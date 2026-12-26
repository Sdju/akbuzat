use super::*;
use serde::Deserialize;
use std::process::Stdio;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    time::{timeout, Duration},
};

#[derive(Deserialize)]
pub struct Service {
    pub methods: Vec<String>,
    #[serde(flatten)]
    backend: Backend,
}
#[derive(Deserialize)]
#[serde(tag = "transport", rename_all = "lowercase")]
enum Backend {
    Stdio { argv: Vec<String> },
    Http { app: String, path: String },
}
impl Service {
    pub fn validate(&self, name: &str, reg: &Registry) -> Result<()> {
        if !crate::valid_id(name) || self.methods.is_empty() {
            return Err("invalid service".into());
        }
        match &self.backend {
            Backend::Stdio { argv } if !argv.is_empty() => Ok(()),
            Backend::Http { app, path } if reg.contains_key(app) && path.starts_with('/') => Ok(()),
            _ => Err(format!("invalid service backend {name}").into()),
        }
    }
}

struct CallGuard {
    session: session::Shared,
    token: String,
}
impl Drop for CallGuard {
    fn drop(&mut self) {
        let mut s = self.session.lock().unwrap();
        if s.token.as_ref() == Some(&self.token) {
            s.calls -= 1
        }
    }
}

const FAILED: Error = (-32010, "service failed");
const LIMIT: usize = 1024 * 1024;
type Key = (String, String);
pub(super) type Pending = std::sync::Mutex<HashMap<Key, tokio::sync::oneshot::Sender<()>>>;
impl Api {
    pub(super) fn cancel(&self, caller: &Caller<'_>, id: &str) -> Reply {
        let key = (caller.token.into(), id.into());
        let tx = self
            .pending
            .lock()
            .unwrap()
            .remove(&key)
            .ok_or((-32004, "unknown operation"))?;
        Ok(json!(tx.send(()).is_ok()))
    }
    async fn execute(
        &self,
        caller: &Caller<'_>,
        params: &Value,
        work: impl std::future::Future<Output = Result<Value>>,
    ) -> Reply {
        let work = timeout(Duration::from_secs(30), work);
        let result = if params.get("operation").is_some() {
            let key = (
                caller.token.to_owned(),
                string(params, "operation")?.to_owned(),
            );
            let (tx, rx) = tokio::sync::oneshot::channel();
            {
                let mut pending = self.pending.lock().unwrap();
                if pending.contains_key(&key) {
                    return Err((-32011, "duplicate operation"));
                }
                pending.insert(key.clone(), tx);
            }
            tokio::select! {
                biased;
                _ = rx => return Err((-32009,"operation cancelled")),
                result = work => {
                   self.pending.lock().unwrap().remove(&key);
                   result
                }
            }
        } else {
            work.await
        };
        result
            .map_err(|_| (-32008, "service timeout"))?
            .map_err(|_| FAILED)
    }

    pub(super) async fn call(&self, caller: &Caller<'_>, params: &Value) -> Reply {
        let method = string(params, "method")?;
        if !caller.allows(&format!("services.{method}")) {
            return Err(DENIED);
        }
        let (name, op) = method.split_once('.').ok_or(INVALID)?;
        let svc = self
            .services
            .get(name)
            .filter(|s| s.methods.iter().any(|m| m == op))
            .ok_or((-32601, "service method not found"))?;
        let args = params.get("params").cloned().unwrap_or(json!({}));
        if !args.is_object() {
            return Err(INVALID);
        }
        let request = json!({"jsonrpc":"2.0","id":1,"method":op,"params":args});
        let response = match &svc.backend {
            Backend::Stdio { argv } => self.execute(caller, params, stdio(argv, request)).await?,
            Backend::Http { app, path } => {
                let (url, credential, _guard) = {
                    let mut instance = self.reg[app].lock().await;
                    let base = instance
                        .endpoint_for_service
                        .clone()
                        .ok_or((-32010, "HTTP services require TCP"))?;
                    if !instance.running() {
                        if caller.remote() && !caller.allows(&format!("apps.start.{app}")) {
                            return Err(DENIED);
                        }
                        instance.ensure(true).await.map_err(|_| FAILED)?;
                        instance.background();
                    }
                    let session = instance.session.clone();
                    let token = {
                        let mut s = session.lock().unwrap();
                        s.calls += 1;
                        s.token.clone().ok_or(FAILED)?
                    };
                    (
                        format!("{base}{path}"),
                        instance.service_token.clone(),
                        CallGuard { session, token },
                    )
                };
                self.execute(caller, params, self.http(&url, &credential, request))
                    .await?
            }
        };
        if response["jsonrpc"] != "2.0" || response["id"] != 1 || response.get("error").is_some() {
            return Err(FAILED);
        }
        response.get("result").cloned().ok_or(FAILED)
    }
    async fn http(&self, url: &str, credential: &str, request: Value) -> Result<Value> {
        let mut response = self
            .client
            .post(url)
            .bearer_auth(credential)
            .json(&request)
            .send()
            .await?
            .error_for_status()?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if bytes.len() + chunk.len() > LIMIT {
                return Err("response too large".into());
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(serde_json::from_slice(&bytes)?)
    }
}
async fn stdio(argv: &[String], request: Value) -> Result<Value> {
    let mut child = Command::new(&argv[0])
        .args(&argv[1..])
        .env_remove("AKBUZAT_TOKEN")
        .env_remove("AKBUZAT_RUNTIME")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut input = child.stdin.take().unwrap();
    input.write_all(format!("{request}\n").as_bytes()).await?;
    drop(input);
    let mut buf = Vec::new();
    child
        .stdout
        .take()
        .unwrap()
        .take((LIMIT + 1) as u64)
        .read_to_end(&mut buf)
        .await?;
    if buf.len() > LIMIT || !child.wait().await?.success() {
        return Err("invalid service response".into());
    }
    Ok(serde_json::from_slice(&buf)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn cancel_is_scoped_to_caller() {
        let api = Api {
            clients: Default::default(),
            reg: Registry::default(),
            sessions: HashMap::new(),
            admin: "operator".into(),
            pending: Default::default(),
            services: HashMap::new(),
            events: broadcast::channel(8).0,
            client: reqwest::Client::new(),
        };
        let caller = api.identify("operator").unwrap();
        let other = Caller {
            principal: Principal::App("demo"),
            token: "app",
            permissions: vec![],
        };
        let params = json!({"operation":"test"});
        let work = api.execute(&caller, &params, std::future::pending());
        let cancel = async {
            tokio::task::yield_now().await;
            assert!(api.cancel(&other, "test").is_err());
            assert_eq!(api.cancel(&caller, "test"), Ok(json!(true)));
        };
        let (reply, _) = tokio::join!(work, cancel);
        assert_eq!(reply.unwrap_err().0, -32009);
        assert!(api.pending.lock().unwrap().is_empty());
    }
}
