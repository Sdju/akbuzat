//! Akbuzat daemon: process/container supervisor, Caddy reverse-proxy orchestrator, RPC API, and Web UI server.

pub mod api;
pub mod approvals;
pub mod config;
pub mod control;
pub mod platform;
pub mod runtime;
pub mod state;
pub mod tray;

use crate::{
    api::RuntimeControl,
    config::Config,
    runtime::{
        auth,
        autostart::AutostartManager,
        bridge,
        caddy::Caddyfile,
        container,
        endpoint::Endpoint,
        process::{
            has_running_dependent, new_registry, shutdown_order, supervise_restart, Instance,
        },
    },
};
use akbuzat_core::Result;
use std::{
    collections::HashMap,
    fs,
    future::IntoFuture,
    net::TcpListener as StdTcpListener,
    path::{Path, PathBuf},
    sync::{atomic::AtomicUsize, Arc, RwLock},
    time::Duration,
};
use tokio::sync::Mutex;

pub fn run_native_host(dir: &Path) -> Result<()> {
    bridge::forward(dir)
}

pub async fn trust_ca(dir: &Path) -> Result<()> {
    runtime::caddy::trust(dir).await
}

pub async fn untrust_ca(dir: &Path) -> Result<()> {
    runtime::caddy::untrust(dir).await
}

fn reserve_ephemeral_loopback_addr() -> Result<std::net::SocketAddr> {
    let listener = StdTcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    drop(listener);
    Ok(addr)
}

#[derive(Debug, Default, Clone, Copy)]
pub struct ServeOptions {
    pub no_autostart: bool,
}

pub async fn serve(dir: &Path) -> Result<()> {
    serve_with_options(dir, ServeOptions::default()).await
}

pub async fn serve_with_options(dir: &Path, options: ServeOptions) -> Result<()> {
    let dir = dir.canonicalize()?;
    let _lock = platform::lock(&dir)?;
    let _ = fs::write(
        dir.join(control::PID_FILE),
        format!("{}\n", std::process::id()),
    );

    let runtime_tag = container::runtime_tag(&dir);
    let (auth_listener, tabs, auth_address, secret) = platform::listeners(&dir).await?;
    let config_path = PathBuf::from("akbuzat.toml");
    let config_base_dir = config_path
        .canonicalize()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));
    let config = Config::load(&config_path)?;
    let domains = config.validate()?;

    if config.apps.iter().any(|a| {
        matches!(
            a.runtime,
            config::AppRuntime::Docker | config::AppRuntime::Podman
        )
    }) {
        container::reconcile_orphans(&runtime_tag).await;
    }

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let url = format!("http://{addr}/api/v1/rpc");

    // Secondary Bearer-token-only RPC listener for containers with `api_access = true`.
    let bridge_listener = tokio::net::TcpListener::bind("0.0.0.0:0").await.ok();
    let bridge_port = bridge_listener
        .as_ref()
        .and_then(|l| l.local_addr().ok())
        .map(|a| a.port());

    let caddy_admin_addr = reserve_ephemeral_loopback_addr()?;
    let mut caddy = Caddyfile::with_domains(
        addr,
        auth_address.clone(),
        &secret,
        domains.base.clone(),
        domains.port,
        domains.api_hosts.clone(),
        domains.ui_hosts.clone(),
    )
    .with_admin_addr(caddy_admin_addr);

    let mut apps = HashMap::new();
    let mut sessions = HashMap::new();
    let mut tray_specs = Vec::new();
    let initial_app_count = config.apps.len();

    for (i, app) in config.apps.iter().cloned().enumerate() {
        let id = app.id.clone();
        let app_domains = domains.apps.get(&id).cloned();
        let endpoint = Endpoint::new_for_app(&app, &dir, i)?;
        let upstream = endpoint.upstream()?;
        caddy.register_app(
            &app,
            upstream.as_deref(),
            app_domains.as_ref(),
            &config_base_dir,
        );

        tray_specs.push((id.clone(), app.cwd.clone(), app.tray.clone()));
        let mut instance = Instance::new(app, endpoint, app_domains);
        instance.runtime_dir = Some(dir.clone());
        instance.api_url = url.clone();
        instance.container_api_bridge_port = bridge_port;
        instance.runtime_tag = runtime_tag.clone();
        sessions.insert(id.clone(), instance.session.clone());
        apps.insert(id, Arc::new(Mutex::new(instance)));
    }

    let (tray_backend, tray_rx) = tray::create_backend(&dir, config.tray.enabled);
    let tray = tray::TrayManager::new(&tray_specs, tray_backend);
    let autostart_disabled = options.no_autostart || AutostartManager::is_disabled_by_env();
    let autostart = AutostartManager::new(config.autostart.clone(), autostart_disabled);

    let shared_domains = Arc::new(RwLock::new(domains.clone()));
    let control = Arc::new(RuntimeControl {
        config_path,
        runtime_dir: dir.clone(),
        runtime_tag: runtime_tag.clone(),
        api_url: url.clone(),
        api_addr: addr,
        caddy_admin_addr: Some(caddy_admin_addr),
        auth_address,
        auth_secret: secret.clone(),
        container_api_bridge_port: bridge_port,
        config: RwLock::new(config.clone()),
        domains: shared_domains.clone(),
        next_endpoint_index: AtomicUsize::new(initial_app_count),
    });

    let reg = new_registry(apps);
    let operator = akbuzat_credentials::Operator {
        url: url.clone(),
        token: akbuzat_core::crypto::token()?,
    };
    let _published = operator.publish(&dir)?;
    let bundle = api::router(
        reg.clone(),
        sessions,
        config.services,
        tray.clone(),
        autostart.clone(),
        domains.allowed_ui_hosts(),
        Some(control),
        &dir,
        operator.token,
    )?;

    // Attach tray manager and live event bus (for log streaming & lifecycle events) to all initial instances.
    {
        let entries: Vec<_> = reg.read().unwrap().values().cloned().collect();
        for entry in entries {
            let mut guard = entry.lock().await;
            guard.tray = Some(tray.clone());
            guard.events = Some(bundle.events.clone());
        }
    }

    let events_bus = bundle.events.clone();
    tokio::spawn(tray::dispatch_events(
        tray.clone(),
        reg.clone(),
        bundle.events,
        tray_rx,
    ));

    if let Some(bridge_listener) = bridge_listener {
        let bridge_router = bundle.container_rpc_router;
        tokio::spawn(async move {
            let _ = axum::serve(bridge_listener, bridge_router).await;
        });
    }

    let rpc = axum::serve(listener, bundle.local_router).into_future();
    tokio::pin!(rpc);

    let mut proxy = caddy.spawn(&dir)?;
    let auth = axum::serve(auth_listener, auth::router(reg.clone(), secret.clone())).into_future();
    let updates = bridge::serve_snapshots(reg.clone(), shared_domains, tabs, secret);
    let shutdown = platform::shutdown();
    tokio::pin!(auth, updates, shutdown);

    // Kick off built-in autostart DAG asynchronously right after RPC, Caddy, and Tray are live.
    let boot = autostart
        .trigger(reg.clone(), Some(events_bus.clone()), false)
        .await;
    if boot.started {
        eprintln!("autostart queued: {}", boot.queued.join(", "));
    } else if let Some(reason) = boot.reason {
        if config.apps.iter().any(|a| a.autostart) {
            eprintln!("autostart skipped: {reason}");
        }
    }

    let mut tick = tokio::time::interval(Duration::from_millis(250));
    let outcome: Result<()> = loop {
        tokio::select! {
            result = &mut shutdown => break result.map_err(Into::into),
            result = proxy.wait() => break Err(format!("caddy exited {result:?}").into()),
            result = &mut rpc => break result.map_err(Into::into),
            result = &mut auth => break result.map_err(Into::into),
            result = &mut updates => break result,
            _ = tick.tick() => {
                let entries: Vec<_> = {
                    let map = reg.read().unwrap();
                    map.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
                };
                for (id, entry) in entries {
                    if let Ok(mut app) = entry.clone().try_lock_owned() {
                        if app.due() {
                            let reg_clone = reg.clone();
                            tokio::spawn(async move {
                                if !has_running_dependent(&reg_clone, &id).await {
                                    app.stop().await;
                                }
                            });
                        } else if app.restart_due() {
                            drop(app);
                            let reg_clone = reg.clone();
                            tokio::spawn(async move {
                                supervise_restart(&reg_clone, &id).await;
                            });
                        }
                    }
                }
            }
        }
    };

    autostart.cancel().await;
    bundle.shortcuts.shutdown().await;
    bundle.power.shutdown().await;
    tray.shutdown();
    let _ = proxy.kill().await;
    let mut had_containers = false;
    let entries = shutdown_order(&reg).await;
    for (_id, entry) in entries {
        let mut guard = entry.lock().await;
        if matches!(
            guard.app.runtime,
            config::AppRuntime::Docker | config::AppRuntime::Podman
        ) {
            had_containers = true;
        }
        guard.stop().await;
    }
    if had_containers {
        container::reconcile_orphans(&runtime_tag).await;
    }
    let _ = fs::remove_file(dir.join("client.json"));
    let _ = fs::remove_file(dir.join(control::PID_FILE));
    platform::cleanup(&dir);
    outcome
}
