//! RPC handlers for `apps.*`, `config.reload`, and `lifecycle.*` methods.

use crate::{
    api::{Api, Caller},
    config::{AppConfig, Config, Transport},
    runtime::{
        endpoint::Endpoint,
        process::{ensure_with_deps, Instance},
    },
};
use akbuzat_core::{
    crypto::ct_eq,
    permissions::{app_get_scope, app_proxy_scope, APPS_LIST, LIFECYCLE_HOLD},
    rpc::{
        required_string, Reply, CONFIG_INVALID, INTERNAL_ERROR, INVALID_PARAMS, PERMISSION_DENIED,
        RELOAD_FAILED, START_FAILED, UNKNOWN_APP,
    },
};
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::sync::Mutex;

impl Api {
    pub(crate) fn apps_list(&self, caller: &Caller<'_>) -> Reply {
        if !caller.remote() && !caller.allows(APPS_LIST) {
            return Err(PERMISSION_DENIED);
        }
        let map = self.reg.read().unwrap();
        let mut ids = map
            .keys()
            .filter(|id| {
                !caller.remote()
                    || caller.allows(&app_get_scope(id))
                    || caller.allows(&app_proxy_scope(id))
            })
            .cloned()
            .collect::<Vec<_>>();
        ids.sort();
        Ok(json!(ids))
    }

    pub(crate) async fn apps_control(
        &self,
        caller: &Caller<'_>,
        method: &str,
        params: &Value,
    ) -> Reply {
        let id = required_string(params, "id")?;
        let proxyable = caller.remote() && caller.allows(&app_proxy_scope(id));
        let can_get = caller.app() == Some(id) || caller.allows_target("apps.get", id);
        let allowed = match method {
            "apps.open" => matches!(caller.principal, super::Principal::Operator),
            "apps.get" => can_get || proxyable,
            "apps.start" | "apps.stop" => caller.allows_target(method, id),
            _ => false,
        };
        if !allowed {
            return Err(PERMISSION_DENIED);
        }
        let instance = self
            .reg
            .read()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or(UNKNOWN_APP)?;

        let open_opts = if method == "apps.open" {
            Some(super::windows::parse_window_options(params)?)
        } else {
            None
        };
        let open_url = if let Some(opts) = &open_opts {
            let rel_path = opts.path.as_deref().unwrap_or("/");
            Some(
                instance
                    .lock()
                    .await
                    .domains
                    .as_ref()
                    .and_then(|d| d.primary_url(rel_path))
                    .ok_or(CONFIG_INVALID)?,
            )
        } else {
            None
        };
        if method == "apps.start" || open_url.is_some() {
            let needs_start = {
                let mut guard = instance.lock().await;
                let running = guard.running();
                if !running {
                    guard.reset_restart_state();
                }
                !running
                    || (guard.app.runtime == crate::config::AppRuntime::Static
                        && !guard.app.depends_on.is_empty())
            };
            if needs_start {
                ensure_with_deps(&self.reg, id, true)
                    .await
                    .map_err(|_| START_FAILED)?;
            }
        }
        let mut app = instance.lock().await;
        if let (Some(url), Some(opts)) = (open_url, open_opts) {
            let runtime_dir = self.control.as_ref().map(|c| c.runtime_dir.clone());
            let req = super::windows::ResolvedOpenRequest::build(
                id,
                url,
                app.app.window.as_ref(),
                &opts,
                akbuzat_core::window::WindowMode::Tab,
                runtime_dir.as_deref(),
            )?;
            let result = super::windows::open_window(&req)
                .map_err(|_| akbuzat_core::rpc::DESKTOP_UNAVAILABLE)?;
            return Ok(json!(result));
        }
        if method == "apps.stop" {
            app.stop().await;
            self.metrics.invalidate(id);
        }
        // Starting or stopping an app alone does not disclose its configuration.
        if caller.remote() || !can_get {
            return if proxyable && app.app.resolved_transport() != Transport::None {
                Ok(json!({"id": id, "running": app.running(), "proxyable": true}))
            } else {
                Ok(json!({"id": id, "running": app.running()}))
            };
        }
        let is_running = app.running();
        let sup = app.supervision();
        let static_cfg = app.app.resolved_static_config();
        let static_root = app
            .app
            .resolved_static_root()
            .map(|p| p.to_string_lossy().into_owned());
        Ok(json!({
            "id": id,
            "running": is_running,
            "runtime": app.app.runtime.as_str(),
            "transport": app.app.resolved_transport().as_str(),
            "lifetime": app.app.lifetime.as_str(),
            "graceSeconds": app.app.grace_seconds,
            "readyCheck": app.app.resolved_ready_check().as_str(),
            "readyPath": app.app.ready_path,
            "startTimeoutSeconds": app.app.start_timeout_seconds,
            "stopTimeoutSeconds": app.app.stop_timeout_seconds,
            "dependsOn": app.app.depends_on,
            "autostart": app.app.autostart,
            "autostartOrder": app.app.autostart_order,
            "autostartDelaySeconds": app.app.autostart_delay_seconds,
            "restart": app.app.restart.as_str(),
            "restartDelaySeconds": app.app.restart_delay_seconds,
            "maxRestarts": app.app.max_restarts,
            "restarts": sup.restarts,
            "restartPending": sup.restart_pending,
            "nextRestartInMs": sup.next_restart_in_ms,
            "restartExhausted": sup.restart_exhausted,
            "lastExitCode": sup.last_exit_code,
            "lastError": sup.last_error,
            "image": app.app.container.as_ref().map(|c| c.image.as_str()),
            "composeFiles": app.app.compose.as_ref().map(|c| &c.files),
            "staticRoot": static_root,
            "spa": static_cfg.as_ref().map(|s| s.spa),
            "staticIndex": static_cfg.as_ref().map(|s| s.index.as_str()),
            "staticBrowse": static_cfg.as_ref().map(|s| s.browse),
            "url": app.domains.as_ref().and_then(|d| d.primary_url("/")),
            "domains": app.domains.as_ref().map(|d| d.pattern_strings()).unwrap_or_default(),
            "leases": app.session.lock().unwrap().list(),
        }))
    }

    pub(crate) async fn apps_logs(&self, caller: &Caller<'_>, params: &Value) -> Reply {
        let id = required_string(params, "id")?;
        if !caller.allows_target("apps.logs", id) {
            return Err(PERMISSION_DENIED);
        }
        let tail = match params.get("tail") {
            None => 200usize,
            Some(v) => v.as_u64().ok_or(INVALID_PARAMS)?.min(2000) as usize,
        };
        let instance = self
            .reg
            .read()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or(UNKNOWN_APP)?;
        let lines = instance.lock().await.logs.tail(tail);
        Ok(json!({
            "id": id,
            "lines": lines,
        }))
    }

    pub(crate) async fn apps_metrics(&self, caller: &Caller<'_>, params: &Value) -> Reply {
        let id = required_string(params, "id")?;
        let allowed = caller.app() == Some(id) || caller.allows_target("apps.metrics", id);
        if !allowed {
            return Err(PERMISSION_DENIED);
        }
        let instance = self
            .reg
            .read()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or(UNKNOWN_APP)?;
        let target = {
            let mut guard = instance.lock().await;
            guard.metrics_target()
        };
        let snapshot = self.metrics.sample(target).await;
        Ok(json!(snapshot))
    }

    pub(crate) async fn apps_add(&self, caller: &Caller<'_>, params: &Value) -> Reply {
        if !caller.admin() {
            return Err(PERMISSION_DENIED);
        }
        let control = self.control.as_ref().ok_or(INTERNAL_ERROR)?;
        let app_cfg: AppConfig =
            serde_json::from_value(params.get("config").cloned().ok_or(INVALID_PARAMS)?)
                .map_err(|_| INVALID_PARAMS)?;
        let persist = params
            .get("persist")
            .and_then(Value::as_bool)
            .unwrap_or(true);

        let mut next_config = control.config.read().unwrap().clone();
        if next_config.apps.iter().any(|a| a.id == app_cfg.id) {
            return Err(CONFIG_INVALID);
        }
        next_config.apps.push(app_cfg.clone());
        let next_domains = next_config.validate().map_err(|_| CONFIG_INVALID)?;

        let app_domains = next_domains.apps.get(&app_cfg.id).cloned();
        let endpoint = Endpoint::new_for_app(&app_cfg, &control.runtime_dir, control.next_index())
            .map_err(|_| CONFIG_INVALID)?;

        let mut instance = Instance::new(app_cfg.clone(), endpoint, app_domains);
        instance.runtime_dir = Some(control.runtime_dir.clone());
        instance.api_url = control.api_url.clone();
        instance.container_api_bridge_port = control.container_api_bridge_port;
        instance.runtime_tag = control.runtime_tag.clone();
        instance.tray = Some(self.tray.clone());
        instance.events = Some(self.events.clone());

        let session = instance.session.clone();
        let id = app_cfg.id.clone();

        if persist {
            next_config
                .save(&control.config_path)
                .map_err(|_| RELOAD_FAILED)?;
        }

        self.sessions.write().unwrap().insert(id.clone(), session);
        self.reg
            .write()
            .unwrap()
            .insert(id.clone(), Arc::new(Mutex::new(instance)));
        *control.domains.write().unwrap() = next_domains.clone();
        *self.allowed_ui_hosts.write().unwrap() = next_domains.allowed_ui_hosts();
        *control.config.write().unwrap() = next_config;
        self.tray
            .register_app(id.clone(), app_cfg.cwd.clone(), app_cfg.tray.clone());
        self.shortcuts_changed.notify_one();

        if let Err(err) = control.reload_caddy(&self.reg).await {
            eprintln!("caddy reload after apps.add({id}) failed: {err}");
            return Err(RELOAD_FAILED);
        }

        Ok(json!({
            "id": id,
            "added": true,
            "persisted": persist,
        }))
    }

    pub(crate) async fn apps_remove(&self, caller: &Caller<'_>, params: &Value) -> Reply {
        let id = required_string(params, "id")?;
        if !caller.allows_target("apps.remove", id) {
            return Err(PERMISSION_DENIED);
        }
        let control = self.control.as_ref().ok_or(INTERNAL_ERROR)?;
        let persist = params
            .get("persist")
            .and_then(Value::as_bool)
            .unwrap_or(true);

        let mut next_config = control.config.read().unwrap().clone();
        let before = next_config.apps.len();
        next_config.apps.retain(|a| a.id != id);
        if next_config.apps.len() == before {
            return Err(UNKNOWN_APP);
        }
        let next_domains = next_config.validate().map_err(|_| CONFIG_INVALID)?;

        if persist {
            next_config
                .save(&control.config_path)
                .map_err(|_| RELOAD_FAILED)?;
        }

        let removed = self.reg.write().unwrap().remove(id);
        self.sessions.write().unwrap().remove(id);
        if let Some(inst) = removed {
            inst.lock().await.stop().await;
        }
        self.metrics.invalidate(id);
        self.tray.unregister_app(id);
        self.shortcuts_changed.notify_one();
        *control.domains.write().unwrap() = next_domains.clone();
        *self.allowed_ui_hosts.write().unwrap() = next_domains.allowed_ui_hosts();
        *control.config.write().unwrap() = next_config;

        if let Err(err) = control.reload_caddy(&self.reg).await {
            eprintln!("caddy reload after apps.remove({id}) failed: {err}");
            return Err(RELOAD_FAILED);
        }

        Ok(json!({
            "id": id,
            "removed": true,
            "persisted": persist,
        }))
    }

    pub(crate) async fn config_reload(&self, caller: &Caller<'_>) -> Reply {
        if !caller.allows("config.reload") {
            return Err(PERMISSION_DENIED);
        }
        let control = self.control.as_ref().ok_or(INTERNAL_ERROR)?;
        let next_config = Config::load(&control.config_path).map_err(|_| CONFIG_INVALID)?;
        let next_domains = next_config.validate().map_err(|_| CONFIG_INVALID)?;

        let dir = control.runtime_dir.clone();
        let approvals = tokio::task::spawn_blocking(move || crate::approvals::read(&dir))
            .await
            .map_err(|_| INTERNAL_ERROR)?;
        let old_ids: Vec<String> = self.reg.read().unwrap().keys().cloned().collect();
        let new_ids: std::collections::HashSet<&str> =
            next_config.apps.iter().map(|a| a.id.as_str()).collect();

        // Stop and remove apps that were deleted from config.
        let mut removed = Vec::new();
        for old_id in &old_ids {
            if !new_ids.contains(old_id.as_str()) {
                let inst = self.reg.write().unwrap().remove(old_id);
                if let Some(inst) = inst {
                    inst.lock().await.stop().await;
                }
                self.sessions.write().unwrap().remove(old_id);
                self.tray.unregister_app(old_id);
                removed.push(old_id.clone());
            }
        }

        // Add new apps or update existing apps (stopping existing ones if their config changed).
        let mut added = Vec::new();
        let mut updated = Vec::new();
        for app_cfg in &next_config.apps {
            let existing = self.reg.read().unwrap().get(&app_cfg.id).cloned();
            let app_domains = next_domains.apps.get(&app_cfg.id).cloned();
            if let Some(inst) = existing {
                let changed = {
                    let guard = inst.lock().await;
                    let permissions_changed = {
                        let session = guard.session.lock().unwrap();
                        session.token.is_some()
                            && session.permissions
                                != crate::approvals::effective(&approvals, app_cfg)
                    };
                    permissions_changed
                        || serde_json::to_value(&guard.app).ok()
                            != serde_json::to_value(app_cfg).ok()
                        || guard.domains.as_ref().map(|d| d.pattern_strings())
                            != app_domains.as_ref().map(|d| d.pattern_strings())
                };
                if !changed {
                    continue;
                }
                inst.lock().await.stop().await;
                updated.push(app_cfg.id.clone());
            } else {
                added.push(app_cfg.id.clone());
            }

            let endpoint =
                Endpoint::new_for_app(app_cfg, &control.runtime_dir, control.next_index())
                    .map_err(|_| CONFIG_INVALID)?;
            let mut instance = Instance::new(app_cfg.clone(), endpoint, app_domains);
            instance.runtime_dir = Some(control.runtime_dir.clone());
            instance.api_url = control.api_url.clone();
            instance.container_api_bridge_port = control.container_api_bridge_port;
            instance.runtime_tag = control.runtime_tag.clone();
            instance.tray = Some(self.tray.clone());
            instance.events = Some(self.events.clone());
            let session = instance.session.clone();

            self.sessions
                .write()
                .unwrap()
                .insert(app_cfg.id.clone(), session);
            self.reg
                .write()
                .unwrap()
                .insert(app_cfg.id.clone(), Arc::new(Mutex::new(instance)));
            self.tray.register_app(
                app_cfg.id.clone(),
                app_cfg.cwd.clone(),
                app_cfg.tray.clone(),
            );
        }

        self.autostart.update_config(next_config.autostart.clone());
        *self.hub_config.write().unwrap() = next_config.hub.clone();
        *self.services.write().unwrap() = next_config.services.clone();
        *control.domains.write().unwrap() = next_domains.clone();
        *self.allowed_ui_hosts.write().unwrap() = next_domains.allowed_ui_hosts();
        *control.config.write().unwrap() = next_config;
        self.shortcuts_changed.notify_one();

        if let Err(err) = control.reload_caddy(&self.reg).await {
            eprintln!("caddy reload after config.reload failed: {err}");
            return Err(RELOAD_FAILED);
        }

        Ok(json!({
            "reloaded": true,
            "added": added,
            "updated": updated,
            "removed": removed,
        }))
    }

    pub(crate) async fn lifecycle_command(
        &self,
        caller: &Caller<'_>,
        method: &str,
        params: &Value,
    ) -> Reply {
        let id = if params.get("app").is_some() {
            required_string(params, "app")?
        } else {
            caller.app().ok_or(INVALID_PARAMS)?
        };
        let delegated =
            caller.admin() || (method == "lifecycle.list" && caller.allows_target(method, id));
        if !delegated && (caller.app() != Some(id) || !caller.allows(LIFECYCLE_HOLD)) {
            return Err(PERMISSION_DENIED);
        }
        let session = self
            .sessions
            .read()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or(UNKNOWN_APP)?;

        // Verify caller generation before any async work.
        {
            let guard = session.lock().unwrap();
            if !delegated
                && !guard
                    .token
                    .as_deref()
                    .is_some_and(|tok| ct_eq(tok.as_bytes(), caller.token.as_bytes()))
            {
                return Err(PERMISSION_DENIED);
            }
        }

        if method == "lifecycle.hold" {
            let prevent_sleep = match params.get("preventSleep") {
                None => false,
                Some(v) => v.as_bool().ok_or(INVALID_PARAMS)?,
            };
            if !prevent_sleep {
                let mut guard = session.lock().unwrap();
                return guard.update(method, params, caller.token, caller.admin());
            }
            if !caller.admin() && !caller.allows(akbuzat_core::permissions::POWER_INHIBIT) {
                return Err(PERMISSION_DENIED);
            }
            let raw_reason = required_string(params, "reason")?;
            let reason = akbuzat_core::power::validate_reason(raw_reason).ok_or(INVALID_PARAMS)?;
            let ttl = params
                .get("ttl")
                .map_or(Some(60), Value::as_u64)
                .filter(|x| (1..=3600).contains(x))
                .ok_or(INVALID_PARAMS)?;
            let grant_lock = session.lock().unwrap().grant_lock.clone();
            let _grant = grant_lock.read_owned().await;
            {
                let guard = session.lock().unwrap();
                if guard.token.is_none() {
                    return Err(akbuzat_core::rpc::APP_STOPPED);
                }
                if !delegated {
                    let token_ok = guard
                        .token
                        .as_deref()
                        .is_some_and(|tok| ct_eq(tok.as_bytes(), caller.token.as_bytes()));
                    let lifecycle_ok = guard
                        .permissions
                        .iter()
                        .any(|p| akbuzat_core::permissions::scope_matches(p, LIFECYCLE_HOLD));
                    let power_ok = guard.permissions.iter().any(|p| {
                        akbuzat_core::permissions::scope_matches(
                            p,
                            akbuzat_core::permissions::POWER_INHIBIT,
                        )
                    });
                    if !token_ok || !lifecycle_ok || !power_ok {
                        return Err(PERMISSION_DENIED);
                    }
                }
            }
            let grant = self
                .power
                .inhibit(id, caller.token, reason.clone(), ttl)
                .await?;
            let insert_res = {
                let mut guard = session.lock().unwrap();
                if guard.token.is_none() {
                    Err(akbuzat_core::rpc::APP_STOPPED)
                } else if !delegated
                    && (!guard
                        .token
                        .as_deref()
                        .is_some_and(|tok| ct_eq(tok.as_bytes(), caller.token.as_bytes()))
                        || !guard
                            .permissions
                            .iter()
                            .any(|p| akbuzat_core::permissions::scope_matches(p, LIFECYCLE_HOLD))
                        || !guard.permissions.iter().any(|p| {
                            akbuzat_core::permissions::scope_matches(
                                p,
                                akbuzat_core::permissions::POWER_INHIBIT,
                            )
                        }))
                {
                    Err(PERMISSION_DENIED)
                } else {
                    let res = guard.insert_hold(caller.token, &reason, ttl, Some(grant.id.clone()));
                    if res.is_ok() {
                        guard.power_owner = Some((self.power.clone(), id.to_owned()));
                    }
                    res
                }
            };
            if let Err(err) = insert_res {
                self.power.release_by_id(id, &grant.id).await;
                return Err(err);
            }
            return insert_res;
        }

        if method == "lifecycle.release" {
            let lease_id = required_string(params, "id")?;
            let power_id = {
                let mut guard = session.lock().unwrap();
                guard.release_hold(lease_id, caller.token, caller.admin())?
            };
            if let Some(pid) = power_id {
                self.power.release_by_id(id, &pid).await;
            }
            return Ok(json!(true));
        }

        if method == "lifecycle.renew" {
            let lease_id = required_string(params, "id")?;
            let (mut reply, power_id) = {
                let mut guard = session.lock().unwrap();
                guard.renew_hold(lease_id, caller.token, caller.admin())?
            };
            if let Some(pid) = power_id {
                if self
                    .power
                    .renew(id, &pid, caller.token, caller.admin())
                    .is_err()
                {
                    session.lock().unwrap().clear_lease_power_id(lease_id);
                    if let Some(obj) = reply.as_object_mut() {
                        obj.remove("preventSleep");
                    }
                }
            }
            return Ok(reply);
        }

        let mut guard = session.lock().unwrap();
        guard.update(method, params, caller.token, caller.admin())
    }
}
