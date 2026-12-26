//! Operator, application, and remote JSON-RPC API, HTTP/WS transports, and embedded Web UI.

mod apps;
mod clients;
mod dispatch;
mod events;
mod remote;
mod services;
mod transport;
mod tray;
mod ui;

use crate::{
    config::ServiceConfig, runtime::process::Registry, state::session::SharedSession,
    tray::TrayManager,
};
use akbuzat_core::{
    crypto::{ct_eq, token},
    Result,
};
use akbuzat_tunnel::GrantStore;
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::Arc,
};
use tokio::sync::broadcast;

#[derive(Clone, Copy)]
pub(crate) enum Principal<'a> {
    Operator,
    App(&'a str),
    Remote,
}

pub(crate) struct Caller<'a> {
    pub(crate) principal: Principal<'a>,
    pub(crate) token: &'a str,
    pub(crate) permissions: Vec<String>,
}

impl<'a> Caller<'a> {
    pub(crate) fn app(&self) -> Option<&'a str> {
        if let Principal::App(id) = self.principal {
            Some(id)
        } else {
            None
        }
    }

    pub(crate) fn admin(&self) -> bool {
        matches!(self.principal, Principal::Operator)
    }

    pub(crate) fn remote(&self) -> bool {
        matches!(self.principal, Principal::Remote)
    }

    pub(crate) fn allows(&self, key: &str) -> bool {
        self.admin() || self.permissions.iter().any(|p| p == key)
    }
}

pub(crate) struct Api {
    pub(crate) grants: GrantStore,
    pub(crate) reg: Registry,
    pub(crate) sessions: HashMap<String, SharedSession>,
    pub(crate) admin: String,
    pub(crate) services: HashMap<String, ServiceConfig>,
    pub(crate) pending: services::PendingOperations,
    pub(crate) events: broadcast::Sender<Value>,
    pub(crate) client: reqwest::Client,
    pub(crate) tray: Arc<TrayManager>,
    pub(crate) allowed_ui_hosts: HashSet<String>,
}

impl Api {
    pub(crate) fn identify<'a>(&'a self, candidate: &'a str) -> Option<Caller<'a>> {
        if ct_eq(candidate.as_bytes(), self.admin.as_bytes()) {
            return Some(Caller {
                principal: Principal::Operator,
                token: candidate,
                permissions: vec![],
            });
        }
        self.sessions.iter().find_map(|(id, session)| {
            let session = session.lock().unwrap();
            session
                .token
                .as_deref()
                .is_some_and(|tok| ct_eq(tok.as_bytes(), candidate.as_bytes()))
                .then(|| Caller {
                    principal: Principal::App(id),
                    token: candidate,
                    permissions: session.permissions.clone(),
                })
        })
    }
}

pub fn router(
    reg: Registry,
    sessions: HashMap<String, SharedSession>,
    services: HashMap<String, ServiceConfig>,
    tray: Arc<TrayManager>,
    allowed_ui_hosts: HashSet<String>,
    dir: &Path,
    url: &str,
) -> Result<(axum::Router, broadcast::Sender<Value>)> {
    for (name, svc) in &services {
        svc.validate(name, |app| reg.contains_key(app))?;
    }
    let admin = token()?;
    std::fs::write(
        dir.join("client.json"),
        serde_json::to_vec(&json!({"url": url, "token": admin}))?,
    )?;
    let events = broadcast::channel(128).0;
    let api = Arc::new(Api {
        grants: GrantStore::new(dir.join("clients")),
        reg,
        sessions,
        admin,
        services,
        pending: Default::default(),
        events: events.clone(),
        client: reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()?,
        tray,
        allowed_ui_hosts,
    });
    tokio::spawn(remote::watch(api.grants.clone(), api.clone()));
    Ok((
        transport::router(api.clone()).merge(ui::router(api)),
        events,
    ))
}
