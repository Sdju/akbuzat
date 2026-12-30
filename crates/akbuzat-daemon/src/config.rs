//! Daemon configuration parsed from `akbuzat.toml`.

use akbuzat_core::{
    domain::{AppDomains, DomainPattern, DEFAULT_BASE_DOMAIN, DEFAULT_HTTPS_PORT},
    id::valid_id,
    tray::TraySpec,
    Result,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub apps: Vec<AppConfig>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub services: HashMap<String, ServiceConfig>,
    #[serde(default)]
    pub tray: TrayConfig,
    #[serde(default)]
    pub domains: DomainsConfig,
    #[serde(default, skip_serializing_if = "AutostartConfig::is_default")]
    pub autostart: AutostartConfig,
    #[serde(default, skip_serializing_if = "HubClientConfig::is_default")]
    pub hub: HubClientConfig,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HubClientConfig {
    /// Default Hub relay URL (e.g. `wss://hub.example.com`) used in UI and CLI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Optional registration token sent when opening `/v1/listen/*` to the Hub.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    /// Environment variable holding the registration token (defaults to `AKBUZAT_HUB_TOKEN`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_env: Option<String>,
}

impl HubClientConfig {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn normalized_url(&self) -> Option<String> {
        self.url
            .as_deref()
            .map(|u| u.trim().trim_end_matches('/').to_owned())
            .filter(|u| !u.is_empty())
    }

    pub fn resolved_token(&self) -> Option<String> {
        if let Some(tok) = self
            .token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(tok.to_owned());
        }
        let env_name = self
            .token_env
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("AKBUZAT_HUB_TOKEN");
        std::env::var(env_name)
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
    }

    pub fn validate(&self) -> Result<()> {
        if let Some(url) = self.normalized_url() {
            let probe = akbuzat_core::peer::Peer {
                hub: url,
                route: "0".repeat(64),
                public: [0; 32],
            };
            probe
                .ws_url("listen")
                .map_err(|e| format!("invalid hub.url: {e}"))?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutostartConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_autostart_concurrency")]
    pub max_concurrency: usize,
    #[serde(default = "default_autostart_retries")]
    pub retries: u32,
    #[serde(default = "default_autostart_retry_delay_seconds")]
    pub retry_delay_seconds: u64,
}

impl Default for AutostartConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_concurrency: default_autostart_concurrency(),
            retries: default_autostart_retries(),
            retry_delay_seconds: default_autostart_retry_delay_seconds(),
        }
    }
}

impl AutostartConfig {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn validate(&self) -> Result<()> {
        if self.max_concurrency == 0 {
            return Err("invalid autostart.max_concurrency: must be >= 1".into());
        }
        if self.retry_delay_seconds == 0 {
            return Err("invalid autostart.retry_delay_seconds: must be >= 1".into());
        }
        Ok(())
    }
}

fn default_autostart_concurrency() -> usize {
    4
}

fn default_autostart_retries() -> u32 {
    2
}

fn default_autostart_retry_delay_seconds() -> u64 {
    2
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DomainsConfig {
    #[serde(default = "default_base_domain")]
    pub base: String,
    #[serde(default = "default_https_port")]
    pub port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub api_aliases: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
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

#[derive(Debug, Clone, Serialize, Deserialize)]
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

    pub fn save(&self, path: &Path) -> Result<()> {
        let rendered = toml::to_string_pretty(self)?;
        let tmp = path.with_extension("toml.tmp");
        fs::write(&tmp, rendered)?;
        fs::rename(&tmp, path)?;
        Ok(())
    }

    /// Validates all apps, runtime definitions, dependency graph, services, domains, and autostart settings.
    pub fn validate(&self) -> Result<ResolvedDomains> {
        self.autostart.validate()?;
        self.hub.validate()?;
        let mut seen = HashSet::new();
        for app in &self.apps {
            if !akbuzat_core::id::is_valid_app_id(&app.id) {
                return Err(format!("invalid app id '{}'", app.id).into());
            }
            if !seen.insert(app.id.as_str()) {
                return Err(format!("duplicate app id '{}'", app.id).into());
            }
            app.validate()?;
        }
        // Validate depends_on references and check for cycles.
        let by_id: HashMap<&str, &AppConfig> =
            self.apps.iter().map(|a| (a.id.as_str(), a)).collect();
        for app in &self.apps {
            for dep in &app.depends_on {
                if dep == &app.id {
                    return Err(format!("app '{}' cannot depend on itself", app.id).into());
                }
                if !by_id.contains_key(dep.as_str()) {
                    return Err(format!("app '{}' depends on unknown app '{dep}'", app.id).into());
                }
            }
        }
        let mut state: HashMap<&str, u8> = HashMap::new(); // 0=unvisited, 1=visiting, 2=done
        fn dfs<'a>(
            id: &'a str,
            by_id: &HashMap<&'a str, &'a AppConfig>,
            state: &mut HashMap<&'a str, u8>,
        ) -> Result<()> {
            state.insert(id, 1);
            if let Some(app) = by_id.get(id) {
                for dep in &app.depends_on {
                    match state.get(dep.as_str()).copied().unwrap_or(0) {
                        1 => {
                            return Err(format!(
                                "dependency cycle detected involving '{id}' -> '{dep}'"
                            )
                            .into())
                        }
                        0 => dfs(dep.as_str(), by_id, state)?,
                        _ => {}
                    }
                }
            }
            state.insert(id, 2);
            Ok(())
        }
        for app in &self.apps {
            if state.get(app.id.as_str()).copied().unwrap_or(0) == 0 {
                dfs(&app.id, &by_id, &mut state)?;
            }
        }
        let domains = self.resolve_domains()?;
        for (name, svc) in &self.services {
            svc.validate(name, |app| by_id.contains_key(app))?;
        }
        Ok(domains)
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
            if app.resolved_transport() == Transport::None {
                if app.domain.is_some() || !app.aliases.is_empty() || app.wildcard {
                    return Err(format!(
                        "app '{}' has transport = \"none\" and cannot configure HTTP domains",
                        app.id
                    )
                    .into());
                }
                continue;
            }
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

fn default_cwd() -> PathBuf {
    PathBuf::from(".")
}

fn default_grace_seconds() -> u32 {
    5
}

fn default_ready_path() -> String {
    "/healthz".to_owned()
}

fn default_start_timeout_seconds() -> u64 {
    20
}

fn default_stop_timeout_seconds() -> u64 {
    5
}

fn default_restart_delay_seconds() -> u64 {
    2
}

fn default_static_index() -> String {
    "index.html".to_owned()
}

fn is_default_static_index(v: &str) -> bool {
    v == "index.html"
}

fn is_false(v: &bool) -> bool {
    !*v
}

fn is_zero_i32(v: &i32) -> bool {
    *v == 0
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

fn is_default_restart_delay(v: &u64) -> bool {
    *v == default_restart_delay_seconds()
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RestartPolicy {
    #[default]
    #[serde(alias = "never")]
    No,
    OnFailure,
    Always,
}

impl RestartPolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::No => "no",
            Self::OnFailure => "on-failure",
            Self::Always => "always",
        }
    }

    pub fn is_no(&self) -> bool {
        matches!(self, Self::No)
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppRuntime {
    #[default]
    Process,
    Docker,
    Podman,
    Compose,
    Static,
}

impl AppRuntime {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Process => "process",
            Self::Docker => "docker",
            Self::Podman => "podman",
            Self::Compose => "compose",
            Self::Static => "static",
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReadyCheck {
    #[default]
    Http,
    Tcp,
    None,
}

impl ReadyCheck {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Tcp => "tcp",
            Self::None => "none",
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PullPolicy {
    #[default]
    Missing,
    Always,
    Never,
}

impl PullPolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::Always => "always",
            Self::Never => "never",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContainerConfig {
    pub image: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub command: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub volumes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ports: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
    #[serde(default)]
    pub pull: PullPolicy,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_args: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub api_access: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComposeConfig {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profiles: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub build: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub api_access: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StaticConfig {
    /// Root directory to serve static files from (resolved relative to `cwd` if relative; defaults to `cwd`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<PathBuf>,
    /// Enable SPA fallback (rewrite missing paths to `/<index>`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub spa: bool,
    /// Directory index file and SPA fallback target (default `"index.html"`).
    #[serde(
        default = "default_static_index",
        skip_serializing_if = "is_default_static_index"
    )]
    pub index: String,
    /// Enable Caddy directory listing (`file_server browse`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub browse: bool,
}

impl Default for StaticConfig {
    fn default() -> Self {
        Self {
            root: None,
            spa: false,
            index: default_static_index(),
            browse: false,
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShellConfig {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_paths: Vec<PathBuf>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_schemes: Vec<String>,
}

impl ShellConfig {
    pub fn validate(&self) -> Result<()> {
        if self.allowed_paths.len() > akbuzat_core::shell::MAX_ALLOWED_PATHS {
            return Err(format!(
                "shell.allowed_paths exceeds maximum of {} entries",
                akbuzat_core::shell::MAX_ALLOWED_PATHS
            )
            .into());
        }
        for path in &self.allowed_paths {
            let Some(raw) = path.to_str() else {
                return Err("shell.allowed_paths contains non-UTF-8 path".into());
            };
            if !akbuzat_core::shell::validate_shell_path(raw) {
                return Err(format!(
                    "shell.allowed_paths entry '{}' must be a valid absolute path",
                    raw
                )
                .into());
            }
        }
        if self.allowed_schemes.len() > akbuzat_core::shell::MAX_ALLOWED_SCHEMES {
            return Err(format!(
                "shell.allowed_schemes exceeds maximum of {} entries",
                akbuzat_core::shell::MAX_ALLOWED_SCHEMES
            )
            .into());
        }
        for scheme in &self.allowed_schemes {
            if !akbuzat_core::shell::valid_scheme_name(scheme) {
                return Err(format!("invalid shell.allowed_schemes entry '{scheme}'").into());
            }
        }
        Ok(())
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchConfig {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub protocols: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub open_browser: bool,
}

impl LaunchConfig {
    pub fn validate(&self) -> Result<()> {
        if self.protocols.len() > akbuzat_core::launch::MAX_PROTOCOLS_PER_APP {
            return Err(format!(
                "launch.protocols exceeds maximum of {} entries",
                akbuzat_core::launch::MAX_PROTOCOLS_PER_APP
            )
            .into());
        }
        let mut seen = HashSet::new();
        for scheme in &self.protocols {
            let Some(normalized) = akbuzat_core::launch::normalize_protocol_scheme(scheme) else {
                return Err(format!("invalid launch.protocols entry '{scheme}'").into());
            };
            if !seen.insert(normalized) {
                return Err(format!("duplicate launch.protocols entry '{scheme}'").into());
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopConfig {
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<PathBuf>,
    #[serde(default)]
    pub categories: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desktop: Option<DesktopConfig>,
    pub id: String,
    #[serde(default)]
    pub runtime: AppRuntime,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub argv: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub permissions: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<Transport>,
    #[serde(default = "default_cwd")]
    pub cwd: PathBuf,
    #[serde(default = "default_lifetime")]
    pub lifetime: Lifetime,
    #[serde(default = "default_grace_seconds")]
    pub grace_seconds: u32,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready_check: Option<ReadyCheck>,
    #[serde(default = "default_ready_path")]
    pub ready_path: String,
    #[serde(default = "default_start_timeout_seconds")]
    pub start_timeout_seconds: u64,
    #[serde(default = "default_stop_timeout_seconds")]
    pub stop_timeout_seconds: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub autostart: bool,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub autostart_order: i32,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub autostart_delay_seconds: u64,
    #[serde(default, skip_serializing_if = "RestartPolicy::is_no")]
    pub restart: RestartPolicy,
    #[serde(
        default = "default_restart_delay_seconds",
        skip_serializing_if = "is_default_restart_delay"
    )]
    pub restart_delay_seconds: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_restarts: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<ContainerConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compose: Option<ComposeConfig>,
    #[serde(rename = "static", default, skip_serializing_if = "Option::is_none")]
    pub static_site: Option<StaticConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<ShellConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch: Option<LaunchConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<akbuzat_core::window::WindowConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tray: Option<TraySpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shortcuts: Vec<akbuzat_core::shortcut::Shortcut>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub wildcard: bool,
}

fn default_lifetime() -> Lifetime {
    Lifetime::Manual
}

impl AppConfig {
    pub fn resolved_transport(&self) -> Transport {
        self.transport.unwrap_or_else(|| match self.runtime {
            AppRuntime::Process => {
                if self.argv.iter().any(|arg| arg.contains("{socket}")) {
                    Transport::Unix
                } else {
                    Transport::Tcp
                }
            }
            AppRuntime::Docker | AppRuntime::Podman => {
                if self.container.as_ref().and_then(|c| c.port).is_some() {
                    Transport::Tcp
                } else {
                    Transport::None
                }
            }
            AppRuntime::Compose => {
                if self.compose.as_ref().and_then(|c| c.port).is_some() {
                    Transport::Tcp
                } else {
                    Transport::None
                }
            }
            AppRuntime::Static => Transport::Static,
        })
    }

    pub fn resolved_ready_check(&self) -> ReadyCheck {
        self.ready_check
            .unwrap_or_else(|| match self.resolved_transport() {
                Transport::None | Transport::Static => ReadyCheck::None,
                Transport::Tcp | Transport::Unix => ReadyCheck::Http,
            })
    }

    pub fn resolved_static_config(&self) -> Option<StaticConfig> {
        (self.runtime == AppRuntime::Static).then(|| self.static_site.clone().unwrap_or_default())
    }

    /// Resolves the static site root path (relative to `cwd` if `static.root` is relative,
    /// or `cwd` itself if `static.root` is omitted).
    pub fn resolved_static_root(&self) -> Option<PathBuf> {
        let cfg = self.resolved_static_config()?;
        let path = match cfg.root {
            Some(root) if root.is_absolute() => root,
            Some(root) => self.cwd.join(root),
            None => self.cwd.clone(),
        };
        Some(path)
    }

    /// Resolves the static site root to an absolute path using `base_dir` when relative.
    pub fn resolved_static_root_from(&self, base_dir: &Path) -> Option<PathBuf> {
        let path = self.resolved_static_root()?;
        if path.is_absolute() {
            Some(path)
        } else {
            Some(base_dir.join(path))
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.grace_seconds == 0 {
            return Err(format!("app '{}': grace_seconds must be > 0", self.id).into());
        }
        if self.start_timeout_seconds == 0 {
            return Err(format!("app '{}': start_timeout_seconds must be > 0", self.id).into());
        }
        if self.stop_timeout_seconds == 0 {
            return Err(format!("app '{}': stop_timeout_seconds must be > 0", self.id).into());
        }
        if self.restart_delay_seconds == 0 {
            return Err(format!("app '{}': restart_delay_seconds must be > 0", self.id).into());
        }
        if !self.ready_path.starts_with('/') {
            return Err(format!("app '{}': ready_path must start with '/'", self.id).into());
        }
        let mut ids = std::collections::HashSet::new();
        let mut keys = std::collections::HashSet::new();
        for shortcut in &self.shortcuts {
            let code = shortcut
                .validate()
                .map_err(|err| format!("{}: {err}", self.id))?;
            if self.shortcuts.len() > 32 || !ids.insert(&shortcut.id) || !keys.insert(code) {
                return Err(format!("{}: duplicate or excessive shortcuts", self.id).into());
            }
        }
        if let Some(shell) = &self.shell {
            shell
                .validate()
                .map_err(|err| format!("invalid shell config for '{}': {err}", self.id))?;
        }
        if let Some(launch) = &self.launch {
            launch
                .validate()
                .map_err(|err| format!("invalid launch config for '{}': {err}", self.id))?;
        }
        if let Some(window) = &self.window {
            window
                .validate()
                .map_err(|err| format!("invalid window config for '{}': {err}", self.id))?;
        }
        if let Some(spec) = &self.tray {
            spec.validate()
                .map_err(|err| format!("invalid tray config for '{}': {err}", self.id))?;
        }
        let transport = self.resolved_transport();
        let ready = self.resolved_ready_check();
        if transport == Transport::None && ready != ReadyCheck::None {
            return Err(format!(
                "app '{}': transport = \"none\" requires ready_check = \"none\"",
                self.id
            )
            .into());
        }
        if self.runtime != AppRuntime::Static {
            if transport == Transport::Static {
                return Err(format!(
                    "app '{}': transport = \"static\" is only valid for runtime = \"static\"",
                    self.id
                )
                .into());
            }
            if self.static_site.is_some() {
                return Err(format!(
                    "app '{}': [apps.static] requires runtime = \"static\"",
                    self.id
                )
                .into());
            }
        }
        match self.runtime {
            AppRuntime::Process => {
                if self.argv.is_empty() {
                    return Err(format!(
                        "app '{}': process runtime requires non-empty argv",
                        self.id
                    )
                    .into());
                }
            }
            AppRuntime::Docker | AppRuntime::Podman => {
                let container = self.container.as_ref().ok_or_else(|| {
                    format!(
                        "app '{}': {} runtime requires [apps.container] configuration",
                        self.id,
                        self.runtime.as_str()
                    )
                })?;
                if container.image.trim().is_empty() {
                    return Err(
                        format!("app '{}': container.image cannot be empty", self.id).into(),
                    );
                }
                if transport == Transport::Unix {
                    return Err(format!(
                        "app '{}': container runtime does not support unix transport (use tcp or none)",
                        self.id
                    )
                    .into());
                }
                if transport == Transport::Tcp && container.port.is_none() {
                    return Err(format!(
                        "app '{}': container with tcp transport requires container.port",
                        self.id
                    )
                    .into());
                }
            }
            AppRuntime::Compose => {
                let compose = self.compose.as_ref().ok_or_else(|| {
                    format!(
                        "app '{}': compose runtime requires [apps.compose] configuration",
                        self.id
                    )
                })?;
                if let Some(engine) = &compose.engine {
                    if engine != "docker" && engine != "podman" {
                        return Err(format!(
                            "app '{}': compose.engine must be 'docker' or 'podman'",
                            self.id
                        )
                        .into());
                    }
                }
                if transport == Transport::Unix {
                    return Err(format!(
                        "app '{}': compose runtime does not support unix transport (use tcp or none)",
                        self.id
                    )
                    .into());
                }
            }
            AppRuntime::Static => {
                if transport != Transport::Static {
                    return Err(format!(
                        "app '{}': static runtime requires transport = \"static\"",
                        self.id
                    )
                    .into());
                }
                if ready != ReadyCheck::None {
                    return Err(format!(
                        "app '{}': static runtime requires ready_check = \"none\"",
                        self.id
                    )
                    .into());
                }
                if !self.argv.is_empty() {
                    return Err(
                        format!("app '{}': static runtime does not use argv", self.id).into(),
                    );
                }
                if self.container.is_some() || self.compose.is_some() {
                    return Err(format!(
                        "app '{}': static runtime cannot configure [apps.container] or [apps.compose]",
                        self.id
                    )
                    .into());
                }
                let static_cfg = self.resolved_static_config().unwrap_or_default();
                let root_path = self.resolved_static_root().unwrap_or_default();
                let root_str = root_path.to_string_lossy();
                if root_str.trim().is_empty()
                    || root_str.contains('\n')
                    || root_str.contains('\r')
                    || root_str.contains('\0')
                {
                    return Err(format!(
                        "app '{}': static root path must be non-empty and single-line",
                        self.id
                    )
                    .into());
                }
                let idx = static_cfg.index.as_str();
                if idx.is_empty()
                    || idx.starts_with('/')
                    || idx.contains('\\')
                    || idx.contains("..")
                    || idx.chars().any(|c| {
                        c.is_whitespace() || c.is_control() || matches!(c, '"' | '{' | '}')
                    })
                {
                    return Err(format!(
                        "app '{}': invalid static.index '{}'",
                        self.id, static_cfg.index
                    )
                    .into());
                }
            }
        }
        Ok(())
    }

    pub fn needs_container_api_bridge(&self) -> bool {
        match self.runtime {
            AppRuntime::Docker | AppRuntime::Podman => {
                self.container.as_ref().is_some_and(|c| c.api_access)
            }
            AppRuntime::Compose => self.compose.as_ref().is_some_and(|c| c.api_access),
            AppRuntime::Process | AppRuntime::Static => false,
        }
    }
}

#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Lifetime {
    Tabs,
    Manual,
}

impl Lifetime {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tabs => "tabs",
            Self::Manual => "manual",
        }
    }
}

#[derive(Debug, Deserialize, Serialize, Default, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Transport {
    #[default]
    Tcp,
    Unix,
    None,
    Static,
}

impl Transport {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tcp => "tcp",
            Self::Unix => "unix",
            Self::None => "none",
            Self::Static => "static",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceConfig {
    pub methods: Vec<String>,
    #[serde(flatten)]
    pub backend: ServiceBackend,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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

    #[test]
    fn validates_container_compose_none_transport_and_depends_on() {
        let valid = parse_config(
            r#"
            [[apps]]
            id = "postgres"
            runtime = "docker"
            lifetime = "manual"
            grace_seconds = 5
            start_timeout_seconds = 60
            stop_timeout_seconds = 15

            [apps.env]
            POSTGRES_PASSWORD = "secret"

            [apps.container]
            image = "postgres:16-alpine"
            volumes = ["./pgdata:/var/lib/postgresql/data"]

            [[apps]]
            id = "web"
            runtime = "docker"
            lifetime = "tabs"
            grace_seconds = 10
            ready_check = "http"
            ready_path = "/api/health"
            depends_on = ["postgres"]

            [apps.container]
            image = "grafana/grafana:latest"
            port = 3000
            api_access = true

            [[apps]]
            id = "stack"
            runtime = "compose"
            lifetime = "manual"
            grace_seconds = 5
            ready_check = "tcp"

            [apps.compose]
            files = ["docker-compose.yml"]
            port = 8080
            "#,
        );
        let domains = valid.validate().unwrap();
        assert!(!domains.apps.contains_key("postgres"));
        assert!(domains.apps.contains_key("web"));
        assert!(domains.apps.contains_key("stack"));
        assert_eq!(valid.apps[0].resolved_transport(), Transport::None);
        assert_eq!(valid.apps[0].resolved_ready_check(), ReadyCheck::None);
        assert_eq!(valid.apps[1].resolved_transport(), Transport::Tcp);
        assert_eq!(valid.apps[1].resolved_ready_check(), ReadyCheck::Http);

        // Dependency cycle is rejected
        let cycle = parse_config(
            r#"
            [[apps]]
            id = "a"
            argv = ["node", "a.mjs", "{port}"]
            depends_on = ["b"]

            [[apps]]
            id = "b"
            argv = ["node", "b.mjs", "{port}"]
            depends_on = ["a"]
            "#,
        );
        assert!(cycle.validate().is_err());

        // Unknown dependency is rejected
        let missing_dep = parse_config(
            r#"
            [[apps]]
            id = "a"
            argv = ["node", "a.mjs", "{port}"]
            depends_on = ["nonexistent"]
            "#,
        );
        assert!(missing_dep.validate().is_err());

        // transport = "none" with domain is rejected
        let bad_domain = parse_config(
            r#"
            [[apps]]
            id = "bg"
            runtime = "docker"
            domain = "bg.local"

            [apps.container]
            image = "redis:alpine"
            "#,
        );
        assert!(bad_domain.validate().is_err());
    }

    #[test]
    fn validates_autostart_and_restart_policies() {
        let cfg = parse_config(
            r#"
            [autostart]
            enabled = true
            max_concurrency = 2
            retries = 3
            retry_delay_seconds = 1

            [[apps]]
            id = "redis"
            runtime = "docker"
            autostart = true
            autostart_order = -10
            restart = "on-failure"
            restart_delay_seconds = 3
            max_restarts = 5

            [apps.container]
            image = "redis:7-alpine"

            [[apps]]
            id = "worker"
            argv = ["node", "worker.mjs"]
            transport = "none"
            ready_check = "none"
            depends_on = ["redis"]
            autostart = true
            autostart_delay_seconds = 2
            restart = "always"
            "#,
        );
        cfg.validate().unwrap();
        assert_eq!(cfg.autostart.max_concurrency, 2);
        assert_eq!(cfg.autostart.retries, 3);
        assert!(cfg.apps[0].autostart);
        assert_eq!(cfg.apps[0].autostart_order, -10);
        assert_eq!(cfg.apps[0].restart, RestartPolicy::OnFailure);
        assert_eq!(cfg.apps[0].restart_delay_seconds, 3);
        assert_eq!(cfg.apps[0].max_restarts, Some(5));
        assert_eq!(cfg.apps[1].restart, RestartPolicy::Always);
        assert_eq!(cfg.apps[1].autostart_delay_seconds, 2);

        let bad_concurrency = parse_config(
            r#"
            [autostart]
            max_concurrency = 0
            "#,
        );
        assert!(bad_concurrency.validate().is_err());

        let bad_restart_delay = parse_config(
            r#"
            [[apps]]
            id = "w"
            argv = ["sh", "-c", "sleep 1"]
            transport = "none"
            ready_check = "none"
            restart = "always"
            restart_delay_seconds = 0
            "#,
        );
        assert!(bad_restart_delay.validate().is_err());
    }

    #[test]
    fn validates_static_and_spa_apps() {
        let cfg = parse_config(
            r#"
            [[apps]]
            id = "docs"
            runtime = "static"
            cwd = "./docs-site"

            [[apps]]
            id = "myspa"
            runtime = "static"
            cwd = "/srv/frontend"
            domain = "app.local"

            [apps.static]
            root = "dist"
            spa = true
            index = "app.html"
            browse = true
            "#,
        );
        let domains = cfg.validate().unwrap();
        assert_eq!(cfg.apps[0].resolved_transport(), Transport::Static);
        assert_eq!(cfg.apps[0].resolved_ready_check(), ReadyCheck::None);
        assert_eq!(
            cfg.apps[0].resolved_static_root().as_deref(),
            Some(Path::new("./docs-site"))
        );
        assert!(!cfg.apps[0].resolved_static_config().unwrap().spa);
        assert!(domains.apps.contains_key("docs"));

        assert_eq!(
            cfg.apps[1].resolved_static_root().as_deref(),
            Some(Path::new("/srv/frontend/dist"))
        );
        let spa_cfg = cfg.apps[1].resolved_static_config().unwrap();
        assert!(spa_cfg.spa);
        assert_eq!(spa_cfg.index, "app.html");
        assert!(spa_cfg.browse);
        assert_eq!(
            domains.apps["myspa"].primary_url("/").as_deref(),
            Some("https://app.local:8443/")
        );

        // Static app cannot specify argv
        let bad_argv = parse_config(
            r#"
            [[apps]]
            id = "bad"
            runtime = "static"
            argv = ["caddy", "file-server"]
            "#,
        );
        assert!(bad_argv.validate().is_err());

        // Process app cannot use [apps.static]
        let bad_section = parse_config(
            r#"
            [[apps]]
            id = "bad"
            argv = ["node", "server.mjs", "{port}"]
            [apps.static]
            spa = true
            "#,
        );
        assert!(bad_section.validate().is_err());

        // Path traversal / invalid index rejected
        let bad_index = parse_config(
            r#"
            [[apps]]
            id = "bad"
            runtime = "static"
            [apps.static]
            index = "../secret.html"
            "#,
        );
        assert!(bad_index.validate().is_err());
    }
}
