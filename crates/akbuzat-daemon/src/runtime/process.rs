//! Managed application process lifecycle, health checking, and grace-period shutdown.

use crate::{
    config::{AppConfig, Lifetime},
    platform,
    runtime::endpoint::Endpoint,
    state::session::SharedSession,
    tray::TrayManager,
};
use akbuzat_core::{crypto::token, domain::AppDomains, Result};
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
    sync::Mutex,
    time::{sleep, timeout, Instant},
};

pub type Registry = Arc<HashMap<String, Arc<Mutex<Instance>>>>;

pub struct Instance {
    app: AppConfig,
    pub domains: AppDomains,
    pub session: SharedSession,
    pub tray: Option<Arc<TrayManager>>,
    pub api_url: String,
    pub endpoint_for_service: Option<String>,
    pub service_token: String,
    held: bool,
    detached: bool,
    endpoint: Endpoint,
    child: Option<(Child, platform::Group)>,
    present: bool,
    pub deadline: Option<Instant>,
    retry: Instant,
}

impl Instance {
    pub fn new(app: AppConfig, endpoint: Endpoint, domains: AppDomains) -> Self {
        let session = SharedSession::default();
        session.lock().unwrap().permissions = app.permissions.clone();
        let endpoint_for_service = endpoint.http_base_url();
        Self {
            domains,
            session,
            tray: None,
            api_url: String::new(),
            endpoint_for_service,
            service_token: String::new(),
            held: false,
            detached: false,
            app,
            endpoint,
            child: None,
            present: false,
            deadline: None,
            retry: Instant::now(),
        }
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
        let mut cmd = Command::new(&self.app.argv[0]);
        cmd.args(self.app.argv[1..].iter().map(|a| self.endpoint.expand(a)))
            .env("AKBUZAT_API", &self.api_url)
            .env("AKBUZAT_APP_ID", &self.app.id)
            .env("AKBUZAT_INSTANCE_ID", &self.app.id)
            .env(
                "AKBUZAT_APP_DOMAINS",
                self.domains.pattern_strings().join(","),
            )
            .env("AKBUZAT_TOKEN", &credential)
            .env("AKBUZAT_SERVICE_TOKEN", &self.service_token)
            .env_remove("AKBUZAT_RUNTIME")
            .current_dir(&self.app.cwd)
            .kill_on_drop(true);
        if let Some(url) = self.domains.primary_url("/") {
            cmd.env("AKBUZAT_APP_URL", url.trim_end_matches('/'));
        }
        let (child, group) = platform::spawn(&mut cmd)?;
        eprintln!("starting {} pid={:?}", self.app.id, child.id());
        self.session.lock().unwrap().token = Some(credential);
        self.child = Some((child, group));
        match timeout(Duration::from_secs(20), self.ready()).await {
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
        loop {
            if let Some(status) = self.child.as_mut().unwrap().0.try_wait()? {
                return Err(format!("exited: {status}").into());
            }
            if let Ok(mut conn) = self.endpoint.connect().await {
                let req = format!(
                    "GET /healthz HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
                    self.domains.healthcheck_host_header()
                );
                conn.write_all(req.as_bytes()).await?;
                let mut status = [0; 12];
                conn.read_exact(&mut status).await?;
                if status.starts_with(b"HTTP/1.") && status[8..10] == *b" 2" {
                    return Ok(());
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
        if let Some((mut child, group)) = self.child.take() {
            eprintln!("stopping {}", self.app.id);
            group.stop(&mut child).await;
            self.endpoint.cleanup();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Transport;

    async fn lifecycle(transport: Transport, placeholder: &str) -> Result<()> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let app = AppConfig {
            id: "demo".into(),
            permissions: vec![],
            argv: vec![
                "node".into(),
                root.join("examples/demo-app/server.mjs")
                    .to_string_lossy()
                    .into_owned(),
                placeholder.into(),
            ],
            cwd: root,
            lifetime: Lifetime::Tabs,
            grace_seconds: 5,
            transport: Some(transport),
            tray: None,
            domain: None,
            aliases: vec![],
            wildcard: false,
        };
        let endpoint = Endpoint::new(
            transport,
            &app.argv,
            &std::env::temp_dir(),
            std::process::id() as usize,
        )?;
        let domains = AppDomains::default_for_app(&app.id);
        let mut instance = Instance::new(app, endpoint, domains);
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
}
