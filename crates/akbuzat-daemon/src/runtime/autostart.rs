//! Built-in DAG-based autostart orchestrator for Akbuzat daemon initialization.
//!
//! Starts apps/containers marked with `autostart = true` (plus any transitive `depends_on`
//! prerequisites) in topological dependency order with bounded concurrency, per-app delays,
//! boot-time retries, live status tracking, event notifications, and clean cancellation on
//! daemon shutdown.

use crate::{config::AutostartConfig, runtime::process::Registry};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{Arc, RwLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    sync::{broadcast, watch, Mutex, Semaphore},
    task::JoinSet,
    time::sleep,
};

pub const ENV_NO_AUTOSTART: &str = "AKBUZAT_NO_AUTOSTART";

type NodeOutcome = Option<Result<(), String>>;
type DepWaiters = Vec<(String, watch::Receiver<NodeOutcome>)>;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum AutostartPhase {
    Pending,
    WaitingDeps,
    Delayed,
    Starting,
    Retrying,
    Running,
    Failed,
    Skipped,
    Stopped,
}

#[derive(Debug, Clone)]
pub struct AutostartEntryState {
    pub id: String,
    pub implicit_dependency: bool,
    pub order: i32,
    pub delay_seconds: u64,
    pub depends_on: Vec<String>,
    pub phase: AutostartPhase,
    pub attempts: u32,
    pub last_error: Option<String>,
    pub started_at_ms: Option<u64>,
    pub finished_at_ms: Option<u64>,
}

#[derive(Debug, Default, Clone)]
struct AutostartRunState {
    run_id: u64,
    running: bool,
    started_at_ms: Option<u64>,
    finished_at_ms: Option<u64>,
    order: Vec<String>,
    entries: HashMap<String, AutostartEntryState>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutostartTriggerResult {
    pub started: bool,
    pub run_id: u64,
    pub queued: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone)]
struct PlanNode {
    id: String,
    implicit_dependency: bool,
    order: i32,
    delay_seconds: u64,
    depends_on: Vec<String>,
}

pub struct AutostartManager {
    config: RwLock<AutostartConfig>,
    disabled_by_env: bool,
    state: RwLock<AutostartRunState>,
    cancel_tx: Mutex<Option<watch::Sender<bool>>>,
}

impl AutostartManager {
    pub fn new(config: AutostartConfig, disabled_by_env: bool) -> Arc<Self> {
        Arc::new(Self {
            config: RwLock::new(config),
            disabled_by_env,
            state: RwLock::new(AutostartRunState::default()),
            cancel_tx: Mutex::new(None),
        })
    }

    pub fn is_disabled_by_env() -> bool {
        std::env::var(ENV_NO_AUTOSTART).ok().is_some_and(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
    }

    pub fn update_config(&self, config: AutostartConfig) {
        *self.config.write().unwrap() = config;
    }

    /// Cancels any currently running autostart pass (e.g. on daemon shutdown or before a new pass).
    pub async fn cancel(&self) {
        if let Some(tx) = self.cancel_tx.lock().await.take() {
            let _ = tx.send(true);
        }
    }

    /// Triggers an asynchronous DAG boot pass over all `autostart = true` apps and their
    /// transitive `depends_on` dependencies.
    ///
    /// When `force` is `false` (daemon startup), respects `[autostart] enabled` and
    /// `AKBUZAT_NO_AUTOSTART`. When `force` is `true` (explicit operator `autostart.run`),
    /// runs regardless of the global disable flag.
    pub async fn trigger(
        self: &Arc<Self>,
        reg: Registry,
        events: Option<broadcast::Sender<Value>>,
        force: bool,
    ) -> AutostartTriggerResult {
        let cfg = self.config.read().unwrap().clone();
        if !force && (!cfg.enabled || self.disabled_by_env) {
            let run_id = self.state.read().unwrap().run_id;
            let reason = if self.disabled_by_env {
                "disabled by AKBUZAT_NO_AUTOSTART"
            } else {
                "disabled by [autostart] enabled = false"
            };
            return AutostartTriggerResult {
                started: false,
                run_id,
                queued: Vec::new(),
                reason: Some(reason.to_owned()),
            };
        }

        // Cancel any previous in-flight pass before starting a fresh one.
        self.cancel().await;

        let plan = build_plan(&reg).await;
        let queued: Vec<String> = plan.iter().map(|n| n.id.clone()).collect();

        let (run_id, started_at) = {
            let mut st = self.state.write().unwrap();
            st.run_id += 1;
            let ts = now_ms();
            st.order = queued.clone();
            st.entries.clear();
            for node in &plan {
                let phase = if node.depends_on.is_empty() {
                    AutostartPhase::Pending
                } else {
                    AutostartPhase::WaitingDeps
                };
                st.entries.insert(
                    node.id.clone(),
                    AutostartEntryState {
                        id: node.id.clone(),
                        implicit_dependency: node.implicit_dependency,
                        order: node.order,
                        delay_seconds: node.delay_seconds,
                        depends_on: node.depends_on.clone(),
                        phase,
                        attempts: 0,
                        last_error: None,
                        started_at_ms: None,
                        finished_at_ms: None,
                    },
                );
            }
            if plan.is_empty() {
                st.running = false;
                st.started_at_ms = Some(ts);
                st.finished_at_ms = Some(ts);
            } else {
                st.running = true;
                st.started_at_ms = Some(ts);
                st.finished_at_ms = None;
            }
            (st.run_id, ts)
        };

        if plan.is_empty() {
            return AutostartTriggerResult {
                started: false,
                run_id,
                queued,
                reason: Some("no autostart apps configured".to_owned()),
            };
        }

        let (cancel_tx, cancel_rx) = watch::channel(false);
        *self.cancel_tx.lock().await = Some(cancel_tx);

        let manager = Arc::clone(self);
        tokio::spawn(async move {
            manager
                .execute_plan(run_id, started_at, plan, cfg, reg, events, cancel_rx)
                .await;
        });

        AutostartTriggerResult {
            started: true,
            run_id,
            queued,
            reason: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_plan(
        self: Arc<Self>,
        run_id: u64,
        _started_at: u64,
        plan: Vec<PlanNode>,
        cfg: AutostartConfig,
        reg: Registry,
        events: Option<broadcast::Sender<Value>>,
        cancel_rx: watch::Receiver<bool>,
    ) {
        let sem = Arc::new(Semaphore::new(cfg.max_concurrency.max(1)));
        let mut senders: HashMap<String, watch::Sender<NodeOutcome>> = HashMap::new();
        let mut receivers: HashMap<String, watch::Receiver<NodeOutcome>> = HashMap::new();
        for node in &plan {
            let (tx, rx) = watch::channel(None);
            senders.insert(node.id.clone(), tx);
            receivers.insert(node.id.clone(), rx);
        }

        let mut join_set = JoinSet::new();
        for node in plan {
            let dep_rxs: DepWaiters = node
                .depends_on
                .iter()
                .filter_map(|dep| receivers.get(dep).map(|rx| (dep.clone(), rx.clone())))
                .collect();
            let done_tx = senders.remove(&node.id).unwrap();
            let manager = Arc::clone(&self);
            let reg = reg.clone();
            let events = events.clone();
            let sem = Arc::clone(&sem);
            let cancel_rx = cancel_rx.clone();
            let retries = cfg.retries;
            let retry_delay_seconds = cfg.retry_delay_seconds;

            join_set.spawn(async move {
                manager
                    .run_node(
                        run_id,
                        node,
                        dep_rxs,
                        done_tx,
                        reg,
                        events,
                        sem,
                        retries,
                        retry_delay_seconds,
                        cancel_rx,
                    )
                    .await;
            });
        }

        while join_set.join_next().await.is_some() {}

        let (summary_running, summary_failed, summary_skipped) = {
            let mut st = self.state.write().unwrap();
            if st.run_id == run_id {
                st.running = false;
                st.finished_at_ms = Some(now_ms());
            }
            let mut ok = 0usize;
            let mut failed = 0usize;
            let mut skipped = 0usize;
            for entry in st.entries.values() {
                match entry.phase {
                    AutostartPhase::Running => ok += 1,
                    AutostartPhase::Failed => failed += 1,
                    AutostartPhase::Skipped => skipped += 1,
                    _ => {}
                }
            }
            (ok, failed, skipped)
        };

        if let Some(tx) = &events {
            let _ = tx.send(json!({
                "topic": "autostart.completed",
                "source": "@daemon",
                "data": {
                    "runId": run_id,
                    "running": summary_running,
                    "failed": summary_failed,
                    "skipped": summary_skipped,
                },
            }));
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_node(
        self: Arc<Self>,
        run_id: u64,
        node: PlanNode,
        mut dep_rxs: DepWaiters,
        done_tx: watch::Sender<NodeOutcome>,
        reg: Registry,
        events: Option<broadcast::Sender<Value>>,
        sem: Arc<Semaphore>,
        retries: u32,
        retry_delay_seconds: u64,
        mut cancel_rx: watch::Receiver<bool>,
    ) {
        // 1. Wait for all upstream dependencies to reach a terminal state.
        for (dep_id, rx) in &mut dep_rxs {
            loop {
                if let Some(outcome) = rx.borrow().clone() {
                    if let Err(dep_err) = outcome {
                        let msg = format!("dependency '{dep_id}' failed: {dep_err}");
                        self.update_entry(run_id, &node.id, &events, |e| {
                            e.phase = AutostartPhase::Skipped;
                            e.last_error = Some(msg.clone());
                            e.finished_at_ms = Some(now_ms());
                        });
                        let _ = done_tx.send(Some(Err(msg)));
                        return;
                    }
                    break;
                }
                tokio::select! {
                    _ = cancel_rx.changed() => {
                        if *cancel_rx.borrow() {
                            self.mark_cancelled(run_id, &node.id, &events, &done_tx);
                            return;
                        }
                    }
                    changed = rx.changed() => {
                        if changed.is_err() {
                            break;
                        }
                    }
                }
            }
        }

        if *cancel_rx.borrow() {
            self.mark_cancelled(run_id, &node.id, &events, &done_tx);
            return;
        }

        // 2. Check if already running (e.g., started manually or from a previous run).
        let instance = {
            let map = reg.read().unwrap();
            map.get(&node.id).cloned()
        };
        let Some(instance) = instance else {
            let msg = format!("unknown app '{}'", node.id);
            self.update_entry(run_id, &node.id, &events, |e| {
                e.phase = AutostartPhase::Failed;
                e.last_error = Some(msg.clone());
                e.finished_at_ms = Some(now_ms());
            });
            let _ = done_tx.send(Some(Err(msg)));
            return;
        };

        if instance.lock().await.running() {
            let ts = now_ms();
            self.update_entry(run_id, &node.id, &events, |e| {
                e.phase = AutostartPhase::Running;
                e.last_error = None;
                e.started_at_ms.get_or_insert(ts);
                e.finished_at_ms = Some(ts);
            });
            let _ = done_tx.send(Some(Ok(())));
            return;
        }

        // 3. Optional per-app startup delay.
        if node.delay_seconds > 0 {
            self.update_entry(run_id, &node.id, &events, |e| {
                e.phase = AutostartPhase::Delayed;
            });
            tokio::select! {
                _ = sleep(Duration::from_secs(node.delay_seconds)) => {}
                _ = cancel_rx.changed() => {
                    if *cancel_rx.borrow() {
                        self.mark_cancelled(run_id, &node.id, &events, &done_tx);
                        return;
                    }
                }
            }
        }

        // 4. Acquire concurrency permit.
        let _permit = tokio::select! {
            permit = sem.acquire_owned() => match permit {
                Ok(p) => p,
                Err(_) => {
                    self.mark_cancelled(run_id, &node.id, &events, &done_tx);
                    return;
                }
            },
            _ = cancel_rx.changed() => {
                if *cancel_rx.borrow() {
                    self.mark_cancelled(run_id, &node.id, &events, &done_tx);
                    return;
                }
                return;
            }
        };

        // 5. Start with bounded boot retries.
        let max_attempts = retries.saturating_add(1);
        for attempt in 1..=max_attempts {
            if *cancel_rx.borrow() {
                self.mark_cancelled(run_id, &node.id, &events, &done_tx);
                return;
            }

            let ts = now_ms();
            self.update_entry(run_id, &node.id, &events, |e| {
                e.phase = if attempt == 1 {
                    AutostartPhase::Starting
                } else {
                    AutostartPhase::Retrying
                };
                e.attempts = attempt;
                e.started_at_ms.get_or_insert(ts);
            });

            let result = {
                let mut guard = instance.lock().await;
                guard.reset_restart_state();
                guard.ensure(true).await
            };

            match result {
                Ok(true) => {
                    self.update_entry(run_id, &node.id, &events, |e| {
                        e.phase = AutostartPhase::Running;
                        e.last_error = None;
                        e.finished_at_ms = Some(now_ms());
                    });
                    let _ = done_tx.send(Some(Ok(())));
                    return;
                }
                Ok(false) => {
                    let msg = "app did not start".to_owned();
                    self.update_entry(run_id, &node.id, &events, |e| {
                        e.phase = AutostartPhase::Failed;
                        e.last_error = Some(msg.clone());
                        e.finished_at_ms = Some(now_ms());
                    });
                    let _ = done_tx.send(Some(Err(msg)));
                    return;
                }
                Err(err) => {
                    let msg = err.to_string();
                    eprintln!(
                        "autostart {} attempt {attempt}/{max_attempts} failed: {msg}",
                        node.id
                    );
                    if attempt < max_attempts {
                        self.update_entry(run_id, &node.id, &events, |e| {
                            e.phase = AutostartPhase::Retrying;
                            e.last_error = Some(msg.clone());
                        });
                        let delay = retry_delay_seconds.saturating_mul(attempt as u64).min(30);
                        tokio::select! {
                            _ = sleep(Duration::from_secs(delay)) => {}
                            _ = cancel_rx.changed() => {
                                if *cancel_rx.borrow() {
                                    self.mark_cancelled(run_id, &node.id, &events, &done_tx);
                                    return;
                                }
                            }
                        }
                    } else {
                        self.update_entry(run_id, &node.id, &events, |e| {
                            e.phase = AutostartPhase::Failed;
                            e.last_error = Some(msg.clone());
                            e.finished_at_ms = Some(now_ms());
                        });
                        let _ = done_tx.send(Some(Err(msg)));
                        return;
                    }
                }
            }
        }
    }

    fn mark_cancelled(
        &self,
        run_id: u64,
        id: &str,
        events: &Option<broadcast::Sender<Value>>,
        done_tx: &watch::Sender<NodeOutcome>,
    ) {
        self.update_entry(run_id, id, events, |e| {
            e.phase = AutostartPhase::Stopped;
            e.finished_at_ms = Some(now_ms());
        });
        let _ = done_tx.send(Some(Err("cancelled".to_owned())));
    }

    fn update_entry(
        &self,
        run_id: u64,
        id: &str,
        events: &Option<broadcast::Sender<Value>>,
        mutate: impl FnOnce(&mut AutostartEntryState),
    ) {
        let snapshot = {
            let mut st = self.state.write().unwrap();
            if st.run_id != run_id {
                return;
            }
            let Some(entry) = st.entries.get_mut(id) else {
                return;
            };
            mutate(entry);
            entry.clone()
        };

        if let Some(tx) = events {
            let _ = tx.send(json!({
                "topic": "autostart.status",
                "source": snapshot.id,
                "data": {
                    "runId": run_id,
                    "app": snapshot.id,
                    "phase": snapshot.phase,
                    "implicitDependency": snapshot.implicit_dependency,
                    "attempts": snapshot.attempts,
                    "lastError": snapshot.last_error,
                    "startedAtMs": snapshot.started_at_ms,
                    "finishedAtMs": snapshot.finished_at_ms,
                },
            }));
        }
    }

    /// Builds a combined JSON status view of `[autostart]` settings, the latest boot run,
    /// and live runtime + crash-supervision state of every autostart/supervised app.
    pub async fn status_json(&self, reg: &Registry) -> Value {
        let cfg = self.config.read().unwrap().clone();
        let state_snapshot = self.state.read().unwrap().clone();

        let instances: Vec<(String, Arc<Mutex<crate::runtime::process::Instance>>)> = {
            let map = reg.read().unwrap();
            map.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
        };

        let mut live_by_id: BTreeMap<String, Value> = BTreeMap::new();
        for (id, inst) in instances {
            let mut guard = inst.lock().await;
            let is_running = guard.running();
            let sup = guard.supervision();
            let entry = state_snapshot.entries.get(&id);
            if !guard.app.autostart && guard.app.restart.is_no() && entry.is_none() {
                continue;
            }
            let phase = match entry {
                Some(e) => {
                    if e.phase == AutostartPhase::Running && !is_running {
                        if sup.restart_pending {
                            AutostartPhase::Retrying
                        } else if sup.restart_exhausted {
                            AutostartPhase::Failed
                        } else {
                            AutostartPhase::Stopped
                        }
                    } else {
                        e.phase
                    }
                }
                None => {
                    if is_running {
                        AutostartPhase::Running
                    } else if sup.restart_pending {
                        AutostartPhase::Retrying
                    } else {
                        AutostartPhase::Stopped
                    }
                }
            };
            let last_error = sup
                .last_error
                .or_else(|| entry.and_then(|e| e.last_error.clone()));

            live_by_id.insert(
                id.clone(),
                json!({
                    "id": id,
                    "autostart": guard.app.autostart,
                    "implicitDependency": entry.is_some_and(|e| e.implicit_dependency),
                    "order": guard.app.autostart_order,
                    "delaySeconds": guard.app.autostart_delay_seconds,
                    "restart": guard.app.restart.as_str(),
                    "restartDelaySeconds": guard.app.restart_delay_seconds,
                    "maxRestarts": guard.app.max_restarts,
                    "dependsOn": guard.app.depends_on,
                    "phase": phase,
                    "running": is_running,
                    "attempts": entry.map(|e| e.attempts).unwrap_or(0),
                    "restarts": sup.restarts,
                    "restartPending": sup.restart_pending,
                    "nextRestartInMs": sup.next_restart_in_ms,
                    "restartExhausted": sup.restart_exhausted,
                    "lastExitCode": sup.last_exit_code,
                    "lastError": last_error,
                    "startedAtMs": entry.and_then(|e| e.started_at_ms),
                    "finishedAtMs": entry.and_then(|e| e.finished_at_ms),
                }),
            );
        }

        // Preserve deterministic boot order first, then any newly enabled/supervised apps.
        let mut apps = Vec::with_capacity(live_by_id.len());
        for id in &state_snapshot.order {
            if let Some(item) = live_by_id.remove(id) {
                apps.push(item);
            }
        }
        apps.extend(live_by_id.into_values());

        json!({
            "enabled": cfg.enabled && !self.disabled_by_env,
            "configEnabled": cfg.enabled,
            "disabledByEnv": self.disabled_by_env,
            "maxConcurrency": cfg.max_concurrency,
            "retries": cfg.retries,
            "retryDelaySeconds": cfg.retry_delay_seconds,
            "running": state_snapshot.running,
            "runId": state_snapshot.run_id,
            "startedAtMs": state_snapshot.started_at_ms,
            "finishedAtMs": state_snapshot.finished_at_ms,
            "apps": apps,
        })
    }
}

/// Computes the minimal closed DAG of all `autostart = true` apps and their transitive
/// `depends_on` dependencies, ordered topologically with `(autostart_order, id)` tie-breaking.
async fn build_plan(reg: &Registry) -> Vec<PlanNode> {
    let entries: Vec<(String, Arc<Mutex<crate::runtime::process::Instance>>)> = {
        let map = reg.read().unwrap();
        map.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    };

    struct RawMeta {
        autostart: bool,
        order: i32,
        delay_seconds: u64,
        depends_on: Vec<String>,
    }

    let mut all: HashMap<String, RawMeta> = HashMap::new();
    for (id, inst) in entries {
        let guard = inst.lock().await;
        all.insert(
            id,
            RawMeta {
                autostart: guard.app.autostart,
                order: guard.app.autostart_order,
                delay_seconds: guard.app.autostart_delay_seconds,
                depends_on: guard.app.depends_on.clone(),
            },
        );
    }

    // Collect all autostart roots + their transitive dependencies.
    let mut included: HashSet<String> = HashSet::new();
    let mut queue: Vec<String> = all
        .iter()
        .filter(|(_, meta)| meta.autostart)
        .map(|(id, _)| id.clone())
        .collect();
    while let Some(id) = queue.pop() {
        if !included.insert(id.clone()) {
            continue;
        }
        if let Some(meta) = all.get(&id) {
            for dep in &meta.depends_on {
                if all.contains_key(dep) && !included.contains(dep) {
                    queue.push(dep.clone());
                }
            }
        }
    }

    if included.is_empty() {
        return Vec::new();
    }

    // Kahn's topological sort with deterministic priority tie-breaking by (autostart_order, id).
    let mut in_degree: HashMap<String, usize> = HashMap::new();
    let mut dependents: HashMap<String, Vec<String>> = HashMap::new();
    for id in &included {
        let deps: Vec<String> = all[id]
            .depends_on
            .iter()
            .filter(|d| included.contains(*d))
            .cloned()
            .collect();
        in_degree.insert(id.clone(), deps.len());
        for dep in deps {
            dependents.entry(dep).or_default().push(id.clone());
        }
    }

    let mut ready: Vec<String> = in_degree
        .iter()
        .filter(|(_, deg)| **deg == 0)
        .map(|(id, _)| id.clone())
        .collect();
    let sort_key = |id: &String| (all[id].order, id.clone());
    ready.sort_by_key(sort_key);

    let mut ordered = Vec::with_capacity(included.len());
    while !ready.is_empty() {
        let curr = ready.remove(0);
        let meta = &all[&curr];
        ordered.push(PlanNode {
            id: curr.clone(),
            implicit_dependency: !meta.autostart,
            order: meta.order,
            delay_seconds: meta.delay_seconds,
            depends_on: meta
                .depends_on
                .iter()
                .filter(|d| included.contains(*d))
                .cloned()
                .collect(),
        });
        if let Some(children) = dependents.get(&curr) {
            for child in children {
                if let Some(deg) = in_degree.get_mut(child) {
                    *deg -= 1;
                    if *deg == 0 {
                        ready.push(child.clone());
                    }
                }
            }
            ready.sort_by_key(sort_key);
        }
    }

    ordered
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        config::AppConfig,
        runtime::{
            endpoint::Endpoint,
            process::{new_registry, Instance},
        },
    };
    use akbuzat_core::Result;

    fn make_instance(toml_str: &str, idx: usize) -> Arc<Mutex<Instance>> {
        let app: AppConfig = toml::from_str(toml_str).unwrap();
        let endpoint = Endpoint::new_for_app(&app, &std::env::temp_dir(), idx).unwrap();
        Arc::new(Mutex::new(Instance::new(app, endpoint, None)))
    }

    async fn wait_until_idle(mgr: &AutostartManager, reg: &Registry) -> Value {
        for _ in 0..100 {
            let st = mgr.status_json(reg).await;
            if st["running"] == false {
                return st;
            }
            sleep(Duration::from_millis(50)).await;
        }
        mgr.status_json(reg).await
    }

    #[tokio::test]
    async fn autostart_respects_depends_on_and_includes_implicit_dependencies() -> Result<()> {
        let db = make_instance(
            r#"
            id = "db"
            argv = ["node", "-e", "setTimeout(() => {}, 5000)"]
            transport = "none"
            ready_check = "none"
            autostart = false
            "#,
            200,
        );
        let api = make_instance(
            r#"
            id = "api"
            argv = ["node", "-e", "setTimeout(() => {}, 5000)"]
            transport = "none"
            ready_check = "none"
            depends_on = ["db"]
            autostart = true
            "#,
            201,
        );
        let manual = make_instance(
            r#"
            id = "manual-app"
            argv = ["node", "-e", "setTimeout(() => {}, 5000)"]
            transport = "none"
            ready_check = "none"
            autostart = false
            "#,
            202,
        );

        let reg = new_registry(HashMap::from([
            ("db".into(), db.clone()),
            ("api".into(), api.clone()),
            ("manual-app".into(), manual.clone()),
        ]));

        let mgr = AutostartManager::new(AutostartConfig::default(), false);
        let trigger = mgr.trigger(reg.clone(), None, false).await;
        assert!(trigger.started);
        assert_eq!(trigger.queued, vec!["db", "api"]);

        let st = wait_until_idle(&mgr, &reg).await;
        let apps = st["apps"].as_array().unwrap();
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0]["id"], "db");
        assert_eq!(apps[0]["implicitDependency"], true);
        assert_eq!(apps[0]["phase"], "running");
        assert_eq!(apps[1]["id"], "api");
        assert_eq!(apps[1]["implicitDependency"], false);
        assert_eq!(apps[1]["phase"], "running");

        assert!(db.lock().await.running());
        assert!(api.lock().await.running());
        assert!(!manual.lock().await.running());

        api.lock().await.stop().await;
        db.lock().await.stop().await;
        Ok(())
    }

    #[tokio::test]
    async fn dependency_failure_skips_dependents_without_blocking_independent_apps() -> Result<()> {
        let broken_db = make_instance(
            r#"
            id = "broken-db"
            argv = ["node", "-e", "process.exit(1)"]
            transport = "none"
            ready_check = "none"
            autostart = true
            "#,
            203,
        );
        let api = make_instance(
            r#"
            id = "api"
            argv = ["node", "-e", "setTimeout(() => {}, 5000)"]
            transport = "none"
            ready_check = "none"
            depends_on = ["broken-db"]
            autostart = true
            "#,
            204,
        );
        let sidecar = make_instance(
            r#"
            id = "sidecar"
            argv = ["node", "-e", "setTimeout(() => {}, 5000)"]
            transport = "none"
            ready_check = "none"
            autostart = true
            "#,
            205,
        );

        let reg = new_registry(HashMap::from([
            ("broken-db".into(), broken_db.clone()),
            ("api".into(), api.clone()),
            ("sidecar".into(), sidecar.clone()),
        ]));

        let cfg = AutostartConfig {
            enabled: true,
            max_concurrency: 2,
            retries: 0,
            retry_delay_seconds: 1,
        };
        let mgr = AutostartManager::new(cfg, false);
        let trigger = mgr.trigger(reg.clone(), None, false).await;
        assert!(trigger.started);

        let st = wait_until_idle(&mgr, &reg).await;
        let by_id: HashMap<&str, &Value> = st["apps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| (a["id"].as_str().unwrap(), a))
            .collect();

        assert_eq!(by_id["broken-db"]["phase"], "failed");
        assert_eq!(by_id["api"]["phase"], "skipped");
        assert_eq!(by_id["sidecar"]["phase"], "running");
        assert!(sidecar.lock().await.running());
        assert!(!api.lock().await.running());

        sidecar.lock().await.stop().await;
        Ok(())
    }

    #[tokio::test]
    async fn disabled_autostart_skips_boot_unless_forced() -> Result<()> {
        let svc = make_instance(
            r#"
            id = "svc"
            argv = ["node", "-e", "setTimeout(() => {}, 5000)"]
            transport = "none"
            ready_check = "none"
            autostart = true
            "#,
            206,
        );
        let reg = new_registry(HashMap::from([("svc".into(), svc.clone())]));

        let mgr = AutostartManager::new(AutostartConfig::default(), true);
        let skipped = mgr.trigger(reg.clone(), None, false).await;
        assert!(!skipped.started);
        assert!(!svc.lock().await.running());

        let forced = mgr.trigger(reg.clone(), None, true).await;
        assert!(forced.started);
        let st = wait_until_idle(&mgr, &reg).await;
        assert_eq!(st["apps"][0]["phase"], "running");
        assert!(svc.lock().await.running());

        svc.lock().await.stop().await;
        Ok(())
    }
}
