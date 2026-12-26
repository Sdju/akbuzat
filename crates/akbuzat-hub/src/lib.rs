//! Opaque WebSocket rendezvous relay. Each waiting socket serves one connection.

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        Path, State,
    },
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use std::{
    collections::HashMap,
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
}

pub fn router() -> Router {
    let hub = Hub {
        waiting: Default::default(),
        capacity: Arc::new(Semaphore::new(256)),
    };
    Router::new()
        .route("/v1/{role}/{route}", get(connect))
        .with_state(hub)
}

pub async fn serve(addr: &str) -> Result<()> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, router()).await?;
    Ok(())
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
