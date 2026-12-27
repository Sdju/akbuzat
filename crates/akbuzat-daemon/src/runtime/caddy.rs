//! Caddyfile generation, managed Caddy reverse-proxy startup, and local CA trust management.

use crate::config::{AppConfig, AppRuntime};
use akbuzat_core::{
    domain::{
        is_single_level_subdomain, AppDomains, DomainPattern, DEFAULT_BASE_DOMAIN,
        DEFAULT_HTTPS_PORT,
    },
    Result,
};
use serde_json::json;
use std::{
    fs,
    net::{SocketAddr, TcpListener},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::process::{Child, Command};

/// Relative path to Caddy's local Root CA certificate inside a runtime directory.
pub const ROOT_CA_REL_PATH: &str = "caddy/pki/authorities/local/root.crt";

/// Relative path to Caddy's wildcard leaf certificate for `*.ak.localhost`.
pub const WILDCARD_CERT_REL_PATH: &str =
    "caddy/certificates/local/wildcard_.ak.localhost/wildcard_.ak.localhost.crt";

fn caddy_binary_name() -> &'static str {
    if cfg!(windows) {
        "caddy.exe"
    } else {
        "caddy"
    }
}

fn resolve_caddy_bin() -> PathBuf {
    if let Ok(explicit) = std::env::var("CADDY_BIN") {
        if !explicit.is_empty() {
            return PathBuf::from(explicit);
        }
    }
    let name = caddy_binary_name();
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    let local = PathBuf::from("target").join("usr").join("bin").join(name);
    if local.is_file() {
        return local;
    }
    if let Ok(exe) = std::env::current_exe() {
        // e.g. target/debug/akbuzat -> target/usr/bin/caddy
        if let Some(target_dir) = exe.parent().and_then(Path::parent) {
            let sibling = target_dir.join("usr").join("bin").join(name);
            if sibling.is_file() {
                return sibling;
            }
        }
    }
    PathBuf::from(name)
}

fn caddy_not_found_err(err: std::io::Error, bin: &Path) -> akbuzat_core::Error {
    if err.kind() == std::io::ErrorKind::NotFound {
        format!(
            "caddy binary not found at '{}' (install caddy in PATH, set CADDY_BIN, or place it in target/usr/bin)",
            bin.display()
        )
        .into()
    } else {
        err.into()
    }
}

enum CaddyAppTarget {
    Proxy {
        upstream: String,
    },
    Static {
        root: PathBuf,
        spa: bool,
        index: String,
        browse: bool,
        with_auth: bool,
    },
}

struct CaddyAppRoute {
    id: String,
    target: CaddyAppTarget,
    patterns: Vec<DomainPattern>,
}

fn quote_caddy_token(raw: &str) -> String {
    let escaped = raw.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

pub struct Caddyfile {
    api_addr: SocketAddr,
    admin_addr: Option<SocketAddr>,
    auth_address: String,
    credential: String,
    base_domain: String,
    port: u16,
    api_hosts: Vec<String>,
    ui_hosts: Vec<String>,
    apps: Vec<CaddyAppRoute>,
}

impl Caddyfile {
    pub fn new(api_addr: SocketAddr, auth_address: String, secret: &str) -> Self {
        Self::with_domains(
            api_addr,
            auth_address,
            secret,
            DEFAULT_BASE_DOMAIN.to_owned(),
            DEFAULT_HTTPS_PORT,
            vec![format!("api.{DEFAULT_BASE_DOMAIN}")],
            vec![format!("ui.{DEFAULT_BASE_DOMAIN}")],
        )
    }

    pub fn with_domains(
        api_addr: SocketAddr,
        auth_address: String,
        secret: &str,
        base_domain: String,
        port: u16,
        api_hosts: Vec<String>,
        ui_hosts: Vec<String>,
    ) -> Self {
        let credential = if secret.is_empty() {
            String::new()
        } else {
            format!("header_up X-Akbuzat-Auth {secret}")
        };
        Self {
            api_addr,
            admin_addr: None,
            auth_address,
            credential,
            base_domain,
            port,
            api_hosts,
            ui_hosts,
            apps: Vec::new(),
        }
    }

    pub fn with_admin_addr(mut self, admin_addr: SocketAddr) -> Self {
        self.admin_addr = Some(admin_addr);
        self
    }

    pub fn add_app(&mut self, id: &str, upstream: &str) {
        let default_host = DomainPattern::Exact(format!("{id}.{}", self.base_domain));
        self.add_app_with_domains(id, upstream, vec![default_host]);
    }

    pub fn add_app_with_domains(&mut self, id: &str, upstream: &str, patterns: Vec<DomainPattern>) {
        self.apps.push(CaddyAppRoute {
            id: id.to_string(),
            target: CaddyAppTarget::Proxy {
                upstream: upstream.to_string(),
            },
            patterns,
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_static_app_with_domains(
        &mut self,
        id: &str,
        root: PathBuf,
        spa: bool,
        index: String,
        browse: bool,
        with_auth: bool,
        patterns: Vec<DomainPattern>,
    ) {
        self.apps.push(CaddyAppRoute {
            id: id.to_string(),
            target: CaddyAppTarget::Static {
                root,
                spa,
                index,
                browse,
                with_auth,
            },
            patterns,
        });
    }

    pub fn register_app(
        &mut self,
        app: &AppConfig,
        upstream: Option<&str>,
        domains: Option<&AppDomains>,
        base_dir: &Path,
    ) {
        let Some(dom) = domains else {
            return;
        };
        if app.runtime == AppRuntime::Static {
            if let (Some(cfg), Some(root)) = (
                app.resolved_static_config(),
                app.resolved_static_root_from(base_dir),
            ) {
                self.add_static_app_with_domains(
                    &app.id,
                    root,
                    cfg.spa,
                    cfg.index,
                    cfg.browse,
                    !app.depends_on.is_empty(),
                    dom.patterns.clone(),
                );
            }
        } else if let Some(upstream) = upstream {
            self.add_app_with_domains(&app.id, upstream, dom.patterns.clone());
        }
    }

    fn render_forward_auth(&self, id: &str, indent: &str) -> String {
        let cred_line = if self.credential.is_empty() {
            String::new()
        } else {
            format!("{indent}  {}\n", self.credential)
        };
        format!(
            "{indent} forward_auth {auth_address} {{\n\
             {cred_line}\
             {indent}  uri /check/{id}\n\
             {indent} }}\n",
            auth_address = self.auth_address,
        )
    }

    fn render_app_route(&self, app: &CaddyAppRoute, indent: &str) -> String {
        match &app.target {
            CaddyAppTarget::Proxy { upstream } => format!(
                "{indent}route {{\n\
                 {auth}\
                 {indent} reverse_proxy {upstream}\n\
                 {indent}}}\n",
                auth = self.render_forward_auth(&app.id, indent),
            ),
            CaddyAppTarget::Static {
                root,
                spa,
                index,
                browse,
                with_auth,
            } => {
                let mut out = format!("{indent}route {{\n");
                if *with_auth {
                    out.push_str(&self.render_forward_auth(&app.id, indent));
                }
                let root_quoted = quote_caddy_token(&root.to_string_lossy());
                out.push_str(&format!("{indent} root * {root_quoted}\n"));
                out.push_str(&format!("{indent} encode zstd gzip\n"));
                if *spa {
                    out.push_str(&format!("{indent} try_files {{path}} {{path}}/ /{index}\n"));
                }
                if index != "index.html" || *browse {
                    out.push_str(&format!("{indent} file_server {{\n"));
                    if index != "index.html" {
                        out.push_str(&format!("{indent}  index {index}\n"));
                    }
                    if *browse {
                        out.push_str(&format!("{indent}  browse\n"));
                    }
                    out.push_str(&format!("{indent} }}\n"));
                } else {
                    out.push_str(&format!("{indent} file_server\n"));
                }
                out.push_str(&format!("{indent}}}\n"));
                out
            }
        }
    }

    pub fn render(&self) -> String {
        let admin_directive = match self.admin_addr {
            Some(addr) => format!("admin {addr}"),
            None => "admin off".to_owned(),
        };
        let mut content = format!(
            "{{\n\
             \x20{admin_directive}\n\
             \x20auto_https disable_redirects\n\
             \x20skip_install_trust\n\
             \x20servers {{\n\
             \x20 strict_sni_host on\n\
             \x20}}\n\
             }}\n"
        );

        let api_base: Vec<&str> = self
            .api_hosts
            .iter()
            .filter(|h| is_single_level_subdomain(h, &self.base_domain))
            .map(String::as_str)
            .collect();
        let ui_base: Vec<&str> = self
            .ui_hosts
            .iter()
            .filter(|h| is_single_level_subdomain(h, &self.base_domain))
            .map(String::as_str)
            .collect();

        let mut app_exact_base: Vec<(usize, &CaddyAppRoute, Vec<&str>)> = Vec::new();
        let mut app_wild_base: Option<&CaddyAppRoute> = None;

        for (i, app) in self.apps.iter().enumerate() {
            let mut exacts = Vec::new();
            for pat in &app.patterns {
                if pat.is_single_subdomain_of(&self.base_domain) {
                    if let Some(host) = pat.as_exact() {
                        exacts.push(host);
                    }
                } else if pat.is_wildcard_of(&self.base_domain) {
                    app_wild_base = Some(app);
                }
            }
            if !exacts.is_empty() {
                app_exact_base.push((i, app, exacts));
            }
        }

        let has_base_block = !api_base.is_empty()
            || !ui_base.is_empty()
            || !app_exact_base.is_empty()
            || app_wild_base.is_some();

        if has_base_block {
            content.push_str(&format!(
                "https://*.{base}:{port} {{\n\
                 \x20bind 127.0.0.1 [::1]\n\
                 \x20tls internal\n",
                base = self.base_domain,
                port = self.port,
            ));

            if !api_base.is_empty() {
                content.push_str(&format!(
                    " @api host {hosts}\n\
                     \x20handle @api {{\n\
                     \x20 reverse_proxy {api_addr}\n\
                     \x20}}\n",
                    hosts = api_base.join(" "),
                    api_addr = self.api_addr,
                ));
            }

            if !ui_base.is_empty() {
                content.push_str(&format!(
                    " @ui host {hosts}\n\
                     \x20handle @ui {{\n\
                     \x20 reverse_proxy {api_addr}\n\
                     \x20}}\n",
                    hosts = ui_base.join(" "),
                    api_addr = self.api_addr,
                ));
            }

            for (i, app, exacts) in &app_exact_base {
                content.push_str(&format!(
                    " @app_{i} host {hosts}\n\
                     \x20handle @app_{i} {{\n",
                    hosts = exacts.join(" "),
                ));
                content.push_str(&self.render_app_route(app, "  "));
                content.push_str(" }\n");
            }

            if let Some(app) = app_wild_base {
                content.push_str(" handle {\n");
                content.push_str(&self.render_app_route(app, "  "));
                content.push_str(" }\n");
            } else {
                content.push_str(" handle {\n  respond 404\n }\n");
            }
            content.push_str("}\n");
        }

        // Dedicated site blocks for custom exact hosts and wildcards outside `*.<base>`.
        for host in self
            .api_hosts
            .iter()
            .chain(self.ui_hosts.iter())
            .filter(|h| !is_single_level_subdomain(h, &self.base_domain))
        {
            content.push_str(&format!(
                "https://{host}:{port} {{\n\
                 \x20bind 127.0.0.1 [::1]\n\
                 \x20tls internal\n\
                 \x20reverse_proxy {api_addr}\n\
                 }}\n",
                port = self.port,
                api_addr = self.api_addr,
            ));
        }

        for app in &self.apps {
            for pat in &app.patterns {
                if pat.is_single_subdomain_of(&self.base_domain)
                    || pat.is_wildcard_of(&self.base_domain)
                {
                    continue;
                }
                content.push_str(&format!(
                    "https://{pat}:{port} {{\n\
                     \x20bind 127.0.0.1 [::1]\n\
                     \x20tls internal\n",
                    port = self.port,
                ));
                content.push_str(&self.render_app_route(app, " "));
                content.push_str("}\n");
            }
        }

        content
    }

    pub fn spawn(self, dir: &Path) -> Result<Child> {
        let file = dir.join("Caddyfile");
        fs::write(&file, self.render())?;
        let caddy_bin = resolve_caddy_bin();
        Command::new(&caddy_bin)
            .args(["run", "--config"])
            .arg(file)
            .env("XDG_DATA_HOME", dir)
            .env("XDG_CONFIG_HOME", dir)
            .kill_on_drop(true)
            .spawn()
            .map_err(|err| caddy_not_found_err(err, &caddy_bin))
    }

    pub async fn reload(self, dir: &Path) -> Result<()> {
        let admin_addr = self
            .admin_addr
            .ok_or("caddy reload requires an admin address")?;
        let file = dir.join("Caddyfile");
        fs::write(&file, self.render())?;
        let caddy_bin = resolve_caddy_bin();
        let output = Command::new(&caddy_bin)
            .args(["reload", "--config"])
            .arg(&file)
            .args(["--address", &admin_addr.to_string()])
            .env("XDG_DATA_HOME", dir)
            .env("XDG_CONFIG_HOME", dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .await
            .map_err(|err| caddy_not_found_err(err, &caddy_bin))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!(
                "caddy reload failed with {}: {}",
                output.status,
                stderr.trim()
            )
            .into());
        }
        Ok(())
    }
}

fn trust_bootstrap_config(admin_addr: SocketAddr) -> String {
    json!({
        "admin": {
            "listen": admin_addr.to_string(),
        },
        "apps": {
            "pki": {
                "certificate_authorities": {
                    "local": {
                        "install_trust": false,
                    }
                }
            }
        }
    })
    .to_string()
}

fn ensure_runtime_dir(dir: &Path) -> Result<PathBuf> {
    if !dir.exists() {
        fs::create_dir_all(dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(dir.canonicalize()?)
}

#[cfg(target_os = "linux")]
fn warn_if_certutil_missing() {
    let found = std::env::var_os("PATH")
        .map(|paths| {
            std::env::split_paths(&paths).any(|dir| {
                let candidate = dir.join("certutil");
                candidate.is_file()
            })
        })
        .unwrap_or(false);
    if !found {
        eprintln!(
            "Note: 'certutil' (nss / libnss3-tools) was not found in PATH; \
             Chromium and Firefox on Linux may require it to trust the local CA."
        );
    }
}

/// Install the runtime directory's Caddy local Root CA into system/browser trust stores.
///
/// Works whether or not `akbuzat serve` is currently running by booting a temporary
/// Caddy instance on an ephemeral loopback admin port without binding port 8443.
pub async fn trust(dir: &Path) -> Result<()> {
    let dir = ensure_runtime_dir(dir)?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let admin_addr = listener.local_addr()?;
    drop(listener);

    let config_path = dir.join(format!(".caddy-trust-{}.json", std::process::id()));
    fs::write(&config_path, trust_bootstrap_config(admin_addr))?;

    let caddy_bin = resolve_caddy_bin();
    let mut caddy = Command::new(&caddy_bin)
        .args(["run", "--config"])
        .arg(&config_path)
        .env("XDG_DATA_HOME", &dir)
        .env("XDG_CONFIG_HOME", &dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|err| {
            let _ = fs::remove_file(&config_path);
            caddy_not_found_err(err, &caddy_bin)
        })?;

    let outcome = run_caddy_trust(&caddy_bin, &dir, admin_addr, &mut caddy).await;

    let _ = caddy.kill().await;
    let _ = caddy.wait().await;
    let _ = fs::remove_file(&config_path);

    outcome
}

async fn run_caddy_trust(
    caddy_bin: &Path,
    dir: &Path,
    admin_addr: SocketAddr,
    caddy: &mut Child,
) -> Result<()> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .build()?;
    let pki_url = format!("http://{admin_addr}/pki/ca/local");

    let mut ready = false;
    for _ in 0..50 {
        if let Some(status) = caddy.try_wait()? {
            return Err(format!("temporary caddy exited early with {status}").into());
        }
        if let Ok(resp) = client.get(&pki_url).send().await {
            if resp.status().is_success() {
                ready = true;
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    if !ready {
        return Err("timed out waiting for temporary caddy PKI admin API".into());
    }

    #[cfg(target_os = "linux")]
    warn_if_certutil_missing();

    let status = Command::new(caddy_bin)
        .args(["trust", "--ca", "local", "--address"])
        .arg(admin_addr.to_string())
        .env("XDG_DATA_HOME", dir)
        .env("XDG_CONFIG_HOME", dir)
        .status()
        .await
        .map_err(|err| caddy_not_found_err(err, caddy_bin))?;

    if !status.success() {
        return Err(format!("caddy trust failed with {status}").into());
    }
    Ok(())
}

/// Remove the runtime directory's Caddy local Root CA from system/browser trust stores.
pub async fn untrust(dir: &Path) -> Result<()> {
    let dir = dir.canonicalize()?;
    let cert = dir.join(ROOT_CA_REL_PATH);
    if !cert.is_file() {
        return Err(format!("local CA certificate not found at {}", cert.display()).into());
    }

    let caddy_bin = resolve_caddy_bin();
    let status = Command::new(&caddy_bin)
        .args(["untrust", "--cert"])
        .arg(&cert)
        .env("XDG_DATA_HOME", &dir)
        .env("XDG_CONFIG_HOME", &dir)
        .status()
        .await
        .map_err(|err| caddy_not_found_err(err, &caddy_bin))?;

    if !status.success() {
        return Err(format!("caddy untrust failed with {status}").into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_wildcard_caddyfile_with_routes() {
        let api_addr: SocketAddr = "127.0.0.1:41234".parse().unwrap();
        let mut caddy = Caddyfile::new(api_addr, "127.0.0.1:41235".into(), "topsecret");
        caddy.add_app("myide", "unix//tmp/ak/app-0.sock");
        let rendered = caddy.render();

        assert!(rendered.contains("skip_install_trust"));
        assert!(rendered.contains("strict_sni_host on"));
        assert!(rendered.contains("https://*.ak.localhost:8443 {"));
        assert!(rendered.contains("@api host api.ak.localhost"));
        assert!(rendered.contains("@ui host ui.ak.localhost"));
        assert!(rendered.contains("@app_0 host myide.ak.localhost"));
        assert!(rendered.contains("header_up X-Akbuzat-Auth topsecret"));
        assert!(rendered.contains("uri /check/myide"));
        assert!(rendered.contains("reverse_proxy unix//tmp/ak/app-0.sock"));
        assert!(rendered.contains("respond 404"));
    }

    #[test]
    fn renders_custom_domains_aliases_and_wildcards() {
        let api_addr: SocketAddr = "127.0.0.1:41234".parse().unwrap();
        let mut caddy = Caddyfile::with_domains(
            api_addr,
            "127.0.0.1:41235".into(),
            "topsecret",
            "ak.localhost".into(),
            9443,
            vec!["api.ak.localhost".into(), "api.local".into()],
            vec!["ui.ak.localhost".into()],
        );
        caddy.add_app_with_domains(
            "myide",
            "unix//tmp/ak/app-0.sock",
            vec![
                DomainPattern::parse("ide.local").unwrap(),
                DomainPattern::parse("*.ide.local").unwrap(),
                DomainPattern::parse("code.ak.localhost").unwrap(),
                DomainPattern::parse("*.myide.ak.localhost").unwrap(),
            ],
        );
        let rendered = caddy.render();

        assert!(rendered.contains("https://*.ak.localhost:9443 {"));
        assert!(rendered.contains("@api host api.ak.localhost"));
        assert!(rendered.contains("@ui host ui.ak.localhost"));
        assert!(rendered.contains("@app_0 host code.ak.localhost"));
        assert!(rendered.contains("https://api.local:9443 {"));
        assert!(rendered.contains("https://ide.local:9443 {"));
        assert!(rendered.contains("https://*.ide.local:9443 {"));
        assert!(rendered.contains("https://*.myide.ak.localhost:9443 {"));
        assert!(rendered.contains("uri /check/myide"));
    }

    #[test]
    fn renders_base_wildcard_app_as_fallback_after_exact_hosts() {
        let api_addr: SocketAddr = "127.0.0.1:41234".parse().unwrap();
        let mut caddy = Caddyfile::new(api_addr, "127.0.0.1:41235".into(), "secret");
        caddy.add_app_with_domains(
            "exact",
            "127.0.0.1:5000",
            vec![DomainPattern::parse("exact.ak.localhost").unwrap()],
        );
        caddy.add_app_with_domains(
            "catchall",
            "127.0.0.1:5001",
            vec![DomainPattern::parse("*.ak.localhost").unwrap()],
        );
        let rendered = caddy.render();

        let exact_pos = rendered.find("@app_0 host exact.ak.localhost").unwrap();
        let catchall_pos = rendered.find("uri /check/catchall").unwrap();
        assert!(exact_pos < catchall_pos);
        assert!(!rendered.contains("respond 404"));
    }

    #[test]
    fn trust_bootstrap_config_disables_auto_install() {
        let addr: SocketAddr = "127.0.0.1:29191".parse().unwrap();
        let parsed: serde_json::Value =
            serde_json::from_str(&trust_bootstrap_config(addr)).unwrap();
        assert_eq!(parsed["admin"]["listen"], "127.0.0.1:29191");
        assert_eq!(
            parsed["apps"]["pki"]["certificate_authorities"]["local"]["install_trust"],
            false
        );
    }

    #[test]
    fn renders_static_and_spa_routes() {
        let api_addr: SocketAddr = "127.0.0.1:41234".parse().unwrap();
        let mut caddy = Caddyfile::new(api_addr, "127.0.0.1:41235".into(), "topsecret");
        caddy.add_static_app_with_domains(
            "myspa",
            PathBuf::from("/tmp/my spa/dist"),
            true,
            "index.html".into(),
            false,
            false,
            vec![DomainPattern::parse("myspa.ak.localhost").unwrap()],
        );
        caddy.add_static_app_with_domains(
            "docs",
            PathBuf::from("/tmp/docs"),
            false,
            "main.html".into(),
            true,
            true,
            vec![DomainPattern::parse("docs.local").unwrap()],
        );
        let rendered = caddy.render();

        assert!(rendered.contains("@app_0 host myspa.ak.localhost"));
        assert!(rendered.contains("root * \"/tmp/my spa/dist\""));
        assert!(rendered.contains("encode zstd gzip"));
        assert!(rendered.contains("try_files {path} {path}/ /index.html"));
        assert!(rendered.contains("file_server\n"));
        assert!(!rendered.contains("uri /check/myspa"));

        assert!(rendered.contains("https://docs.local:8443 {"));
        assert!(rendered.contains("uri /check/docs"));
        assert!(rendered.contains("root * \"/tmp/docs\""));
        assert!(rendered.contains("index main.html"));
        assert!(rendered.contains("browse"));
    }

    #[tokio::test]
    async fn untrust_errors_when_root_ca_missing() {
        let dir = std::env::temp_dir().join(format!("ak-untrust-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let err = untrust(&dir).await.unwrap_err();
        assert!(err.to_string().contains("local CA certificate not found"));
        let _ = fs::remove_dir_all(&dir);
    }
}
