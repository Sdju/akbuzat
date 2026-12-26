//! Managed application/container process lifecycle, dependency startup, log capture,
//! health checking, and grace-period shutdown.

use crate::{
    config::{AppConfig, AppRuntime, Lifetime, ReadyCheck},
    platform,
    runtime::{
        container,
        endpoint::Endpoint,
        logs::{spawn_stream_reader, LogBuffer},
    },
    state::session::SharedSession,
    tray::TrayManager,
};
use akbuzat_core::{crypto::token, domain::AppDomains, Result};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    process::Stdio,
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
}

impl Instance {
    pub fn new(app: AppConfig, endpoint: Endpoint, domains: Option<AppDomains>) -> Self {
        let session = SharedSession::default();
        session.lock().unwrap().permissions = app.permissions.clone();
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
        }
    }

    pub fn upstream(&self) -> Result<Option<String>> {
        self.endpoint.upstream()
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

    pub fn running(&mut self) -> bool {
        if let Some((child, _)) = &mut self.child {
            if matches!(child.try_wait(), Ok(Some(_))) {
                self.clear();
            }
        }
        self.child.is_some()
    }

    fn clear(&mut self) {
        self.child = None;
        self.active_container = None;
        self.active_compose_project = None;
        self.session.lock().unwrap().reset();
        if let Some(tray) = &self.tray {
            tray.clear_session_dynamic(&self.app.id);
        }
        self.held = false;
        self.detached = false;
        self.deadline = None;
    }

    pub fn due(&mut self) -> bool {
        if !self.running() {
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
        if let Some((child, _)) = &mut self.child {
            if child.try_wait()?.is_none() {
                if nav && self.deadline.is_some() {
                    self.defer();
                }
                return Ok(true);
            }
            self.clear();
        }
        if !nav {
            return Ok(false);
        }
        if Instant::now() < self.retry {
            return Err("startup cooldown".into());
        }
        self.endpoint.prepare()?;
        let credential = token()?;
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
        self.session.lock().unwrap().token = Some(credential);
        self.child = Some((child, group));

        let start_timeout = Duration::from_secs(self.app.start_timeout_seconds);
        match timeout(start_timeout, self.ready()).await {
            Ok(Ok(())) => Ok(true),
            result => {
                self.stop().await;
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
    let instance = {
        let map = reg.read().unwrap();
        map.get(id).cloned()
    }
    .ok_or_else(|| format!("unknown app '{id}'"))?;

    if !nav {
        let mut app = instance.lock().await;
        return app.ensure(false).await;
    }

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

    for dep_id in &order {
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
            if guard.app.depends_on.iter().any(|d| d == id) && guard.running() {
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
}
