//! Opaque WebSocket rendezvous relay with optional static Remote UI serving.

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        Path, State,
    },
    http::{header, HeaderValue, StatusCode},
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

#[derive(Clone)]
struct Hub {
    waiting: Arc<Mutex<HashMap<String, oneshot::Sender<WebSocket>>>>,
    capacity: Arc<Semaphore>,
    ui_dir: Option<Arc<PathBuf>>,
}

pub fn router() -> Router {
    router_with_ui(None)
}

pub fn router_with_ui(ui_dir: Option<PathBuf>) -> Router {
    let ui_dir = ui_dir
        .and_then(|dir| dir.canonicalize().ok())
        .filter(|dir| dir.is_dir())
        .map(Arc::new);
    let has_ui = ui_dir.is_some();
    let hub = Hub {
        waiting: Default::default(),
        capacity: Arc::new(Semaphore::new(256)),
        ui_dir,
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
    serve_with_ui(addr, None).await
}

pub async fn serve_with_ui(addr: &str, ui_dir: Option<PathBuf>) -> Result<()> {
    let ui_dir = match ui_dir {
        Some(dir) => {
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
            Some(canonical)
        }
        None => None,
    };
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, router_with_ui(ui_dir)).await?;
    Ok(())
}

async fn healthz() -> Response {
    let mut res = (StatusCode::OK, r#"{"ok":true}"#).into_response();
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

async fn serve_root(State(hub): State<Hub>) -> Response {
    serve_ui_path(&hub, "")
}

async fn serve_static(State(hub): State<Hub>, Path(path): Path<String>) -> Response {
    if path == "v1" || path.starts_with("v1/") || path == "index.html" {
        return StatusCode::NOT_FOUND.into_response();
    }
    serve_ui_path(&hub, &path)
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
        _ => "application/octet-stream",
    }
}

fn serve_ui_path(hub: &Hub, rel: &str) -> Response {
    let Some(root) = hub.ui_dir.as_deref() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let clean = rel.trim_start_matches('/');
    let requested = if clean.is_empty() || clean == "remote" {
        "remote.html"
    } else {
        clean
    };
    if requested == "index.html" {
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
    let is_immutable_asset = target
        .strip_prefix(root)
        .ok()
        .and_then(|p| p.components().next())
        .is_some_and(|c| c.as_os_str() == "assets");
    match std::fs::read(&target) {
        Ok(bytes) => {
            let mut res = bytes.into_response();
            res.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static(content_type(&target)),
            );
            res.headers_mut().insert(
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            );
            res.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static(if is_immutable_asset {
                    "public, max-age=31536000, immutable"
                } else {
                    "no-cache"
                }),
            );
            res
        }
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn connect(
    State(hub): State<Hub>,
    Path((role, route)): Path<(String, String)>,
    ws: WebSocketUpgrade,
) -> Response {
    if route.len() != 64 || !route.bytes().all(|b| b.is_ascii_hexdigit()) {
        return StatusCode::BAD_REQUEST.into_response();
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
                if map.contains_key(&route) {
                    return;
                }
                map.insert(route.clone(), tx);
            }
            let mut other = tokio::select! {
                peer = &mut rx => match peer {
                    Ok(s) => s,
                    Err(_) => return,
                },
                _ = socket.recv() => {
                    // A join may already have consumed our sender.
                    rx.close();
                    hub.waiting.lock().unwrap().retain(|_, tx| !tx.is_closed());
                    return;
                }
            };
            loop {
                let (packet, to) = tokio::select! {
                    p = socket.recv() => (p, &mut other),
                    p = other.recv() => (p, &mut socket),
                };
                let Some(Ok(msg @ Message::Binary(_))) = packet else {
                    break;
                };
                if !matches!(
                    tokio::time::timeout(Duration::from_secs(15), to.send(msg)).await,
                    Ok(Ok(()))
                ) {
                    break;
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
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let req = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut buf = String::new();
        stream.read_to_string(&mut buf).await.unwrap();
        buf
    }

    #[tokio::test]
    async fn healthz_and_remote_ui_serving() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("akbuzat-hub-ui-test-{nanos}"));
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        std::fs::write(dir.join("remote.html"), "<html>remote</html>").unwrap();
        std::fs::write(dir.join("index.html"), "<html>operator</html>").unwrap();
        std::fs::write(dir.join("assets/app.js"), "console.log('ok');").unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router_with_ui(Some(dir))).await;
        });

        let health = http_get(addr, "/healthz").await;
        assert!(health.starts_with("HTTP/1.1 200 OK\r\n"), "{health}");
        assert!(health.contains(r#"{"ok":true}"#), "{health}");

        let root = http_get(addr, "/").await;
        assert!(root.starts_with("HTTP/1.1 200 OK\r\n"), "{root}");
        assert!(root.contains("<html>remote</html>"), "{root}");

        let remote_route = http_get(addr, "/remote").await;
        assert!(
            remote_route.starts_with("HTTP/1.1 200 OK\r\n"),
            "{remote_route}"
        );
        assert!(
            remote_route.contains("<html>remote</html>"),
            "{remote_route}"
        );

        let operator = http_get(addr, "/index.html").await;
        assert!(
            operator.starts_with("HTTP/1.1 404 Not Found\r\n"),
            "{operator}"
        );

        let asset = http_get(addr, "/assets/app.js").await;
        assert!(asset.starts_with("HTTP/1.1 200 OK\r\n"), "{asset}");
        assert!(
            asset.contains("application/javascript; charset=utf-8"),
            "{asset}"
        );
        assert!(asset.contains("immutable"), "{asset}");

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
        assert!(health.contains(r#"{"ok":true}"#), "{health}");

        let root = http_get(addr, "/").await;
        assert!(root.starts_with("HTTP/1.1 404 Not Found\r\n"), "{root}");

        server.abort();
    }
}
