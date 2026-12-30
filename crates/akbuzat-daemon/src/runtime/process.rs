//! Managed application/container process lifecycle, dependency startup, log capture,
//! health checking, and grace-period shutdown.

use crate::{
    config::{AppConfig, AppRuntime, Lifetime, ReadyCheck, RestartPolicy},
    platform,
    runtime::{
        container,
        endpoint::Endpoint,
        logs::{spawn_stream_reader, LogBuffer},
    },
    state::session::SharedSession,
    tray::TrayManager,
};
use akbuzat_core::{crypto::token, domain::AppDomains, launch::LaunchPayload, Result};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    process::{ExitStatus, Stdio},
    sync::{Arc, RwLock},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
    sync::{broadcast, Mutex},
    time::{sleep, timeout, Instant},
};

pub type Registry = Arc<RwLock<HashMap<String, Arc<Mutex<Instance>>>>>;

pub fn new_registry(map: HashMap<String, Arc<Mutex<Instance>>>) -> Registry {
    Arc::new(RwLock::new(map))
}

const STABLE_UPTIME_SECS: u64 = 30;
const MAX_RESTART_BACKOFF_SECS: u64 = 60;

#[derive(Debug, Clone)]
pub struct SupervisionSnapshot {
    pub restarts: u32,
    pub restart_pending: bool,
    pub next_restart_in_ms: Option<u64>,
    pub restart_exhausted: bool,
    pub last_exit_code: Option<i32>,
    pub last_error: Option<String>,
}

pub struct Instance {
    pub app: AppConfig,
    pub domains: Option<AppDomains>,
    pub session: SharedSession,
    pub tray: Option<Arc<TrayManager>>,
    pub logs: LogBuffer,
    pub events: Option<broadcast::Sender<Value>>,
    pub api_url: String,
    pub container_api_bridge_port: Option<u16>,
    pub runtime_tag: String,
    pub runtime_dir: Option<std::path::PathBuf>,
    pub endpoint_for_service: Option<String>,
    pub service_token: String,
    held: bool,
    detached: bool,
    endpoint: Endpoint,
    child: Option<(Child, platform::Group)>,
    active_container: Option<String>,
    active_compose_project: Option<String>,
    present: bool,
    pub deadline: Option<Instant>,
    retry: Instant,
    desired_running: bool,
    started_at: Option<Instant>,
    restarts: u32,
    consecutive_restarts: u32,
    next_restart_at: Option<Instant>,
    last_exit_code: Option<i32>,
    last_error: Option<String>,
    restart_exhausted: bool,
}

impl Instance {
    pub fn new(app: AppConfig, endpoint: Endpoint, domains: Option<AppDomains>) -> Self {
        let session = SharedSession::default();
        session.lock().unwrap().shortcuts.configure(&app.shortcuts);

        let endpoint_for_service = endpoint.http_base_url();
        Self {
            domains,
            session,
            tray: None,
            logs: LogBuffer::default(),
            events: None,
            api_url: String::new(),
            container_api_bridge_port: None,
            runtime_tag: "local".to_owned(),
            runtime_dir: None,
            endpoint_for_service,
            service_token: String::new(),
            held: false,
            detached: false,
            app,
            endpoint,
            child: None,
            active_container: None,
            active_compose_project: None,
            present: false,
            deadline: None,
            retry: Instant::now(),
            desired_running: false,
            started_at: None,
            restarts: 0,
            consecutive_restarts: 0,
            next_restart_at: None,
            last_exit_code: None,
            last_error: None,
            restart_exhausted: false,
        }
    }

    pub fn supervision(&self) -> SupervisionSnapshot {
        let now = Instant::now();
        let next_restart_in_ms = self.next_restart_at.map(|at| {
            at.checked_duration_since(now)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0)
        });
        SupervisionSnapshot {
            restarts: self.restarts,
            restart_pending: self.next_restart_at.is_some(),
            next_restart_in_ms,
            restart_exhausted: self.restart_exhausted,
            last_exit_code: self.last_exit_code,
            last_error: self.last_error.clone(),
        }
    }

    pub fn reset_restart_state(&mut self) {
        self.consecutive_restarts = 0;
        self.restart_exhausted = false;
        self.next_restart_at = None;
        self.last_error = None;
        self.retry = Instant::now();
    }

    pub fn clear_cooldown(&mut self) {
        self.retry = Instant::now();
    }

    fn emit_lifecycle_event(&self, state: &str) {
        let Some(tx) = &self.events else { return };
        let snap = self.supervision();
        let _ = tx.send(json!({
            "topic": "apps.lifecycle",
            "source": self.app.id,
            "data": {
                "app": self.app.id,
                "state": state,
                "restarts": snap.restarts,
                "restartPending": snap.restart_pending,
                "nextRestartInMs": snap.next_restart_in_ms,
                "restartExhausted": snap.restart_exhausted,
                "exitCode": snap.last_exit_code,
                "error": snap.last_error,
            },
        }));
    }

    fn restart_backoff_secs(&self) -> u64 {
        let shift = self.consecutive_restarts.min(5);
        self.app
            .restart_delay_seconds
            .saturating_mul(1u64 << shift)
            .min(MAX_RESTART_BACKOFF_SECS)
    }

    fn handle_child_exit(&mut self, status: ExitStatus) {
        let stable = self
            .started_at
            .is_some_and(|t| t.elapsed() >= Duration::from_secs(STABLE_UPTIME_SECS));
        if stable {
            self.consecutive_restarts = 0;
        }
        self.last_exit_code = status.code();
        self.clear_runtime_state();

        let should_restart = self.desired_running
            && match self.app.restart {
                RestartPolicy::No => false,
                RestartPolicy::OnFailure => !status.success(),
                RestartPolicy::Always => true,
            };

        if should_restart {
            self.last_error = Some(format!("exited with {status}"));
            if self
                .app
                .max_restarts
                .is_some_and(|max| self.consecutive_restarts >= max)
            {
                self.restart_exhausted = true;
                self.desired_running = false;
                self.next_restart_at = None;
                eprintln!(
                    "{} exceeded max_restarts ({}); staying stopped",
                    self.app.id,
                    self.app.max_restarts.unwrap_or_default()
                );
                self.emit_lifecycle_event("crashed");
            } else {
                let delay = self.restart_backoff_secs();
                self.next_restart_at = Some(Instant::now() + Duration::from_secs(delay));
                eprintln!(
                    "{} exited ({status}); scheduling restart in {delay}s",
                    self.app.id
                );
                self.emit_lifecycle_event("restarting");
            }
        } else {
            self.desired_running = false;
            self.next_restart_at = None;
            if !status.success() {
                self.last_error = Some(format!("exited with {status}"));
            }
            self.emit_lifecycle_event("stopped");
        }
    }

    /// Checks whether a supervised process/container has crashed and its backoff window elapsed.
    pub fn restart_due(&mut self) -> bool {
        if self.app.runtime == AppRuntime::Static || self.running() {
            return false;
        }
        if self.desired_running && self.next_restart_at.is_some_and(|t| t <= Instant::now()) {
            self.next_restart_at = None;
            self.retry = Instant::now();
            return true;
        }
        false
    }

    pub fn record_restart_attempt(&mut self) {
        self.restarts = self.restarts.saturating_add(1);
        self.consecutive_restarts = self.consecutive_restarts.saturating_add(1);
    }

    pub fn record_restart_failure(&mut self, err: &str) {
        self.last_error = Some(err.to_owned());
        if self.app.restart.is_no() {
            self.desired_running = false;
            self.next_restart_at = None;
            return;
        }
        if self
            .app
            .max_restarts
            .is_some_and(|max| self.consecutive_restarts >= max)
        {
            self.restart_exhausted = true;
            self.desired_running = false;
            self.next_restart_at = None;
            self.emit_lifecycle_event("crashed");
        } else {
            self.desired_running = true;
            let delay = self.restart_backoff_secs();
            self.next_restart_at = Some(Instant::now() + Duration::from_secs(delay));
            self.emit_lifecycle_event("restarting");
        }
    }

    pub fn upstream(&self) -> Result<Option<String>> {
        self.endpoint.upstream()
    }

    pub fn tcp_port(&self) -> Option<u16> {
        self.endpoint.tcp_port()
    }

    #[cfg(unix)]
    pub fn unix_socket_path(&self) -> Option<std::path::PathBuf> {
        self.endpoint.unix_path().map(std::path::Path::to_path_buf)
    }

    pub fn observe(&mut self, present: bool) {
        if self.present && !present && self.app.lifetime == Lifetime::Tabs && self.child.is_some() {
            self.detached = true;
            self.defer();
        }
        if present {
            self.detached = false;
            self.deadline = None;
        }
        self.present = present;
    }

    pub fn background(&mut self) {
        if !self.present && self.app.lifetime == Lifetime::Tabs {
            self.detached = true;
            self.defer();
        }
    }

    #[cfg(test)]
    pub(crate) async fn kill_child_for_test(&mut self) -> Result<()> {
        self.child.as_mut().ok_or("missing child")?.0.kill().await?;
        Ok(())
    }

    pub fn running(&mut self) -> bool {
        if self.app.runtime == AppRuntime::Static {
            return true;
        }
        if let Some((child, _)) = &mut self.child {
            if let Ok(Some(status)) = child.try_wait() {
                self.handle_child_exit(status);
            }
        }
        self.child.is_some()
    }

    pub fn metrics_target(&mut self) -> crate::runtime::metrics::MetricsTarget {
        let running = self.running();
        let instance_id = self
            .session
            .lock()
            .unwrap()
            .launch
            .instance_id()
            .map(ToOwned::to_owned);
        crate::runtime::metrics::MetricsTarget {
            app_id: self.app.id.clone(),
            runtime: self.app.runtime,
            running,
            instance_id,
            root_pid: self.child.as_ref().and_then(|(c, _)| c.id()),
            container_name: self.active_container.clone(),
            compose_project: self.active_compose_project.clone(),
            compose_engine: self.app.compose.as_ref().and_then(|c| c.engine.clone()),
            compose_files: self
                .app
                .compose
                .as_ref()
                .map(|c| c.files.clone())
                .unwrap_or_default(),
            compose_profiles: self
                .app
                .compose
                .as_ref()
                .map(|c| c.profiles.clone())
                .unwrap_or_default(),
            cwd: self.app.cwd.clone(),
        }
    }

    fn clear_runtime_state(&mut self) {
        self.child = None;
        self.active_container = None;
        self.active_compose_project = None;
        self.started_at = None;
        self.session.lock().unwrap().reset();
        if let Some(tray) = &self.tray {
            tray.clear_session_dynamic(&self.app.id);
        }
        self.held = false;
        self.detached = false;
        self.deadline = None;
    }

    pub fn due(&mut self) -> bool {
        if self.app.runtime == AppRuntime::Static || !self.running() {
            return false;
        }
        let mut session = self.session.lock().unwrap();
        let held = session.held();
        if held {
            self.deadline = None;
        } else if self.held && self.detached {
            self.deadline =
                Some(Instant::now() + Duration::from_secs(self.app.grace_seconds.into()));
        }
        self.held = held;
        if self.deadline.is_some_and(|d| d <= Instant::now()) {
            session.reset();
            return true;
        }
        false
    }

    fn defer(&mut self) {
        self.deadline = Some(Instant::now() + Duration::from_secs(self.app.grace_seconds.into()));
    }

    pub async fn ensure(&mut self, nav: bool) -> Result<bool> {
        self.ensure_with_initial(nav, None).await
    }

    pub(crate) async fn ensure_with_initial(
        &mut self,
        nav: bool,
        initial: Option<LaunchPayload>,
    ) -> Result<bool> {
        if self.app.runtime == AppRuntime::Static {
            return Ok(true);
        }
        if let Some((child, _)) = &mut self.child {
            if let Some(status) = child.try_wait()? {
                if nav {
                    self.last_exit_code = status.code();
                    self.clear_runtime_state();
                } else {
                    self.handle_child_exit(status);
                }
            } else {
                if nav && self.deadline.is_some() {
                    self.defer();
                }
                return Ok(true);
            }
        }
        if !nav {
            return Ok(false);
        }
        if Instant::now() < self.retry {
            return Err("startup cooldown".into());
        }
        self.endpoint.prepare()?;
        if self.runtime_dir.is_some() || !self.app.permissions.is_empty() {
            let dir = self
                .runtime_dir
                .clone()
                .ok_or("missing approval directory")?;
            let app = self.app.clone();
            let (permissions, scope) = tokio::task::spawn_blocking(move || {
                let permissions = if app.permissions.is_empty() {
                    Vec::new()
                } else {
                    crate::approvals::effective(&crate::approvals::read(&dir), &app)
                };
                // A running app may request its first secrets grant later. Bind the
                // namespace now, before the executable on disk can change.
                let scope = crate::approvals::secret_scope(&dir, &app).ok();
                (permissions, scope)
            })
            .await?;
            if permissions.len() != self.app.permissions.len() {
                eprintln!(
                    "{}: some requested permissions are not approved",
                    self.app.id
                );
            }
            let mut session = self.session.lock().unwrap();
            session.secret_scope = scope;
            session.permissions = permissions;
        }
        let credential = token()?;
        let instance_id = token()?;
        self.service_token = token()?;

        let mut cmd = match self.app.runtime {
            AppRuntime::Process => {
                let mut cmd = Command::new(&self.app.argv[0]);
                cmd.args(self.app.argv[1..].iter().map(|a| self.endpoint.expand(a)))
                    .env("AKBUZAT_API", &self.api_url)
                    .env("AKBUZAT_APP_ID", &self.app.id)
                    .env("AKBUZAT_INSTANCE_ID", &self.app.id)
                    .env("AKBUZAT_TOKEN", &credential)
                    .env("AKBUZAT_SERVICE_TOKEN", &self.service_token)
                    .env_remove("AKBUZAT_RUNTIME")
                    .current_dir(&self.app.cwd)
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .kill_on_drop(true);
                if let Some(d) = &self.domains {
                    cmd.env("AKBUZAT_APP_DOMAINS", d.pattern_strings().join(","));
                    if let Some(url) = d.primary_url("/") {
                        cmd.env("AKBUZAT_APP_URL", url.trim_end_matches('/'));
                    }
                }
                for (k, v) in &self.app.env {
                    cmd.env(k, self.endpoint.expand(v));
                }
                cmd
            }
            AppRuntime::Docker | AppRuntime::Podman => {
                let spec = self
                    .app
                    .container
                    .as_ref()
                    .ok_or("missing container configuration")?;
                let (cmd, name) = container::build_oci_run_command(
                    &self.app,
                    spec,
                    &self.endpoint,
                    self.domains.as_ref(),
                    &self.runtime_tag,
                    &credential,
                    &self.service_token,
                    self.container_api_bridge_port,
                )?;
                container::remove_stale_oci_container(self.app.runtime, &name).await;
                self.active_container = Some(name);
                cmd
            }
            AppRuntime::Compose => {
                let spec = self
                    .app
                    .compose
                    .as_ref()
                    .ok_or("missing compose configuration")?;
                let (cmd, project) = container::build_compose_up_command(
                    &self.app,
                    spec,
                    &self.endpoint,
                    self.domains.as_ref(),
                    &self.runtime_tag,
                    &credential,
                    &self.service_token,
                    self.container_api_bridge_port,
                )?;
                self.active_compose_project = Some(project);
                cmd
            }
            AppRuntime::Static => return Ok(true),
        };

        let (mut child, group) = platform::spawn(&mut cmd)?;
        if let Some(stdout) = child.stdout.take() {
            spawn_stream_reader(
                stdout,
                "stdout",
                self.app.id.clone(),
                self.logs.clone(),
                self.events.clone(),
            );
        }
        if let Some(stderr) = child.stderr.take() {
            spawn_stream_reader(
                stderr,
                "stderr",
                self.app.id.clone(),
                self.logs.clone(),
                self.events.clone(),
            );
        }
        eprintln!(
            "starting {} (runtime={}) pid={:?}",
            self.app.id,
            self.app.runtime.as_str(),
            child.id()
        );
        {
            let mut session = self.session.lock().unwrap();
            session.token = Some(credential);
            session.launch.mark_started(instance_id, initial);
        }
        self.child = Some((child, group));

        let start_timeout = Duration::from_secs(self.app.start_timeout_seconds);
        match timeout(start_timeout, self.ready()).await {
            Ok(Ok(())) => {
                self.desired_running = true;
                self.started_at = Some(Instant::now());
                self.next_restart_at = None;
                self.restart_exhausted = false;
                self.last_error = None;
                self.emit_lifecycle_event("running");
                Ok(true)
            }
            result => {
                let err_msg = match &result {
                    Ok(Err(e)) => e.to_string(),
                    Err(_) => format!(
                        "startup timed out after {}s",
                        self.app.start_timeout_seconds
                    ),
                    Ok(Ok(())) => unreachable!(),
                };
                self.stop().await;
                self.last_error = Some(err_msg);
                self.retry = Instant::now() + Duration::from_secs(2);
                result??;
                unreachable!()
            }
        }
    }

    async fn ready(&mut self) -> Result<()> {
        let mode = self.app.resolved_ready_check();
        if mode == ReadyCheck::None {
            sleep(Duration::from_millis(50)).await;
            if let Some(status) = self.child.as_mut().unwrap().0.try_wait()? {
                return Err(format!("exited: {status}").into());
            }
            return Ok(());
        }
        let host_header = self
            .domains
            .as_ref()
            .map(|d| d.healthcheck_host_header())
            .unwrap_or_else(|| "localhost".to_owned());
        loop {
            if let Some(status) = self.child.as_mut().unwrap().0.try_wait()? {
                return Err(format!("exited: {status}").into());
            }
            if let Ok(mut conn) = self.endpoint.connect().await {
                if mode == ReadyCheck::Tcp {
                    return Ok(());
                }
                let req = format!(
                    "GET {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
                    self.app.ready_path, host_header
                );
                if conn.write_all(req.as_bytes()).await.is_ok() {
                    let mut status = [0; 12];
                    if conn.read_exact(&mut status).await.is_ok()
                        && status.starts_with(b"HTTP/1.")
                        && status[8..10] == *b" 2"
                    {
                        return Ok(());
                    }
                }
            }
            sleep(Duration::from_millis(100)).await;
        }
    }

    pub async fn stop(&mut self) {
        self.desired_running = false;
        self.next_restart_at = None;
        self.restart_exhausted = false;
        self.started_at = None;
        self.session.lock().unwrap().reset();
        if let Some(tray) = &self.tray {
            tray.clear_session_dynamic(&self.app.id);
        }
        self.held = false;
        self.detached = false;
        self.deadline = None;

        let container_name = self.active_container.take();
        let compose_project = self.active_compose_project.take();
        let stop_timeout = Duration::from_secs(self.app.stop_timeout_seconds);

        if let Some(name) = container_name {
            eprintln!("stopping container {} ({name})", self.app.id);
            container::stop_oci_container(self.app.runtime, &name, self.app.stop_timeout_seconds)
                .await;
        } else if let (Some(project), Some(compose)) = (compose_project, self.app.compose.clone()) {
            eprintln!("stopping compose stack {} ({project})", self.app.id);
            container::stop_compose_stack(
                &self.app,
                &compose,
                &project,
                self.app.stop_timeout_seconds,
            )
            .await;
        }

        if let Some((mut child, group)) = self.child.take() {
            eprintln!("stopping {}", self.app.id);
            group.stop(&mut child, stop_timeout).await;
            self.endpoint.cleanup();
        }
    }
}

/// Ensures `id` and all of its transitive `depends_on` dependencies are started in topological order.
pub async fn ensure_with_deps(reg: &Registry, id: &str, nav: bool) -> Result<bool> {
    if nav && !ensure_dependencies(reg, id).await? {
        return Ok(false);
    }
    let instance = reg
        .read()
        .unwrap()
        .get(id)
        .cloned()
        .ok_or_else(|| format!("unknown app '{id}'"))?;
    let mut app = instance.lock().await;
    app.ensure(nav).await
}

pub(crate) async fn ensure_dependencies(reg: &Registry, id: &str) -> Result<bool> {
    // Collect dependency chain in topological start order (dependencies first).
    let mut order = Vec::new();
    let mut visited = HashSet::new();
    let mut stack = vec![(id.to_owned(), false)];
    while let Some((curr, expanded)) = stack.pop() {
        if expanded {
            order.push(curr);
            continue;
        }
        if !visited.insert(curr.clone()) {
            continue;
        }
        stack.push((curr.clone(), true));
        let deps = {
            let entry = reg.read().unwrap().get(&curr).cloned();
            match entry {
                Some(inst) => inst.lock().await.app.depends_on.clone(),
                None => return Err(format!("unknown dependency '{curr}'").into()),
            }
        };
        for dep in deps.into_iter().rev() {
            if !visited.contains(&dep) {
                stack.push((dep, false));
            }
        }
    }

    for dep_id in order.iter().filter(|dep| dep.as_str() != id) {
        let entry = {
            let map = reg.read().unwrap();
            map.get(dep_id).cloned()
        }
        .ok_or_else(|| format!("unknown app '{dep_id}'"))?;
        let mut app = entry.lock().await;
        let ok = app.ensure(true).await?;
        if !ok {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Returns all apps ordered so dependents are stopped before their dependencies.
pub async fn shutdown_order(reg: &Registry) -> Vec<(String, Arc<Mutex<Instance>>)> {
    let entries: Vec<(String, Arc<Mutex<Instance>>)> = {
        let map = reg.read().unwrap();
        map.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    };
    let mut deps_map: HashMap<String, Vec<String>> = HashMap::new();
    let mut by_id: HashMap<String, Arc<Mutex<Instance>>> = HashMap::new();
    for (id, inst) in entries {
        let deps = inst.lock().await.app.depends_on.clone();
        deps_map.insert(id.clone(), deps);
        by_id.insert(id, inst);
    }

    // Topological order: dependencies first, dependents last.
    let mut topo = Vec::with_capacity(by_id.len());
    let mut visited = HashSet::new();
    let mut ids: Vec<String> = by_id.keys().cloned().collect();
    ids.sort();
    for root in ids {
        if visited.contains(&root) {
            continue;
        }
        let mut stack = vec![(root, false)];
        while let Some((curr, expanded)) = stack.pop() {
            if expanded {
                topo.push(curr);
                continue;
            }
            if !visited.insert(curr.clone()) {
                continue;
            }
            stack.push((curr.clone(), true));
            if let Some(deps) = deps_map.get(&curr) {
                for dep in deps.iter().rev() {
                    if by_id.contains_key(dep) && !visited.contains(dep) {
                        stack.push((dep.clone(), false));
                    }
                }
            }
        }
    }
    // Reverse so dependents stop first and dependencies stop last.
    topo.reverse();
    topo.into_iter()
        .filter_map(|id| by_id.remove(&id).map(|inst| (id, inst)))
        .collect()
}

/// Performs a single supervised restart attempt for an app whose `restart_due()` fired.
pub async fn supervise_restart(reg: &Registry, id: &str) {
    let instance = {
        let map = reg.read().unwrap();
        map.get(id).cloned()
    };
    let Some(instance) = instance else { return };
    {
        let mut guard = instance.lock().await;
        if guard.running() {
            return;
        }
        guard.record_restart_attempt();
        guard.clear_cooldown();
    }
    if let Err(err) = ensure_with_deps(reg, id, true).await {
        eprintln!("supervised restart of {id} failed: {err}");
        let mut guard = instance.lock().await;
        guard.record_restart_failure(&err.to_string());
    }
}

/// Returns true if any currently running app lists `id` in its `depends_on`.
pub async fn has_running_dependent(reg: &Registry, id: &str) -> bool {
    let entries: Vec<(String, Arc<Mutex<Instance>>)> = {
        let map = reg.read().unwrap();
        map.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    };
    for (other_id, inst) in entries {
        if other_id == id {
            continue;
        }
        if let Ok(mut guard) = inst.try_lock() {
            let active = if guard.app.runtime == AppRuntime::Static {
                guard.present
            } else {
                guard.running()
            };
            if guard.app.depends_on.iter().any(|d| d == id) && active {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Transport;

    async fn lifecycle(transport: Transport, placeholder: &str) -> Result<()> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let app: AppConfig = toml::from_str(&format!(
            r#"
            id = "demo"
            argv = ["node", {:?}, {:?}]
            cwd = {:?}
            lifetime = "tabs"
            grace_seconds = 5
            transport = {:?}
            "#,
            root.join("examples/demo-app/server.mjs").to_string_lossy(),
            placeholder,
            root.to_string_lossy(),
            transport.as_str(),
        ))?;
        let endpoint = Endpoint::new(
            transport,
            &app.argv,
            &std::env::temp_dir(),
            std::process::id() as usize,
        )?;
        let domains = AppDomains::default_for_app(&app.id);
        let mut instance = Instance::new(app, endpoint, Some(domains));
        for _ in 0..2 {
            assert!(!instance.ensure(false).await?);
            assert!(instance.ensure(true).await?);
            let pid = instance.child.as_ref().unwrap().0.id();
            assert!(instance.ensure(false).await?);
            assert_eq!(instance.child.as_ref().unwrap().0.id(), pid);
            instance.observe(true);
            instance.observe(false);
            assert!(instance.deadline.is_some());
            instance.observe(true);
            assert!(instance.deadline.is_none());
            instance.stop().await;
        }
        Ok(())
    }

    #[tokio::test]
    async fn tcp_lifecycle() -> Result<()> {
        lifecycle(Transport::Tcp, "{port}").await
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn socket_lifecycle() -> Result<()> {
        lifecycle(Transport::Unix, "{socket}").await
    }

    #[tokio::test]
    async fn none_transport_captures_logs() -> Result<()> {
        let app: AppConfig = toml::from_str(
            r#"
            id = "worker"
            argv = ["sh", "-c", "echo hello-akbuzat; sleep 5"]
            cwd = "."
            lifetime = "manual"
            grace_seconds = 5
            transport = "none"
            ready_check = "none"
            "#,
        )?;
        let endpoint = Endpoint::new_for_app(&app, &std::env::temp_dir(), 99)?;
        let mut instance = Instance::new(app, endpoint, None);
        assert!(instance.ensure(true).await?);
        sleep(Duration::from_millis(150)).await;
        let lines = instance.logs.tail(10);
        assert!(lines.iter().any(|l| l.line.contains("hello-akbuzat")));
        instance.stop().await;
        Ok(())
    }

    #[tokio::test]
    async fn restart_on_failure_and_max_restarts_supervision() -> Result<()> {
        let app: AppConfig = toml::from_str(
            r#"
            id = "flaky"
            argv = ["node", "-e", "setTimeout(() => process.exit(1), 150)"]
            cwd = "."
            lifetime = "manual"
            grace_seconds = 5
            transport = "none"
            ready_check = "none"
            restart = "on-failure"
            restart_delay_seconds = 1
            max_restarts = 1
            "#,
        )?;
        let endpoint = Endpoint::new_for_app(&app, &std::env::temp_dir(), 100)?;
        let inst = Arc::new(Mutex::new(Instance::new(app, endpoint, None)));
        let reg = new_registry(HashMap::from([("flaky".to_owned(), inst.clone())]));

        assert!(inst.lock().await.ensure(true).await?);
        // Wait for the first exit to be noticed.
        sleep(Duration::from_millis(400)).await;
        {
            let mut guard = inst.lock().await;
            assert!(!guard.running());
            let snap = guard.supervision();
            assert_eq!(snap.last_exit_code, Some(1));
            assert!(snap.restart_pending);
            assert!(!snap.restart_exhausted);
        }

        // Wait for 1s backoff and trigger supervised restart.
        sleep(Duration::from_millis(1100)).await;
        assert!(inst.lock().await.restart_due());
        supervise_restart(&reg, "flaky").await;
        assert_eq!(inst.lock().await.supervision().restarts, 1);

        // Wait for the second exit: max_restarts = 1 should now be exhausted.
        sleep(Duration::from_millis(400)).await;
        {
            let mut guard = inst.lock().await;
            assert!(!guard.running());
            let snap = guard.supervision();
            assert!(!snap.restart_pending);
            assert!(snap.restart_exhausted);
        }
        Ok(())
    }

    #[tokio::test]
    async fn restart_on_failure_does_not_restart_clean_exit_but_always_does() -> Result<()> {
        let app_on_fail: AppConfig = toml::from_str(
            r#"
            id = "clean-once"
            argv = ["node", "-e", "setTimeout(() => process.exit(0), 120)"]
            cwd = "."
            lifetime = "manual"
            transport = "none"
            ready_check = "none"
            restart = "on-failure"
            restart_delay_seconds = 1
            "#,
        )?;
        let ep1 = Endpoint::new_for_app(&app_on_fail, &std::env::temp_dir(), 101)?;
        let mut inst1 = Instance::new(app_on_fail, ep1, None);
        assert!(inst1.ensure(true).await?);
        sleep(Duration::from_millis(350)).await;
        assert!(!inst1.running());
        assert_eq!(inst1.supervision().last_exit_code, Some(0));
        assert!(!inst1.supervision().restart_pending);

        let app_always: AppConfig = toml::from_str(
            r#"
            id = "always-up"
            argv = ["node", "-e", "setTimeout(() => process.exit(0), 120)"]
            cwd = "."
            lifetime = "manual"
            transport = "none"
            ready_check = "none"
            restart = "always"
            restart_delay_seconds = 1
            "#,
        )?;
        let ep2 = Endpoint::new_for_app(&app_always, &std::env::temp_dir(), 102)?;
        let mut inst2 = Instance::new(app_always, ep2, None);
        assert!(inst2.ensure(true).await?);
        sleep(Duration::from_millis(350)).await;
        assert!(!inst2.running());
        assert!(inst2.supervision().restart_pending);
        inst2.stop().await;
        assert!(!inst2.supervision().restart_pending);
        Ok(())
    }

    #[tokio::test]
    async fn static_app_is_always_running_and_respects_tab_presence_for_dependents() -> Result<()> {
        let api_app: AppConfig = toml::from_str(
            r#"
            id = "api"
            argv = ["sh", "-c", "sleep 5"]
            transport = "none"
            ready_check = "none"
            lifetime = "tabs"
            "#,
        )?;
        let spa_app: AppConfig = toml::from_str(
            r#"
            id = "spa"
            runtime = "static"
            depends_on = ["api"]
            [static]
            root = "./dist"
            spa = true
            "#,
        )?;
        let api_ep = Endpoint::new_for_app(&api_app, &std::env::temp_dir(), 103)?;
        let spa_ep = Endpoint::new_for_app(&spa_app, &std::env::temp_dir(), 104)?;
        let api_inst = Arc::new(Mutex::new(Instance::new(api_app, api_ep, None)));
        let spa_inst = Arc::new(Mutex::new(Instance::new(
            spa_app,
            spa_ep,
            Some(AppDomains::default_for_app("spa")),
        )));
        let reg = new_registry(HashMap::from([
            ("api".to_owned(), api_inst.clone()),
            ("spa".to_owned(), spa_inst.clone()),
        ]));

        assert!(spa_inst.lock().await.running());
        assert!(spa_inst.lock().await.upstream()?.is_none());
        assert!(!spa_inst.lock().await.due());
        // Static dependent without an open tab must not block backend auto-stop.
        assert!(!has_running_dependent(&reg, "api").await);
        // Opening a tab on the static frontend holds its backend dependency.
        spa_inst.lock().await.observe(true);
        assert!(has_running_dependent(&reg, "api").await);
        spa_inst.lock().await.observe(false);
        assert!(!has_running_dependent(&reg, "api").await);

        // ensure_with_deps starts backend dependency when navigating to static frontend.
        assert!(ensure_with_deps(&reg, "spa", true).await?);
        assert!(api_inst.lock().await.running());
        api_inst.lock().await.stop().await;
        Ok(())
    }
}
