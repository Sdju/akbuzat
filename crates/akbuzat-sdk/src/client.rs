//! Async Tokio JSON-RPC 2.0 client covering all 33 Akbuzat API v1 methods.

use crate::{
    env::{AkbuzatEnv, Credentials},
    error::{SdkError, SdkResult},
    events::EventSubscription,
    lifecycle::Lease,
    types::{
        ApiMethodDescription, ApiSchema, AppAddResult, AppLogsResponse, AppRemoveResult, AppStatus,
        AutostartRunResult, AutostartSetParams, AutostartSetResult, AutostartStatus,
        ClientPairResult, ClientQrResult, ConfigReloadResult, LeaseGrant, LeaseInfo,
        PairedClientSummary, PermissionChangedEvent, PermissionQueryResult,
        PermissionRequestResult, SelfInfo, StorageInfo, TrayActionEvent, TrayListResponse,
        TraySpec, TrayState,
    },
};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::{
    future::Future,
    path::Path,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

struct ClientInner {
    api_url: String,
    token: String,
    app_id: Option<String>,
    env: AkbuzatEnv,
    http: reqwest::Client,
    timeout: Option<Duration>,
    next_id: AtomicU64,
}

/// Async client for Akbuzat API v1 (cheaply cloneable via internal `Arc`).
#[derive(Clone)]
pub struct AkbuzatClient {
    inner: Arc<ClientInner>,
}

impl AkbuzatClient {
    /// Builds a client from resolved [`Credentials`].
    pub fn from_credentials(creds: Credentials) -> SdkResult<Self> {
        Self::build(creds, None)
    }

    /// Builds a client from resolved [`Credentials`] and a custom HTTP request timeout.
    pub fn from_credentials_with_timeout(creds: Credentials, timeout: Duration) -> SdkResult<Self> {
        Self::build(creds, Some(timeout))
    }

    fn build(creds: Credentials, timeout: Option<Duration>) -> SdkResult<Self> {
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|err| SdkError::Transport {
                message: format!("failed to build HTTP client: {err}"),
                status: None,
            })?;
        Ok(Self {
            inner: Arc::new(ClientInner {
                api_url: creds.api_url,
                token: creds.token,
                app_id: creds.app_id,
                env: creds.env,
                http,
                timeout,
                next_id: AtomicU64::new(1),
            }),
        })
    }

    /// Connects using explicit `api_url` and `token`.
    pub fn connect(api_url: impl Into<String>, token: impl Into<String>) -> SdkResult<Self> {
        Self::from_credentials(Credentials::direct(api_url, token)?)
    }

    /// Connects using `AKBUZAT_API` + `AKBUZAT_TOKEN` or `AKBUZAT_RUNTIME/client.json`.
    pub fn from_env() -> SdkResult<Self> {
        Self::from_credentials(Credentials::from_env()?)
    }

    /// Connects if Akbuzat environment credentials exist, or returns `Ok(None)` when running standalone.
    pub fn try_from_env() -> SdkResult<Option<Self>> {
        let env = AkbuzatEnv::from_process();
        if env.api_url.is_none() && env.token.is_none() && env.runtime_dir.is_none() {
            return Ok(None);
        }
        Ok(Some(Self::from_credentials(
            Credentials::from_env_snapshot(env)?,
        )?))
    }

    /// Connects as operator using `<runtime_dir>/client.json`.
    pub fn from_runtime_dir(dir: impl AsRef<Path>) -> SdkResult<Self> {
        Self::from_credentials(Credentials::from_runtime_dir(dir.as_ref())?)
    }

    pub fn api_url(&self) -> &str {
        &self.inner.api_url
    }

    pub fn app_id(&self) -> Option<&str> {
        self.inner.app_id.as_deref()
    }

    pub fn env(&self) -> &AkbuzatEnv {
        &self.inner.env
    }

    /// Calls an arbitrary JSON-RPC 2.0 method and deserializes its `result`.
    pub async fn rpc<T: DeserializeOwned>(&self, method: &str, params: Value) -> SdkResult<T> {
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let envelope = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        let response = self
            .inner
            .http
            .post(&self.inner.api_url)
            .timeout(
                self.inner
                    .timeout
                    .unwrap_or_else(|| akbuzat_core::rpc::default_http_timeout(method)),
            )
            .bearer_auth(&self.inner.token)
            .json(&envelope)
            .send()
            .await
            .map_err(|err| SdkError::Transport {
                message: format!("HTTP error calling {method}: {err}"),
                status: err.status().map(|s| s.as_u16()),
            })?;

        let status = response.status();
        if !status.is_success() {
            return Err(SdkError::Transport {
                message: format!("HTTP {} calling {method}", status.as_u16()),
                status: Some(status.as_u16()),
            });
        }

        let body: Value = response.json().await.map_err(|err| SdkError::Transport {
            message: format!("invalid JSON reply calling {method}: {err}"),
            status: Some(status.as_u16()),
        })?;

        if let Some(error) = body.get("error") {
            let code = error["code"].as_i64().unwrap_or(-32603) as i32;
            let message = error["message"]
                .as_str()
                .unwrap_or("internal error")
                .to_owned();
            return Err(SdkError::Rpc {
                code,
                message,
                method: Some(method.to_owned()),
            });
        }

        let result = body.get("result").cloned().unwrap_or(Value::Null);
        Ok(serde_json::from_value(result)?)
    }

    // -----------------------------------------------------------------------
    // API Introspection & Identity
    // -----------------------------------------------------------------------

    pub async fn api_methods(&self) -> SdkResult<Vec<String>> {
        self.rpc("api.methods", json!({})).await
    }

    pub async fn api_describe(&self, method: &str) -> SdkResult<ApiMethodDescription> {
        self.rpc("api.describe", json!({ "method": method })).await
    }

    pub async fn api_schema(&self) -> SdkResult<ApiSchema> {
        self.rpc("api.schema", json!({})).await
    }

    pub async fn self_get(&self) -> SdkResult<SelfInfo> {
        self.rpc("self.get", json!({})).await
    }

    // -----------------------------------------------------------------------
    // Applications & Configuration
    // -----------------------------------------------------------------------

    pub async fn apps_list(&self) -> SdkResult<Vec<String>> {
        self.rpc("apps.list", json!({})).await
    }

    pub async fn apps_get(&self, id: &str) -> SdkResult<AppStatus> {
        self.rpc("apps.get", json!({ "id": id })).await
    }

    pub async fn desktop_install(&self, id: &str) -> SdkResult<crate::DesktopResult> {
        self.rpc("desktop.install", json!({ "id": id })).await
    }

    pub async fn desktop_uninstall(&self, id: &str) -> SdkResult<crate::DesktopResult> {
        self.rpc("desktop.uninstall", json!({ "id": id })).await
    }

    pub async fn apps_open(&self, id: &str) -> SdkResult<crate::AppOpenResult> {
        self.rpc("apps.open", json!({ "id": id })).await
    }

    pub async fn apps_open_with(
        &self,
        id: &str,
        options: &crate::WindowOpenOptions,
    ) -> SdkResult<crate::WindowOpenResult> {
        let mut params = serde_json::to_value(options)?;
        if let Some(obj) = params.as_object_mut() {
            obj.insert("id".into(), json!(id));
        }
        self.rpc("apps.open", params).await
    }

    pub async fn windows_open(
        &self,
        options: &crate::WindowOpenOptions,
    ) -> SdkResult<crate::WindowOpenResult> {
        self.rpc("windows.open", serde_json::to_value(options)?)
            .await
    }

    pub async fn windows_open_for(
        &self,
        app: &str,
        options: &crate::WindowOpenOptions,
    ) -> SdkResult<crate::WindowOpenResult> {
        let mut params = serde_json::to_value(options)?;
        if let Some(obj) = params.as_object_mut() {
            obj.insert("app".into(), json!(app));
        }
        self.rpc("windows.open", params).await
    }

    pub async fn apps_start(&self, id: &str) -> SdkResult<AppStatus> {
        self.rpc("apps.start", json!({ "id": id })).await
    }

    pub async fn apps_stop(&self, id: &str) -> SdkResult<AppStatus> {
        self.rpc("apps.stop", json!({ "id": id })).await
    }

    pub async fn apps_logs(&self, id: &str, tail: Option<usize>) -> SdkResult<AppLogsResponse> {
        let params = match tail {
            Some(t) => json!({ "id": id, "tail": t }),
            None => json!({ "id": id }),
        };
        self.rpc("apps.logs", params).await
    }

    pub async fn apps_metrics(&self, id: &str) -> SdkResult<crate::AppMetrics> {
        self.rpc("apps.metrics", json!({ "id": id })).await
    }

    pub async fn apps_add(&self, config: Value, persist: bool) -> SdkResult<AppAddResult> {
        self.rpc("apps.add", json!({ "config": config, "persist": persist }))
            .await
    }

    pub async fn apps_remove(&self, id: &str, persist: bool) -> SdkResult<AppRemoveResult> {
        self.rpc("apps.remove", json!({ "id": id, "persist": persist }))
            .await
    }

    pub async fn config_reload(&self) -> SdkResult<ConfigReloadResult> {
        self.rpc("config.reload", json!({})).await
    }

    // -----------------------------------------------------------------------
    // Autostart & Supervision
    // -----------------------------------------------------------------------

    pub async fn autostart_status(&self) -> SdkResult<AutostartStatus> {
        self.rpc("autostart.status", json!({})).await
    }

    pub async fn autostart_run(&self, force: bool) -> SdkResult<AutostartRunResult> {
        self.rpc("autostart.run", json!({ "force": force })).await
    }

    pub async fn autostart_set(
        &self,
        params: &AutostartSetParams,
    ) -> SdkResult<AutostartSetResult> {
        self.rpc("autostart.set", serde_json::to_value(params)?)
            .await
    }

    pub async fn autostart_wait(
        &self,
        timeout: Duration,
        poll_interval: Duration,
    ) -> SdkResult<AutostartStatus> {
        let deadline = Instant::now() + timeout;
        loop {
            let status = self.autostart_status().await?;
            if !status.running {
                return Ok(status);
            }
            if Instant::now() >= deadline {
                return Err(SdkError::Transport {
                    message: format!("timed out waiting for autostart run #{}", status.run_id),
                    status: None,
                });
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            tokio::time::sleep(poll_interval.min(remaining)).await;
        }
    }

    // -----------------------------------------------------------------------
    // Lifecycle Leases
    // -----------------------------------------------------------------------

    pub async fn lifecycle_list(&self, app: Option<&str>) -> SdkResult<Vec<LeaseInfo>> {
        let params = match app {
            Some(id) => json!({ "app": id }),
            None => json!({}),
        };
        self.rpc("lifecycle.list", params).await
    }

    pub async fn lifecycle_hold(
        &self,
        reason: impl Into<String>,
        ttl: u64,
        app: Option<&str>,
    ) -> SdkResult<Lease> {
        self.lifecycle_hold_with_sleep(reason, ttl, false, app)
            .await
    }

    pub async fn lifecycle_hold_with_sleep(
        &self,
        reason: impl Into<String>,
        ttl: u64,
        prevent_sleep: bool,
        app: Option<&str>,
    ) -> SdkResult<Lease> {
        let reason = reason.into();
        let mut params = json!({ "reason": reason, "ttl": ttl });
        if prevent_sleep {
            params["preventSleep"] = json!(true);
        }
        if let Some(id) = app {
            params["app"] = json!(id);
        }
        let grant: LeaseGrant = self.rpc("lifecycle.hold", params).await?;
        Ok(Lease::start(
            self.clone(),
            grant,
            reason,
            app.map(str::to_owned),
        ))
    }

    pub async fn lifecycle_renew(&self, id: &str, app: Option<&str>) -> SdkResult<LeaseGrant> {
        let params = match app {
            Some(app_id) => json!({ "id": id, "app": app_id }),
            None => json!({ "id": id }),
        };
        self.rpc("lifecycle.renew", params).await
    }

    pub async fn lifecycle_release(&self, id: &str, app: Option<&str>) -> SdkResult<bool> {
        let params = match app {
            Some(app_id) => json!({ "id": id, "app": app_id }),
            None => json!({ "id": id }),
        };
        self.rpc("lifecycle.release", params).await
    }

    /// Acquires a lease for the duration of `fut`, renewing automatically and releasing when done.
    pub async fn with_hold<T, Fut>(
        &self,
        reason: impl Into<String>,
        ttl: u64,
        app: Option<&str>,
        fut: Fut,
    ) -> SdkResult<T>
    where
        Fut: Future<Output = T>,
    {
        let lease = self.lifecycle_hold(reason, ttl, app).await?;
        let output = fut.await;
        lease.release().await?;
        Ok(output)
    }

    // -----------------------------------------------------------------------
    // Power (Sleep Inhibition)
    // -----------------------------------------------------------------------

    pub async fn power_list(
        &self,
        app: Option<&str>,
    ) -> SdkResult<Vec<akbuzat_core::power::PowerLeaseInfo>> {
        let params = match app {
            Some(id) => json!({ "app": id }),
            None => json!({}),
        };
        self.rpc("power.list", params).await
    }

    pub async fn power_inhibit(
        &self,
        reason: impl Into<String>,
        ttl: Option<u64>,
        app: Option<&str>,
    ) -> SdkResult<akbuzat_core::power::PowerGrant> {
        let mut params = json!({ "reason": reason.into() });
        if let Some(ttl) = ttl {
            params["ttl"] = json!(ttl);
        }
        if let Some(id) = app {
            params["app"] = json!(id);
        }
        self.rpc("power.inhibit", params).await
    }

    pub async fn power_renew(
        &self,
        id: &str,
        app: Option<&str>,
    ) -> SdkResult<akbuzat_core::power::PowerGrant> {
        let params = match app {
            Some(app_id) => json!({ "id": id, "app": app_id }),
            None => json!({ "id": id }),
        };
        self.rpc("power.renew", params).await
    }

    pub async fn power_release(&self, id: &str, app: Option<&str>) -> SdkResult<bool> {
        let params = match app {
            Some(app_id) => json!({ "id": id, "app": app_id }),
            None => json!({ "id": id }),
        };
        self.rpc("power.release", params).await
    }

    // -----------------------------------------------------------------------
    // Services
    // -----------------------------------------------------------------------

    pub async fn services_list(&self) -> SdkResult<Vec<String>> {
        self.rpc("services.list", json!({})).await
    }

    pub async fn services_call<T: DeserializeOwned>(
        &self,
        method: &str,
        params: Value,
        operation: Option<&str>,
    ) -> SdkResult<T> {
        let payload = match operation {
            Some(op) => json!({ "method": method, "params": params, "operation": op }),
            None => json!({ "method": method, "params": params }),
        };
        self.rpc("services.call", payload).await
    }

    pub async fn services_cancel(&self, operation_id: &str) -> SdkResult<bool> {
        self.rpc("services.cancel", json!({ "id": operation_id }))
            .await
    }

    // -----------------------------------------------------------------------
    // Events
    // -----------------------------------------------------------------------

    pub async fn events_emit(&self, topic: &str, data: Value) -> SdkResult<bool> {
        self.rpc("events.emit", json!({ "topic": topic, "data": data }))
            .await
    }

    pub async fn events_subscribe<T: DeserializeOwned>(
        &self,
        topic: impl Into<String>,
    ) -> SdkResult<EventSubscription<T>> {
        EventSubscription::connect(&self.inner.api_url, &self.inner.token, topic.into()).await
    }

    // -----------------------------------------------------------------------
    pub async fn secrets_available(&self) -> SdkResult<bool> {
        self.rpc("secrets.available", json!({})).await
    }

    pub async fn secrets_get(&self, name: &str) -> SdkResult<Option<String>> {
        self.rpc("secrets.get", json!({"name":name})).await
    }

    pub async fn secrets_set(&self, name: &str, value: &str) -> SdkResult<bool> {
        self.rpc("secrets.set", json!({"name":name,"value":value}))
            .await
    }

    pub async fn secrets_delete(&self, name: &str) -> SdkResult<bool> {
        self.rpc("secrets.delete", json!({"name":name})).await
    }

    // System notifications
    pub async fn notifications_show(&self, message: &crate::Notification) -> SdkResult<bool> {
        self.rpc("notifications.show", json!(message)).await
    }

    pub async fn notifications_close(&self, id: &str) -> SdkResult<bool> {
        self.rpc("notifications.close", json!({"id":id})).await
    }

    // -----------------------------------------------------------------------
    // Application Permissions
    // -----------------------------------------------------------------------

    pub async fn permissions_query(&self, name: &str) -> SdkResult<PermissionQueryResult> {
        self.rpc("permissions.query", json!({ "name": name })).await
    }

    pub async fn permissions_request(
        &self,
        name: &str,
        reason: Option<&str>,
    ) -> SdkResult<PermissionRequestResult> {
        let mut params = json!({ "name": name });
        if let Some(reason) = reason {
            params["reason"] = json!(reason);
        }
        self.rpc("permissions.request", params).await
    }

    pub async fn permissions_subscribe_changes(
        &self,
    ) -> SdkResult<EventSubscription<PermissionChangedEvent>> {
        let app = match self.app_id() {
            Some(id) => id.to_owned(),
            None => self.self_get().await?.app.ok_or_else(|| {
                SdkError::Config("missing AKBUZAT_APP_ID for permissions.onChange".into())
            })?,
        };
        self.events_subscribe(format!("permissions.changed.{app}"))
            .await
    }

    // -----------------------------------------------------------------------
    // Storage
    // -----------------------------------------------------------------------

    pub async fn storage_info(&self) -> SdkResult<StorageInfo> {
        self.rpc("storage.info", json!({})).await
    }

    pub async fn storage_get_user_folder(&self, name: impl AsRef<str>) -> SdkResult<String> {
        self.rpc("storage.getUserFolder", json!({ "name": name.as_ref() }))
            .await
    }

    pub async fn storage_get_app_folder(&self, name: impl AsRef<str>) -> SdkResult<String> {
        self.rpc("storage.getAppFolder", json!({ "name": name.as_ref() }))
            .await
    }

    // -----------------------------------------------------------------------
    // System Info & Capabilities (`system.*`)
    // -----------------------------------------------------------------------

    pub async fn system_info(&self) -> SdkResult<crate::SystemInfo> {
        self.rpc("system.info", json!({})).await
    }

    pub async fn system_capabilities(&self) -> SdkResult<crate::SystemCapabilities> {
        self.rpc("system.capabilities", json!({})).await
    }

    // -----------------------------------------------------------------------
    // System Tray
    // -----------------------------------------------------------------------

    pub async fn tray_list(&self) -> SdkResult<TrayListResponse> {
        self.rpc("tray.list", json!({})).await
    }

    pub async fn tray_get(&self, app: Option<&str>) -> SdkResult<TrayState> {
        let params = match app {
            Some(id) => json!({ "app": id }),
            None => json!({}),
        };
        self.rpc("tray.get", params).await
    }

    pub async fn tray_set(&self, spec: &TraySpec, app: Option<&str>) -> SdkResult<TrayState> {
        let mut value = serde_json::to_value(spec)?;
        if let Some(id) = app {
            if let Some(map) = value.as_object_mut() {
                map.insert("app".into(), json!(id));
            }
        }
        self.rpc("tray.set", value).await
    }

    pub async fn tray_clear(&self, app: Option<&str>) -> SdkResult<bool> {
        let params = match app {
            Some(id) => json!({ "app": id }),
            None => json!({}),
        };
        self.rpc("tray.clear", params).await
    }

    pub async fn tray_subscribe_actions(
        &self,
        app: Option<&str>,
    ) -> SdkResult<EventSubscription<TrayActionEvent>> {
        let target = app.or(self.app_id()).ok_or_else(|| {
            SdkError::Config("missing AKBUZAT_APP_ID (pass app or set AKBUZAT_APP_ID)".into())
        })?;
        self.events_subscribe(format!("tray.action.{target}")).await
    }

    // -----------------------------------------------------------------------
    // Remote Clients & Hub Pairing
    // -----------------------------------------------------------------------

    pub async fn clients_list(&self) -> SdkResult<Vec<PairedClientSummary>> {
        self.rpc("clients.list", json!({})).await
    }

    pub async fn clients_pair(
        &self,
        id: &str,
        hub: &str,
        public_key: &str,
        permissions: &[String],
    ) -> SdkResult<ClientPairResult> {
        self.rpc(
            "clients.pair",
            json!({
                "id": id,
                "hub": hub,
                "publicKey": public_key,
                "permissions": permissions,
            }),
        )
        .await
    }

    pub async fn clients_revoke(&self, id: &str) -> SdkResult<bool> {
        self.rpc("clients.revoke", json!({ "id": id })).await
    }

    pub async fn clients_qr(&self, id: &str) -> SdkResult<ClientQrResult> {
        self.rpc("clients.qr", json!({ "id": id })).await
    }

    // -----------------------------------------------------------------------
    // Native File Dialogs
    // -----------------------------------------------------------------------

    pub async fn dialogs_pick_directory(
        &self,
        request: &crate::PickDirectoryRequest,
    ) -> SdkResult<crate::PickDirectoryResult> {
        self.rpc("dialogs.pickDirectory", serde_json::to_value(request)?)
            .await
    }

    pub async fn dialogs_open_files(
        &self,
        request: &crate::OpenFilesRequest,
    ) -> SdkResult<crate::OpenFilesResult> {
        self.rpc("dialogs.openFiles", serde_json::to_value(request)?)
            .await
    }

    pub async fn dialogs_save_file(
        &self,
        request: &crate::SaveFileRequest,
    ) -> SdkResult<crate::SaveFileResult> {
        self.rpc("dialogs.saveFile", serde_json::to_value(request)?)
            .await
    }

    // -----------------------------------------------------------------------
    // Host Shell Actions
    // -----------------------------------------------------------------------

    pub async fn shell_open_external(&self, url: &str) -> SdkResult<bool> {
        self.rpc("shell.openExternal", json!({ "url": url })).await
    }

    pub async fn shell_open_path(&self, path: &str) -> SdkResult<bool> {
        self.rpc("shell.openPath", json!({ "path": path })).await
    }

    pub async fn shell_show_item_in_folder(&self, path: &str) -> SdkResult<bool> {
        self.rpc("shell.showItemInFolder", json!({ "path": path }))
            .await
    }

    pub async fn shell_trash_item(&self, path: &str) -> SdkResult<bool> {
        self.rpc("shell.trashItem", json!({ "path": path })).await
    }

    // -----------------------------------------------------------------------
    // Relaunch & Custom URL Protocols
    // -----------------------------------------------------------------------

    pub async fn launch_info(&self, app: Option<&str>) -> SdkResult<crate::LaunchInfo> {
        let params = match app {
            Some(id) => json!({ "app": id }),
            None => json!({}),
        };
        self.rpc("launch.info", params).await
    }

    pub async fn launch_is_protocol_registered(
        &self,
        scheme: &str,
        app: Option<&str>,
    ) -> SdkResult<crate::ProtocolStatus> {
        let mut params = json!({ "scheme": scheme });
        if let Some(id) = app {
            params["app"] = json!(id);
        }
        self.rpc("launch.isProtocolRegistered", params).await
    }

    pub async fn launch_register_protocol(
        &self,
        id: &str,
        scheme: &str,
    ) -> SdkResult<crate::ProtocolRegistration> {
        self.rpc(
            "launch.registerProtocol",
            json!({ "id": id, "scheme": scheme }),
        )
        .await
    }

    pub async fn launch_unregister_protocol(
        &self,
        id: &str,
        scheme: &str,
    ) -> SdkResult<crate::ProtocolRegistration> {
        self.rpc(
            "launch.unregisterProtocol",
            json!({ "id": id, "scheme": scheme }),
        )
        .await
    }

    pub async fn launch_dispatch(
        &self,
        request: &crate::LaunchDispatchRequest,
    ) -> SdkResult<Value> {
        self.rpc("launch.dispatch", serde_json::to_value(request)?)
            .await
    }

    pub async fn launch_subscribe(&self) -> SdkResult<EventSubscription<crate::LaunchPayload>> {
        let app = match self.app_id() {
            Some(id) => id.to_owned(),
            None => self.self_get().await?.app.ok_or_else(|| {
                SdkError::Config("missing AKBUZAT_APP_ID for launch_subscribe".into())
            })?,
        };
        self.events_subscribe(format!("launch.received.{app}"))
            .await
    }

    // -------------------------------------------------------------------------
    // Global Shortcuts (`shortcuts.*`)
    // -------------------------------------------------------------------------

    pub async fn shortcuts_capabilities(&self) -> SdkResult<crate::ShortcutCapabilities> {
        self.rpc("shortcuts.capabilities", json!({})).await
    }

    pub async fn shortcuts_list(&self) -> SdkResult<Vec<crate::ShortcutState>> {
        self.rpc("shortcuts.list", json!({})).await
    }

    pub async fn shortcuts_register(&self, id: &str, keys: &str) -> SdkResult<bool> {
        self.rpc("shortcuts.register", json!({ "id": id, "keys": keys }))
            .await
    }

    pub async fn shortcuts_register_with_mode(
        &self,
        id: &str,
        keys: &str,
        mode: crate::ShortcutMode,
    ) -> SdkResult<bool> {
        self.rpc(
            "shortcuts.register",
            json!({ "id": id, "keys": keys, "mode": mode.as_str() }),
        )
        .await
    }

    pub async fn shortcuts_unregister(&self, id: &str) -> SdkResult<bool> {
        self.rpc("shortcuts.unregister", json!({ "id": id })).await
    }

    pub async fn shortcuts_subscribe(
        &self,
    ) -> SdkResult<EventSubscription<crate::ShortcutActionEvent>> {
        let app = match self.app_id() {
            Some(id) => id.to_owned(),
            None => self.self_get().await?.app.ok_or_else(|| {
                SdkError::Config("missing AKBUZAT_APP_ID for shortcuts_subscribe".into())
            })?,
        };
        self.events_subscribe(format!("shortcuts.action.{app}"))
            .await
    }
}
