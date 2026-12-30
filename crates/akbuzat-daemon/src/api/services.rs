//! RPC handlers and backend executors (STDIO and HTTP) for `services.*`.

use crate::{
    api::{Api, Caller},
    config::ServiceBackend,
    state::session::SharedSession,
};
use akbuzat_core::{
    permissions::{app_start_scope, service_scope},
    rpc::{
        required_string, Reply, DUPLICATE_OPERATION, HTTP_SERVICES_REQUIRE_TCP, INVALID_PARAMS,
        OPERATION_CANCELLED, PERMISSION_DENIED, SERVICE_FAILED, SERVICE_METHOD_NOT_FOUND,
        SERVICE_TIMEOUT, UNKNOWN_OPERATION,
    },
    Result,
};
use serde_json::{json, Value};
use std::{collections::HashMap, process::Stdio, sync::Mutex, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    sync::oneshot,
    time::timeout,
};

const RESPONSE_LIMIT: usize = 1024 * 1024;
type OperationKey = (String, String);
pub(crate) type PendingOperations = Mutex<HashMap<OperationKey, oneshot::Sender<()>>>;

struct CallGuard {
    session: SharedSession,
    token: String,
}

impl Drop for CallGuard {
    fn drop(&mut self) {
        let mut session = self.session.lock().unwrap();
        if session.token.as_ref() == Some(&self.token) {
            session.calls -= 1;
        }
    }
}

impl Api {
    pub(crate) fn services_list(&self, caller: &Caller<'_>) -> Reply {
        let services = self.services.read().unwrap();
        Ok(json!(services
            .iter()
            .flat_map(|(name, svc)| svc.methods.iter().map(move |m| format!("{name}.{m}")))
            .filter(|m| caller.allows(&service_scope(m)))
            .collect::<Vec<_>>()))
    }

    pub(crate) fn services_cancel(&self, caller: &Caller<'_>, id: &str) -> Reply {
        let key = (caller.token.into(), id.into());
        let tx = self
            .pending
            .lock()
            .unwrap()
            .remove(&key)
            .ok_or(UNKNOWN_OPERATION)?;
        Ok(json!(tx.send(()).is_ok()))
    }

    async fn execute_service(
        &self,
        caller: &Caller<'_>,
        params: &Value,
        work: impl std::future::Future<Output = Result<Value>>,
    ) -> Reply {
        let work = timeout(Duration::from_secs(30), work);
        let result = if params.get("operation").is_some() {
            let key = (
                caller.token.to_owned(),
                required_string(params, "operation")?.to_owned(),
            );
            let (tx, rx) = oneshot::channel();
            {
                let mut pending = self.pending.lock().unwrap();
                if pending.contains_key(&key) {
                    return Err(DUPLICATE_OPERATION);
                }
                pending.insert(key.clone(), tx);
            }
            tokio::select! {
                biased;
                _ = rx => return Err(OPERATION_CANCELLED),
                result = work => {
                    self.pending.lock().unwrap().remove(&key);
                    result
                }
            }
        } else {
            work.await
        };
        result
            .map_err(|_| SERVICE_TIMEOUT)?
            .map_err(|_| SERVICE_FAILED)
    }

    pub(crate) async fn services_call(&self, caller: &Caller<'_>, params: &Value) -> Reply {
        let method = required_string(params, "method")?;
        if !caller.allows(&service_scope(method)) {
            return Err(PERMISSION_DENIED);
        }
        let (name, op) = method.split_once('.').ok_or(INVALID_PARAMS)?;
        let backend = {
            let services = self.services.read().unwrap();
            let svc = services
                .get(name)
                .filter(|s| s.methods.iter().any(|m| m == op))
                .ok_or(SERVICE_METHOD_NOT_FOUND)?;
            svc.backend.clone()
        };
        let args = params.get("params").cloned().unwrap_or(json!({}));
        if !args.is_object() {
            return Err(INVALID_PARAMS);
        }
        let request = json!({"jsonrpc": "2.0", "id": 1, "method": op, "params": args});
        let response = match &backend {
            ServiceBackend::Stdio { argv } => {
                self.execute_service(caller, params, call_stdio(argv, request))
                    .await?
            }
            ServiceBackend::Http { app, path } => {
                let (url, credential, _guard) = {
                    let entry = self
                        .reg
                        .read()
                        .unwrap()
                        .get(app)
                        .cloned()
                        .ok_or(SERVICE_FAILED)?;
                    let mut instance = entry.lock().await;
                    let base = instance
                        .endpoint_for_service
                        .clone()
                        .ok_or(HTTP_SERVICES_REQUIRE_TCP)?;
                    if !instance.running() {
                        if caller.remote() && !caller.allows(&app_start_scope(app)) {
                            return Err(PERMISSION_DENIED);
                        }
                        drop(instance);
                        crate::runtime::process::ensure_with_deps(&self.reg, app, true)
                            .await
                            .map_err(|_| SERVICE_FAILED)?;
                        instance = entry.lock().await;
                        instance.background();
                    }
                    let session = instance.session.clone();
                    let token = {
                        let mut s = session.lock().unwrap();
                        s.calls += 1;
                        s.token.clone().ok_or(SERVICE_FAILED)?
                    };
                    (
                        format!("{base}{path}"),
                        instance.service_token.clone(),
                        CallGuard { session, token },
                    )
                };
                self.execute_service(caller, params, self.call_http(&url, &credential, request))
                    .await?
            }
        };
        if response["jsonrpc"] != "2.0" || response["id"] != 1 || response.get("error").is_some() {
            return Err(SERVICE_FAILED);
        }
        response.get("result").cloned().ok_or(SERVICE_FAILED)
    }

    async fn call_http(&self, url: &str, credential: &str, request: Value) -> Result<Value> {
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
            if bytes.len() + chunk.len() > RESPONSE_LIMIT {
                return Err("response too large".into());
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(serde_json::from_slice(&bytes)?)
    }
}

async fn call_stdio(argv: &[String], request: Value) -> Result<Value> {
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
        .take((RESPONSE_LIMIT + 1) as u64)
        .read_to_end(&mut buf)
        .await?;
    if buf.len() > RESPONSE_LIMIT || !child.wait().await?.success() {
        return Err("invalid service response".into());
    }
    Ok(serde_json::from_slice(&buf)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{api::Principal, runtime::process::Registry};
    use akbuzat_tunnel::GrantStore;
    use tokio::sync::broadcast;

    #[tokio::test]
    async fn cancel_is_scoped_to_caller() {
        let api = Api {
            grants: GrantStore::new(Default::default()),
            reg: Registry::default(),
            sessions: std::sync::RwLock::new(HashMap::new()),
            admin: "operator".into(),
            pending: Default::default(),
            services: std::sync::RwLock::new(HashMap::new()),
            events: broadcast::channel(8).0,
            client: reqwest::Client::new(),
            shortcuts_changed: Default::default(),
            shortcut_capabilities: Default::default(),
            power: crate::api::power::PowerManager::new(),
            metrics: crate::runtime::metrics::MetricsCollector::new(),
            tray: crate::tray::TrayManager::noop(&[]),
            autostart: crate::runtime::autostart::AutostartManager::new(Default::default(), false),
            allowed_ui_hosts: Default::default(),
            control: None,
            hub_config: Default::default(),
            remote_status: Default::default(),
            ephemeral_proxies: Default::default(),
        };
        let caller = api.identify("operator").unwrap();
        let other = Caller {
            principal: Principal::App("demo".into()),
            token: "app",
            permissions: vec![],
        };
        let params = json!({"operation": "test"});
        let work = api.execute_service(&caller, &params, std::future::pending());
        let cancel = async {
            tokio::task::yield_now().await;
            assert!(api.services_cancel(&other, "test").is_err());
            assert_eq!(api.services_cancel(&caller, "test"), Ok(json!(true)));
        };
        let (reply, _) = tokio::join!(work, cancel);
        assert_eq!(reply.unwrap_err(), OPERATION_CANCELLED);
        assert!(api.pending.lock().unwrap().is_empty());
    }
}
