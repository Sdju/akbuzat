//! Official Rust SDK (`akbuzat-sdk`) for integrating local web apps, services, and operator tools
//! with Akbuzat API v1.
//!
//! # Features
//! - Full coverage of all 33 JSON-RPC 2.0 methods (`api.*`, `self.*`, `apps.*`, `config.*`,
//!   `autostart.*`, `lifecycle.*`, `services.*`, `events.*`, `tray.*`, `clients.*`)
//! - Automatic environment & operator `client.json` credential discovery
//! - Background-renewing [`Lease`] handles with [`AkbuzatClient::with_hold`]
//! - WebSocket event subscriptions via [`EventSubscription`]
//! - HTTP and STDIO service provider routing with constant-time token verification ([`ServiceRouter`])

pub mod client;
pub mod env;
pub mod error;
pub mod events;
pub mod lifecycle;
pub mod service;
pub mod types;

pub use akbuzat_core::dialog::{
    FileFilter, OpenFilesRequest, OpenFilesResult, PickDirectoryRequest, PickDirectoryResult,
    SaveFileRequest, SaveFileResult,
};
pub use akbuzat_core::launch::{
    LaunchDispatchRequest, LaunchInfo, LaunchPayload, ProtocolRegistration, ProtocolStatus,
};
pub use akbuzat_core::metrics::{AppMetrics, MetricsSource};
pub use akbuzat_core::notification::{Notification, NotificationAction};
pub use akbuzat_core::power::{PowerGrant, PowerLeaseInfo};
pub use akbuzat_core::shell::{
    OpenExternalRequest, OpenPathRequest, ShowItemInFolderRequest, TrashItemRequest,
};
pub use akbuzat_core::shortcut::{ShortcutCapabilities, ShortcutFeatureSupport, ShortcutMode};
pub use akbuzat_core::storage::{AppFolder, UserFolder};
pub use akbuzat_core::system::{CapabilityStatus, SystemCapabilities, SystemInfo};
pub use akbuzat_core::window::{WindowConfig, WindowMode, WindowOpenOptions, WindowOpenResult};
pub use client::AkbuzatClient;
pub use env::{is_running_in_akbuzat, parse_app_endpoint, AkbuzatEnv, AppEndpoint, Credentials};
pub use error::{rpc_code, SdkError, SdkResult};
pub use events::EventSubscription;
pub use lifecycle::Lease;
pub use service::{
    verify_env_service_token, verify_service_token, ServiceHttpResponse, ServiceRouter,
};
pub use types::*;

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        extract::{
            ws::{Message, WebSocket, WebSocketUpgrade},
            State,
        },
        http::{HeaderMap, StatusCode},
        response::IntoResponse,
        routing::post,
        Json, Router,
    };
    use serde_json::{json, Value};
    use std::{
        collections::HashMap,
        sync::{
            atomic::{AtomicU32, Ordering},
            Arc, Mutex,
        },
        time::Duration,
    };
    use tokio::sync::broadcast;

    struct MockState {
        token: String,
        leases: Mutex<HashMap<String, (u64, u32)>>,
        lease_seq: AtomicU32,
        autostart_polls: AtomicU32,
        events: broadcast::Sender<Value>,
    }

    async fn mock_http(
        State(state): State<Arc<MockState>>,
        headers: HeaderMap,
        Json(req): Json<Value>,
    ) -> impl IntoResponse {
        let auth = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if auth != format!("Bearer {}", state.token) {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        let id = req["id"].clone();
        let method = req["method"].as_str().unwrap_or("");
        let params = &req["params"];

        let reply = match method {
            "api.methods" => Ok(json!(["api.methods", "self.get", "apps.list"])),
            "api.schema" => Ok(json!({ "version": 1, "methods": [] })),
            "self.get" => Ok(json!({
                "app": "myide",
                "admin": false,
                "permissions": ["lifecycle.hold", "tray.manage"]
            })),
            "permissions.query" => Ok(json!({
                "name": params["name"],
                "state": "prompt",
                "declared": false
            })),
            "permissions.request" => Ok(json!({
                "id": "req-1",
                "name": params["name"],
                "status": "pending"
            })),
            "storage.info" => Ok(json!({
                "app": "myide",
                "runtime": "process",
                "containerized": false,
                "appFolders": {
                    "data": "/tmp/ak/myide/data",
                    "config": "/tmp/ak/myide/config",
                    "cache": "/tmp/ak/myide/cache",
                    "logs": "/tmp/ak/myide/logs"
                },
                "userFolders": {
                    "downloads": "/home/u/Downloads",
                    "documents": "/home/u/Documents",
                    "desktop": null
                }
            })),
            "storage.getUserFolder" => Ok(json!(format!(
                "/home/u/{}",
                params["name"].as_str().unwrap_or("")
            ))),
            "storage.getAppFolder" => Ok(json!(format!(
                "/tmp/ak/myide/{}",
                params["name"].as_str().unwrap_or("")
            ))),
            "dialogs.pickDirectory" => Ok(json!({ "canceled": false, "path": "/tmp/project" })),
            "dialogs.openFiles" => {
                Ok(json!({ "canceled": false, "paths": ["/tmp/a.txt", "/tmp/b.txt"] }))
            }
            "dialogs.saveFile" => Ok(json!({ "canceled": false, "path": "/tmp/out.pdf" })),
            "shell.openExternal"
            | "shell.openPath"
            | "shell.showItemInFolder"
            | "shell.trashItem" => Ok(json!(true)),
            "launch.info" => Ok(json!({
                "app": params["app"].as_str().unwrap_or("myide"),
                "instanceId": params["app"].as_str().unwrap_or("myide"),
                "startedAt": 1700000000000u64,
                "protocols": ["projector"],
                "initial": {
                    "id": "launch-1",
                    "app": "myide",
                    "coldStart": true,
                    "receivedAt": 1700000000001u64,
                    "url": "projector://open?path=/tmp/demo"
                }
            })),
            "launch.isProtocolRegistered" => Ok(json!({
                "app": params["app"].as_str().unwrap_or("myide"),
                "scheme": params["scheme"],
                "registered": true
            })),
            "launch.registerProtocol" | "launch.unregisterProtocol" => Ok(json!({
                "id": params["id"],
                "scheme": params["scheme"],
                "registered": method == "launch.registerProtocol",
                "changed": true
            })),
            "launch.dispatch" => Ok(json!({
                "id": "launch-2",
                "app": params["id"],
                "coldStart": false,
                "openedBrowser": false
            })),
            "shortcuts.capabilities" => Ok(json!({
                "available": true,
                "backend": "kglobalaccel",
                "features": {
                    "register": true,
                    "hold": true,
                    "capture": false,
                    "mouse": false,
                    "scancodes": false
                }
            })),
            "shortcuts.list" => Ok(json!([{
                "app": "myide",
                "id": "dictate",
                "keys": "Ctrl+Alt+Space",
                "mode": "hold",
                "dynamic": true,
                "status": "active",
                "held": false
            }])),
            "shortcuts.register" | "shortcuts.unregister" => Ok(json!(true)),
            "system.info" => Ok(json!({
                "os": "linux",
                "arch": "x86_64",
                "locale": "ru-RU",
                "locales": ["ru-RU", "en-US"],
                "graphicalSession": true,
                "sessionType": "wayland",
                "desktop": "KDE"
            })),
            "system.capabilities" => Ok(json!({
                "graphicalSession": true,
                "capabilities": {
                    "storage": {
                        "available": true,
                        "osSupported": true,
                        "adapterAvailable": true,
                        "permitted": true,
                        "backend": "xdg-dirs",
                        "permissions": ["storage.appFolders", "storage.userFolders"],
                        "grantedPermissions": ["storage.appFolders"]
                    }
                }
            })),
            "apps.list" => Ok(json!(["myide", "postgres"])),
            "desktop.install" | "desktop.uninstall" => Ok(json!({
                "id": params["id"], "installed": method == "desktop.install", "changed": true
            })),
            "apps.open" => Ok(json!({
                "id": params["id"],
                "url": format!("https://myide.ak.localhost{}", params["path"].as_str().unwrap_or("/")),
                "mode": params["mode"].as_str().unwrap_or("tab"),
                "requestedMode": params["mode"].as_str().unwrap_or("tab"),
                "browser": "xdg-open",
                "fallback": false
            })),
            "windows.open" => Ok(json!({
                "id": params["app"].as_str().unwrap_or("myide"),
                "url": format!("https://myide.ak.localhost{}", params["path"].as_str().unwrap_or("/")),
                "mode": params["mode"].as_str().unwrap_or("app"),
                "requestedMode": params["mode"].as_str().unwrap_or("app"),
                "browser": "chromium",
                "fallback": false
            })),
            "apps.get" | "apps.start" | "apps.stop" => {
                let app_id = params["id"].as_str().unwrap_or("");
                if app_id == "missing" {
                    Err((rpc_code::NOT_FOUND, "unknown application"))
                } else {
                    Ok(json!({ "id": app_id, "running": method != "apps.stop" }))
                }
            }
            "apps.logs" => Ok(json!({
                "id": params["id"],
                "lines": [{ "seq": 1, "tsMs": 1000, "stream": "stdout", "line": "ready" }]
            })),
            "apps.metrics" => Ok(json!({
                "id": params["id"],
                "running": true,
                "runtime": "process",
                "available": true,
                "source": "procfs",
                "sampledAtMs": 1000,
                "intervalMs": 2000,
                "cpuPercent": 12.5,
                "memoryBytes": 16_777_216,
                "processCount": 2,
                "reason": null
            })),
            "apps.add" => Ok(json!({
                "id": params["config"]["id"],
                "added": true,
                "persisted": params["persist"].as_bool().unwrap_or(true)
            })),
            "apps.remove" => Ok(json!({
                "id": params["id"],
                "removed": true,
                "persisted": params["persist"].as_bool().unwrap_or(true)
            })),
            "config.reload" => Ok(json!({
                "reloaded": true,
                "added": [],
                "updated": ["myide"],
                "removed": []
            })),
            "autostart.status" => {
                let n = state.autostart_polls.fetch_add(1, Ordering::Relaxed);
                Ok(json!({
                    "enabled": true,
                    "running": n == 0,
                    "runId": 1,
                    "apps": []
                }))
            }
            "autostart.run" => Ok(json!({ "started": true, "runId": 2, "queued": ["postgres"] })),
            "autostart.set" => Ok(json!({
                "id": params["id"],
                "autostart": params["enabled"].as_bool().unwrap_or(true),
                "autostartOrder": params["order"].as_i64().unwrap_or(0),
                "autostartDelaySeconds": 0,
                "restart": params["restart"].as_str().unwrap_or("no"),
                "restartDelaySeconds": 2,
                "maxRestarts": params["maxRestarts"],
                "persisted": true
            })),
            "lifecycle.hold" => {
                let seq = state.lease_seq.fetch_add(1, Ordering::Relaxed) + 1;
                let lid = format!("lease-{seq}");
                let ttl = params["ttl"].as_u64().unwrap_or(60);
                state.leases.lock().unwrap().insert(lid.clone(), (ttl, 0));
                Ok(json!({ "id": lid, "ttl": ttl }))
            }
            "lifecycle.renew" => {
                let lid = params["id"].as_str().unwrap_or("");
                let mut map = state.leases.lock().unwrap();
                if let Some((ttl, renewals)) = map.get_mut(lid) {
                    *renewals += 1;
                    Ok(json!({ "id": lid, "ttl": *ttl }))
                } else {
                    Err((rpc_code::NOT_FOUND, "unknown or expired lease"))
                }
            }
            "lifecycle.release" => {
                let lid = params["id"].as_str().unwrap_or("");
                let removed = state.leases.lock().unwrap().remove(lid).is_some();
                if removed {
                    Ok(json!(true))
                } else {
                    Err((rpc_code::NOT_FOUND, "unknown or expired lease"))
                }
            }
            "lifecycle.list" => {
                let map = state.leases.lock().unwrap();
                let list: Vec<Value> = map
                    .iter()
                    .map(|(lid, (ttl, _))| {
                        json!({ "id": lid, "reason": "test", "ttl": ttl, "remainingMs": ttl * 1000 })
                    })
                    .collect();
                Ok(json!(list))
            }
            "power.inhibit" => Ok(json!({
                "id": "pwr-1",
                "ttl": params["ttl"].as_u64().unwrap_or(300),
                "backend": "systemd-logind",
            })),
            "power.renew" => Ok(json!({
                "id": params["id"].as_str().unwrap_or("pwr-1"),
                "ttl": 300,
                "backend": "systemd-logind",
            })),
            "power.release" => Ok(json!(true)),
            "power.list" => Ok(json!([{
                "id": "pwr-1",
                "reason": "Training",
                "ttl": 300,
                "remainingMs": 299000,
                "backend": "systemd-logind",
            }])),
            "services.list" => Ok(json!(["echo.copy"])),
            "services.call" => Ok(params["params"].clone()),
            "services.cancel" => Ok(json!(true)),
            "events.emit" => {
                let _ = state.events.send(json!({
                    "topic": params["topic"],
                    "source": "myide",
                    "data": params["data"],
                }));
                Ok(json!(true))
            }
            "tray.list" => Ok(json!({ "backend": "noop", "available": false, "apps": [] })),
            "tray.get" | "tray.set" => Ok(json!({
                "app": params["app"].as_str().unwrap_or("myide"),
                "active": true,
                "dynamic": true,
                "backend": "noop",
                "available": false,
                "tray": { "title": params["title"].as_str().unwrap_or("My IDE") }
            })),
            "tray.clear" => Ok(json!(true)),
            "clients.list" => Ok(json!([])),
            "clients.qr" => Ok(
                json!({ "dataUrl": format!("data:image/png;base64,{}", params["id"].as_str().unwrap_or("")) }),
            ),
            "clients.revoke" => Ok(json!(true)),
            _ => Err((rpc_code::METHOD_NOT_FOUND, "method not found")),
        };

        let body = match reply {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err((code, message)) => {
                json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
            }
        };
        Json(body).into_response()
    }

    async fn mock_ws(
        State(state): State<Arc<MockState>>,
        headers: HeaderMap,
        ws: WebSocketUpgrade,
    ) -> impl IntoResponse {
        let auth = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if auth != format!("Bearer {}", state.token) {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        ws.on_upgrade(move |socket| handle_ws(socket, state))
    }

    async fn handle_ws(mut socket: WebSocket, state: Arc<MockState>) {
        let mut rx = state.events.subscribe();
        let mut subscribed: Option<String> = None;
        loop {
            tokio::select! {
                incoming = socket.recv() => match incoming {
                    Some(Ok(Message::Text(text))) => {
                        let req: Value = serde_json::from_str(&text).unwrap();
                        let topic = req["params"]["topic"].as_str().unwrap_or("").to_owned();
                        if req["method"] == "events.subscribe" {
                            if topic == "forbidden" {
                                let err = json!({
                                    "jsonrpc": "2.0",
                                    "id": req["id"],
                                    "error": { "code": rpc_code::PERMISSION_DENIED, "message": "permission denied" }
                                });
                                let _ = socket.send(Message::Text(err.to_string().into())).await;
                                break;
                            }
                            subscribed = Some(topic);
                            let ok = json!({ "jsonrpc": "2.0", "id": req["id"], "result": true });
                            let _ = socket.send(Message::Text(ok.to_string().into())).await;
                        } else if req["method"] == "events.unsubscribe" {
                            subscribed = None;
                            let ok = json!({ "jsonrpc": "2.0", "id": req["id"], "result": true });
                            let _ = socket.send(Message::Text(ok.to_string().into())).await;
                        }
                    }
                    _ => break,
                },
                ev = rx.recv() => {
                    let Ok(ev) = ev else { break };
                    if subscribed.as_deref() == ev["topic"].as_str() {
                        let notif = json!({ "jsonrpc": "2.0", "method": "events.message", "params": ev });
                        if socket.send(Message::Text(notif.to_string().into())).await.is_err() {
                            break;
                        }
                    }
                }
            }
        }
    }

    async fn spawn_mock_daemon() -> (String, Arc<MockState>) {
        let state = Arc::new(MockState {
            token: "test-token".into(),
            leases: Mutex::new(HashMap::new()),
            lease_seq: AtomicU32::new(0),
            autostart_polls: AtomicU32::new(0),
            events: broadcast::channel(16).0,
        });
        let router = Router::new()
            .route("/api/v1/rpc", post(mock_http).get(mock_ws))
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        (format!("http://{addr}/api/v1/rpc"), state)
    }

    #[tokio::test]
    async fn client_covers_rpc_leases_events_and_errors() {
        let (url, state) = spawn_mock_daemon().await;
        let creds = Credentials::direct(&url, "test-token")
            .unwrap()
            .with_app_id("myide");
        let client = AkbuzatClient::from_credentials(creds).unwrap();

        assert!(client
            .api_methods()
            .await
            .unwrap()
            .contains(&"apps.list".to_owned()));
        assert_eq!(client.api_schema().await.unwrap().version, 1);
        assert_eq!(
            client.self_get().await.unwrap().app.as_deref(),
            Some("myide")
        );
        assert_eq!(
            client
                .permissions_query("notifications.show")
                .await
                .unwrap()
                .state,
            "prompt"
        );
        assert_eq!(
            client
                .permissions_request("notifications.show", Some("Build done"))
                .await
                .unwrap()
                .status,
            "pending"
        );
        let storage_info = client.storage_info().await.unwrap();
        assert_eq!(storage_info.app, "myide");
        assert!(!storage_info.containerized);
        assert_eq!(
            storage_info.app_folders.unwrap().data.as_deref(),
            Some("/tmp/ak/myide/data")
        );
        assert_eq!(
            client
                .storage_get_user_folder(UserFolder::Downloads)
                .await
                .unwrap(),
            "/home/u/downloads"
        );
        assert_eq!(
            client
                .storage_get_app_folder(AppFolder::Data)
                .await
                .unwrap(),
            "/tmp/ak/myide/data"
        );
        let picked_dir = client
            .dialogs_pick_directory(&PickDirectoryRequest {
                title: Some("Project".into()),
                default_path: None,
            })
            .await
            .unwrap();
        assert!(!picked_dir.canceled);
        assert_eq!(picked_dir.path.as_deref(), Some("/tmp/project"));
        let opened = client
            .dialogs_open_files(&OpenFilesRequest {
                multiple: true,
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(opened.paths, vec!["/tmp/a.txt", "/tmp/b.txt"]);
        let saved = client
            .dialogs_save_file(&SaveFileRequest {
                default_name: Some("out.pdf".into()),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(saved.path.as_deref(), Some("/tmp/out.pdf"));
        assert!(client
            .shell_open_external("https://example.com")
            .await
            .unwrap());
        assert!(client.shell_open_path("/tmp/out.pdf").await.unwrap());
        assert!(client
            .shell_show_item_in_folder("/tmp/out.pdf")
            .await
            .unwrap());
        assert!(client.shell_trash_item("/tmp/out.pdf").await.unwrap());
        let launch_info = client.launch_info(None).await.unwrap();
        assert_eq!(launch_info.app, "myide");
        assert_eq!(launch_info.protocols, vec!["projector"]);
        assert!(launch_info.initial.unwrap().cold_start);
        assert!(
            client
                .launch_is_protocol_registered("projector", None)
                .await
                .unwrap()
                .registered
        );
        assert!(
            client
                .launch_register_protocol("myide", "projector")
                .await
                .unwrap()
                .registered
        );
        assert!(
            !client
                .launch_unregister_protocol("myide", "projector")
                .await
                .unwrap()
                .registered
        );
        let dispatched = client
            .launch_dispatch(&LaunchDispatchRequest {
                id: "myide".into(),
                url: Some("projector://open?path=/tmp/demo".into()),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(dispatched["app"], "myide");
        let caps = client.shortcuts_capabilities().await.unwrap();
        assert!(caps.available);
        assert_eq!(caps.backend, "kglobalaccel");
        assert!(caps.features.hold);
        assert!(!caps.features.capture);
        assert!(client
            .shortcuts_register_with_mode("dictate", "Ctrl+Alt+Space", ShortcutMode::Hold)
            .await
            .unwrap());
        let list = client.shortcuts_list().await.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].mode, ShortcutMode::Hold);
        assert!(!list[0].held);
        assert!(client.shortcuts_unregister("dictate").await.unwrap());
        let sys_info = client.system_info().await.unwrap();
        assert_eq!(sys_info.os, "linux");
        assert_eq!(sys_info.locale.as_deref(), Some("ru-RU"));
        assert!(sys_info.graphical_session);
        let sys_caps = client.system_capabilities().await.unwrap();
        assert!(sys_caps.graphical_session);
        assert!(sys_caps.capabilities["storage"].available);
        assert_eq!(client.apps_list().await.unwrap(), vec!["myide", "postgres"]);
        assert!(client.desktop_install("myide").await.unwrap().installed);
        assert_eq!(client.apps_open("myide").await.unwrap().id, "myide");
        let opened_app = client
            .apps_open_with(
                "myide",
                &WindowOpenOptions {
                    path: Some("/settings".into()),
                    mode: Some(WindowMode::Tab),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(opened_app.url, "https://myide.ak.localhost/settings");
        assert_eq!(opened_app.mode, WindowMode::Tab);
        let opened_win = client
            .windows_open(&WindowOpenOptions {
                path: Some("/editor".into()),
                mode: Some(WindowMode::App),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(opened_win.url, "https://myide.ak.localhost/editor");
        assert_eq!(opened_win.mode, WindowMode::App);
        assert_eq!(
            client
                .windows_open_for("myide", &WindowOpenOptions::default())
                .await
                .unwrap()
                .id,
            "myide"
        );
        let pwr = client
            .power_inhibit("Training", Some(300), None)
            .await
            .unwrap();
        assert_eq!(pwr.backend, "systemd-logind");
        assert_eq!(client.power_list(None).await.unwrap().len(), 1);
        assert_eq!(client.power_renew(&pwr.id, None).await.unwrap().id, pwr.id);
        assert!(client.power_release(&pwr.id, None).await.unwrap());
        assert!(!client.desktop_uninstall("myide").await.unwrap().installed);
        assert!(client.apps_start("myide").await.unwrap().running);
        assert!(!client.apps_stop("myide").await.unwrap().running);
        assert_eq!(
            client
                .apps_logs("myide", Some(10))
                .await
                .unwrap()
                .lines
                .len(),
            1
        );
        let metrics = client.apps_metrics("myide").await.unwrap();
        assert!(metrics.available);
        assert_eq!(metrics.cpu_percent, Some(12.5));
        assert_eq!(metrics.process_count, Some(2));
        assert!(
            client
                .apps_add(json!({ "id": "spa", "runtime": "static" }), true)
                .await
                .unwrap()
                .added
        );
        assert!(client.apps_remove("spa", true).await.unwrap().removed);
        assert!(client.config_reload().await.unwrap().reloaded);

        assert!(client.autostart_run(true).await.unwrap().started);
        let set_res = client
            .autostart_set(&AutostartSetParams {
                id: "postgres".into(),
                enabled: Some(true),
                restart: Some("on-failure".into()),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(set_res.restart, "on-failure");
        let waited = client
            .autostart_wait(Duration::from_secs(2), Duration::from_millis(10))
            .await
            .unwrap();
        assert!(!waited.running);

        let echo: Value = client
            .services_call("echo.copy", json!({ "k": "v" }), None)
            .await
            .unwrap();
        assert_eq!(echo, json!({ "k": "v" }));
        assert_eq!(
            client.clients_qr("phone").await.unwrap().data_url,
            "data:image/png;base64,phone"
        );

        let tray = client
            .tray_set(
                &TraySpec {
                    title: Some("My IDE".into()),
                    icon: Some(tray_icon_from_png_bytes(b"\x89PNG")),
                    ..Default::default()
                },
                None,
            )
            .await
            .unwrap();
        assert!(tray.active);
        assert!(client.tray_clear(None).await.unwrap());

        let err = client.apps_get("missing").await.unwrap_err();
        assert!(err.is_not_found());

        // Lease auto-renewal + release
        let lease = client.lifecycle_hold("Build", 1, None).await.unwrap();
        let lease_id = lease.id().to_owned();
        tokio::time::sleep(Duration::from_millis(450)).await;
        assert!(state.leases.lock().unwrap()[&lease_id].1 >= 1);
        lease.release().await.unwrap();
        assert!(state.leases.lock().unwrap().is_empty());

        // WebSocket event subscription
        let mut sub = client.events_subscribe::<Value>("demo.done").await.unwrap();
        client
            .events_emit("demo.done", json!({ "ok": true }))
            .await
            .unwrap();
        let ev = sub.next().await.unwrap().unwrap();
        assert_eq!(ev.topic, "demo.done");
        assert_eq!(ev.data, json!({ "ok": true }));
        sub.close().await.unwrap();

        let denied = client
            .events_subscribe::<Value>("forbidden")
            .await
            .err()
            .unwrap();
        assert!(denied.is_permission_denied());
    }

    #[tokio::test]
    async fn service_router_handles_http_and_stdio() {
        assert!(verify_service_token(Some("Bearer tok"), Some("tok")));
        assert!(!verify_service_token(Some("Bearer bad"), Some("tok")));
        assert!(!verify_service_token(None, Some("tok")));

        let router = ServiceRouter::new()
            .with_service_token("svc-secret")
            .method(
                "echo",
                |params| async move { Ok(json!({ "echo": params })) },
            );

        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "echo", "params": { "a": 1 } })
            .to_string();

        let unauth = router.handle_http("POST", None, body.as_bytes()).await;
        assert_eq!(unauth.status, 403);

        let ok = router
            .handle_http("POST", Some("Bearer svc-secret"), body.as_bytes())
            .await;
        assert_eq!(ok.status, 200);
        let parsed: Value = serde_json::from_str(ok.body.as_deref().unwrap()).unwrap();
        assert_eq!(parsed["result"], json!({ "echo": { "a": 1 } }));

        let mut out = Vec::new();
        let stdio_res = router
            .run_stdio_with(body.as_bytes(), &mut out)
            .await
            .unwrap();
        assert_eq!(stdio_res["result"], json!({ "echo": { "a": 1 } }));
        assert_eq!(serde_json::from_slice::<Value>(&out).unwrap(), stdio_res);
    }

    #[test]
    fn env_and_endpoint_parsing() {
        let map = HashMap::from([
            (
                "AKBUZAT_API".into(),
                "http://127.0.0.1:1234/api/v1/rpc".into(),
            ),
            ("AKBUZAT_TOKEN".into(), "tok".into()),
            ("AKBUZAT_APP_ID".into(), "myide".into()),
            (
                "AKBUZAT_APP_DOMAINS".into(),
                "myide.ak.localhost, *.ide.local".into(),
            ),
        ]);
        let env = AkbuzatEnv::from_map(&map);
        assert!(env.is_managed);
        assert_eq!(env.app_domains, vec!["myide.ak.localhost", "*.ide.local"]);

        assert_eq!(
            parse_app_endpoint(Some("8080"), 3000).unwrap(),
            AppEndpoint::Tcp {
                host: "127.0.0.1".into(),
                port: 8080
            }
        );
        assert_eq!(
            parse_app_endpoint(Some("/tmp/app.sock"), 3000).unwrap(),
            AppEndpoint::Unix {
                socket_path: "/tmp/app.sock".into()
            }
        );
    }
}
