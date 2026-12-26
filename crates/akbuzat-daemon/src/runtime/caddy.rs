//! Caddyfile generation and managed Caddy reverse-proxy process startup.

use akbuzat_core::Result;
use std::{fs, net::SocketAddr, path::Path};
use tokio::process::{Child, Command};

pub struct Caddyfile {
    content: String,
    auth_address: String,
    credential: String,
}

impl Caddyfile {
    pub fn new(api_addr: SocketAddr, auth_address: String, secret: &str) -> Self {
        let credential = if secret.is_empty() {
            String::new()
        } else {
            format!("header_up X-Akbuzat-Auth {secret}")
        };
        let mut content = String::from(
            r#"{
 admin off
 auto_https disable_redirects
 skip_install_trust
 servers {
  strict_sni_host on
 }
}
"#,
        );
        content.push_str(&format!(
            "https://api.ak.localhost:8443 {{\n bind 127.0.0.1 [::1]\n tls internal\n reverse_proxy {api_addr}\n}}\n"
        ));
        content.push_str(&format!(
            "https://ui.ak.localhost:8443 {{\n bind 127.0.0.1 [::1]\n tls internal\n reverse_proxy {api_addr}\n}}\n"
        ));
        Self {
            content,
            auth_address,
            credential,
        }
    }

    pub fn add_app(&mut self, id: &str, upstream: &str) {
        self.content.push_str(&format!(
            r#"
https://{id}.ak.localhost:8443 {{
 bind 127.0.0.1 [::1]
 tls internal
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

    pub fn spawn(self, dir: &Path) -> Result<Child> {
        let file = dir.join("Caddyfile");
        fs::write(&file, self.content)?;
        Ok(Command::new("caddy")
            .args(["run", "--config"])
            .arg(file)
            .env("XDG_DATA_HOME", dir)
            .env("XDG_CONFIG_HOME", dir)
            .kill_on_drop(true)
            .spawn()?)
    }
}
