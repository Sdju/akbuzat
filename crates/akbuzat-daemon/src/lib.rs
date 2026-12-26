//! Akbuzat daemon: process supervisor, Caddy reverse-proxy orchestrator, RPC API, and Web UI server.

pub mod api;
pub mod config;
pub mod control;
pub mod platform;
pub mod runtime;
pub mod state;
pub mod tray;

use crate::{
    config::Config,
    runtime::{
        auth, bridge,
        caddy::Caddyfile,
        endpoint::Endpoint,
        process::{Instance, Registry},
    },
};
use akbuzat_core::{id::is_valid_app_id, Result};
use std::{collections::HashMap, fs, future::IntoFuture, path::Path, sync::Arc, time::Duration};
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

pub async fn serve(dir: &Path) -> Result<()> {
    let dir = dir.canonicalize()?;
    let _lock = platform::lock(&dir)?;
    let _ = fs::write(
        dir.join(control::PID_FILE),
        format!("{}\n", std::process::id()),
    );
    let (auth_listener, tabs, auth_address, secret) = platform::listeners(&dir).await?;
    let config = Config::load(Path::new("akbuzat.toml"))?;
    let domains = config.resolve_domains()?;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let url = format!("http://{addr}/api/v1/rpc");

    let mut caddy = Caddyfile::with_domains(
        addr,
        auth_address,
        &secret,
        domains.base.clone(),
        domains.port,
        domains.api_hosts.clone(),
        domains.ui_hosts.clone(),
    );
    let mut apps = HashMap::new();
    let mut sessions = HashMap::new();
    let mut tray_specs = Vec::new();

    for (i, app) in config.apps.into_iter().enumerate() {
        let id = &app.id;
        if !is_valid_app_id(id)
            || apps.contains_key(id)
            || app.argv.is_empty()
            || app.grace_seconds == 0
        {
            return Err(format!("invalid or duplicate app {id}").into());
        }
        if let Some(spec) = &app.tray {
            spec.validate()
                .map_err(|err| format!("invalid tray config for {id}: {err}"))?;
        }
        let app_domains = domains
            .apps
            .get(id)
            .cloned()
            .ok_or_else(|| format!("missing resolved domains for {id}"))?;
        let transport = app.resolved_transport();
        let endpoint = Endpoint::new(transport, &app.argv, &dir, i)?;
        let upstream = endpoint.upstream()?;
        caddy.add_app_with_domains(id, &upstream, app_domains.patterns.clone());

        let key = id.clone();
        tray_specs.push((key.clone(), app.cwd.clone(), app.tray.clone()));
        let mut instance = Instance::new(app, endpoint, app_domains);
        instance.api_url = url.clone();
        sessions.insert(key.clone(), instance.session.clone());
        apps.insert(key, Arc::new(Mutex::new(instance)));
    }
    if apps.is_empty() {
        return Err("no apps".into());
    }

    let (tray_backend, tray_rx) = tray::create_backend(&dir, config.tray.enabled);
    let tray = tray::TrayManager::new(&tray_specs, tray_backend);
    for entry in apps.values() {
        entry.lock().await.tray = Some(tray.clone());
    }

    let reg: Registry = Arc::new(apps);
    let (router_api, events) = api::router(
        reg.clone(),
        sessions,
        config.services,
        tray.clone(),
        domains.allowed_ui_hosts(),
        &dir,
        &url,
    )?;
    tokio::spawn(tray::dispatch_events(
        tray.clone(),
        reg.clone(),
        events,
        tray_rx,
    ));
    let rpc = axum::serve(listener, router_api).into_future();
    tokio::pin!(rpc);

    let mut proxy = caddy.spawn(&dir)?;
    let auth = axum::serve(auth_listener, auth::router(reg.clone(), secret.clone())).into_future();
    let updates = bridge::serve_snapshots(reg.clone(), domains, tabs, secret);
    let shutdown = platform::shutdown();
    tokio::pin!(auth, updates, shutdown);

    let mut tick = tokio::time::interval(Duration::from_millis(250));
    let outcome: Result<()> = loop {
        tokio::select! {
            result = &mut shutdown => break result.map_err(Into::into),
            result = proxy.wait() => break Err(format!("caddy exited {result:?}").into()),
            result = &mut rpc => break result.map_err(Into::into),
            result = &mut auth => break result.map_err(Into::into),
            result = &mut updates => break result,
            _ = tick.tick() => for entry in reg.values() {
                if let Ok(mut app) = entry.clone().try_lock_owned() {
                    if app.due() {
                        tokio::spawn(async move { app.stop().await });
                    }
                }
            }
        }
    };

    tray.shutdown();
    let _ = proxy.kill().await;
    for entry in reg.values() {
        entry.lock().await.stop().await;
    }
    let _ = fs::remove_file(dir.join("client.json"));
    let _ = fs::remove_file(dir.join(control::PID_FILE));
    platform::cleanup(&dir);
    outcome
}
