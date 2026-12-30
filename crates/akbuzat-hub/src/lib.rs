//! Opaque WebSocket rendezvous relay with optional registration auth, keepalive,
//! and static Remote UI / isolated per-app subdomain Service Worker serving.

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        Path, State,
    },
    http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use std::{
    collections::HashMap,
    path::{Path as FsPath, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{oneshot, Semaphore};

pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T> = std::result::Result<T, Error>;

pub const DEFAULT_MAX_CONNECTIONS: usize = 1024;
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(25);
const FORWARD_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone)]
pub struct HubConfig {
    pub ui_dir: Option<PathBuf>,
    pub token: Option<String>,
    /// Optional base Hub domain (e.g. `hub.example.com`). When set, hosts matching
    /// `*.<domain>` are treated as isolated per-app proxy subdomains. When unset,
    /// hosts whose first DNS label contains `--` (e.g. `myide--pc1.hub.example.com`)
    /// are treated as app subdomains.
    pub domain: Option<String>,
    pub max_connections: usize,
}

impl Default for HubConfig {
    fn default() -> Self {
        Self {
            ui_dir: None,
            token: None,
            domain: None,
            max_connections: DEFAULT_MAX_CONNECTIONS,
        }
    }
}

#[derive(Clone)]
struct Hub {
    waiting: Arc<Mutex<HashMap<String, oneshot::Sender<WebSocket>>>>,
    capacity: Arc<Semaphore>,
    ui_dir: Option<Arc<PathBuf>>,
    token: Option<Arc<String>>,
    domain: Option<Arc<String>>,
}

pub fn router() -> Router {
    router_with_config(HubConfig::default())
}

pub fn router_with_ui(ui_dir: Option<PathBuf>) -> Router {
    router_with_config(HubConfig {
        ui_dir,
        ..HubConfig::default()
    })
}

pub fn router_with_config(config: HubConfig) -> Router {
    let ui_dir = config
        .ui_dir
        .and_then(|dir| dir.canonicalize().ok())
        .filter(|dir| dir.is_dir())
        .map(Arc::new);
    let token = config
        .token
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
        .map(Arc::new);
    let domain = config
        .domain
        .map(|d| normalize_host(&d))
        .filter(|d| !d.is_empty())
        .map(Arc::new);
    let has_ui = ui_dir.is_some();
    let max_connections = config.max_connections.max(1);
    let hub = Hub {
        waiting: Default::default(),
        capacity: Arc::new(Semaphore::new(max_connections)),
        ui_dir,
        token,
        domain,
    };
    let mut app = Router::new()
        .route("/healthz", get(healthz))
        .route("/v1/{role}/{route}", get(connect));
    if has_ui {
        app = app
            .route("/", get(serve_root))
            .route("/{*path}", get(serve_static));
    }
    app.with_state(hub)
}

pub async fn serve(addr: &str) -> Result<()> {
    serve_with_config(addr, HubConfig::default()).await
}

pub async fn serve_with_ui(addr: &str, ui_dir: Option<PathBuf>) -> Result<()> {
    serve_with_config(
        addr,
        HubConfig {
            ui_dir,
            ..HubConfig::default()
        },
    )
    .await
}

pub async fn serve_with_config(addr: &str, mut config: HubConfig) -> Result<()> {
    if let Some(dir) = config.ui_dir.take() {
        let canonical = dir
            .canonicalize()
            .map_err(|e| format!("invalid ui directory {}: {e}", dir.display()))?;
        if !canonical.is_dir() {
            return Err(format!("ui path is not a directory: {}", canonical.display()).into());
        }
        if !canonical.join("remote.html").is_file() {
            return Err(format!(
                "ui directory {} does not contain remote.html",
                canonical.display()
            )
            .into());
        }
        config.ui_dir = Some(canonical);
    }
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, router_with_config(config)).await?;
    Ok(())
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn normalize_host(raw: &str) -> String {
    let trimmed = raw.trim();
    let without_port = if trimmed.starts_with('[') {
        trimmed
            .split(']')
            .next()
            .map(|s| format!("{s}]"))
            .unwrap_or_else(|| trimmed.to_owned())
    } else {
        trimmed.split(':').next().unwrap_or(trimmed).to_owned()
    };
    without_port.trim_end_matches('.').to_ascii_lowercase()
}

fn is_app_subdomain(hub: &Hub, headers: &HeaderMap) -> bool {
    let Some(raw_host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let host = normalize_host(raw_host);
    if host.is_empty() {
        return false;
    }
    if let Some(base) = hub.domain.as_deref() {
        if host == *base {
            return false;
        }
        let suffix = format!(".{base}");
        return host.ends_with(&suffix) && host.len() > suffix.len();
    }
    let mut parts = host.split('.');
    let Some(first) = parts.next() else {
        return false;
    };
    parts.next().is_some() && first.contains("--")
}

fn is_listen_authorized(hub: &Hub, headers: &HeaderMap) -> bool {
    let Some(expected) = hub.token.as_deref() else {
        return true;
    };
    if let Some(bearer) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
    {
        if ct_eq(bearer.as_bytes(), expected.as_bytes()) {
            return true;
        }
    }
    false
}

async fn healthz(State(hub): State<Hub>) -> Response {
    let auth_required = hub.token.is_some();
    let domain_json = match hub.domain.as_deref() {
        Some(d) => format!(r#","domain":"{d}""#),
        None => String::new(),
    };
    let body = format!(r#"{{"ok":true,"hub":true,"authRequired":{auth_required}{domain_json}}}"#);
    let mut res = (StatusCode::OK, body).into_response();
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

async fn serve_root(State(hub): State<Hub>, headers: HeaderMap) -> Response {
    if is_app_subdomain(&hub, &headers) {
        serve_subdomain_path(&hub, "").await
    } else {
        serve_hub_ui_path(&hub, "").await
    }
}

async fn serve_static(
    State(hub): State<Hub>,
    headers: HeaderMap,
    Path(path): Path<String>,
) -> Response {
    if is_app_subdomain(&hub, &headers) {
        return serve_subdomain_path(&hub, &path).await;
    }
    if path == "v1"
        || path.starts_with("v1/")
        || path == "index.html"
        || path == "sw.js"
        || path == "proxy.html"
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    serve_hub_ui_path(&hub, &path).await
}

fn content_type(path: &FsPath) -> &'static str {
    match path.extension().and_then(|e| e.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("json") => "application/json; charset=utf-8",
        Some("webmanifest") => "application/manifest+json; charset=utf-8",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        Some("wasm") => "application/wasm",
        _ => "application/octet-stream",
    }
}

fn is_immutable_asset_path(rel: &FsPath) -> bool {
    let mut parts = rel.components().map(|c| c.as_os_str());
    match (parts.next(), parts.next()) {
        (Some(a), _) if a == "assets" => true,
        (Some(a), Some(b)) if a == "_akbuzat" && b == "assets" => true,
        _ => false,
    }
}

async fn read_static_response(root: &FsPath, target: &FsPath) -> Response {
    let rel_target = target.strip_prefix(root).ok();
    let is_immutable = rel_target.is_some_and(is_immutable_asset_path);
    let is_sw = rel_target.is_some_and(|p| p == FsPath::new("sw.js"));
    match tokio::fs::read(target).await {
        Ok(bytes) => {
            let mut res = bytes.into_response();
            res.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static(content_type(target)),
            );
            res.headers_mut().insert(
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            );
            res.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static(if is_immutable {
                    "public, max-age=31536000, immutable"
                } else {
                    "no-cache"
                }),
            );
            if is_sw {
                res.headers_mut().insert(
                    HeaderName::from_static("service-worker-allowed"),
                    HeaderValue::from_static("/"),
                );
            }
            res
        }
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// Serves isolated per-app proxy subdomains (`<app>--<profile>-<digest>.<hub-domain>`):
/// only `/sw.js`, `/_akbuzat/*`, and fallback to `proxy.html` bootstrapper.
async fn serve_subdomain_path(hub: &Hub, rel: &str) -> Response {
    let Some(root) = hub.ui_dir.as_deref() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let clean = rel.trim_start_matches('/');
    if clean != "_akbuzat/boot" && (clean == "sw.js" || clean.starts_with("_akbuzat/")) {
        if let Ok(candidate) = root.join(clean).canonicalize() {
            if candidate.starts_with(root) && candidate.is_file() {
                return read_static_response(root, &candidate).await;
            }
        }
        return StatusCode::NOT_FOUND.into_response();
    }
    let bootstrap = root.join("proxy.html");
    if bootstrap.is_file() {
        return read_static_response(root, &bootstrap).await;
    }
    StatusCode::NOT_FOUND.into_response()
}

/// Serves the main Hub Remote UI (never exposes `index.html`, `sw.js`, or `proxy.html`).
async fn serve_hub_ui_path(hub: &Hub, rel: &str) -> Response {
    let Some(root) = hub.ui_dir.as_deref() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let clean = rel.trim_start_matches('/');
    let requested = if clean.is_empty() || clean == "remote" {
        "remote.html"
    } else {
        clean
    };
    if requested == "index.html" || requested == "sw.js" || requested == "proxy.html" {
        return StatusCode::NOT_FOUND.into_response();
    }
    let candidate = root.join(requested).canonicalize().ok();
    let target = match candidate {
        Some(ref p) if p.starts_with(root) && p.is_file() => p.clone(),
        _ if !requested.contains('.') => {
            let fallback = root.join("remote.html");
            if fallback.is_file() {
                fallback
            } else {
                return StatusCode::NOT_FOUND.into_response();
            }
        }
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    read_static_response(root, &target).await
}

async fn connect(
    State(hub): State<Hub>,
    Path((role, route)): Path<(String, String)>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if route.len() != 64 || !route.bytes().all(|b| b.is_ascii_hexdigit()) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    if role == "listen" && !is_listen_authorized(&hub, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Ok(permit) = hub.capacity.clone().try_acquire_owned() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let ws = ws.max_message_size(65535).max_frame_size(65535);
    match role.as_str() {
        "join" => {
            let Some(tx) = hub.waiting.lock().unwrap().remove(&route) else {
                return StatusCode::NOT_FOUND.into_response();
            };
            ws.on_upgrade(move |socket| async move {
                let _ = tx.send(socket);
            })
        }
        "listen" => ws.on_upgrade(move |mut socket| async move {
            let _permit = permit;
            let (tx, mut rx) = oneshot::channel();
            {
                let mut map = hub.waiting.lock().unwrap();
                // Replacing any stale waiting sender immediately closes the superseded listener.
                let _ = map.insert(route.clone(), tx);
            }
            let mut ping_tick = tokio::time::interval(KEEPALIVE_INTERVAL);
            ping_tick.tick().await;
            let mut other = loop {
                tokio::select! {
                    peer = &mut rx => match peer {
                        Ok(s) => break s,
                        Err(_) => return,
                    },
                    _ = ping_tick.tick() => {
                        if !matches!(
                            tokio::time::timeout(FORWARD_TIMEOUT, socket.send(Message::Ping(Vec::new().into()))).await,
                            Ok(Ok(()))
                        ) {
                            rx.close();
                            hub.waiting.lock().unwrap().retain(|_, tx| !tx.is_closed());
                            return;
                        }
                    }
                    pkt = socket.recv() => match pkt {
                        Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                        _ => {
                            // A join may already have consumed our sender.
                            rx.close();
                            hub.waiting.lock().unwrap().retain(|_, tx| !tx.is_closed());
                            return;
                        }
                    }
                }
            };
            let mut pair_ping = tokio::time::interval(KEEPALIVE_INTERVAL);
            pair_ping.tick().await;
            loop {
                enum Action {
                    ForwardToOther(Option<std::result::Result<Message, axum::Error>>),
                    ForwardToSocket(Option<std::result::Result<Message, axum::Error>>),
                    Keepalive,
                }
                let action = tokio::select! {
                    p = socket.recv() => Action::ForwardToOther(p),
                    p = other.recv() => Action::ForwardToSocket(p),
                    _ = pair_ping.tick() => Action::Keepalive,
                };
                match action {
                    Action::Keepalive => {
                        let r1 = tokio::time::timeout(
                            FORWARD_TIMEOUT,
                            socket.send(Message::Ping(Vec::new().into())),
                        )
                        .await;
                        let r2 = tokio::time::timeout(
                            FORWARD_TIMEOUT,
                            other.send(Message::Ping(Vec::new().into())),
                        )
                        .await;
                        if !matches!(r1, Ok(Ok(()))) || !matches!(r2, Ok(Ok(()))) {
                            break;
                        }
                    }
                    Action::ForwardToOther(packet) => match packet {
                        Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                        Some(Ok(msg @ Message::Binary(_))) => {
                            if !matches!(
                                tokio::time::timeout(FORWARD_TIMEOUT, other.send(msg)).await,
                                Ok(Ok(()))
                            ) {
                                break;
                            }
                        }
                        _ => {
                            let _ = other.send(Message::Close(None)).await;
                            break;
                        }
                    },
                    Action::ForwardToSocket(packet) => match packet {
                        Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                        Some(Ok(msg @ Message::Binary(_))) => {
                            if !matches!(
                                tokio::time::timeout(FORWARD_TIMEOUT, socket.send(msg)).await,
                                Ok(Ok(()))
                            ) {
                                break;
                            }
                        }
                        _ => {
                            let _ = socket.send(Message::Close(None)).await;
                            break;
                        }
                    },
                }
            }
        }),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn http_get(addr: std::net::SocketAddr, path: &str) -> String {
        http_get_with_host(addr, "localhost", path, &[]).await
    }

    async fn http_get_with_host(
        addr: std::net::SocketAddr,
        host: &str,
        path: &str,
        extra_headers: &[(&str, &str)],
    ) -> String {
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let has_conn = extra_headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("connection"));
        let mut req = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n");
        if !has_conn {
            req.push_str("Connection: close\r\n");
        }
        for (k, v) in extra_headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str("\r\n");
        stream.write_all(req.as_bytes()).await.unwrap();
        if has_conn {
            let mut raw = [0u8; 4096];
            let n = stream.read(&mut raw).await.unwrap();
            return String::from_utf8_lossy(&raw[..n]).into_owned();
        }
        let mut buf = String::new();
        stream.read_to_string(&mut buf).await.unwrap();
        buf
    }

    #[tokio::test]
    async fn healthz_remote_ui_and_isolated_app_subdomains() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("akbuzat-hub-ui-test-{nanos}"));
        std::fs::create_dir_all(dir.join("_akbuzat/assets")).unwrap();
        std::fs::write(dir.join("remote.html"), "<html>remote</html>").unwrap();
        std::fs::write(dir.join("proxy.html"), "<html>proxy-bootstrap</html>").unwrap();
        std::fs::write(dir.join("index.html"), "<html>operator</html>").unwrap();
        std::fs::write(dir.join("sw.js"), "self.addEventListener('fetch',()=>{});").unwrap();
        std::fs::write(dir.join("_akbuzat/ws-shim.js"), "// ws shim").unwrap();
        std::fs::write(dir.join("_akbuzat/assets/app.js"), "console.log('ok');").unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(
                listener,
                router_with_config(HubConfig {
                    ui_dir: Some(dir),
                    domain: Some("hub.example.com".into()),
                    ..HubConfig::default()
                }),
            )
            .await;
        });

        let health = http_get_with_host(addr, "hub.example.com", "/healthz", &[]).await;
        assert!(health.starts_with("HTTP/1.1 200 OK\r\n"), "{health}");
        assert!(health.contains(r#""ok":true"#), "{health}");
        assert!(health.contains(r#""domain":"hub.example.com""#), "{health}");

        // Main Hub serves remote.html, blocks index.html, sw.js, and proxy.html.
        let root = http_get_with_host(addr, "hub.example.com", "/", &[]).await;
        assert!(root.contains("<html>remote</html>"), "{root}");
        let operator = http_get_with_host(addr, "hub.example.com", "/index.html", &[]).await;
        assert!(
            operator.starts_with("HTTP/1.1 404 Not Found\r\n"),
            "{operator}"
        );
        let root_sw = http_get_with_host(addr, "hub.example.com", "/sw.js", &[]).await;
        assert!(
            root_sw.starts_with("HTTP/1.1 404 Not Found\r\n"),
            "{root_sw}"
        );
        let root_proxy = http_get_with_host(addr, "hub.example.com", "/proxy.html", &[]).await;
        assert!(
            root_proxy.starts_with("HTTP/1.1 404 Not Found\r\n"),
            "{root_proxy}"
        );

        // Isolated app subdomain serves proxy.html bootstrap, /sw.js, and /_akbuzat/* only.
        let sub_host = "myide--pc1.hub.example.com";
        let sub_root = http_get_with_host(addr, sub_host, "/", &[]).await;
        assert!(
            sub_root.contains("<html>proxy-bootstrap</html>"),
            "{sub_root}"
        );
        let boot = http_get_with_host(addr, sub_host, "/_akbuzat/boot", &[]).await;
        assert!(boot.contains("<html>proxy-bootstrap</html>"), "{boot}");
        let sub_nested = http_get_with_host(addr, sub_host, "/settings/profile", &[]).await;
        assert!(
            sub_nested.contains("<html>proxy-bootstrap</html>"),
            "{sub_nested}"
        );

        let sub_sw = http_get_with_host(addr, sub_host, "/sw.js", &[]).await;
        assert!(sub_sw.starts_with("HTTP/1.1 200 OK\r\n"), "{sub_sw}");
        assert!(sub_sw.contains("service-worker-allowed: /"), "{sub_sw}");
        assert!(sub_sw.contains("cache-control: no-cache"), "{sub_sw}");

        let sub_shim = http_get_with_host(addr, sub_host, "/_akbuzat/ws-shim.js", &[]).await;
        assert!(sub_shim.starts_with("HTTP/1.1 200 OK\r\n"), "{sub_shim}");
        assert!(sub_shim.contains("// ws shim"), "{sub_shim}");

        let asset = http_get_with_host(addr, sub_host, "/_akbuzat/assets/app.js", &[]).await;
        assert!(asset.starts_with("HTTP/1.1 200 OK\r\n"), "{asset}");
        assert!(asset.contains("immutable"), "{asset}");

        server.abort();
    }

    #[tokio::test]
    async fn listen_token_enforces_bearer_header_only() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(
                listener,
                router_with_config(HubConfig {
                    token: Some("super-secret".into()),
                    ..HubConfig::default()
                }),
            )
            .await;
        });

        let health = http_get(addr, "/healthz").await;
        assert!(health.contains(r#""authRequired":true"#), "{health}");

        let route = "a".repeat(64);
        let ws_headers = [
            ("Connection", "Upgrade"),
            ("Upgrade", "websocket"),
            ("Sec-WebSocket-Version", "13"),
            ("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ=="),
        ];

        let unauth = http_get_with_host(
            addr,
            "localhost",
            &format!("/v1/listen/{route}"),
            &ws_headers,
        )
        .await;
        assert!(
            unauth.starts_with("HTTP/1.1 401 Unauthorized\r\n"),
            "{unauth}"
        );

        // Query-string token must be rejected so secrets never leak via URL logs.
        let query_tok = http_get_with_host(
            addr,
            "localhost",
            &format!("/v1/listen/{route}?token=super-secret"),
            &ws_headers,
        )
        .await;
        assert!(
            query_tok.starts_with("HTTP/1.1 401 Unauthorized\r\n"),
            "{query_tok}"
        );

        let wrong = http_get_with_host(
            addr,
            "localhost",
            &format!("/v1/listen/{route}"),
            &[
                ("Connection", "Upgrade"),
                ("Upgrade", "websocket"),
                ("Sec-WebSocket-Version", "13"),
                ("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ=="),
                ("Authorization", "Bearer wrong"),
            ],
        )
        .await;
        assert!(
            wrong.starts_with("HTTP/1.1 401 Unauthorized\r\n"),
            "{wrong}"
        );

        // Join without listen returns 404 (not 401), since join is authorized by secret route + Noise KK.
        let join =
            http_get_with_host(addr, "localhost", &format!("/v1/join/{route}"), &ws_headers).await;
        assert!(join.starts_with("HTTP/1.1 404 Not Found\r\n"), "{join}");

        server.abort();
    }

    #[tokio::test]
    async fn relay_only_mode_serves_healthz_and_404_at_root() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router()).await;
        });

        let health = http_get(addr, "/healthz").await;
        assert!(health.starts_with("HTTP/1.1 200 OK\r\n"), "{health}");
        assert!(health.contains(r#""ok":true"#), "{health}");

        let root = http_get(addr, "/").await;
        assert!(root.starts_with("HTTP/1.1 404 Not Found\r\n"), "{root}");

        server.abort();
    }
}
