//! Caddyfile generation, managed Caddy reverse-proxy startup, and local CA trust management.

use akbuzat_core::Result;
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

pub struct Caddyfile {
    api_addr: SocketAddr,
    auth_address: String,
    credential: String,
    apps: Vec<(String, String)>,
}

impl Caddyfile {
    pub fn new(api_addr: SocketAddr, auth_address: String, secret: &str) -> Self {
        let credential = if secret.is_empty() {
            String::new()
        } else {
            format!("header_up X-Akbuzat-Auth {secret}")
        };
        Self {
            api_addr,
            auth_address,
            credential,
            apps: Vec::new(),
        }
    }

    pub fn add_app(&mut self, id: &str, upstream: &str) {
        self.apps.push((id.to_string(), upstream.to_string()));
    }

    pub fn render(&self) -> String {
        let mut content = format!(
            r#"{{
 admin off
 auto_https disable_redirects
 skip_install_trust
 servers {{
  strict_sni_host on
 }}
}}
https://*.ak.localhost:8443 {{
 bind 127.0.0.1 [::1]
 tls internal
 @api host api.ak.localhost
 handle @api {{
  reverse_proxy {api_addr}
 }}
 @ui host ui.ak.localhost
 handle @ui {{
  reverse_proxy {api_addr}
 }}
"#,
            api_addr = self.api_addr,
        );

        for (i, (id, upstream)) in self.apps.iter().enumerate() {
            content.push_str(&format!(
                r#" @app_{i} host {id}.ak.localhost
 handle @app_{i} {{
  route {{
   forward_auth {auth_address} {{
    {credential}
    uri /check/{id}
   }}
   reverse_proxy {upstream}
  }}
 }}
"#,
                auth_address = self.auth_address,
                credential = self.credential,
            ));
        }

        content.push_str(" handle {\n  respond 404\n }\n}\n");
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

    #[tokio::test]
    async fn untrust_errors_when_root_ca_missing() {
        let dir = std::env::temp_dir().join(format!("ak-untrust-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let err = untrust(&dir).await.unwrap_err();
        assert!(err.to_string().contains("local CA certificate not found"));
        let _ = fs::remove_dir_all(&dir);
    }
}
