//! HTTP POST and WebSocket JSON-RPC 2.0 transport adapter (`/api/v1/rpc`).

use crate::api::{ui::session_cookie_token, Api, Caller, Principal};
use akbuzat_core::{
    permissions::{
        event_subscribe_scope, launch_received_topic, permissions_changed_topic, tray_action_topic,
        LAUNCH_RECEIVE, PERMISSIONS_REQUESTED_TOPIC, SHORTCUTS_MANAGE, TRAY_MANAGE,
    },
    rpc::{
        event_notification, required_string, response_envelope, INVALID_REQUEST, PARSE_ERROR,
        PERMISSION_DENIED,
    },
};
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
use serde_json::{json, Value};
use std::{collections::HashSet, sync::Arc};

pub(crate) fn router(api: Arc<Api>) -> Router {
    Router::new()
        .route("/api/v1/rpc", post(http).get(upgrade))
        .with_state(api)
}

/// Bearer-token-only `/api/v1/rpc` router exposed to containers via the host gateway bridge.
pub(crate) fn bearer_only_router(api: Arc<Api>) -> Router {
    Router::new()
        .route(
            "/api/v1/rpc",
            post(http_bearer_only).get(upgrade_bearer_only),
        )
        .with_state(api)
}

fn bearer_credentials(api: &Api, headers: &HeaderMap) -> std::result::Result<String, StatusCode> {
    if let Some(token) = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
    {
        return api
            .identify(token)
            .map(|_| token.into())
            .ok_or(StatusCode::UNAUTHORIZED);
    }
    Err(StatusCode::UNAUTHORIZED)
}

fn credentials(api: &Api, headers: &HeaderMap) -> std::result::Result<String, StatusCode> {
    if let Ok(token) = bearer_credentials(api, headers) {
        return Ok(token);
    }
    session_cookie_token(api, headers).ok_or(StatusCode::UNAUTHORIZED)
}

async fn http_bearer_only(
    State(api): State<Arc<Api>>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let token = match bearer_credentials(&api, &headers) {
        Ok(t) => t,
        Err(status) => return status.into_response(),
    };
    let response = tokio::spawn(async move { handle(&api, &token, &body, None).await }).await;
    match response {
        Ok(Some(value)) => Json(value).into_response(),
        Ok(None) => StatusCode::NO_CONTENT.into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn upgrade_bearer_only(
    State(api): State<Arc<Api>>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    match bearer_credentials(&api, &headers) {
        Ok(token) => ws
            .max_message_size(1024 * 1024)
            .on_upgrade(move |socket| stream(socket, api, token)),
        Err(status) => status.into_response(),
    }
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

fn can_subscribe_topic(caller: &Caller<'_>, topic: &str) -> bool {
    if topic == PERMISSIONS_REQUESTED_TOPIC {
        return matches!(caller.principal, Principal::Operator);
    }
    if topic.starts_with("permissions.changed.") {
        return matches!(caller.principal, Principal::Operator)
            || caller
                .app()
                .is_some_and(|app| topic == permissions_changed_topic(app));
    }
    let own_launch = caller
        .app()
        .is_some_and(|app| caller.allows(LAUNCH_RECEIVE) && topic == launch_received_topic(app));
    if topic.starts_with("launch.received.") {
        return own_launch;
    }
    let own_shortcut = caller
        .app()
        .is_some_and(|app| caller.allows(SHORTCUTS_MANAGE) && topic == super::shortcuts::topic(app));
    if topic.starts_with("shortcuts.action.") {
        return own_shortcut;
    }
    let allowed_own_tray = caller
        .app()
        .is_some_and(|app| caller.allows(TRAY_MANAGE) && topic == tray_action_topic(app));
    if topic.starts_with("tray.action.") {
        return matches!(caller.principal, Principal::Operator) || allowed_own_tray;
    }
    allowed_own_tray || caller.allows(&event_subscribe_scope(topic))
}

async fn handle(
    api: &Api,
    token: &str,
    body: &[u8],
    topics: Option<&mut HashSet<String>>,
) -> Option<Value> {
    let Ok(request) = serde_json::from_slice::<Value>(body) else {
        return Some(response_envelope(&Value::Null, Err(PARSE_ERROR)));
    };
    let id = &request["id"];
    if request["jsonrpc"] != "2.0"
        || !request["method"].is_string()
        || !(id.is_null() || id.is_number() || id.is_string())
    {
        return Some(response_envelope(&Value::Null, Err(INVALID_REQUEST)));
    }
    let method = request["method"].as_str().unwrap();
    let params = request.get("params").cloned().unwrap_or(json!({}));
    let reply = match api.identify(token) {
        None => Err(PERMISSION_DENIED),
        Some(caller) => match (method, topics) {
            ("events.subscribe" | "events.unsubscribe", Some(topics)) => {
                required_string(&params, "topic").and_then(|topic| {
                    if method == "events.subscribe" {
                        if !can_subscribe_topic(&caller, topic) {
                            return Err(PERMISSION_DENIED);
                        }
                        topics.insert(topic.into());
                    } else {
                        topics.remove(topic);
                    }
                    Ok(json!(true))
                })
            }
            _ => api.dispatch(&caller, method, &params).await,
        },
    };
    request.get("id").map(|_| response_envelope(id, reply))
}

async fn stream(mut socket: WebSocket, api: Arc<Api>, token: String) {
    let mut events = api.events.subscribe();
    let mut topics = HashSet::new();
    let app = api
        .identify(&token)
        .and_then(|c| c.app().map(str::to_owned))
        .unwrap_or_default();
    let shortcut_topic = super::shortcuts::topic(&app);
    let launch_topic = launch_received_topic(&app);
    loop {
        let value = tokio::select! {
            launch = api.next_launch(&token, &app), if topics.contains(&launch_topic) => {
                let Some(caller) = api.identify(&token) else {
                    break;
                };
                if launch.is_none() || !can_subscribe_topic(&caller, &launch_topic) {
                    topics.remove(&launch_topic);
                    continue;
                }
                launch.as_ref().map(event_notification)
            },
            action = api.next_shortcut(&token, &app), if topics.contains(&shortcut_topic) => {
                let Some(action) = action else { break };
                let Some(caller) = api.identify(&token) else {
                    break;
                };
                if !can_subscribe_topic(&caller, &shortcut_topic) {
                    topics.remove(&shortcut_topic);
                    continue;
                }
                Some(event_notification(&action))
            },
            incoming = socket.recv() => match incoming {
                Some(Ok(Message::Text(text))) => {
                    handle(&api, &token, text.as_bytes(), Some(&mut topics)).await
                }
                Some(Ok(Message::Close(_))) => {
                    let _ = futures_util::SinkExt::flush(&mut socket).await;
                    break;
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                _ => break,
            },
            event = events.recv() => {
                let Ok(event) = event else { break };
                let Some(caller) = api.identify(&token) else {
                    break;
                };
                let Some(topic) = event["topic"].as_str() else {
                    continue;
                };
                if !topics.contains(topic) {
                    continue;
                }
                if !can_subscribe_topic(&caller, topic) {
                    topics.remove(topic);
                    continue;
                }
                Some(event_notification(&event))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::dispatch::tests::test_api;
    use akbuzat_sdk::{AkbuzatClient, Credentials};
    use tokio::time::{timeout, Duration};

    #[tokio::test]
    async fn live_revocation_stops_active_subscription_while_allowing_own_permissions_changed() {
        let (api, session) = test_api(&["events.subscribe.demo.done"]);
        let api = Arc::new(api);
        let app = router(api.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let creds = Credentials::direct(format!("http://{addr}/api/v1/rpc"), "app-secret")
            .unwrap()
            .with_app_id("demo");
        let client = AkbuzatClient::from_credentials(creds).unwrap();

        // App can subscribe to its own permissions.changed.<app_id> without extra permission.
        let mut perm_sub = client.permissions_subscribe_changes().await.unwrap();

        // App cannot subscribe to another app's permissions.changed or operator topic.
        for forbidden in ["permissions.changed.other", "permissions.requested"] {
            let err = client
                .events_subscribe::<Value>(forbidden)
                .await
                .err()
                .unwrap();
            assert!(err.is_permission_denied(), "topic: {forbidden}");
        }

        // Subscribe to demo.done while permitted.
        let mut topic_sub = client.events_subscribe::<Value>("demo.done").await.unwrap();

        // Event arrives before revocation.
        let _ = api
            .events
            .send(json!({"topic": "demo.done", "source": "demo", "data": 1}));
        let msg = timeout(Duration::from_secs(2), topic_sub.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(msg.data, json!(1));

        // Live revoke events.subscribe.demo.done and emit permissions.changed.demo.
        session.lock().unwrap().permissions.clear();
        let _ = api
            .events
            .send(json!({"topic": "demo.done", "source": "demo", "data": 2}));
        let _ = api.events.send(json!({
            "topic": "permissions.changed.demo",
            "source": "@operator",
            "data": {"app": "demo", "effective": [], "granted": [], "revoked": ["events.subscribe.demo.done"], "denied": []}
        }));

        // permissions.changed.demo is delivered.
        let changed = timeout(Duration::from_secs(2), perm_sub.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(changed.data.revoked, vec!["events.subscribe.demo.done"]);

        // Revoked demo.done event is NOT delivered.
        assert!(
            timeout(Duration::from_millis(150), topic_sub.next())
                .await
                .is_err(),
            "revoked topic must not deliver further events"
        );
    }
}
