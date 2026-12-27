//! WebSocket event subscriptions (`events.subscribe` / `events.message`).

use crate::{
    error::{SdkError, SdkResult},
    types::EventMessage,
};
use futures_util::{SinkExt, StreamExt};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio_tungstenite::{
    tungstenite::{client::IntoClientRequest, Message},
    MaybeTlsStream, WebSocketStream,
};

type WsStream = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Active WebSocket subscription for a single Akbuzat event topic.
pub struct EventSubscription<T = Value> {
    topic: String,
    ws: WsStream,
    _marker: std::marker::PhantomData<T>,
}

impl<T: DeserializeOwned> EventSubscription<T> {
    pub(crate) async fn connect(api_url: &str, token: &str, topic: String) -> SdkResult<Self> {
        let ws_url = if let Some(rest) = api_url.strip_prefix("http://") {
            format!("ws://{rest}")
        } else if let Some(rest) = api_url.strip_prefix("https://") {
            format!("wss://{rest}")
        } else {
            api_url.to_owned()
        };

        let mut req = ws_url
            .into_client_request()
            .map_err(|err| SdkError::Transport {
                message: format!("invalid WebSocket URL: {err}"),
                status: None,
            })?;
        let auth_value = format!("Bearer {token}")
            .parse()
            .map_err(|err| SdkError::Config(format!("invalid authorization header: {err}")))?;
        req.headers_mut().insert("authorization", auth_value);

        let (mut ws, _) =
            tokio_tungstenite::connect_async(req)
                .await
                .map_err(|err| SdkError::Transport {
                    message: format!("WebSocket connect failed: {err}"),
                    status: None,
                })?;

        let sub_req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "events.subscribe",
            "params": { "topic": topic },
        });
        ws.send(Message::Text(sub_req.to_string().into()))
            .await
            .map_err(|err| SdkError::Transport {
                message: format!("WebSocket subscribe send failed: {err}"),
                status: None,
            })?;

        while let Some(frame) = ws.next().await {
            let msg = frame.map_err(|err| SdkError::Transport {
                message: format!("WebSocket read error: {err}"),
                status: None,
            })?;
            match msg {
                Message::Text(text) => {
                    let reply: Value = serde_json::from_str(&text)?;
                    if let Some(error) = reply.get("error") {
                        let code = error["code"].as_i64().unwrap_or(-32603) as i32;
                        let message = error["message"]
                            .as_str()
                            .unwrap_or("subscription rejected")
                            .to_owned();
                        let _ = ws.close(None).await;
                        return Err(SdkError::Rpc {
                            code,
                            message,
                            method: Some("events.subscribe".into()),
                        });
                    }
                    return Ok(Self {
                        topic,
                        ws,
                        _marker: std::marker::PhantomData,
                    });
                }
                Message::Ping(payload) => {
                    let _ = ws.send(Message::Pong(payload)).await;
                }
                Message::Close(_) => {
                    return Err(SdkError::Transport {
                        message: "WebSocket closed before subscription confirmation".into(),
                        status: None,
                    });
                }
                _ => {}
            }
        }

        Err(SdkError::Transport {
            message: "WebSocket stream ended before subscription confirmation".into(),
            status: None,
        })
    }

    pub fn topic(&self) -> &str {
        &self.topic
    }

    /// Awaits the next event message on this topic, returning `Ok(None)` when the stream closes.
    pub async fn next(&mut self) -> SdkResult<Option<EventMessage<T>>> {
        while let Some(frame) = self.ws.next().await {
            let msg = frame.map_err(|err| SdkError::Transport {
                message: format!("WebSocket read error: {err}"),
                status: None,
            })?;
            match msg {
                Message::Text(text) => {
                    let envelope: Value = serde_json::from_str(&text)?;
                    if envelope["method"] == "events.message" {
                        let params = envelope["params"].clone();
                        if params["topic"].as_str() == Some(self.topic.as_str()) {
                            let parsed: EventMessage<T> = serde_json::from_value(params)?;
                            return Ok(Some(parsed));
                        }
                    }
                }
                Message::Ping(payload) => {
                    let _ = self.ws.send(Message::Pong(payload)).await;
                }
                Message::Close(_) => return Ok(None),
                _ => {}
            }
        }
        Ok(None)
    }

    /// Unsubscribes and closes the underlying WebSocket connection cleanly.
    pub async fn close(mut self) -> SdkResult<()> {
        let unsub = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "events.unsubscribe",
            "params": { "topic": self.topic },
        });
        let _ = self.ws.send(Message::Text(unsub.to_string().into())).await;
        let _ = self.ws.close(None).await;
        Ok(())
    }
}
