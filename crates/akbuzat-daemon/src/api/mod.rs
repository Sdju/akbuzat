//! Operator, application, and remote JSON-RPC API, HTTP/WS transports, and embedded Web UI.

mod apps;
mod autostart;
mod clients;
mod desktop;
mod dialogs;
pub(crate) mod dispatch;
mod events;
pub(crate) mod launch;
pub(crate) mod notifications;
mod permissions;
pub(crate) mod power;
mod remote;
mod remote_proxy;
mod secrets;
mod services;
mod shell;
pub(crate) mod shortcuts;
mod storage;
mod system;
mod transport;
mod tray;
mod ui;
pub(crate) mod windows;

use crate::{
    config::{Config, HubClientConfig, ResolvedDomains, ServiceConfig},
    runtime::{autostart::AutostartManager, caddy::Caddyfile, process::Registry},
    state::session::SharedSession,
    tray::TrayManager,
};
use akbuzat_core::{crypto::ct_eq, Result};
use akbuzat_tunnel::GrantStore;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, RwLock,
    },
};
use tokio::sync::broadcast;

#[derive(Clone)]
pub(crate) enum Principal {
    Operator,
    App(String),
    Remote,
}

pub(crate) struct Caller<'a> {
    pub(crate) principal: Principal,
    pub(crate) token: &'a str,
    pub(crate) permissions: Vec<String>,
}

impl Caller<'_> {
    pub(crate) fn app(&self) -> Option<&str> {
        if let Principal::App(id) = &self.principal {
            Some(id.as_str())
        } else {
            None
        }
    }

    pub(crate) fn admin(&self) -> bool {
        matches!(self.principal, Principal::Operator)
            || (self.app().is_some() && self.permissions.iter().any(|p| p == "admin"))
    }

    pub(crate) fn remote(&self) -> bool {
        matches!(self.principal, Principal::Remote)
    }

    // Only local apps can use wildcards across IDs. Hub grants remain exact.
    pub(crate) fn allows_target(&self, method: &str, id: &str) -> bool {
        self.admin()
            || self.permissions.iter().any(|scope| {
                let target = scope.strip_prefix(method).and_then(|s| s.strip_prefix('.'));
                target == Some(id) || (self.app().is_some() && target == Some("*"))
            })
    }

    pub(crate) fn allows(&self, key: &str) -> bool {
        self.admin() || self.permissions.iter().any(|p| p == key)
    }
}

/// Live runtime metadata required to add/remove apps, reload `akbuzat.toml`, and hot-reload Caddy.
pub struct RuntimeControl {
    pub config_path: PathBuf,
    pub runtime_dir: PathBuf,
    pub runtime_tag: String,
    pub api_url: String,
    pub api_addr: SocketAddr,
    pub caddy_admin_addr: Option<SocketAddr>,
    pub auth_address: String,
    pub auth_secret: String,
    pub container_api_bridge_port: Option<u16>,
    pub config: RwLock<Config>,
    pub domains: Arc<RwLock<ResolvedDomains>>,
    pub next_endpoint_index: AtomicUsize,
}

impl RuntimeControl {
    pub fn next_index(&self) -> usize {
        self.next_endpoint_index.fetch_add(1, Ordering::Relaxed)
    }

    /// Rebuilds the Caddyfile from the current registry + resolved domains and triggers a live reload.
    pub async fn reload_caddy(&self, reg: &Registry) -> Result<()> {
        let Some(admin_addr) = self.caddy_admin_addr else {
            return Ok(());
        };
        let domains = self.domains.read().unwrap().clone();
        let mut caddy = Caddyfile::with_domains(
            self.api_addr,
            self.auth_address.clone(),
            &self.auth_secret,
            domains.base.clone(),
            domains.port,
            domains.api_hosts.clone(),
            domains.ui_hosts.clone(),
        )
        .with_admin_addr(admin_addr);

        let base_dir = self
            .config_path
            .canonicalize()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));

        let entries: Vec<_> = {
            let map = reg.read().unwrap();
            map.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
        };
        for (_id, inst) in entries {
            let guard = inst.lock().await;
            let upstream = guard.upstream()?;
            caddy.register_app(
                &guard.app,
                upstream.as_deref(),
                guard.domains.as_ref(),
                &base_dir,
            );
        }
        caddy.reload(&self.runtime_dir).await
    }
}

pub(crate) struct Api {
    pub(crate) grants: GrantStore,
    pub(crate) reg: Registry,
    pub(crate) sessions: RwLock<HashMap<String, SharedSession>>,
    pub(crate) admin: String,
    pub(crate) services: RwLock<HashMap<String, ServiceConfig>>,
    pub(crate) pending: services::PendingOperations,
    pub(crate) events: broadcast::Sender<Value>,
    pub(crate) client: reqwest::Client,
    shortcuts_changed: Arc<tokio::sync::Notify>,
    pub(crate) shortcut_capabilities: RwLock<akbuzat_core::shortcut::ShortcutCapabilities>,
    pub(crate) power: Arc<power::PowerManager>,
    pub(crate) metrics: Arc<crate::runtime::metrics::MetricsCollector>,
    pub(crate) tray: Arc<TrayManager>,
    pub(crate) autostart: Arc<AutostartManager>,
    pub(crate) allowed_ui_hosts: RwLock<HashSet<String>>,
    pub(crate) control: Option<Arc<RuntimeControl>>,
    pub(crate) hub_config: RwLock<HubClientConfig>,
    pub(crate) remote_status: RwLock<HashMap<String, remote::RemoteClientStatus>>,
    pub(crate) ephemeral_proxies: RwLock<HashMap<String, Vec<remote::EphemeralProxyHandle>>>,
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
        let sessions = self.sessions.read().unwrap();
        let found = sessions.iter().find_map(|(id, session)| {
            let session = session.lock().unwrap();
            session
                .token
                .as_deref()
                .is_some_and(|tok| ct_eq(tok.as_bytes(), candidate.as_bytes()))
                .then(|| (id.clone(), session.permissions.clone()))
        });
        drop(sessions);
        // Note: `Caller::app()` borrows from `self` — for dynamic sessions, we leak nothing
        // by storing Principal::App(String). Let's keep Principal::App(String) owned!
        found.map(|(id, permissions)| Caller {
            principal: Principal::App(id),
            token: candidate,
            permissions,
        })
    }
}

pub struct RouterBundle {
    pub(crate) shortcuts: shortcuts::Worker,
    pub(crate) power: power::Worker,
    pub local_router: axum::Router,
    pub container_rpc_router: axum::Router,
    pub events: broadcast::Sender<Value>,
}

#[allow(clippy::too_many_arguments)]
pub fn router(
    reg: Registry,
    sessions: HashMap<String, SharedSession>,
    services: HashMap<String, ServiceConfig>,
    tray: Arc<TrayManager>,
    autostart: Arc<AutostartManager>,
    allowed_ui_hosts: HashSet<String>,
    control: Option<Arc<RuntimeControl>>,
    dir: &Path,
    admin: String,
) -> Result<RouterBundle> {
    {
        let map = reg.read().unwrap();
        for (name, svc) in &services {
            svc.validate(name, |app| map.contains_key(app))?;
        }
    }
    let events = broadcast::channel(256).0;
    let hub_config = control
        .as_ref()
        .map(|c| c.config.read().unwrap().hub.clone())
        .unwrap_or_default();
    let power = power::PowerManager::new();
    let api = Arc::new(Api {
        grants: GrantStore::new(dir.join("clients")),
        reg,
        sessions: RwLock::new(sessions),
        admin,
        services: RwLock::new(services),
        pending: Default::default(),
        events: events.clone(),
        client: reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()?,
        shortcuts_changed: Default::default(),
        shortcut_capabilities: Default::default(),
        power: power.clone(),
        metrics: crate::runtime::metrics::MetricsCollector::new(),
        tray,
        autostart,
        allowed_ui_hosts: RwLock::new(allowed_ui_hosts),
        control,
        hub_config: RwLock::new(hub_config),
        remote_status: RwLock::new(HashMap::new()),
        ephemeral_proxies: RwLock::new(HashMap::new()),
    });
    tokio::spawn(remote::watch(api.grants.clone(), api.clone()));
    Ok(RouterBundle {
        shortcuts: shortcuts::start(api.clone()),
        power: power.start(),
        local_router: transport::router(api.clone()).merge(ui::router(api.clone())),
        container_rpc_router: transport::bearer_only_router(api),
        events,
    })
}
