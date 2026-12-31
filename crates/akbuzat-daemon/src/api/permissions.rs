//! Runtime permission queries, dynamic app requests, operator denials, and live updates.

use crate::{
    api::{Api, Caller, Principal},
    approvals::PendingPermissionRequest,
};
#[cfg(target_os = "linux")]
use akbuzat_core::permissions::NOTIFICATIONS_SHOW;
use akbuzat_core::{
    crypto::token,
    permissions::{
        is_app_requestable_scope, permissions_changed_topic, scope_matches,
        validate_permission_scope, DIALOGS_OPEN, LAUNCH_RECEIVE, OPERATOR_SOURCE,
        PERMISSIONS_REQUESTED_TOPIC, POWER_INHIBIT, SHORTCUTS_MANAGE, TRAY_MANAGE,
    },
    rpc::{
        required_string, Reply, RpcError, APP_STOPPED, INTERNAL_ERROR, INVALID_PARAMS,
        PERMISSION_DENIED, PERMISSION_REQUEST_LIMIT, UNKNOWN_APP,
    },
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_PENDING_REQUESTS: usize = 32;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn optional_reason(params: &Value) -> Result<Option<String>, RpcError> {
    let Some(value) = params.get("reason") else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    let raw = value.as_str().ok_or(INVALID_PARAMS)?.trim();
    if raw.is_empty() || raw.len() > 256 || raw.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(INVALID_PARAMS);
    }
    Ok(Some(raw.to_owned()))
}

impl Api {
    fn snapshot_pending_requests(&self) -> HashMap<String, Vec<PendingPermissionRequest>> {
        let sessions = self.sessions.read().unwrap();
        let mut out = HashMap::new();
        for (id, session) in sessions.iter() {
            let pending = session.lock().unwrap().pending_permission_requests.clone();
            if !pending.is_empty() {
                out.insert(id.clone(), pending);
            }
        }
        out
    }

    pub(crate) fn permissions_query(&self, caller: &Caller<'_>, params: &Value) -> Reply {
        let Some(app_id) = caller.app() else {
            return Err(PERMISSION_DENIED);
        };
        let name = required_string(params, "name")?;
        if !validate_permission_scope(name) {
            return Err(INVALID_PARAMS);
        }
        let session = self
            .sessions
            .read()
            .unwrap()
            .get(app_id)
            .cloned()
            .ok_or(UNKNOWN_APP)?;
        let declared = self.control.as_ref().is_some_and(|c| {
            c.config
                .read()
                .unwrap()
                .apps
                .iter()
                .find(|a| a.id == app_id)
                .is_some_and(|a| a.permissions.iter().any(|p| scope_matches(p, name)))
        });
        let guard = session.lock().unwrap();
        if guard.token.is_none() {
            return Err(APP_STOPPED);
        }
        let state = if guard.permissions.iter().any(|p| scope_matches(p, name)) {
            "granted"
        } else if guard
            .pending_permission_requests
            .iter()
            .any(|r| r.name == name)
        {
            "pending"
        } else if guard.denied_permissions.contains(name) {
            "denied"
        } else {
            "prompt"
        };
        Ok(json!({
            "name": name,
            "state": state,
            "declared": declared,
        }))
    }

    pub(crate) fn permissions_request(&self, caller: &Caller<'_>, params: &Value) -> Reply {
        let Some(app_id) = caller.app() else {
            return Err(PERMISSION_DENIED);
        };
        let name = required_string(params, "name")?;
        if !is_app_requestable_scope(name) {
            return Err(INVALID_PARAMS);
        }
        let reason = optional_reason(params)?;
        let session = self
            .sessions
            .read()
            .unwrap()
            .get(app_id)
            .cloned()
            .ok_or(UNKNOWN_APP)?;
        let created = {
            let mut guard = session.lock().unwrap();
            if guard.token.is_none() {
                return Err(APP_STOPPED);
            }
            if guard.permissions.iter().any(|p| scope_matches(p, name)) {
                return Ok(json!({
                    "id": Value::Null,
                    "name": name,
                    "status": "granted",
                }));
            }
            if let Some(existing) = guard
                .pending_permission_requests
                .iter_mut()
                .find(|r| r.name == name)
            {
                if reason.is_some() {
                    existing.reason = reason;
                }
                return Ok(json!({
                    "id": existing.id,
                    "name": existing.name,
                    "status": "pending",
                }));
            }
            if guard.pending_permission_requests.len() >= MAX_PENDING_REQUESTS {
                return Err(PERMISSION_REQUEST_LIMIT);
            }
            let req = PendingPermissionRequest {
                id: token().map_err(|_| INTERNAL_ERROR)?,
                name: name.to_owned(),
                reason,
                created_at: now_ms(),
            };
            guard.denied_permissions.remove(name);
            guard.pending_permission_requests.push(req.clone());
            req
        };
        let _ = self.events.send(json!({
            "topic": PERMISSIONS_REQUESTED_TOPIC,
            "source": app_id,
            "data": {
                "app": app_id,
                "request": created,
            },
        }));
        Ok(json!({
            "id": created.id,
            "name": created.name,
            "status": "pending",
        }))
    }

    pub(crate) async fn permissions_operator(
        &self,
        caller: &Caller<'_>,
        method: &str,
        params: &Value,
    ) -> Reply {
        if !matches!(caller.principal, Principal::Operator) {
            return Err(PERMISSION_DENIED);
        }
        let control = self.control.as_ref().ok_or(INTERNAL_ERROR)?;
        if method == "permissions.list" {
            let apps = control.config.read().unwrap().apps.clone();
            let dir = control.runtime_dir.clone();
            let pending = self.snapshot_pending_requests();
            return tokio::task::spawn_blocking(move || {
                crate::approvals::manage_with_pending(
                    &dir,
                    &apps,
                    &pending,
                    "permissions.list",
                    &json!({}),
                )
            })
            .await
            .map_err(|_| INTERNAL_ERROR)?;
        }

        let id = required_string(params, "id")?;
        let session = self.sessions.read().unwrap().get(id).cloned();
        let grant_lock = session
            .as_ref()
            .map(|s| s.lock().unwrap().grant_lock.clone());
        let _grant = match grant_lock {
            Some(lock) => Some(lock.write_owned().await),
            None => None,
        };

        if method == "permissions.deny" {
            let revision = required_string(params, "revision")?;
            let selection = params
                .get("permissions")
                .map(|value| serde_json::from_value::<Vec<String>>(value.clone()))
                .transpose()
                .map_err(|_| INVALID_PARAMS)?;
            let apps = control.config.read().unwrap().apps.clone();
            let dir = control.runtime_dir.clone();
            let pending = self.snapshot_pending_requests();
            let app_id = id.to_owned();
            let rev = revision.to_owned();
            tokio::task::spawn_blocking(move || {
                crate::approvals::check_revision(&dir, &apps, &pending, &app_id, &rev)
            })
            .await
            .map_err(|_| INTERNAL_ERROR)??;

            let Some(session) = session else {
                return Err(INVALID_PARAMS);
            };
            let (denied_names, effective, remaining) = {
                let mut guard = session.lock().unwrap();
                let to_deny: Vec<String> = match selection {
                    Some(list) => {
                        if list.is_empty()
                            || list.iter().any(|name| {
                                !guard
                                    .pending_permission_requests
                                    .iter()
                                    .any(|r| r.name == *name)
                            })
                        {
                            return Err(INVALID_PARAMS);
                        }
                        list
                    }
                    None => {
                        if guard.pending_permission_requests.is_empty() {
                            return Err(INVALID_PARAMS);
                        }
                        guard
                            .pending_permission_requests
                            .iter()
                            .map(|r| r.name.clone())
                            .collect()
                    }
                };
                guard
                    .pending_permission_requests
                    .retain(|r| !to_deny.contains(&r.name));
                for name in &to_deny {
                    guard.denied_permissions.insert(name.clone());
                }
                (
                    to_deny,
                    guard.permissions.clone(),
                    guard.pending_permission_requests.clone(),
                )
            };
            self.emit_permissions_changed(id, &effective, &[], &[], &denied_names);
            return Ok(json!({
                "id": id,
                "denied": denied_names,
                "pendingRequests": remaining,
            }));
        }

        let old_effective = session
            .as_ref()
            .map(|s| s.lock().unwrap().permissions.clone())
            .unwrap_or_default();
        let apps = control.config.read().unwrap().apps.clone();
        let dir = control.runtime_dir.clone();
        let pending = self.snapshot_pending_requests();
        let operation = method.to_owned();
        let input = params.clone();
        let result = tokio::task::spawn_blocking(move || {
            crate::approvals::manage_with_pending(&dir, &apps, &pending, &operation, &input)
        })
        .await
        .map_err(|_| INTERNAL_ERROR)??;

        let new_effective: Vec<String> =
            serde_json::from_value(result["effective"].clone()).unwrap_or_default();
        let admin_changed = old_effective.iter().any(|p| p == "admin")
            != new_effective.iter().any(|p| p == "admin");

        if admin_changed {
            let instance = self.reg.read().unwrap().get(id).cloned();
            if let Some(instance) = instance {
                instance.lock().await.stop().await;
                self.shortcuts_changed.notify_one();
            }
            return Ok(result);
        }

        let granted: Vec<String> = new_effective
            .iter()
            .filter(|p| !old_effective.contains(p))
            .cloned()
            .collect();
        let revoked: Vec<String> = old_effective
            .iter()
            .filter(|p| !new_effective.contains(p))
            .cloned()
            .collect();

        let mut is_running = false;
        let mut notify_shortcuts = false;
        let mut clear_tray = false;
        let mut clear_power = false;

        if let Some(session) = session {
            let mut guard = session.lock().unwrap();
            is_running = guard.token.is_some();
            if is_running {
                guard.permissions = new_effective.clone();
                guard
                    .pending_permission_requests
                    .retain(|r| !new_effective.iter().any(|p| scope_matches(p, &r.name)));
                guard
                    .denied_permissions
                    .retain(|d| !new_effective.iter().any(|p| scope_matches(p, d)));
                let still_has_shortcuts = guard
                    .permissions
                    .iter()
                    .any(|p| scope_matches(p, SHORTCUTS_MANAGE));
                if !still_has_shortcuts
                    && old_effective
                        .iter()
                        .any(|p| scope_matches(p, SHORTCUTS_MANAGE))
                {
                    guard.shortcuts.reset();
                    notify_shortcuts = true;
                } else if granted.iter().any(|p| p == SHORTCUTS_MANAGE) {
                    notify_shortcuts = true;
                }
                let still_has_tray = guard
                    .permissions
                    .iter()
                    .any(|p| scope_matches(p, TRAY_MANAGE));
                if !still_has_tray && old_effective.iter().any(|p| scope_matches(p, TRAY_MANAGE)) {
                    clear_tray = true;
                }
                #[cfg(target_os = "linux")]
                {
                    let still_has_notifications = guard
                        .permissions
                        .iter()
                        .any(|p| scope_matches(p, NOTIFICATIONS_SHOW));
                    if !still_has_notifications
                        && old_effective
                            .iter()
                            .any(|p| scope_matches(p, NOTIFICATIONS_SHOW))
                    {
                        guard.notifications.take();
                    }
                }
                let still_has_dialogs = guard
                    .permissions
                    .iter()
                    .any(|p| scope_matches(p, DIALOGS_OPEN));
                if !still_has_dialogs
                    && old_effective.iter().any(|p| scope_matches(p, DIALOGS_OPEN))
                {
                    guard.dialog_cancel.take();
                }
                let still_has_launch = guard
                    .permissions
                    .iter()
                    .any(|p| scope_matches(p, LAUNCH_RECEIVE));
                if !still_has_launch
                    && old_effective
                        .iter()
                        .any(|p| scope_matches(p, LAUNCH_RECEIVE))
                {
                    guard.launch.clear_queue();
                }
                let still_has_power = guard
                    .permissions
                    .iter()
                    .any(|p| scope_matches(p, POWER_INHIBIT));
                if !still_has_power
                    && old_effective
                        .iter()
                        .any(|p| scope_matches(p, POWER_INHIBIT))
                {
                    guard.clear_power_links();
                    clear_power = true;
                }
            }
        }

        if clear_power {
            self.power.release_app(id).await;
        }
        if clear_tray {
            let _ = self.tray.clear_dynamic(id);
        }
        if notify_shortcuts {
            self.shortcuts_changed.notify_one();
        }
        if is_running && (!granted.is_empty() || !revoked.is_empty()) {
            self.emit_permissions_changed(id, &new_effective, &granted, &revoked, &[]);
        }
        Ok(result)
    }

    fn emit_permissions_changed(
        &self,
        app_id: &str,
        effective: &[String],
        granted: &[String],
        revoked: &[String],
        denied: &[String],
    ) {
        let _ = self.events.send(json!({
            "topic": permissions_changed_topic(app_id),
            "source": OPERATOR_SOURCE,
            "data": {
                "app": app_id,
                "effective": effective,
                "granted": granted,
                "revoked": revoked,
                "denied": denied,
            },
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::dispatch::tests::test_api;

    #[tokio::test]
    async fn app_can_query_and_request_permissions_with_dedup_and_limits() {
        let (api, session) = test_api(&["lifecycle.hold"]);
        let app = api.identify("app-secret").unwrap();
        let op = api.identify("operator").unwrap();

        // Operator cannot call app-only methods.
        assert_eq!(
            api.dispatch(&op, "permissions.query", &json!({"name": "tray.manage"}))
                .await,
            Err(PERMISSION_DENIED)
        );
        assert_eq!(
            api.dispatch(&op, "permissions.request", &json!({"name": "tray.manage"}))
                .await,
            Err(PERMISSION_DENIED)
        );

        // App cannot request admin or invalid scopes.
        for bad in [
            "admin",
            "",
            "unknown.scope",
            "events.emit.permissions.changed.demo",
        ] {
            assert_eq!(
                api.dispatch(&app, "permissions.request", &json!({"name": bad}))
                    .await,
                Err(INVALID_PARAMS),
                "bad scope: {bad}"
            );
        }

        // Granted permission returns granted immediately.
        assert_eq!(
            api.dispatch(
                &app,
                "permissions.query",
                &json!({"name": "lifecycle.hold"})
            )
            .await
            .unwrap()["state"],
            "granted"
        );
        assert_eq!(
            api.dispatch(
                &app,
                "permissions.request",
                &json!({"name": "lifecycle.hold"})
            )
            .await
            .unwrap()["status"],
            "granted"
        );

        // Unapproved permission starts in prompt, transitions to pending, deduplicates.
        assert_eq!(
            api.dispatch(
                &app,
                "permissions.query",
                &json!({"name": "notifications.show"})
            )
            .await
            .unwrap()["state"],
            "prompt"
        );
        let mut events = api.events.subscribe();
        let first = api
            .dispatch(
                &app,
                "permissions.request",
                &json!({"name": "notifications.show", "reason": "Show build status"}),
            )
            .await
            .unwrap();
        assert_eq!(first["status"], "pending");
        let evt = events.try_recv().unwrap();
        assert_eq!(evt["topic"], PERMISSIONS_REQUESTED_TOPIC);
        assert_eq!(evt["source"], "demo");
        assert_eq!(evt["data"]["request"]["name"], "notifications.show");

        let second = api
            .dispatch(
                &app,
                "permissions.request",
                &json!({"name": "notifications.show", "reason": "Updated reason"}),
            )
            .await
            .unwrap();
        assert_eq!(second["id"], first["id"]);
        assert_eq!(
            api.dispatch(
                &app,
                "permissions.query",
                &json!({"name": "notifications.show"})
            )
            .await
            .unwrap()["state"],
            "pending"
        );

        // Simulate denial and re-request.
        {
            let mut guard = session.lock().unwrap();
            guard.pending_permission_requests.clear();
            guard.denied_permissions.insert("notifications.show".into());
        }
        assert_eq!(
            api.dispatch(
                &app,
                "permissions.query",
                &json!({"name": "notifications.show"})
            )
            .await
            .unwrap()["state"],
            "denied"
        );
        let retry = api
            .dispatch(
                &app,
                "permissions.request",
                &json!({"name": "notifications.show"}),
            )
            .await
            .unwrap();
        assert_eq!(retry["status"], "pending");
        assert_ne!(retry["id"], first["id"]);

        // Resetting session clears pending and denied state.
        session.lock().unwrap().reset();
        assert!(session
            .lock()
            .unwrap()
            .pending_permission_requests
            .is_empty());
        assert!(session.lock().unwrap().denied_permissions.is_empty());
    }
}
