//! Bindings belong to an application session. Static entries survive session reset.
#[cfg(target_os = "linux")]
mod kde;

use super::{Api, Caller, Principal};
use crate::state::session::SharedSession;
use akbuzat_core::{
    permissions::SHORTCUTS_MANAGE,
    rpc::{required_string, Reply, INVALID_PARAMS, PERMISSION_DENIED},
    shortcut::Shortcut,
    tray::TrayAction,
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::Arc,
    time::Duration,
};
use tokio::{
    sync::{oneshot, Notify},
    time::Instant,
};

struct Entry {
    spec: Shortcut,
    dynamic: bool,
    status: &'static str,
}

#[derive(Default)]
pub(crate) struct Bindings {
    pub(super) grant_lock: Arc<tokio::sync::RwLock<()>>,
    entries: BTreeMap<String, Entry>,
    changed: Option<Arc<Notify>>,
    ready: Arc<Notify>,
    queue: VecDeque<(Instant, Value)>,
}

impl Bindings {
    pub fn configure(&mut self, specs: &[Shortcut]) {
        for spec in specs {
            self.entries.insert(
                spec.id.clone(),
                Entry {
                    spec: spec.clone(),
                    dynamic: false,
                    status: "pending",
                },
            );
        }
    }

    pub fn reset(&mut self) {
        self.queue.clear();
        self.ready.notify_waiters();
        self.entries.retain(|_, entry| !entry.dynamic);
        if let Some(changed) = self.changed.take() {
            changed.notify_one();
        }
    }

    fn push(&mut self, until: Instant, value: Value) {
        self.queue.retain(|(ttl, _)| *ttl > Instant::now());
        if self.queue.len() >= 32 || until <= Instant::now() {
            eprintln!("shortcut event expired or queue full");
            return;
        }
        self.queue.push_back((until, value));
        self.ready.notify_one();
    }
}

pub fn topic(app: &str) -> String {
    format!("shortcuts.action.{app}")
}

impl Api {
    pub(super) fn shortcuts_rpc(&self, caller: &Caller<'_>, method: &str, params: &Value) -> Reply {
        let sessions = self.sessions.read().unwrap();
        let operator = matches!(caller.principal, Principal::Operator);
        if !operator && !caller.allows(SHORTCUTS_MANAGE) {
            return Err(PERMISSION_DENIED);
        }
        if method == "shortcuts.list" {
            let mut rows = vec![];
            for (app, session) in sessions.iter() {
                if !operator && caller.app() != Some(app) {
                    continue;
                }
                let guard = session.lock().unwrap();
                for e in guard.shortcuts.entries.values() {
                    rows.push(json!({"app":app,"id":e.spec.id,"keys":e.spec.keys,"dynamic":e.dynamic,"status":e.status}));
                }
            }
            rows.sort_by(|a, b| a["app"].as_str().cmp(&b["app"].as_str()));
            return Ok(json!(rows));
        }
        let app = caller.app().ok_or(PERMISSION_DENIED)?;
        let mut guard = sessions.get(app).ok_or(PERMISSION_DENIED)?.lock().unwrap();
        if guard.token.as_deref() != Some(caller.token) {
            return Err(PERMISSION_DENIED);
        }
        let id = required_string(params, "id")?;
        let bindings = &mut guard.shortcuts;
        if bindings.entries.get(id).is_some_and(|e| !e.dynamic) {
            return Err(PERMISSION_DENIED);
        }
        if method == "shortcuts.unregister" {
            let removed = bindings.entries.remove(id).is_some();
            bindings
                .queue
                .retain(|(_, event)| event["data"]["shortcut"] != id);
            self.shortcuts_changed.notify_one();
            return Ok(json!(removed));
        }
        let spec = Shortcut {
            id: id.into(),
            keys: required_string(params, "keys")?.into(),
            action: TrayAction::Event {
                id: id.into(),
                data: None,
            },
        };
        spec.validate().map_err(|_| INVALID_PARAMS)?;
        if bindings.entries.len() >= 32 && !bindings.entries.contains_key(id) {
            return Err(INVALID_PARAMS);
        }
        if bindings.entries.get(id).is_some_and(|e| e.spec != spec) {
            bindings
                .queue
                .retain(|(_, event)| event["data"]["shortcut"] != id);
        }
        bindings.entries.insert(
            id.into(),
            Entry {
                spec,
                dynamic: true,
                status: "pending",
            },
        );
        bindings.changed = Some(self.shortcuts_changed.clone());
        self.shortcuts_changed.notify_one();
        Ok(json!(true))
    }

    // Only one socket can claim an input, including when reconnects overlap.
    pub(super) async fn next_shortcut(&self, token: &str, app: &str) -> Option<Value> {
        let session = self.sessions.read().unwrap().get(app)?.clone();
        loop {
            let ready = {
                let mut guard = session.lock().unwrap();
                if guard.token.as_deref() != Some(token) || !allowed(&guard.permissions) {
                    return None;
                }
                while let Some((expiry, event)) = guard.shortcuts.queue.pop_front() {
                    if expiry > Instant::now() {
                        return Some(event);
                    }
                    eprintln!("shortcut event expired for {app}");
                }
                guard.shortcuts.ready.clone()
            };
            ready.notified().await;
        }
    }
}

async fn approved_apps(
    control: Option<Arc<super::RuntimeControl>>,
) -> akbuzat_core::Result<std::collections::HashSet<String>> {
    let Some(control) = control else {
        return Ok(Default::default());
    };
    Ok(tokio::task::spawn_blocking(move || {
        let approvals = crate::approvals::read(&control.runtime_dir);
        control
            .config
            .read()
            .unwrap()
            .apps
            .iter()
            .filter(|app| allowed(&crate::approvals::effective(&approvals, app)))
            .map(|app| app.id.clone())
            .collect()
    })
    .await?)
}

fn allowed(permissions: &[String]) -> bool {
    permissions
        .iter()
        .any(|p| p == SHORTCUTS_MANAGE || p == "admin")
}

#[derive(Clone)]
struct Binding {
    session: SharedSession,
    app: String,
    spec: Shortcut,
    dynamic: bool,
    token: Option<String>,
}

impl Binding {
    fn status(&self, status: &'static str) {
        let mut s = self.session.lock().unwrap();
        if self.dynamic && self.token != s.token {
            return;
        }
        if let Some(entry) = s.shortcuts.entries.get_mut(&self.spec.id) {
            if entry.spec == self.spec {
                entry.status = status;
            }
        }
    }

    async fn fire(self, api: Arc<Api>, until: Instant) {
        let control = api.control.clone();
        self.fire_with_grants(api, until, approved_apps(control))
            .await;
    }

    async fn fire_with_grants(
        mut self,
        api: Arc<Api>,
        until: Instant,
        grants: impl std::future::Future<
            Output = akbuzat_core::Result<std::collections::HashSet<String>>,
        >,
    ) {
        let current = || {
            api.sessions
                .read()
                .unwrap()
                .get(&self.app)
                .is_some_and(|s| Arc::ptr_eq(s, &self.session))
        };
        if !current() || Instant::now() >= until {
            return;
        }
        let TrayAction::Event { id, data } = &self.spec.action else {
            crate::tray::dispatch_action(
                &api.reg,
                &api.events,
                self.app,
                "shortcut",
                self.spec.action,
            )
            .await;
            return;
        };
        if !self.dynamic {
            // Serialize the grant check and launch with permission changes for this app.
            let lock = self.session.lock().unwrap().shortcuts.grant_lock.clone();
            let _grant = lock.read().await;
            let previous = self.session.lock().unwrap().token.clone();
            if !grants.await.is_ok_and(|apps| apps.contains(&self.app))
                || !current()
                || Instant::now() >= until
            {
                return;
            }
            if !matches!(
                crate::runtime::process::ensure_dependencies(&api.reg, &self.app).await,
                Ok(true)
            ) {
                eprintln!("shortcut dependency launch failed for {}", self.app);
                return;
            }
            let instance = api.reg.read().unwrap().get(&self.app).cloned();
            let Some(instance) = instance else { return };
            let mut app = instance.lock().await;
            if !Arc::ptr_eq(&app.session, &self.session)
                || !current()
                || Instant::now() >= until
                || (previous.is_some() && previous != self.session.lock().unwrap().token)
            {
                return;
            }
            // ensure may reap a dead child and start its replacement under this lock.
            if !matches!(app.ensure(true).await, Ok(true)) {
                eprintln!("shortcut launch failed for {}", self.app);
                return;
            }
            self.token = self.session.lock().unwrap().token.clone();
            if self.token.is_none() {
                return;
            }
        }
        if !current() {
            return;
        }
        let mut s = self.session.lock().unwrap();
        if s.token.is_none()
            || self.token != s.token
            || !allowed(&s.permissions)
            || !s
                .shortcuts
                .entries
                .get(&self.spec.id)
                .is_some_and(|e| e.spec == self.spec && e.status == "active")
        {
            return;
        }
        s.shortcuts.push(
            until,
            json!({"topic":topic(&self.app),"source":"@shortcuts",
            "data":{"app":self.app,"shortcut":self.spec.id,"id":id,"data":data}}),
        );
    }
}

pub(crate) struct Worker(oneshot::Sender<()>, tokio::task::JoinHandle<()>);
impl Worker {
    pub(crate) async fn shutdown(self) {
        let _ = self.0.send(());
        let mut task = self.1;
        if tokio::time::timeout(Duration::from_secs(3), &mut task)
            .await
            .is_err()
        {
            task.abort();
            eprintln!("shortcut shutdown timed out");
        }
    }
}

pub(super) fn start(api: Arc<Api>) -> Worker {
    let (stop, rx) = oneshot::channel();
    Worker(stop, tokio::spawn(run(api, rx)))
}

fn snapshot(api: &Api) -> Vec<Binding> {
    let sessions = api.sessions.read().unwrap();
    let mut bindings = vec![];
    for (app, session) in sessions.iter() {
        let s = session.lock().unwrap();
        for e in s.shortcuts.entries.values() {
            bindings.push(Binding {
                app: app.clone(),
                session: session.clone(),
                spec: e.spec.clone(),
                dynamic: e.dynamic,
                token: if e.dynamic { s.token.clone() } else { None },
            });
        }
    }
    bindings.sort_by(|a, b| (a.dynamic, &a.app).cmp(&(b.dynamic, &b.app)));
    bindings
}

async fn run(api: Arc<Api>, mut stop: oneshot::Receiver<()>) {
    loop {
        let has_entries = !snapshot(&api).is_empty();
        if has_entries {
            #[cfg(target_os = "linux")]
            if std::env::var_os("AKBUZAT_NO_SHORTCUTS").is_none() {
                match kde::serve(&api, &mut stop).await {
                    Ok(()) => return,
                    Err(err) => eprintln!("KGlobalAccel: {err}"),
                }
            }
            for binding in snapshot(&api) {
                binding.status("unavailable");
            }
        }
        tokio::select! {
            _ = &mut stop => return,
            _ = api.shortcuts_changed.notified() => (),
            _ = tokio::time::sleep(Duration::from_secs(30)), if has_entries => (),
        }
    }
}

#[cfg(test)]
mod tests;
