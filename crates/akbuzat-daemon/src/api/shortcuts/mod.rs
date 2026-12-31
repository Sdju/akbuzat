//! Bindings belong to an application session. Static entries survive session reset.
#[cfg(target_os = "linux")]
mod kde;
#[cfg(target_os = "linux")]
mod portal;

use super::{Api, Caller, Principal};
use crate::state::session::SharedSession;
use akbuzat_core::{
    permissions::SHORTCUTS_MANAGE,
    rpc::{required_string, Reply, INVALID_PARAMS, PERMISSION_DENIED},
    shortcut::{Shortcut, ShortcutCapabilities, ShortcutMode},
    tray::TrayAction,
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashSet, VecDeque},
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
    held: bool,
}

#[derive(Default)]
pub(crate) struct Bindings {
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
                    held: false,
                },
            );
        }
    }

    pub fn reset(&mut self) {
        self.queue.clear();
        self.ready.notify_waiters();
        self.entries.retain(|_, entry| !entry.dynamic);
        for entry in self.entries.values_mut() {
            entry.held = false;
        }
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

    fn push_synthetic_release(&mut self, app: &str, spec: &Shortcut, reason: &'static str) {
        let TrayAction::Event { id, data } = &spec.action else {
            return;
        };
        let until = Instant::now() + Duration::from_secs(30);
        self.push(
            until,
            json!({
                "topic": topic(app),
                "source": "@shortcuts",
                "data": {
                    "app": app,
                    "shortcut": spec.id,
                    "id": id,
                    "data": data,
                    "phase": "released",
                    "reason": reason,
                }
            }),
        );
    }
}

pub fn topic(app: &str) -> String {
    format!("shortcuts.action.{app}")
}

impl Api {
    pub(super) fn set_shortcut_capabilities(&self, caps: ShortcutCapabilities) {
        *self.shortcut_capabilities.write().unwrap() = caps;
    }

    pub(super) fn shortcuts_rpc(&self, caller: &Caller<'_>, method: &str, params: &Value) -> Reply {
        let operator = matches!(caller.principal, Principal::Operator);
        if !operator && !caller.allows(SHORTCUTS_MANAGE) {
            return Err(PERMISSION_DENIED);
        }
        if method == "shortcuts.capabilities" {
            let caps = self.shortcut_capabilities.read().unwrap().clone();
            return Ok(json!(caps));
        }
        let sessions = self.sessions.read().unwrap();
        if method == "shortcuts.list" {
            let mut rows = vec![];
            for (app, session) in sessions.iter() {
                if !operator && caller.app() != Some(app) {
                    continue;
                }
                let guard = session.lock().unwrap();
                for e in guard.shortcuts.entries.values() {
                    rows.push(json!({
                        "app": app,
                        "id": e.spec.id,
                        "keys": e.spec.keys,
                        "mode": e.spec.mode.as_str(),
                        "dynamic": e.dynamic,
                        "status": e.status,
                        "held": e.held,
                    }));
                }
            }
            rows.sort_by(|a, b| {
                (a["app"].as_str(), a["id"].as_str()).cmp(&(b["app"].as_str(), b["id"].as_str()))
            });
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
            let removed_entry = bindings.entries.remove(id);
            bindings
                .queue
                .retain(|(_, event)| event["data"]["shortcut"] != id);
            if let Some(entry) = &removed_entry {
                if entry.held && entry.spec.mode == ShortcutMode::Hold {
                    bindings.push_synthetic_release(app, &entry.spec, "unregistered");
                }
            }
            self.shortcuts_changed.notify_one();
            return Ok(json!(removed_entry.is_some()));
        }
        let mode = match params.get("mode") {
            None | Some(Value::Null) => ShortcutMode::Trigger,
            Some(Value::String(s)) if s == "trigger" => ShortcutMode::Trigger,
            Some(Value::String(s)) if s == "hold" => ShortcutMode::Hold,
            _ => return Err(INVALID_PARAMS),
        };
        let spec = Shortcut {
            id: id.into(),
            keys: required_string(params, "keys")?.into(),
            action: TrayAction::Event {
                id: id.into(),
                data: None,
            },
            mode,
        };
        spec.validate().map_err(|_| INVALID_PARAMS)?;
        if bindings.entries.len() >= 32 && !bindings.entries.contains_key(id) {
            return Err(INVALID_PARAMS);
        }
        let replaced_held = bindings
            .entries
            .get(id)
            .filter(|e| e.spec != spec)
            .map(|e| (e.held, e.spec.clone()));
        if let Some((was_held, old_spec)) = replaced_held {
            bindings
                .queue
                .retain(|(_, event)| event["data"]["shortcut"] != id);
            if was_held && old_spec.mode == ShortcutMode::Hold {
                bindings.push_synthetic_release(app, &old_spec, "reassigned");
            }
        }
        bindings.entries.insert(
            id.into(),
            Entry {
                spec,
                dynamic: true,
                status: "pending",
                held: false,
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

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
async fn approved_apps(
    control: Option<Arc<super::RuntimeControl>>,
) -> akbuzat_core::Result<HashSet<String>> {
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

// Static events may start a stopped app, so check the signed grant even before
// the app has a session token. Built-in actions come directly from operator TOML.
#[cfg(target_os = "linux")]
pub(super) async fn desired_bindings(api: &Api) -> akbuzat_core::Result<BTreeMap<String, Binding>> {
    let bindings = snapshot(api);
    let mut grants = HashSet::new();
    if bindings
        .iter()
        .any(|b| !b.dynamic && matches!(b.spec.action, TrayAction::Event { .. }))
    {
        grants = approved_apps(api.control.clone()).await?;
    }
    let mut desired = BTreeMap::new();
    let mut used = HashSet::new();
    for b in bindings {
        if !b.dynamic
            && matches!(b.spec.action, TrayAction::Event { .. })
            && !grants.contains(&b.app)
        {
            b.release_if_held(api, "lost");
            b.status("denied");
            continue;
        }
        let code = b.spec.validate()?;
        if !used.insert(code) {
            b.release_if_held(api, "lost");
            b.status("conflict");
            continue;
        }
        desired.insert(format!("{}:{}", b.app, b.spec.id), b);
    }
    Ok(desired)
}

#[derive(Clone)]
pub(super) struct Binding {
    pub(super) session: SharedSession,
    pub(super) app: String,
    pub(super) spec: Shortcut,
    pub(super) dynamic: bool,
    pub(super) token: Option<String>,
}

impl Binding {
    pub(super) fn status(&self, status: &'static str) {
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

    pub(super) fn release_if_held(&self, api: &Api, reason: &'static str) {
        if self.spec.mode != ShortcutMode::Hold {
            return;
        }
        let current = api
            .sessions
            .read()
            .unwrap()
            .get(&self.app)
            .is_some_and(|s| Arc::ptr_eq(s, &self.session));
        if !current {
            return;
        }
        let mut s = self.session.lock().unwrap();
        if s.token.is_none() || (self.dynamic && self.token != s.token) || !allowed(&s.permissions)
        {
            return;
        }
        let was_held = s
            .shortcuts
            .entries
            .get_mut(&self.spec.id)
            .filter(|e| e.spec == self.spec && e.held)
            .map(|e| {
                e.held = false;
                true
            })
            .unwrap_or(false);
        if was_held {
            s.shortcuts
                .push_synthetic_release(&self.app, &self.spec, reason);
        }
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(super) async fn fire(self, api: Arc<Api>, until: Instant) {
        let control = api.control.clone();
        self.fire_with_grants(api, until, approved_apps(control))
            .await;
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(super) async fn release(self, api: Arc<Api>, until: Instant, reason: &'static str) {
        if self.spec.mode != ShortcutMode::Hold || Instant::now() >= until {
            return;
        }
        let current = api
            .sessions
            .read()
            .unwrap()
            .get(&self.app)
            .is_some_and(|s| Arc::ptr_eq(s, &self.session));
        if !current {
            return;
        }
        let TrayAction::Event { id, data } = &self.spec.action else {
            return;
        };
        let mut s = self.session.lock().unwrap();
        if s.token.is_none() || (self.dynamic && self.token != s.token) || !allowed(&s.permissions)
        {
            return;
        }
        let was_held = s
            .shortcuts
            .entries
            .get_mut(&self.spec.id)
            .filter(|e| e.spec == self.spec && e.held)
            .map(|e| {
                e.held = false;
                true
            })
            .unwrap_or(false);
        if !was_held {
            return;
        }
        s.shortcuts.push(
            until,
            json!({
                "topic": topic(&self.app),
                "source": "@shortcuts",
                "data": {
                    "app": self.app,
                    "shortcut": self.spec.id,
                    "id": id,
                    "data": data,
                    "phase": "released",
                    "reason": reason,
                }
            }),
        );
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    async fn fire_with_grants(
        mut self,
        api: Arc<Api>,
        until: Instant,
        grants: impl std::future::Future<Output = akbuzat_core::Result<HashSet<String>>>,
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
            let lock = self.session.lock().unwrap().grant_lock.clone();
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
        if s.token.is_none() || self.token != s.token || !allowed(&s.permissions) {
            return;
        }
        let Some(entry) = s
            .shortcuts
            .entries
            .get_mut(&self.spec.id)
            .filter(|e| e.spec == self.spec && e.status == "active")
        else {
            return;
        };
        if self.spec.mode == ShortcutMode::Hold {
            if entry.held {
                // Suppress OS key auto-repeat while already held.
                return;
            }
            entry.held = true;
        }
        s.shortcuts.push(
            until,
            json!({
                "topic": topic(&self.app),
                "source": "@shortcuts",
                "data": {
                    "app": self.app,
                    "shortcut": self.spec.id,
                    "id": id,
                    "data": data,
                    "phase": "pressed",
                }
            }),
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

#[cfg(target_os = "linux")]
enum LinuxBackend {
    Kde,
    Portal,
    None(String),
}

#[cfg(target_os = "linux")]
async fn detect_linux_backend() -> LinuxBackend {
    let forced = std::env::var("AKBUZAT_SHORTCUTS_BACKEND").ok();
    let bus = match zbus::Connection::session().await {
        Ok(bus) => bus,
        Err(err) => return LinuxBackend::None(format!("session D-Bus unavailable: {err}")),
    };
    let prefer = forced.as_deref().unwrap_or("auto");
    if prefer == "kde" || prefer == "auto" {
        if kde::probe(&bus).await {
            return LinuxBackend::Kde;
        }
        if prefer == "kde" {
            return LinuxBackend::None("org.kde.kglobalaccel is not available".into());
        }
    }
    if prefer == "portal" || prefer == "auto" {
        if portal::probe(&bus).await {
            return LinuxBackend::Portal;
        }
        if prefer == "portal" {
            return LinuxBackend::None(
                "org.freedesktop.portal.GlobalShortcuts is not available".into(),
            );
        }
    }
    LinuxBackend::None(
        "no supported Linux shortcut backend (KGlobalAccel or GlobalShortcuts portal)".into(),
    )
}

async fn run(api: Arc<Api>, mut stop: oneshot::Receiver<()>) {
    loop {
        #[cfg(target_os = "linux")]
        let disabled = std::env::var_os("AKBUZAT_NO_SHORTCUTS").is_some();
        #[cfg(not(target_os = "linux"))]
        let disabled = true;

        if disabled {
            #[cfg(target_os = "linux")]
            api.set_shortcut_capabilities(ShortcutCapabilities::unavailable(
                "disabled by AKBUZAT_NO_SHORTCUTS",
            ));
            #[cfg(not(target_os = "linux"))]
            api.set_shortcut_capabilities(ShortcutCapabilities::unavailable(
                "global shortcuts are not supported on this platform",
            ));
            for binding in snapshot(&api) {
                binding.release_if_held(&api, "lost");
                binding.status("unavailable");
            }
            tokio::select! {
                _ = &mut stop => return,
                _ = api.shortcuts_changed.notified() => continue,
            }
        }

        #[cfg(target_os = "linux")]
        {
            match detect_linux_backend().await {
                LinuxBackend::Kde => {
                    api.set_shortcut_capabilities(ShortcutCapabilities::kglobalaccel());
                    if !snapshot(&api).is_empty() {
                        match kde::serve(&api, &mut stop).await {
                            Ok(()) => return,
                            Err(err) => {
                                eprintln!("KGlobalAccel: {err}");
                                for binding in snapshot(&api) {
                                    binding.release_if_held(&api, "lost");
                                    binding.status("unavailable");
                                }
                            }
                        }
                    }
                }
                LinuxBackend::Portal => {
                    api.set_shortcut_capabilities(ShortcutCapabilities::portal());
                    if !snapshot(&api).is_empty() {
                        match portal::serve(&api, &mut stop).await {
                            Ok(()) => return,
                            Err(err) => {
                                eprintln!("GlobalShortcuts portal: {err}");
                                for binding in snapshot(&api) {
                                    binding.release_if_held(&api, "lost");
                                    binding.status("unavailable");
                                }
                            }
                        }
                    }
                }
                LinuxBackend::None(reason) => {
                    api.set_shortcut_capabilities(ShortcutCapabilities::unavailable(reason));
                    for binding in snapshot(&api) {
                        binding.release_if_held(&api, "lost");
                        binding.status("unavailable");
                    }
                }
            }
        }

        let has_entries = !snapshot(&api).is_empty();
        tokio::select! {
            _ = &mut stop => return,
            _ = api.shortcuts_changed.notified() => (),
            _ = tokio::time::sleep(Duration::from_secs(30)), if has_entries => (),
        }
    }
}

#[cfg(test)]
mod tests;
