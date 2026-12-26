use std::{future::IntoFuture, os::fd::AsRawFd};
mod native;
mod process;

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
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::Arc,
    time::Duration,
};
use tokio::{net::UnixListener, process::Command, sync::Mutex, time::Instant};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
type Registry = Arc<HashMap<String, Arc<Mutex<Instance>>>>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    apps: Vec<App>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct App {
    id: String,
    argv: Vec<String>,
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
    headers: HeaderMap,
) -> StatusCode {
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

async fn snapshots(reg: Registry, listener: UnixListener) -> Result<()> {
    let mut profiles: HashMap<String, HashSet<String>> = HashMap::new();
    loop {
        let (stream, _) = listener.accept().await?;
        if let Ok(Ok(snapshot)) =
            tokio::time::timeout(Duration::from_secs(2), native::read(stream)).await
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
    let mut args = std::env::args().skip(1);
    let mode = args.next().ok_or("usage: akbuzat serve|native DIRECTORY")?;
    let dir = PathBuf::from(args.next().ok_or("missing directory")?).canonicalize()?;
    if mode == "native" {
        return native::forward(&dir.join("tabs.sock"));
    }
    if mode != "serve"
        || dir.as_os_str().len() > 80
        || !dir
            .to_string_lossy()
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"/-._".contains(&c))
    {
        return Err("use serve with a short, simple private directory path".into());
    }
    if fs::metadata(&dir)?.permissions().mode() & 0o077 != 0 {
        return Err("runtime directory must be private (0700)".into());
    }
    let lock = fs::File::create(dir.join("daemon.lock"))?;
    // Keep the descriptor open until shutdown, including socket cleanup.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err("runtime directory already in use".into());
    }
    for name in ["auth.sock", "tabs.sock"] {
        let _ = fs::remove_file(dir.join(name));
    }
    let auth_listener = UnixListener::bind(dir.join("auth.sock"))?;
    let tabs = UnixListener::bind(dir.join("tabs.sock"))?;
    let config: Config = toml::from_str(&fs::read_to_string("akbuzat.toml")?)?;
    let mut apps = HashMap::new();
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
    for (i, app) in config.apps.into_iter().enumerate() {
        let id = &app.id;
        if !valid_id(id) || apps.contains_key(id) || app.argv.is_empty() || app.grace_seconds == 0 {
            return Err(format!("invalid or duplicate app {id}").into());
        }
        let socket = dir.join(format!("app{i}.sock"));
        caddy.push_str(&format!(
            r#"
https://{id}.ak.localhost:8443 {{
 bind 127.0.0.1 [::1]
 tls internal
 route {{
  forward_auth unix/{auth} {{
   uri /check/{id}
  }}
  reverse_proxy unix/{upstream}
 }}
}}
"#,
            auth = dir.join("auth.sock").display(),
            upstream = socket.display()
        ));
        apps.insert(id.clone(), Arc::new(Mutex::new(Instance::new(app, socket))));
    }
    if apps.is_empty() {
        return Err("no apps".into());
    }
    let reg = Arc::new(apps);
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
        .with_state(reg.clone());
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let mut tick = tokio::time::interval(Duration::from_millis(250));
    let auth = axum::serve(auth_listener, router).into_future();
    let updates = snapshots(reg.clone(), tabs);
    tokio::pin!(auth, updates);
    let outcome: Result<()> = loop {
        tokio::select! {
            _ = term.recv() => break Ok(()),
            _ = tokio::signal::ctrl_c() => break Ok(()),
            result = proxy.wait() => break Err(format!("caddy exited {result:?}").into()),
            result = &mut auth => break result.map_err(Into::into),
            result = &mut updates => break result,
            _ = tick.tick() => for entry in reg.values() {
                if let Ok(mut app) = entry.clone().try_lock_owned() {
                    if app.deadline.is_some_and(|d| d <= Instant::now()) {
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
    for name in ["auth.sock", "tabs.sock"] {
        let _ = fs::remove_file(dir.join(name));
    }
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
