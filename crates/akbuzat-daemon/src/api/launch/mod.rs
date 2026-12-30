//! Relaunch delivery, cold-start launch context, and URL protocol registration (`launch.*`).

#[cfg(target_os = "linux")]
mod linux;

use super::{Api, Caller, Principal};
use crate::runtime::process::ensure_dependencies;
use akbuzat_core::{
    crypto::token,
    id::is_valid_app_id,
    launch::{
        normalize_protocol_scheme, validate_launch_arg, validate_launch_file_path,
        validate_launch_url, LaunchDispatchRequest, LaunchInfo, LaunchPayload, LAUNCH_QUEUE_LIMIT,
        LAUNCH_QUEUE_TTL_SECS, MAX_LAUNCH_ARGS, MAX_LAUNCH_FILES,
    },
    permissions::{launch_received_topic, LAUNCH_RECEIVE, LAUNCH_SOURCE},
    rpc::{
        required_string, Reply, RpcError, APP_STOPPED, INTERNAL_ERROR, INVALID_PARAMS,
        LAUNCH_UNAVAILABLE, PERMISSION_DENIED, START_FAILED, UNKNOWN_APP,
    },
};
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    fs,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{sync::Notify, time::Instant};

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn allowed(permissions: &[String]) -> bool {
    permissions
        .iter()
        .any(|p| p == LAUNCH_RECEIVE || p == "admin")
}

#[derive(Default)]
pub(crate) struct LaunchState {
    instance_id: String,
    pub(crate) started_at: Option<u64>,
    pub(crate) initial: Option<LaunchPayload>,
    ready: Arc<Notify>,
    queue: VecDeque<(Instant, Value)>,
}

impl LaunchState {
    pub(crate) fn instance_id(&self) -> Option<&str> {
        (!self.instance_id.is_empty()).then_some(self.instance_id.as_str())
    }

    pub(crate) fn mark_started(&mut self, instance_id: String, initial: Option<LaunchPayload>) {
        self.instance_id = instance_id;
        self.initial = initial;
        self.started_at = Some(now_ms());
    }

    pub(crate) fn reset(&mut self) {
        self.instance_id.clear();
        self.started_at = None;
        self.initial = None;
        self.queue.clear();
        self.ready.notify_waiters();
    }

    pub(crate) fn clear_queue(&mut self) {
        self.queue.clear();
        self.ready.notify_waiters();
    }

    fn push(&mut self, ttl: Duration, value: Value) {
        let now = Instant::now();
        self.queue.retain(|(expiry, _)| *expiry > now);
        if self.queue.len() >= LAUNCH_QUEUE_LIMIT {
            eprintln!("launch event queue full; dropping oldest event");
            self.queue.pop_front();
        }
        self.queue.push_back((now + ttl, value));
        self.ready.notify_one();
    }
}

fn resolve_target_app(caller: &Caller<'_>, params: &Value) -> Result<String, RpcError> {
    let requested = match params.get("app") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if is_valid_app_id(s) => Some(s.as_str()),
        _ => return Err(INVALID_PARAMS),
    };
    match &caller.principal {
        Principal::Operator => requested.map(str::to_owned).ok_or(INVALID_PARAMS),
        Principal::App(own) => {
            if !caller.allows(LAUNCH_RECEIVE) {
                return Err(PERMISSION_DENIED);
            }
            if let Some(app) = requested {
                if app != own {
                    return Err(PERMISSION_DENIED);
                }
            }
            Ok(own.clone())
        }
        Principal::Remote => Err(PERMISSION_DENIED),
    }
}

fn validate_dispatch_request(params: &Value) -> Result<LaunchDispatchRequest, RpcError> {
    let req: LaunchDispatchRequest =
        serde_json::from_value(params.clone()).map_err(|_| INVALID_PARAMS)?;
    if !is_valid_app_id(&req.id) {
        return Err(INVALID_PARAMS);
    }
    if req.url.is_none() && req.files.is_empty() && req.args.is_empty() {
        return Err(INVALID_PARAMS);
    }
    if let Some(url) = &req.url {
        if validate_launch_url(url).is_none() {
            return Err(INVALID_PARAMS);
        }
    }
    if req.args.len() > MAX_LAUNCH_ARGS || req.args.iter().any(|a| !validate_launch_arg(a)) {
        return Err(INVALID_PARAMS);
    }
    if req.files.len() > MAX_LAUNCH_FILES || req.files.iter().any(|f| !validate_launch_file_path(f))
    {
        return Err(INVALID_PARAMS);
    }
    Ok(req)
}

fn canonicalize_launch_files(files: Vec<String>) -> Result<Vec<String>, RpcError> {
    let mut resolved = Vec::with_capacity(files.len());
    for raw in files {
        let canonical = fs::canonicalize(&raw).map_err(|_| INVALID_PARAMS)?;
        // Verify metadata is readable so inaccessible files fail fast.
        fs::metadata(&canonical).map_err(|_| INVALID_PARAMS)?;
        let s = canonical.to_str().ok_or(INVALID_PARAMS)?.to_owned();
        resolved.push(s);
    }
    Ok(resolved)
}

impl Api {
    pub(super) async fn launch_rpc(
        &self,
        caller: &Caller<'_>,
        method: &str,
        params: &Value,
    ) -> Reply {
        match method {
            "launch.info" => self.launch_info(caller, params),
            "launch.isProtocolRegistered" => {
                self.launch_is_protocol_registered(caller, params).await
            }
            "launch.registerProtocol" | "launch.unregisterProtocol" => {
                self.launch_manage_protocol(caller, method, params).await
            }
            "launch.dispatch" => self.launch_dispatch(caller, params).await,
            _ => Err(INVALID_PARAMS),
        }
    }

    fn launch_info(&self, caller: &Caller<'_>, params: &Value) -> Reply {
        let app_id = resolve_target_app(caller, params)?;
        let session = self
            .sessions
            .read()
            .unwrap()
            .get(&app_id)
            .cloned()
            .ok_or(UNKNOWN_APP)?;

        let protocols = self
            .control
            .as_ref()
            .and_then(|control| {
                control
                    .config
                    .read()
                    .unwrap()
                    .apps
                    .iter()
                    .find(|a| a.id == app_id)
                    .and_then(|a| a.launch.as_ref())
                    .map(|cfg| {
                        cfg.protocols
                            .iter()
                            .filter_map(|p| normalize_protocol_scheme(p))
                            .collect::<Vec<_>>()
                    })
            })
            .unwrap_or_default();

        let guard = session.lock().unwrap();
        if guard.token.is_none() {
            return Err(APP_STOPPED);
        }
        if let Principal::App(_) = &caller.principal {
            if guard.token.as_deref() != Some(caller.token) || !allowed(&guard.permissions) {
                return Err(PERMISSION_DENIED);
            }
        }
        let info = LaunchInfo {
            app: app_id,
            instance_id: guard.launch.instance_id.clone(),
            started_at: guard.launch.started_at.unwrap_or(0),
            protocols,
            initial: guard.launch.initial.clone(),
        };
        serde_json::to_value(info).map_err(|_| INTERNAL_ERROR)
    }

    async fn launch_is_protocol_registered(&self, caller: &Caller<'_>, params: &Value) -> Reply {
        let app_id = resolve_target_app(caller, params)?;
        let raw_scheme = required_string(params, "scheme")?;
        let scheme = normalize_protocol_scheme(raw_scheme).ok_or(INVALID_PARAMS)?;
        if !self.sessions.read().unwrap().contains_key(&app_id) {
            return Err(UNKNOWN_APP);
        }
        #[cfg(target_os = "linux")]
        {
            let control = self.control.as_ref().ok_or(LAUNCH_UNAVAILABLE)?;
            let dir = control.runtime_dir.clone();
            let status = tokio::task::spawn_blocking(move || {
                linux::is_protocol_registered(&app_id, &scheme, &dir)
            })
            .await
            .map_err(|_| LAUNCH_UNAVAILABLE)??;
            serde_json::to_value(status).map_err(|_| INTERNAL_ERROR)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (app_id, scheme);
            Err(LAUNCH_UNAVAILABLE)
        }
    }

    async fn launch_manage_protocol(
        &self,
        caller: &Caller<'_>,
        method: &str,
        params: &Value,
    ) -> Reply {
        if !matches!(caller.principal, Principal::Operator) {
            return Err(PERMISSION_DENIED);
        }
        let id = required_string(params, "id")?;
        if !is_valid_app_id(id) {
            return Err(INVALID_PARAMS);
        }
        let raw_scheme = required_string(params, "scheme")?;
        let scheme = normalize_protocol_scheme(raw_scheme).ok_or(INVALID_PARAMS)?;
        #[cfg(target_os = "linux")]
        {
            let control = self.control.as_ref().ok_or(LAUNCH_UNAVAILABLE)?;
            if method == "launch.registerProtocol" {
                let exists = control
                    .config
                    .read()
                    .unwrap()
                    .apps
                    .iter()
                    .any(|a| a.id == id);
                if !exists {
                    return Err(UNKNOWN_APP);
                }
            }
            let id = id.to_owned();
            let dir = control.runtime_dir.clone();
            let register = method == "launch.registerProtocol";
            let result = tokio::task::spawn_blocking(move || {
                if register {
                    linux::register_protocol(&id, &scheme, &dir)
                } else {
                    linux::unregister_protocol(&id, &scheme, &dir)
                }
            })
            .await
            .map_err(|_| LAUNCH_UNAVAILABLE)??;
            serde_json::to_value(result).map_err(|_| INTERNAL_ERROR)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (id, scheme, method);
            Err(LAUNCH_UNAVAILABLE)
        }
    }

    async fn launch_dispatch(&self, caller: &Caller<'_>, params: &Value) -> Reply {
        if !matches!(caller.principal, Principal::Operator) {
            return Err(PERMISSION_DENIED);
        }
        let req = validate_dispatch_request(params)?;
        let files = if req.files.is_empty() {
            Vec::new()
        } else {
            let raw_files = req.files;
            tokio::task::spawn_blocking(move || canonicalize_launch_files(raw_files))
                .await
                .map_err(|_| INTERNAL_ERROR)??
        };

        let session = self
            .sessions
            .read()
            .unwrap()
            .get(&req.id)
            .cloned()
            .ok_or(UNKNOWN_APP)?;

        // Serialize launch authorization check with permission revocations.
        let grant_lock = session.lock().unwrap().grant_lock.clone();
        let _grant = grant_lock.read().await;

        let approved = if let Some(control) = &self.control {
            let dir = control.runtime_dir.clone();
            let app = control
                .config
                .read()
                .unwrap()
                .apps
                .iter()
                .find(|a| a.id == req.id)
                .cloned()
                .ok_or(UNKNOWN_APP)?;
            tokio::task::spawn_blocking(move || {
                let approvals = crate::approvals::read(&dir);
                allowed(&crate::approvals::effective(&approvals, &app))
            })
            .await
            .map_err(|_| INTERNAL_ERROR)?
        } else {
            allowed(&session.lock().unwrap().permissions)
        };
        if !approved {
            return Err(PERMISSION_DENIED);
        }

        let instance = self.reg.read().unwrap().get(&req.id).cloned();
        let mut payload = LaunchPayload {
            id: token().map_err(|_| INTERNAL_ERROR)?,
            app: req.id.clone(),
            cold_start: false,
            received_at: now_ms(),
            url: req.url,
            files,
            args: req.args,
        };

        // Dependencies can lock this instance too. Recheck under the instance
        // lock afterwards and keep it through enqueue to order concurrent opens.
        let mut open_browser_req = None;
        let instance_guard = if let Some(instance) = instance {
            let needs_start = !instance.lock().await.running();
            if needs_start
                && !ensure_dependencies(&self.reg, &req.id)
                    .await
                    .map_err(|_| START_FAILED)?
            {
                return Err(START_FAILED);
            }
            let mut guard = instance.lock_owned().await;
            if !guard.running() {
                guard.reset_restart_state();
                payload.cold_start = true;
                guard
                    .ensure_with_initial(true, Some(payload.clone()))
                    .await
                    .map_err(|_| START_FAILED)?;
            }
            if guard.app.launch.as_ref().is_some_and(|l| l.open_browser) {
                if let Some(url) = guard.domains.as_ref().and_then(|d| d.primary_url("/")) {
                    let runtime_dir = self.control.as_ref().map(|c| c.runtime_dir.clone());
                    open_browser_req = super::windows::ResolvedOpenRequest::build(
                        &req.id,
                        url,
                        guard.app.window.as_ref(),
                        &akbuzat_core::window::WindowOpenOptions::default(),
                        akbuzat_core::window::WindowMode::Tab,
                        runtime_dir.as_deref(),
                    )
                    .ok();
                }
            }
            Some(guard)
        } else {
            None
        };

        {
            let mut guard = session.lock().unwrap();
            if guard.token.is_none() {
                return Err(APP_STOPPED);
            }
            if !allowed(&guard.permissions) {
                return Err(PERMISSION_DENIED);
            }
            let event = json!({
                "topic": launch_received_topic(&req.id),
                "source": LAUNCH_SOURCE,
                "data": &payload,
            });
            guard
                .launch
                .push(Duration::from_secs(LAUNCH_QUEUE_TTL_SECS), event);
        }
        drop(instance_guard);

        let mut opened_browser = false;
        if let Some(open_req) = open_browser_req {
            if super::windows::open_window(&open_req).is_ok() {
                opened_browser = true;
            }
        }

        Ok(json!({
            "id": payload.id,
            "app": payload.app,
            "coldStart": payload.cold_start,
            "openedBrowser": opened_browser,
        }))
    }

    // Only one WebSocket connection can claim each launch event, including during reconnects.
    pub(super) async fn next_launch(&self, token: &str, app: &str) -> Option<Value> {
        let session = self.sessions.read().unwrap().get(app)?.clone();
        loop {
            let ready = {
                let mut guard = session.lock().unwrap();
                if guard.token.as_deref() != Some(token) || !allowed(&guard.permissions) {
                    return None;
                }
                while let Some((expiry, event)) = guard.launch.queue.pop_front() {
                    if expiry > Instant::now() {
                        return Some(event);
                    }
                    eprintln!("launch event expired for {app}");
                }
                guard.launch.ready.clone().notified_owned()
            };
            ready.await;
        }
    }
}

#[cfg(test)]
mod tests;
