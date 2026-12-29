//! Local operator and application RPC client (HTTP POST, WebSocket streaming, and lifecycle hold supervisor).

use akbuzat_core::{rpc::request_envelope, Result};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::{path::PathBuf, time::Duration};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message};

#[derive(Clone, Debug, Default)]
pub(crate) struct RuntimeConfig {
    pub(crate) runtime: Option<PathBuf>,
    pub(crate) api: Option<String>,
    pub(crate) token: Option<String>,
}

pub(crate) struct OperatorClient {
    url: String,
    token: String,
}

impl OperatorClient {
    pub(crate) fn load(config: &RuntimeConfig) -> Result<Self> {
        if config.api.is_some() || config.token.is_some() {
            let url = config
                .api
                .clone()
                .ok_or("AKBUZAT_API (or --api) is required when AKBUZAT_TOKEN/--token is set")?;
            let token = config
                .token
                .clone()
                .ok_or("AKBUZAT_TOKEN (or --token) is required when AKBUZAT_API/--api is set")?;
            return Ok(Self { url, token });
        }
        let dir = config
            .runtime
            .as_ref()
            .ok_or("set AKBUZAT_RUNTIME or pass --runtime to the daemon directory")?;
        let credentials = akbuzat_credentials::Operator::load(dir)?;
        Ok(Self {
            url: credentials.url,
            token: credentials.token,
        })
    }

    pub(crate) async fn call(&self, method: &str, params: Value) -> Result<Value> {
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(akbuzat_core::rpc::default_http_timeout(method))
            .build()?;
        let response: Value = client
            .post(&self.url)
            .bearer_auth(&self.token)
            .json(&request_envelope(method, params))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        if let Some(error) = response.get("error") {
            return Err(error.to_string().into());
        }
        Ok(response["result"].clone())
    }

    pub(crate) async fn stream(&self, subscription: Option<Value>) -> Result<()> {
        let mut req = self
            .url
            .replacen("http://", "ws://", 1)
            .into_client_request()?;
        req.headers_mut()
            .insert("authorization", format!("Bearer {}", self.token).parse()?);
        let (mut ws, _) = tokio_tungstenite::connect_async(req).await?;
        let mut input = BufReader::new(tokio::io::stdin()).lines();
        let subscribe = subscription.is_some();
        let mut reading = !subscribe;
        if let Some(value) = subscription {
            ws.send(Message::Text(value.to_string().into())).await?;
        }
        loop {
            tokio::select! {
                line = input.next_line(), if reading => match line? {
                    Some(line) => ws.send(Message::Text(line.into())).await?,
                    None => {
                        reading = false;
                        ws.send(Message::Close(None)).await?;
                    }
                },
                frame = ws.next() => match frame.transpose()? {
                    Some(Message::Text(text)) => {
                        println!("{text}");
                        if subscription_mode_error(&text, subscribe) {
                            return Err("subscription rejected".into());
                        }
                    }
                    None | Some(Message::Close(_)) => break,
                    _ => {}
                }
            }
        }
        Ok(())
    }

    pub(crate) async fn hold(&self, mut params: Value, cmd: &[String]) -> Result<()> {
        let mut lease = json!({});
        if let Some(app) = params.get("app") {
            lease["app"] = app.clone();
        }
        if params.get("reason").is_none() {
            params["reason"] = json!(cmd[0]);
        }
        let grant = self.call("lifecycle.hold", params).await?;
        lease["id"] = grant["id"].clone();
        let interval = Duration::from_millis(grant["ttl"].as_u64().unwrap() * 333);
        let status: Result<_> = async {
            let mut child = tokio::process::Command::new(&cmd[0])
                .args(&cmd[1..])
                .kill_on_drop(true)
                .spawn()?;
            loop {
                tokio::select! {
                    status = child.wait() => break Ok(status?),
                    _ = tokio::time::sleep(interval) => {
                        self.call("lifecycle.renew", lease.clone()).await?;
                    }
                }
            }
        }
        .await;
        if let Err(e) = self.call("lifecycle.release", lease).await {
            eprintln!("release failed: {e}");
        }
        std::process::exit(status?.code().unwrap_or(1))
    }
}

fn subscription_mode_error(text: &str, subscription: bool) -> bool {
    subscription && serde_json::from_str::<Value>(text).is_ok_and(|v| v.get("error").is_some())
}
