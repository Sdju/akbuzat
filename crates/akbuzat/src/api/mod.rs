mod qr;
mod remote;
pub mod service;
pub mod session;
mod transport;
mod ui;
use crate::{Registry, Result};
use serde_json::{json, Value};
use std::{collections::HashMap, path::Path, sync::Arc};
use tokio::sync::broadcast;

type Error = (i32, &'static str);
type Reply = std::result::Result<Value, Error>;
const INVALID: Error = (-32602, "invalid params");
const INTERNAL: Error = (-32603, "internal error");
const DENIED: Error = (-32001, "permission denied");
const MISSING: Error = (-32004, "unknown application");
const METHODS: &[(&str, &str)] = &[
    ("api.methods", ""),
    ("api.describe", "method"),
    ("api.schema", ""),
    ("self.get", ""),
    ("clients.list", ""),
    ("clients.pair", "id hub publicKey permissions?"),
    ("clients.revoke", "id"),
    ("clients.qr", "id"),
    ("apps.list", ""),
    ("apps.get", "id"),
    ("apps.start", "id"),
    ("apps.stop", "id"),
    ("lifecycle.list", "app?"),
    ("lifecycle.hold", "reason ttl? app?"),
    ("lifecycle.release", "id app?"),
    ("lifecycle.renew", "id app?"),
    ("services.list", ""),
    ("services.call", "method params? operation?"),
    ("services.cancel", "id"),
    ("events.emit", "topic data?"),
    ("events.subscribe", "topic"),
    ("events.unsubscribe", "topic"),
];

struct Api {
    clients: std::path::PathBuf,
    reg: Registry,
    sessions: HashMap<String, session::Shared>,
    admin: String,
    services: HashMap<String, service::Service>,
    pending: service::Pending,
    events: broadcast::Sender<Value>,
    client: reqwest::Client,
}
pub fn router(
    reg: Registry,
    sessions: HashMap<String, session::Shared>,
    services: HashMap<String, service::Service>,
    dir: &Path,
    url: &str,
) -> Result<axum::Router> {
    for (name, svc) in &services {
        svc.validate(name, &reg)?;
    }
    let admin = session::token()?;
    std::fs::write(
        dir.join("client.json"),
        serde_json::to_vec(&json!({"url":url,"token":admin}))?,
    )?;
    let api = Arc::new(Api {
        clients: dir.join("clients"),
        reg,
        sessions,
        admin,
        services,
        pending: Default::default(),
        events: broadcast::channel(128).0,
        client: reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()?,
    });
    tokio::spawn(remote::watch(api.clients.clone(), api.clone()));
    Ok(transport::router(api.clone()).merge(ui::router(api)))
}
fn string<'a>(p: &'a Value, key: &str) -> std::result::Result<&'a str, Error> {
    p[key]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 256)
        .ok_or(INVALID)
}

#[derive(Clone, Copy)]
enum Principal<'a> {
    Operator,
    App(&'a str),
    Remote,
}
struct Caller<'a> {
    principal: Principal<'a>,
    token: &'a str,
    permissions: Vec<String>,
}
impl<'a> Caller<'a> {
    fn app(&self) -> Option<&'a str> {
        if let Principal::App(id) = self.principal {
            Some(id)
        } else {
            None
        }
    }
    fn admin(&self) -> bool {
        matches!(self.principal, Principal::Operator)
    }
    fn remote(&self) -> bool {
        matches!(self.principal, Principal::Remote)
    }
    fn allows(&self, key: &str) -> bool {
        self.admin() || self.permissions.iter().any(|p| p == key)
    }
}
impl Api {
    fn identify<'a>(&'a self, token: &'a str) -> Option<Caller<'a>> {
        if token == self.admin {
            return Some(Caller {
                principal: Principal::Operator,
                token,
                permissions: vec![],
            });
        }
        self.sessions.iter().find_map(|(id, session)| {
            let session = session.lock().unwrap();
            (session.token.as_deref() == Some(token)).then(|| Caller {
                principal: Principal::App(id),
                token,
                permissions: session.permissions.clone(),
            })
        })
    }
    async fn dispatch(&self, caller: &Caller<'_>, method: &str, p: &Value) -> Reply {
        if caller.remote()
            && !matches!(
                method,
                "apps.list"
                    | "apps.get"
                    | "apps.start"
                    | "apps.stop"
                    | "services.list"
                    | "services.call"
            )
        {
            return Err(DENIED);
        }
        let (_, args) = METHODS
            .iter()
            .find(|(m, _)| *m == method)
            .ok_or((-32601, "method not found"))?;
        let map = p.as_object().ok_or(INVALID)?;
        if map.keys().any(|key| {
            !args
                .split_whitespace()
                .any(|a| a.trim_end_matches('?') == key)
        }) {
            return Err(INVALID);
        }
        match method {
            "api.methods" => Ok(json!(METHODS.iter().map(|m| m.0).collect::<Vec<_>>())),
            "api.schema" => Ok(
                json!({"version":1,"methods":METHODS.iter().map(|(m,a)|json!({"method":m,"params":a})).collect::<Vec<_>>()}),
            ),
            "api.describe" => {
                let name = string(p, "method")?;
                let (_, a) = METHODS
                    .iter()
                    .find(|m| m.0 == name)
                    .ok_or((-32601, "method not found"))?;
                Ok(json!({"method":name,"params":a}))
            }
            "self.get" => Ok(
                json!({"app":caller.app(),"admin":caller.admin(),"permissions":caller.permissions}),
            ),
            "clients.list" => {
                if !caller.admin() {
                    return Err(DENIED);
                }
                let dir = self.clients.clone();
                let list = tokio::task::spawn_blocking(move || crate::tunnel::list_grants(&dir))
                    .await
                    .map_err(|_| INTERNAL)?
                    .map_err(|_| INTERNAL)?;
                Ok(json!(list
                    .into_iter()
                    .map(|(id, grant)| grant.summary(id))
                    .collect::<Vec<_>>()))
            }
            "clients.pair" => {
                if !caller.admin() {
                    return Err(DENIED);
                }
                let id = string(p, "id")?.to_owned();
                let hub = string(p, "hub")?.to_owned();
                let key = string(p, "publicKey")?.to_owned();
                let permissions = match p.get("permissions") {
                    None => vec![],
                    Some(v) => v
                        .as_array()
                        .ok_or(INVALID)?
                        .iter()
                        .map(|item| {
                            item.as_str()
                                .filter(|s| !s.is_empty() && s.len() <= 256)
                                .map(str::to_owned)
                                .ok_or(INVALID)
                        })
                        .collect::<std::result::Result<Vec<_>, _>>()?,
                };
                let dir = self.clients.clone();
                tokio::task::spawn_blocking(move || {
                    let grant = crate::tunnel::pair_grant(&dir, &id, &hub, &key, permissions)
                        .map_err(|_| INVALID)?;
                    let qr_data_url = qr::qr_data_url(&grant).ok();
                    Ok(json!({
                        "invitation": grant.invitation(),
                        "qrDataUrl": qr_data_url,
                    }))
                })
                .await
                .map_err(|_| INTERNAL)?
            }
            "clients.revoke" => {
                if !caller.admin() {
                    return Err(DENIED);
                }
                let id = string(p, "id")?.to_owned();
                let dir = self.clients.clone();
                tokio::task::spawn_blocking(move || {
                    crate::tunnel::revoke_grant(&dir, &id).map_err(|_| (-32004, "unknown client"))
                })
                .await
                .map_err(|_| INTERNAL)??;
                Ok(json!(true))
            }
            "clients.qr" => self.client_qr(caller, string(p, "id")?).await,
            "apps.list" => {
                if !caller.remote() && !caller.allows("apps.list") {
                    return Err(DENIED);
                }
                let mut ids = self
                    .reg
                    .keys()
                    .filter(|id| !caller.remote() || caller.allows(&format!("apps.get.{id}")))
                    .collect::<Vec<_>>();
                ids.sort();
                Ok(json!(ids))
            }
            "apps.get" | "apps.start" | "apps.stop" => {
                let id = string(p, "id")?;
                if caller.remote() {
                    if !caller.allows(&format!("{method}.{id}")) {
                        return Err(DENIED);
                    }
                } else if !(caller.admin() || method == "apps.get" && caller.app() == Some(id)) {
                    return Err(DENIED);
                }
                let mut app = self.reg.get(id).ok_or(MISSING)?.lock().await;
                if method == "apps.start" && !app.running() {
                    app.ensure(true)
                        .await
                        .map_err(|_| (-32002, "start failed"))?;
                }
                if method == "apps.stop" {
                    app.stop().await;
                }
                if caller.remote() {
                    return Ok(json!({"id":id,"running":app.running()}));
                }
                Ok(
                    json!({"id":id,"running":app.running(),"leases":app.session.lock().unwrap().list()}),
                )
            }
            m if m.starts_with("lifecycle.") => {
                let id = if p.get("app").is_some() {
                    string(p, "app")?
                } else {
                    caller.app().ok_or(INVALID)?
                };
                if !caller.admin() && (caller.app() != Some(id) || !caller.allows("lifecycle.hold"))
                {
                    return Err(DENIED);
                }
                let mut session = self.sessions.get(id).ok_or(MISSING)?.lock().unwrap();
                if !caller.admin() && session.token.as_deref() != Some(caller.token) {
                    return Err(DENIED);
                }
                session.update(m, p, caller.token, caller.admin())
            }
            "services.list" => Ok(json!(self
                .services
                .iter()
                .flat_map(|(name, s)| s.methods.iter().map(move |m| format!("{name}.{m}")))
                .filter(|m| caller.allows(&format!("services.{m}")))
                .collect::<Vec<_>>())),
            "services.cancel" => self.cancel(caller, string(p, "id")?),
            "services.call" => self.call(caller, p).await,
            "events.emit" => {
                let topic = string(p, "topic")?;
                if !caller.allows(&format!("events.emit.{topic}")) {
                    return Err(DENIED);
                }
                let _ = self
                    .events
                    .send(json!({"topic":topic,"source":caller.app(),"data":p["data"]}));
                Ok(json!(true))
            }
            _ => Err((-32006, "requires a streaming connection")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn application_is_scoped_to_one_generation() {
        let session = session::Shared::default();
        {
            let mut s = session.lock().unwrap();
            s.token = Some("app-secret".into());
            s.permissions = vec!["lifecycle.hold".into()];
        }
        let api = Api {
            clients: Default::default(),
            reg: Registry::default(),
            sessions: HashMap::from([("demo".into(), session.clone())]),
            admin: "operator".into(),
            services: HashMap::new(),
            pending: Default::default(),
            events: broadcast::channel(8).0,
            client: reqwest::Client::new(),
        };
        let caller = api.identify("app-secret").unwrap();
        for (method, params) in [
            ("apps.stop", json!({"id":"demo"})),
            ("lifecycle.hold", json!({"app":"other","reason":"foo"})),
            ("services.call", json!({"method":"other.run"})),
            ("events.emit", json!({"topic":"admin"})),
        ] {
            assert_eq!(api.dispatch(&caller, method, &params).await, Err(DENIED));
        }
        let grant = api
            .dispatch(
                &caller,
                "lifecycle.hold",
                &json!({"reason":"build","ttl":1}),
            )
            .await
            .unwrap();
        assert!(session.lock().unwrap().held());
        session.lock().unwrap().reset();
        assert!(!session.lock().unwrap().held());
        assert!(api.identify("app-secret").is_none());
        assert_eq!(
            api.dispatch(&caller, "lifecycle.renew", &json!({"id":grant["id"]}))
                .await,
            Err(DENIED)
        );
    }
}
