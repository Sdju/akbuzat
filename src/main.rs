use std::future::IntoFuture;
mod api;
mod cli;
mod endpoint;
mod hub;
mod native;
mod platform;
mod process;
mod tunnel;

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::get,
    Router,
};
use process::Instance;
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::PathBuf,
    sync::Arc,
    time::Duration,
};
use tokio::{process::Command, sync::Mutex};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
type Registry = Arc<HashMap<String, Arc<Mutex<Instance>>>>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    apps: Vec<App>,
    #[serde(default)]
    services: HashMap<String, api::service::Service>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct App {
    id: String,
    argv: Vec<String>,
    #[serde(default)]
    permissions: Vec<String>,
    #[serde(default)]
    transport: Option<endpoint::Transport>,
    cwd: PathBuf,
    lifetime: Lifetime,
    grace_seconds: u32,
}
#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Lifetime {
    Tabs,
    Manual,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 63
        && !id.starts_with('-')
        && !id.ends_with('-')
        && id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

fn navigation(h: &HeaderMap) -> bool {
    h.get("x-forwarded-method").is_some_and(|v| v == "GET")
        && h.get("sec-fetch-mode").is_some_and(|v| v == "navigate")
        && h.get("sec-fetch-dest").is_some_and(|v| v == "document")
        && h.get("sec-fetch-site")
            .is_some_and(|v| v == "none" || v == "same-origin")
        && !h.contains_key("sec-purpose")
        && !h.contains_key("purpose")
}

async fn check(
    State(reg): State<Registry>,
    Path(id): Path<String>,
    axum::Extension(secret): axum::Extension<String>,
    headers: HeaderMap,
) -> StatusCode {
    if !secret.is_empty()
        && headers
            .get("x-akbuzat-auth")
            .is_none_or(|v| v.as_bytes() != secret.as_bytes())
    {
        return StatusCode::FORBIDDEN;
    }
    if !reg.contains_key(&id) {
        return StatusCode::NOT_FOUND;
    }
    // A cancelled browser request must not interrupt a transition halfway.
    tokio::spawn(async move {
        let mut app = reg[&id].lock().await;
        match app.ensure(navigation(&headers)).await {
            Ok(true) => StatusCode::NO_CONTENT,
            Ok(false) => StatusCode::FORBIDDEN,
            Err(e) => {
                eprintln!("{id}: {e}");
                StatusCode::SERVICE_UNAVAILABLE
            }
        }
    })
    .await
    .unwrap_or(StatusCode::SERVICE_UNAVAILABLE)
}

async fn snapshots(reg: Registry, listener: platform::Listener, secret: String) -> Result<()> {
    let mut profiles: HashMap<String, HashSet<String>> = HashMap::new();
    loop {
        let (stream, _) = listener.accept().await?;
        if let Ok(Ok(snapshot)) =
            tokio::time::timeout(Duration::from_secs(2), native::read(stream, &secret)).await
        {
            profiles.insert(snapshot.profile, snapshot.apps);
            for (id, entry) in reg.iter() {
                let present = profiles.values().any(|apps| apps.contains(id));
                entry.lock().await.observe(present);
            }
        }
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let mode = args.next().ok_or("usage: akbuzat serve|native DIRECTORY")?;
    #[cfg(windows)]
    if mode.to_string_lossy().starts_with("chrome-extension://") {
        return native::forward(
            std::env::current_exe()?
                .parent()
                .ok_or("missing host directory")?,
        );
    }
    if mode != "native" && mode != "serve" {
        return cli::run(std::env::args().skip(1).collect()).await;
    }
    let dir = PathBuf::from(args.next().ok_or("missing directory")?).canonicalize()?;
    if mode == "native" {
        return native::forward(&dir);
    }
    if mode != "serve" {
        return Err("expected serve or native".into());
    }
    let _lock = platform::lock(&dir)?;
    let (auth_listener, tabs, auth_address, secret) = platform::listeners(&dir).await?;
    let credential = if secret.is_empty() {
        String::new()
    } else {
        format!("header_up X-Akbuzat-Auth {secret}")
    };
    let config: Config = toml::from_str(&fs::read_to_string("akbuzat.toml")?)?;
    let mut apps = HashMap::new();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let url = format!("http://{addr}/api/v1/rpc");
    let mut sessions = HashMap::new();
    let mut caddy = String::from(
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
    caddy.push_str(&format!(
        "https://api.ak.localhost:8443 {{\n bind 127.0.0.1 [::1]\n tls internal\n reverse_proxy {addr}\n}}\n"
    ));
    caddy.push_str(&format!(
        "https://ui.ak.localhost:8443 {{\n bind 127.0.0.1 [::1]\n tls internal\n reverse_proxy {addr}\n}}\n"
    ));
    for (i, app) in config.apps.into_iter().enumerate() {
        let id = &app.id;
        if id == "api"
            || id == "ui"
            || !valid_id(id)
            || apps.contains_key(id)
            || app.argv.is_empty()
            || app.grace_seconds == 0
        {
            return Err(format!("invalid or duplicate app {id}").into());
        }
        let transport = app.transport.unwrap_or_else(|| {
            if app.argv.iter().any(|arg| arg.contains("{socket}")) {
                endpoint::Transport::Unix
            } else {
                endpoint::Transport::Tcp
            }
        });
        let endpoint = endpoint::Endpoint::new(transport, &app.argv, &dir, i)?;
        let upstream = endpoint.upstream()?;
        caddy.push_str(&format!(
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
        ));
        let key = id.clone();
        let mut instance = Instance::new(app, endpoint);
        instance.api_url = url.clone();
        sessions.insert(key.clone(), instance.session.clone());
        apps.insert(key, Arc::new(Mutex::new(instance)));
    }
    if apps.is_empty() {
        return Err("no apps".into());
    }
    let reg = Arc::new(apps);
    let router_api = api::router(reg.clone(), sessions, config.services, &dir, &url)?;
    let rpc = axum::serve(listener, router_api).into_future();
    tokio::pin!(rpc);
    let file = dir.join("Caddyfile");
    fs::write(&file, caddy)?;
    let mut proxy = Command::new("caddy")
        .args(["run", "--config"])
        .arg(file)
        .env("XDG_DATA_HOME", &dir)
        .env("XDG_CONFIG_HOME", &dir)
        .kill_on_drop(true)
        .spawn()?;
    let router = Router::new()
        .route("/check/{id}", get(check))
        .layer(axum::Extension(secret.clone()))
        .with_state(reg.clone());
    let shutdown = platform::shutdown();
    tokio::pin!(shutdown);
    let mut tick = tokio::time::interval(Duration::from_millis(250));
    let auth = axum::serve(auth_listener, router).into_future();
    let updates = snapshots(reg.clone(), tabs, secret);
    tokio::pin!(auth, updates);
    let outcome: Result<()> = loop {
        tokio::select! {
            result = &mut shutdown => break result.map_err(Into::into),
            result = proxy.wait() => break Err(format!("caddy exited {result:?}").into()),
            result = &mut rpc => break result.map_err(Into::into),
            result = &mut auth => break result.map_err(Into::into),
            result = &mut updates => break result,
            _ = tick.tick() => for entry in reg.values() {
                if let Ok(mut app) = entry.clone().try_lock_owned() {
                    if app.due() {
                        tokio::spawn(async move { app.stop().await });
                    }
                }
            }
        }
    };
    let _ = proxy.kill().await;
    for entry in reg.values() {
        entry.lock().await.stop().await;
    }
    let _ = fs::remove_file(dir.join("client.json"));
    platform::cleanup(&dir);
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dns_labels() {
        assert!(valid_id("demo--ide"));
        for id in [
            "",
            "-a",
            "a-",
            "A",
            "a.b",
            "a/b",
            "a\n",
            "*",
            &"x".repeat(64),
        ] {
            assert!(!valid_id(id));
        }
    }

    #[test]
    fn only_direct_document_get_can_start() {
        let mut h = HeaderMap::new();
        for (name, value) in [
            ("x-forwarded-method", "GET"),
            ("sec-fetch-mode", "navigate"),
            ("sec-fetch-site", "none"),
            ("sec-fetch-dest", "document"),
        ] {
            h.insert(name, value.parse().unwrap());
        }
        assert!(navigation(&h));
        for (name, value) in [
            ("sec-purpose", "prefetch"),
            ("sec-fetch-site", "cross-site"),
            ("sec-fetch-dest", "iframe"),
            ("x-forwarded-method", "POST"),
        ] {
            let mut other = h.clone();
            other.insert(name, value.parse().unwrap());
            assert!(!navigation(&other));
        }
    }
}
