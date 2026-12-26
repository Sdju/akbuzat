//! Daemon configuration parsed from `akbuzat.toml`.

use akbuzat_core::{
    domain::{AppDomains, DomainPattern, DEFAULT_BASE_DOMAIN, DEFAULT_HTTPS_PORT},
    id::valid_id,
    tray::TraySpec,
    Result,
};
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub apps: Vec<AppConfig>,
    #[serde(default)]
    pub services: HashMap<String, ServiceConfig>,
    #[serde(default)]
    pub tray: TrayConfig,
    #[serde(default)]
    pub domains: DomainsConfig,
}

#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct DomainsConfig {
    #[serde(default = "default_base_domain")]
    pub base: String,
    #[serde(default = "default_https_port")]
    pub port: u16,
    #[serde(default)]
    pub api: Option<String>,
    #[serde(default)]
    pub ui: Option<String>,
    #[serde(default)]
    pub api_aliases: Vec<String>,
    #[serde(default)]
    pub ui_aliases: Vec<String>,
}

impl Default for DomainsConfig {
    fn default() -> Self {
        Self {
            base: default_base_domain(),
            port: default_https_port(),
            api: None,
            ui: None,
            api_aliases: Vec::new(),
            ui_aliases: Vec::new(),
        }
    }
}

fn default_base_domain() -> String {
    DEFAULT_BASE_DOMAIN.to_owned()
}

fn default_https_port() -> u16 {
    DEFAULT_HTTPS_PORT
}

/// Validated and deduplicated global + per-app domain configuration.
#[derive(Debug, Clone)]
pub struct ResolvedDomains {
    pub base: String,
    pub port: u16,
    pub api_hosts: Vec<String>,
    pub ui_hosts: Vec<String>,
    pub apps: HashMap<String, AppDomains>,
}

impl ResolvedDomains {
    /// Returns all allowed operator UI/API hostnames (excluding loopback, which is always allowed).
    pub fn allowed_ui_hosts(&self) -> HashSet<String> {
        self.api_hosts
            .iter()
            .chain(self.ui_hosts.iter())
            .cloned()
            .collect()
    }
}

#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct TrayConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl Default for TrayConfig {
    fn default() -> Self {
        Self { enabled: true }
    }
}

fn default_true() -> bool {
    true
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        Ok(toml::from_str(&fs::read_to_string(path)?)?)
    }

    /// Validates and resolves global `[domains]` and per-app `domain` / `aliases` / `wildcard` settings.
    pub fn resolve_domains(&self) -> Result<ResolvedDomains> {
        if self.domains.port == 0 {
            return Err("invalid domains.port: must be between 1 and 65535".into());
        }
        let base = DomainPattern::parse_exact(&self.domains.base)
            .map_err(|err| format!("invalid domains.base: {err}"))?;

        let api_primary = match &self.domains.api {
            Some(raw) => DomainPattern::parse_exact(raw)
                .map_err(|err| format!("invalid domains.api: {err}"))?,
            None => format!("api.{base}"),
        };
        let ui_primary = match &self.domains.ui {
            Some(raw) => DomainPattern::parse_exact(raw)
                .map_err(|err| format!("invalid domains.ui: {err}"))?,
            None => format!("ui.{base}"),
        };

        let mut api_hosts = vec![api_primary];
        for raw in &self.domains.api_aliases {
            let host = DomainPattern::parse_exact(raw)
                .map_err(|err| format!("invalid domains.api_aliases entry '{raw}': {err}"))?;
            if !api_hosts.contains(&host) {
                api_hosts.push(host);
            }
        }

        let mut ui_hosts = vec![ui_primary];
        for raw in &self.domains.ui_aliases {
            let host = DomainPattern::parse_exact(raw)
                .map_err(|err| format!("invalid domains.ui_aliases entry '{raw}': {err}"))?;
            if !ui_hosts.contains(&host) {
                ui_hosts.push(host);
            }
        }

        let mut claimed: HashMap<DomainPattern, String> = HashMap::new();
        for host in &api_hosts {
            claimed.insert(DomainPattern::Exact(host.clone()), "api".into());
        }
        for host in &ui_hosts {
            let pat = DomainPattern::Exact(host.clone());
            if let Some(owner) = claimed.insert(pat, "ui".into()) {
                return Err(format!("domain '{host}' conflicts with {owner}").into());
            }
        }

        let mut apps = HashMap::new();
        for app in &self.apps {
            let primary = match &app.domain {
                Some(raw) => DomainPattern::parse(raw)
                    .map_err(|err| format!("invalid domain for app '{}': {err}", app.id))?,
                None => DomainPattern::Exact(format!("{}.{base}", app.id)),
            };

            let mut patterns = vec![primary.clone()];

            if app.wildcard {
                match &primary {
                    DomainPattern::Exact(host) => {
                        let wild = DomainPattern::Wildcard(host.clone());
                        if !patterns.contains(&wild) {
                            patterns.push(wild);
                        }
                    }
                    DomainPattern::Wildcard(_) => {
                        return Err(format!(
                            "app '{}' cannot set wildcard = true when domain '{}' is already a wildcard",
                            app.id, primary
                        )
                        .into());
                    }
                }
            }

            for raw in &app.aliases {
                let pat = DomainPattern::parse(raw)
                    .map_err(|err| format!("invalid alias '{raw}' for app '{}': {err}", app.id))?;
                if !patterns.contains(&pat) {
                    patterns.push(pat);
                }
            }

            for pat in &patterns {
                if let Some(owner) = claimed.insert(pat.clone(), format!("app '{}'", app.id)) {
                    return Err(format!(
                        "domain '{pat}' for app '{}' conflicts with {owner}",
                        app.id
                    )
                    .into());
                }
            }

            let primary_host = patterns
                .iter()
                .find_map(|p| p.as_exact().map(str::to_owned));
            let healthcheck_host = primary_host.clone().unwrap_or_else(|| {
                patterns
                    .iter()
                    .find_map(|p| p.wildcard_suffix().map(|s| format!("{}.{s}", app.id)))
                    .unwrap_or_else(|| format!("{}.{base}", app.id))
            });

            apps.insert(
                app.id.clone(),
                AppDomains {
                    patterns,
                    primary_host,
                    port: self.domains.port,
                    healthcheck_host,
                },
            );
        }

        Ok(ResolvedDomains {
            base,
            port: self.domains.port,
            api_hosts,
            ui_hosts,
            apps,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppConfig {
    pub id: String,
    pub argv: Vec<String>,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(default)]
    pub transport: Option<Transport>,
    pub cwd: PathBuf,
    pub lifetime: Lifetime,
    pub grace_seconds: u32,
    #[serde(default)]
    pub tray: Option<TraySpec>,
    #[serde(default)]
    pub domain: Option<String>,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub wildcard: bool,
}

impl AppConfig {
    pub fn resolved_transport(&self) -> Transport {
        self.transport.unwrap_or_else(|| {
            if self.argv.iter().any(|arg| arg.contains("{socket}")) {
                Transport::Unix
            } else {
                Transport::Tcp
            }
        })
    }
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Lifetime {
    Tabs,
    Manual,
}

#[derive(Deserialize, Default, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Transport {
    #[default]
    Tcp,
    Unix,
}

#[derive(Deserialize)]
pub struct ServiceConfig {
    pub methods: Vec<String>,
    #[serde(flatten)]
    pub backend: ServiceBackend,
}

#[derive(Deserialize)]
#[serde(tag = "transport", rename_all = "lowercase")]
pub enum ServiceBackend {
    Stdio { argv: Vec<String> },
    Http { app: String, path: String },
}

impl ServiceConfig {
    pub fn validate(&self, name: &str, app_exists: impl Fn(&str) -> bool) -> Result<()> {
        if !valid_id(name) || self.methods.is_empty() {
            return Err("invalid service".into());
        }
        match &self.backend {
            ServiceBackend::Stdio { argv } if !argv.is_empty() => Ok(()),
            ServiceBackend::Http { app, path } if app_exists(app) && path.starts_with('/') => {
                Ok(())
            }
            _ => Err(format!("invalid service backend {name}").into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_config(toml_str: &str) -> Config {
        toml::from_str(toml_str).unwrap()
    }

    #[test]
    fn default_domains_match_legacy_behavior() {
        let cfg = parse_config(
            r#"
            [[apps]]
            id = "myide"
            argv = ["node", "server.mjs", "{port}"]
            cwd = "."
            lifetime = "tabs"
            grace_seconds = 5
            "#,
        );
        let resolved = cfg.resolve_domains().unwrap();
        assert_eq!(resolved.base, "ak.localhost");
        assert_eq!(resolved.port, 8443);
        assert_eq!(resolved.api_hosts, vec!["api.ak.localhost"]);
        assert_eq!(resolved.ui_hosts, vec!["ui.ak.localhost"]);
        let app = &resolved.apps["myide"];
        assert_eq!(app.pattern_strings(), vec!["myide.ak.localhost"]);
        assert_eq!(
            app.primary_url("/").as_deref(),
            Some("https://myide.ak.localhost:8443/")
        );
    }

    #[test]
    fn custom_domain_aliases_wildcard_and_global_domains() {
        let cfg = parse_config(
            r#"
            [domains]
            base = "dev.localhost"
            port = 9443
            api = "api.local"
            ui = "panel.local"
            ui_aliases = ["ui.dev.localhost"]

            [[apps]]
            id = "myide"
            argv = ["node", "server.mjs", "{port}"]
            cwd = "."
            lifetime = "tabs"
            grace_seconds = 5
            domain = "ide.local"
            wildcard = true
            aliases = ["code.dev.localhost", "*.preview.local", "ide.local"]

            [[apps]]
            id = "tenants"
            argv = ["node", "server.mjs", "{port}"]
            cwd = "."
            lifetime = "manual"
            grace_seconds = 5
            domain = "*.tenants.local"
            "#,
        );
        let resolved = cfg.resolve_domains().unwrap();
        assert_eq!(resolved.base, "dev.localhost");
        assert_eq!(resolved.port, 9443);
        assert_eq!(resolved.api_hosts, vec!["api.local"]);
        assert_eq!(resolved.ui_hosts, vec!["panel.local", "ui.dev.localhost"]);

        let myide = &resolved.apps["myide"];
        assert_eq!(
            myide.pattern_strings(),
            vec![
                "ide.local",
                "*.ide.local",
                "code.dev.localhost",
                "*.preview.local"
            ]
        );
        assert_eq!(
            myide.primary_url("/work").as_deref(),
            Some("https://ide.local:9443/work")
        );

        let tenants = &resolved.apps["tenants"];
        assert_eq!(tenants.pattern_strings(), vec!["*.tenants.local"]);
        assert_eq!(tenants.primary_url("/"), None);
        assert_eq!(
            tenants.healthcheck_host_header(),
            "tenants.tenants.local:9443"
        );
    }

    #[test]
    fn rejects_conflicting_or_invalid_domain_configs() {
        // Duplicate across apps
        let dup = parse_config(
            r#"
            [[apps]]
            id = "a"
            argv = ["node", "a.mjs"]
            cwd = "."
            lifetime = "manual"
            grace_seconds = 5
            domain = "shared.local"

            [[apps]]
            id = "b"
            argv = ["node", "b.mjs"]
            cwd = "."
            lifetime = "manual"
            grace_seconds = 5
            aliases = ["shared.local"]
            "#,
        );
        assert!(dup.resolve_domains().is_err());

        // Conflicts with api/ui
        let ui_conflict = parse_config(
            r#"
            [[apps]]
            id = "a"
            argv = ["node", "a.mjs"]
            cwd = "."
            lifetime = "manual"
            grace_seconds = 5
            aliases = ["ui.ak.localhost"]
            "#,
        );
        assert!(ui_conflict.resolve_domains().is_err());

        // wildcard = true on wildcard domain
        let nested_wild = parse_config(
            r#"
            [[apps]]
            id = "a"
            argv = ["node", "a.mjs"]
            cwd = "."
            lifetime = "manual"
            grace_seconds = 5
            domain = "*.foo.local"
            wildcard = true
            "#,
        );
        assert!(nested_wild.resolve_domains().is_err());

        // Exact + wildcard on different apps is ALLOWED (exact overrides wildcard)
        let exact_and_wild = parse_config(
            r#"
            [[apps]]
            id = "admin"
            argv = ["node", "a.mjs"]
            cwd = "."
            lifetime = "manual"
            grace_seconds = 5
            domain = "admin.tenants.local"

            [[apps]]
            id = "tenants"
            argv = ["node", "b.mjs"]
            cwd = "."
            lifetime = "manual"
            grace_seconds = 5
            domain = "*.tenants.local"
            "#,
        );
        assert!(exact_and_wild.resolve_domains().is_ok());
    }
}
