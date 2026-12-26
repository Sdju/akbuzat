use crate::Result;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{env, path::PathBuf, time::Duration};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message};

#[derive(Deserialize)]
struct Client {
    url: String,
    token: String,
}
impl Client {
    fn load() -> Result<Self> {
        if env::var_os("AKBUZAT_TOKEN").is_some() || env::var_os("AKBUZAT_API").is_some() {
            return Ok(Self {
                url: env::var("AKBUZAT_API")?,
                token: env::var("AKBUZAT_TOKEN")?,
            });
        }
        let dir =
            env::var_os("AKBUZAT_RUNTIME").ok_or("set AKBUZAT_RUNTIME to the daemon directory")?;
        Ok(serde_json::from_slice(&std::fs::read(
            PathBuf::from(dir).join("client.json"),
        )?)?)
    }
    async fn call(&self, method: &str, params: Value) -> Result<Value> {
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(60))
            .build()?;
        let response: Value = client
            .post(&self.url)
            .bearer_auth(&self.token)
            .json(&request(method, params))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        if let Some(e) = response.get("error") {
            return Err(e.to_string().into());
        }
        Ok(response["result"].clone())
    }
    async fn stream(&self, subscription: Option<Value>) -> Result<()> {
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
                            return Err("subscription rejected".into())
                        }
                    }
                    None | Some(Message::Close(_)) => break,
                    _ => {}
                }
            }
        }
        Ok(())
    }
    async fn hold(&self, mut params: Value, cmd: &[String]) -> Result<()> {
        let mut lease = json!({});
        if let Some(app) = params.get("app") {
            lease["app"] = app.clone();
        }
        if params.get("reason").is_none() {
            params["reason"] = json!(cmd[0])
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
            eprintln!("release failed: {e}")
        }
        std::process::exit(status?.code().unwrap_or(1))
    }
}
fn subscription_mode_error(text: &str, subscription: bool) -> bool {
    subscription && serde_json::from_str::<Value>(text).is_ok_and(|v| v.get("error").is_some())
}
fn request(method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0","id":1,"method":method,"params":params})
}

pub async fn run(mut args: Vec<String>) -> Result<()> {
    if args[0] == "--help" || args[0] == "help" {
        println!("akbuzat serve DIRECTORY | rpc | GROUP METHOD [ARGS] [--json] [--stdin]\nakbuzat hub serve ADDRESS | clients pair ID HUB PUBLIC_KEY [PERMISSION ...] | clients qr ID [--png] | clients list | clients revoke ID | remote init | remote trust | remote GROUP METHOD [ARGS]\nUse api methods or api describe METHOD. Set AKBUZAT_RUNTIME for operator commands.");
        return Ok(());
    }
    if args[0] == "hub" && args.len() == 3 && args[1] == "serve" {
        return crate::hub::serve(&args[2]).await;
    }
    if (args[0] == "clients" && args.get(1).is_none_or(|s| s != "qr"))
        || (args[0] == "remote"
            && matches!(args.get(1).map(String::as_str), Some("init" | "trust")))
    {
        return crate::tunnel::manage(&args);
    }
    let remote = args[0] == "remote";
    if remote {
        args.remove(0);
    }
    if args.is_empty() {
        return Err("expected GROUP METHOD".into());
    }
    let client = if remote { None } else { Some(Client::load()?) };
    if args[0] == "rpc" {
        return client.ok_or("remote rpc unavailable")?.stream(None).await;
    }
    let cmd = if let Some(n) = args.iter().position(|a| a == "--") {
        args.split_off(n + 1)
    } else {
        vec![]
    };
    args.retain(|s| s != "--");
    if args.len() < 2 {
        return Err("expected GROUP METHOD".into());
    }
    let method = format!("{}.{}", args[0], args[1]);
    let mut params = json!({});
    let mut compact = false;
    let mut png = false;
    let mut rest = args.into_iter().skip(2);
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--json" => compact = true,
            "--png" if method == "clients.qr" => png = true,
            "--stdin" => {
                let mut buf = Vec::new();
                tokio::io::stdin()
                    .take(1048577)
                    .read_to_end(&mut buf)
                    .await?;
                if buf.len() > 1048576 {
                    return Err("input too large".into());
                }
                let value: Value = serde_json::from_slice(&buf)?;
                match method.as_str() {
                    "services.call" => params["params"] = value,
                    "events.emit" => params["data"] = value,
                    _ => params
                        .as_object_mut()
                        .unwrap()
                        .extend(value.as_object().ok_or("expected object")?.clone()),
                }
            }
            _ if arg.starts_with("--") => {
                let key = &arg[2..];
                let val = rest.next().ok_or("missing option value")?;
                if method == "services.call" && key != "operation" {
                    params["params"][key] = json!(val)
                } else if key == "ttl" {
                    params[key] = json!(val.parse::<u64>()?)
                } else {
                    params[key] = json!(val)
                }
            }
            _ => {
                let key = match method.as_str() {
                    "api.describe" | "services.call" => "method",
                    "events.emit" | "events.subscribe" => "topic",
                    _ => "id",
                };
                if params.get(key).is_some() {
                    return Err("unexpected argument".into());
                }
                params[key] = json!(arg)
            }
        }
    }
    if !cmd.is_empty() {
        if method != "lifecycle.hold" {
            return Err("expected lifecycle hold before --".into());
        }
        return client
            .ok_or("remote hold unavailable")?
            .hold(params, &cmd)
            .await;
    }
    let result = if let Some(client) = client {
        if method == "events.subscribe" {
            return client.stream(Some(request(&method, params))).await;
        }
        client.call(&method, params).await?
    } else {
        crate::tunnel::request(request(&method, params), method == "events.subscribe").await?
    };
    if png {
        use base64::{engine::general_purpose::STANDARD, Engine};
        use std::io::Write;
        let data = result["dataUrl"]
            .as_str()
            .and_then(|s| s.strip_prefix("data:image/png;base64,"))
            .ok_or("invalid QR response")?;
        std::io::stdout()
            .lock()
            .write_all(&STANDARD.decode(data)?)?;
    } else if compact {
        println!("{result}")
    } else {
        println!("{result:#}")
    }
    Ok(())
}
