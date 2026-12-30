//! System tray state management, action dispatch, and cross-platform native backend host.

pub mod icon;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
pub mod open;
#[cfg(windows)]
mod windows;

use crate::{runtime::process::Registry, tray::icon::ResolvedIcon};
use akbuzat_core::{
    permissions::{tray_action_topic, TRAY_SOURCE},
    rpc::{RpcError, INVALID_PARAMS, UNKNOWN_APP},
    tray::{TrayAction, TraySpec},
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tokio::sync::{broadcast, mpsc};

/// Interaction event emitted by a native tray backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayEvent {
    Activate { app: String },
    Menu { app: String, id: String },
}

/// Effective tray presentation sent to the native backend for a single application.
#[derive(Debug, Clone)]
pub struct ResolvedTray {
    pub app_id: String,
    pub title: String,
    pub tooltip: String,
    pub icon: ResolvedIcon,
    pub spec: TraySpec,
}

/// Platform-specific system tray backend interface.
pub trait TrayBackend: Send + Sync {
    fn name(&self) -> &'static str;
    fn available(&self) -> bool;
    fn sync(&self, app: &str, tray: Option<ResolvedTray>);
    fn shutdown(&self);
}

/// Headless / disabled tray backend used in tests or when tray is disabled.
pub struct NoopBackend;

impl TrayBackend for NoopBackend {
    fn name(&self) -> &'static str {
        "noop"
    }

    fn available(&self) -> bool {
        false
    }

    fn sync(&self, _app: &str, _tray: Option<ResolvedTray>) {}

    fn shutdown(&self) {}
}

struct DynamicTray {
    spec: TraySpec,
    /// `Some(token)` when set by a running app session (cleared on app stop).
    /// `None` when set by the operator (persists across app restarts until cleared).
    owner_token: Option<String>,
}

struct AppTrayEntry {
    cwd: PathBuf,
    static_spec: Option<TraySpec>,
    dynamic: Option<DynamicTray>,
}

impl AppTrayEntry {
    fn effective(&self) -> Option<(&TraySpec, bool)> {
        if let Some(dyn_tray) = &self.dynamic {
            Some((&dyn_tray.spec, true))
        } else {
            self.static_spec.as_ref().map(|spec| (spec, false))
        }
    }

    fn resolved(&self, app_id: &str) -> Option<ResolvedTray> {
        let (spec, _) = self.effective()?;
        let title = spec.title.clone().unwrap_or_else(|| app_id.to_owned());
        let tooltip = spec.tooltip.clone().unwrap_or_else(|| title.clone());
        let icon = icon::resolve_icon(spec.icon.as_ref(), &self.cwd);
        Some(ResolvedTray {
            app_id: app_id.to_owned(),
            title,
            tooltip,
            icon,
            spec: spec.clone(),
        })
    }
}

/// Centralized manager for declarative and dynamic application tray icons.
pub struct TrayManager {
    entries: Mutex<HashMap<String, AppTrayEntry>>,
    backend: Box<dyn TrayBackend>,
}

impl TrayManager {
    pub fn new(
        apps: &[(String, PathBuf, Option<TraySpec>)],
        backend: Box<dyn TrayBackend>,
    ) -> Arc<Self> {
        let mut entries = HashMap::new();
        for (id, cwd, static_spec) in apps {
            entries.insert(
                id.clone(),
                AppTrayEntry {
                    cwd: cwd.clone(),
                    static_spec: static_spec.clone(),
                    dynamic: None,
                },
            );
        }
        let manager = Arc::new(Self {
            entries: Mutex::new(entries),
            backend,
        });
        manager.sync_all();
        manager
    }

    pub fn noop(apps: &[(String, PathBuf, Option<TraySpec>)]) -> Arc<Self> {
        Self::new(apps, Box::new(NoopBackend))
    }

    pub fn backend_name(&self) -> &'static str {
        self.backend.name()
    }

    pub fn available(&self) -> bool {
        self.backend.available()
    }

    fn sync_all(&self) {
        let snapshots: Vec<(String, Option<ResolvedTray>)> = {
            let entries = self.entries.lock().unwrap();
            entries
                .iter()
                .map(|(id, entry)| (id.clone(), entry.resolved(id)))
                .collect()
        };
        for (id, resolved) in snapshots {
            if resolved.is_some() {
                self.backend.sync(&id, resolved);
            }
        }
    }

    pub fn set_dynamic(
        &self,
        app: &str,
        spec: TraySpec,
        owner_token: Option<String>,
    ) -> std::result::Result<Value, RpcError> {
        if spec.validate().is_err() {
            return Err(INVALID_PARAMS);
        }
        let (resolved, snapshot) = {
            let mut entries = self.entries.lock().unwrap();
            let entry = entries.get_mut(app).ok_or(UNKNOWN_APP)?;
            entry.dynamic = Some(DynamicTray { spec, owner_token });
            (entry.resolved(app), self.entry_json(app, entry))
        };
        self.backend.sync(app, resolved);
        Ok(snapshot)
    }

    pub fn clear_dynamic(&self, app: &str) -> std::result::Result<bool, RpcError> {
        let (had_dynamic, resolved) = {
            let mut entries = self.entries.lock().unwrap();
            let entry = entries.get_mut(app).ok_or(UNKNOWN_APP)?;
            let had = entry.dynamic.take().is_some();
            (had, entry.resolved(app))
        };
        if had_dynamic {
            self.backend.sync(app, resolved);
        }
        Ok(had_dynamic)
    }

    /// Clears dynamic tray state owned by a stopped application session, reverting to static config.
    pub fn clear_session_dynamic(&self, app: &str) {
        let resolved = {
            let mut entries = self.entries.lock().unwrap();
            let Some(entry) = entries.get_mut(app) else {
                return;
            };
            let should_clear = entry
                .dynamic
                .as_ref()
                .is_some_and(|dyn_tray| dyn_tray.owner_token.is_some());
            if !should_clear {
                return;
            }
            entry.dynamic = None;
            entry.resolved(app)
        };
        self.backend.sync(app, resolved);
    }

    pub fn get(&self, app: &str) -> std::result::Result<Value, RpcError> {
        let entries = self.entries.lock().unwrap();
        let entry = entries.get(app).ok_or(UNKNOWN_APP)?;
        Ok(self.entry_json(app, entry))
    }

    pub fn list(&self) -> Value {
        let entries = self.entries.lock().unwrap();
        let mut ids: Vec<&String> = entries.keys().collect();
        ids.sort();
        let apps: Vec<Value> = ids
            .into_iter()
            .filter_map(|id| {
                let entry = &entries[id];
                entry.effective().map(|_| self.entry_json(id, entry))
            })
            .collect();
        json!({
            "backend": self.backend.name(),
            "available": self.backend.available(),
            "apps": apps,
        })
    }

    fn entry_json(&self, app: &str, entry: &AppTrayEntry) -> Value {
        let (spec, dynamic) = match entry.effective() {
            Some((spec, dynamic)) => (Some(spec), dynamic),
            None => (None, false),
        };
        json!({
            "app": app,
            "active": spec.is_some(),
            "dynamic": dynamic,
            "backend": self.backend.name(),
            "available": self.backend.available(),
            "tray": spec,
        })
    }

    /// Resolves a backend interaction event into the effective `TrayAction` to execute.
    pub fn resolve_action(&self, event: &TrayEvent) -> Option<TrayAction> {
        let entries = self.entries.lock().unwrap();
        match event {
            TrayEvent::Activate { app } => {
                let entry = entries.get(app)?;
                let (spec, dynamic) = entry.effective()?;
                Some(spec.click.clone().unwrap_or_else(|| {
                    if dynamic {
                        TrayAction::Event {
                            id: "activate".into(),
                            data: None,
                        }
                    } else {
                        TrayAction::OpenUrl { path: None }
                    }
                }))
            }
            TrayEvent::Menu { app, id } => {
                let entry = entries.get(app)?;
                let (spec, _) = entry.effective()?;
                spec.find_item_action(id)
            }
        }
    }

    pub fn shutdown(&self) {
        self.backend.shutdown();
    }

    pub fn register_app(&self, id: String, cwd: PathBuf, static_spec: Option<TraySpec>) {
        let resolved = {
            let mut entries = self.entries.lock().unwrap();
            let entry = AppTrayEntry {
                cwd,
                static_spec,
                dynamic: None,
            };
            let resolved = entry.resolved(&id);
            entries.insert(id.clone(), entry);
            resolved
        };
        self.backend.sync(&id, resolved);
    }

    pub fn unregister_app(&self, id: &str) {
        self.entries.lock().unwrap().remove(id);
        self.backend.sync(id, None);
    }
}

pub fn create_backend(
    #[allow(unused_variables)] dir: &std::path::Path,
    enabled: bool,
) -> (Box<dyn TrayBackend>, mpsc::UnboundedReceiver<TrayEvent>) {
    let (tx, rx) = mpsc::unbounded_channel();
    if !enabled || std::env::var_os("AKBUZAT_NO_TRAY").is_some() {
        return (Box::new(NoopBackend), rx);
    }
    #[cfg(target_os = "linux")]
    {
        (Box::new(linux::LinuxTrayBackend::spawn(tx)), rx)
    }
    #[cfg(windows)]
    {
        (Box::new(windows::WindowsTrayBackend::spawn(tx)), rx)
    }
    #[cfg(target_os = "macos")]
    {
        (Box::new(macos::MacOsTrayBackend::spawn(dir, tx)), rx)
    }
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    {
        let _ = tx;
        (Box::new(NoopBackend), rx)
    }
}

/// Processes tray interaction events from the native backend and executes built-in or event actions.
pub async fn dispatch_events(
    tray: Arc<TrayManager>,
    reg: Registry,
    events: broadcast::Sender<Value>,
    mut rx: mpsc::UnboundedReceiver<TrayEvent>,
) {
    while let Some(event) = rx.recv().await {
        let Some(action) = tray.resolve_action(&event) else {
            continue;
        };
        let (app, kind) = match &event {
            TrayEvent::Activate { app } => (app.clone(), "activate"),
            TrayEvent::Menu { app, .. } => (app.clone(), "menu"),
        };
        dispatch_action(&reg, &events, app, kind, action).await;
    }
}

pub(crate) async fn dispatch_action(
    reg: &Registry,
    events: &broadcast::Sender<Value>,
    app: String,
    kind: &str,
    action: TrayAction,
) {
    match action {
        TrayAction::OpenUrl { path } => {
            let rel = path.as_deref().unwrap_or("/");
            let instance = reg.read().unwrap().get(&app).cloned();
            let url = if let Some(instance) = instance {
                instance
                    .lock()
                    .await
                    .domains
                    .as_ref()
                    .and_then(|d| d.primary_url(rel))
            } else {
                Some(open::app_url(&app, rel))
            };
            if let Some(url) = url {
                open::open_url(&url);
            }
        }
        TrayAction::OpenWindow { path } => {
            let rel = path.as_deref().unwrap_or("/");
            let instance = reg.read().unwrap().get(&app).cloned();
            if let Some(instance) = instance {
                let (cfg, url, runtime_dir) = {
                    let guard = instance.lock().await;
                    let url = guard.domains.as_ref().and_then(|d| d.primary_url(rel));
                    (guard.app.clone(), url, guard.runtime_dir.clone())
                };
                if let Some(url) = url {
                    crate::api::windows::open_app_window_detached(
                        &cfg,
                        url,
                        runtime_dir.as_deref(),
                    );
                }
            } else {
                open::open_app_url(&app, rel);
            }
        }
        TrayAction::AppStart => {
            let reg_clone = reg.clone();
            let app_id = app.clone();
            tokio::spawn(async move {
                if let Err(err) =
                    crate::runtime::process::ensure_with_deps(&reg_clone, &app_id, true).await
                {
                    eprintln!("tray app_start failed: {err}");
                }
            });
        }
        TrayAction::AppStop => {
            if let Some(instance) = reg.read().unwrap().get(&app).cloned() {
                tokio::spawn(async move {
                    instance.lock().await.stop().await;
                });
            }
        }
        TrayAction::AppRestart => {
            let reg_clone = reg.clone();
            let app_id = app.clone();
            tokio::spawn(async move {
                let instance = reg_clone.read().unwrap().get(&app_id).cloned();
                if let Some(instance) = instance {
                    instance.lock().await.stop().await;
                }
                if let Err(err) =
                    crate::runtime::process::ensure_with_deps(&reg_clone, &app_id, true).await
                {
                    eprintln!("tray app_restart failed: {err}");
                }
            });
        }
        TrayAction::Event { id, data } => {
            let _ = events.send(json!({
                "topic": tray_action_topic(&app),
                "source": TRAY_SOURCE,
                "data": {
                    "app": app,
                    "kind": kind,
                    "id": id,
                    "data": data,
                },
            }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use akbuzat_core::tray::TrayMenuItem;

    type SyncLog = Arc<Mutex<Vec<(String, Option<String>)>>>;

    struct RecordingBackend {
        synced: SyncLog,
    }

    impl TrayBackend for RecordingBackend {
        fn name(&self) -> &'static str {
            "mock"
        }

        fn available(&self) -> bool {
            true
        }

        fn sync(&self, app: &str, tray: Option<ResolvedTray>) {
            self.synced
                .lock()
                .unwrap()
                .push((app.to_owned(), tray.map(|t| t.title)));
        }

        fn shutdown(&self) {}
    }

    #[test]
    fn dynamic_tray_overrides_static_and_reverts_on_session_stop() {
        let synced = Arc::new(Mutex::new(Vec::new()));
        let static_spec = TraySpec {
            title: Some("Static IDE".into()),
            ..TraySpec::default()
        };
        let mgr = TrayManager::new(
            &[("myide".into(), PathBuf::from("."), Some(static_spec))],
            Box::new(RecordingBackend {
                synced: synced.clone(),
            }),
        );
        assert_eq!(
            *synced.lock().unwrap(),
            vec![("myide".into(), Some("Static IDE".into()))]
        );

        let dyn_spec = TraySpec {
            title: Some("Building...".into()),
            items: vec![TrayMenuItem::Item {
                id: "cancel".into(),
                label: "Cancel".into(),
                enabled: true,
                checked: None,
                action: None,
                items: vec![],
            }],
            ..TraySpec::default()
        };
        let state = mgr
            .set_dynamic("myide", dyn_spec, Some("app-tok".into()))
            .unwrap();
        assert_eq!(state["dynamic"], true);
        assert_eq!(state["tray"]["title"], "Building...");
        assert_eq!(
            mgr.resolve_action(&TrayEvent::Activate {
                app: "myide".into()
            }),
            Some(TrayAction::Event {
                id: "activate".into(),
                data: None
            })
        );
        assert_eq!(
            mgr.resolve_action(&TrayEvent::Menu {
                app: "myide".into(),
                id: "cancel".into()
            }),
            Some(TrayAction::Event {
                id: "cancel".into(),
                data: None
            })
        );

        mgr.clear_session_dynamic("myide");
        let reverted = mgr.get("myide").unwrap();
        assert_eq!(reverted["dynamic"], false);
        assert_eq!(reverted["tray"]["title"], "Static IDE");
        assert_eq!(
            mgr.resolve_action(&TrayEvent::Activate {
                app: "myide".into()
            }),
            Some(TrayAction::OpenUrl { path: None })
        );
    }

    #[test]
    fn operator_override_survives_session_stop() {
        let synced = Arc::new(Mutex::new(Vec::new()));
        let mgr = TrayManager::new(
            &[("myide".into(), PathBuf::from("."), None)],
            Box::new(RecordingBackend { synced }),
        );
        let op_spec = TraySpec {
            title: Some("Operator Pin".into()),
            ..TraySpec::default()
        };
        mgr.set_dynamic("myide", op_spec, None).unwrap();
        mgr.clear_session_dynamic("myide");
        let state = mgr.get("myide").unwrap();
        assert_eq!(state["dynamic"], true);
        assert_eq!(state["tray"]["title"], "Operator Pin");
    }

    #[tokio::test]
    async fn dispatch_events_emits_tray_action_topic() {
        let mgr = TrayManager::noop(&[(
            "myide".into(),
            PathBuf::from("."),
            Some(TraySpec {
                items: vec![TrayMenuItem::Item {
                    id: "ping".into(),
                    label: "Ping".into(),
                    enabled: true,
                    checked: None,
                    action: Some(TrayAction::Event {
                        id: "ping".into(),
                        data: Some(json!({"n": 1})),
                    }),
                    items: vec![],
                }],
                ..TraySpec::default()
            }),
        )]);
        let (ev_tx, mut ev_rx) = broadcast::channel(8);
        let (tx, rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(dispatch_events(mgr, Registry::default(), ev_tx, rx));

        tx.send(TrayEvent::Menu {
            app: "myide".into(),
            id: "ping".into(),
        })
        .unwrap();
        let msg = ev_rx.recv().await.unwrap();
        assert_eq!(msg["topic"], "tray.action.myide");
        assert_eq!(msg["source"], "@tray");
        assert_eq!(msg["data"]["kind"], "menu");
        assert_eq!(msg["data"]["id"], "ping");
        assert_eq!(msg["data"]["data"]["n"], 1);
        drop(tx);
        task.await.unwrap();
    }
}
