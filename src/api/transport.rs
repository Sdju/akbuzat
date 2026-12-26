use super::*;
use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        State,
    },
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use std::collections::HashSet;

pub(super) fn router(api: Arc<Api>) -> Router {
    Router::new()
        .route("/api/v1/rpc", post(http).get(upgrade))
        .with_state(api)
}
fn credentials(api: &Api, h: &HeaderMap) -> std::result::Result<String, StatusCode> {
    if let Some(token) = h
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
    {
        return api
            .identify(token)
            .map(|_| token.into())
            .ok_or(StatusCode::UNAUTHORIZED);
    }
    super::ui::session_cookie_token(api, h).ok_or(StatusCode::UNAUTHORIZED)
}
async fn http(
    State(api): State<Arc<Api>>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let token = match credentials(&api, &headers) {
        Ok(t) => t,
        Err(status) => return status.into_response(),
    };
    // Finish process transitions even if a client disconnects.
    let response = tokio::spawn(async move { handle(&api, &token, &body, None).await }).await;
    match response {
        Ok(Some(value)) => Json(value).into_response(),
        Ok(None) => StatusCode::NO_CONTENT.into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}
async fn upgrade(
    State(api): State<Arc<Api>>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    match credentials(&api, &headers) {
        Ok(token) => ws
            .max_message_size(1024 * 1024)
            .on_upgrade(move |socket| stream(socket, api, token)),
        Err(status) => status.into_response(),
    }
}
pub(super) fn response(id: &Value, reply: Reply) -> Value {
    match reply {
        Ok(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
        Err((code, message)) => {
            json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
        }
    }
}
async fn handle(
    api: &Api,
    token: &str,
    body: &[u8],
    topics: Option<&mut HashSet<String>>,
) -> Option<Value> {
    let Ok(request) = serde_json::from_slice::<Value>(body) else {
        return Some(response(&Value::Null, Err((-32700, "parse error"))));
    };
    let id = &request["id"];
    if request["jsonrpc"] != "2.0"
        || !request["method"].is_string()
        || !(id.is_null() || id.is_number() || id.is_string())
    {
        return Some(response(&Value::Null, Err((-32600, "invalid request"))));
    }
    let method = request["method"].as_str().unwrap();
    let params = request.get("params").cloned().unwrap_or(json!({}));
    let reply = match api.identify(token) {
        None => Err(DENIED),
        Some(caller) => match (method, topics) {
            ("events.subscribe" | "events.unsubscribe", Some(topics)) => string(&params, "topic")
                .and_then(|topic| {
                    if !caller.allows(&format!("events.subscribe.{topic}")) {
                        return Err(DENIED);
                    }
                    if method == "events.subscribe" {
                        topics.insert(topic.into());
                    } else {
                        topics.remove(topic);
                    }
                    Ok(json!(true))
                }),
            _ => api.dispatch(&caller, method, &params).await,
        },
    };
    request.get("id").map(|_| response(id, reply))
}

async fn stream(mut socket: WebSocket, api: Arc<Api>, token: String) {
    let mut events = api.events.subscribe();
    let mut topics = HashSet::new();
    loop {
        let value = tokio::select! {
            incoming = socket.recv() => match incoming {
                Some(Ok(Message::Text(text))) => handle(&api, &token, text.as_bytes(), Some(&mut topics)).await,
                Some(Ok(Message::Close(_))) => {
                    let _ = futures_util::SinkExt::flush(&mut socket).await;
                    break
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                _ => break
            },
            event = events.recv() => {
                let Ok(event) = event else { break };
                if api.identify(&token).is_none() { break }
                if !topics.contains(event["topic"].as_str().unwrap()) { continue }
                Some(json!({"jsonrpc":"2.0","method":"events.message","params":event}))
            }
        };
        if let Some(value) = value {
            if socket
                .send(Message::Text(value.to_string().into()))
                .await
                .is_err()
            {
                break;
            }
        }
    }
}
