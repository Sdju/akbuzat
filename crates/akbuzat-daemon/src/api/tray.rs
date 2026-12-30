//! RPC handlers for `tray.list`, `tray.get`, `tray.set`, and `tray.clear`.

use crate::api::{Api, Caller};
use akbuzat_core::{
    crypto::ct_eq,
    permissions::TRAY_MANAGE,
    rpc::{required_string, Reply, APP_STOPPED, INVALID_PARAMS, PERMISSION_DENIED, UNKNOWN_APP},
    tray::TraySpec,
};
use serde_json::{json, Value};

impl Api {
    pub(crate) fn tray_list(&self, caller: &Caller<'_>) -> Reply {
        if !caller.allows("tray.list") {
            return Err(PERMISSION_DENIED);
        }
        Ok(self.tray.list())
    }

    pub(crate) fn tray_get(&self, caller: &Caller<'_>, params: &Value) -> Reply {
        let id = resolve_tray_target(caller, params)?;
        if !caller.allows_target("tray.get", id)
            && (caller.app() != Some(id) || !caller.allows(TRAY_MANAGE))
        {
            return Err(PERMISSION_DENIED);
        }
        self.tray.get(id)
    }

    pub(crate) fn tray_set(&self, caller: &Caller<'_>, params: &Value) -> Reply {
        let id = resolve_tray_target(caller, params)?;
        if !caller.admin() && (caller.app() != Some(id) || !caller.allows(TRAY_MANAGE)) {
            return Err(PERMISSION_DENIED);
        }
        let owner_token = verify_tray_session(self, caller, id)?;
        let mut raw = params.as_object().ok_or(INVALID_PARAMS)?.clone();
        raw.remove("app");
        let spec: TraySpec =
            serde_json::from_value(Value::Object(raw)).map_err(|_| INVALID_PARAMS)?;
        self.tray.set_dynamic(id, spec, owner_token)
    }

    pub(crate) fn tray_clear(&self, caller: &Caller<'_>, params: &Value) -> Reply {
        let id = resolve_tray_target(caller, params)?;
        if !caller.admin() && (caller.app() != Some(id) || !caller.allows(TRAY_MANAGE)) {
            return Err(PERMISSION_DENIED);
        }
        let _ = verify_tray_session(self, caller, id)?;
        Ok(json!(self.tray.clear_dynamic(id)?))
    }
}

fn resolve_tray_target<'a>(
    caller: &'a Caller<'_>,
    params: &'a Value,
) -> std::result::Result<&'a str, akbuzat_core::rpc::RpcError> {
    if params.get("app").is_some() {
        required_string(params, "app")
    } else {
        caller.app().ok_or(INVALID_PARAMS)
    }
}

fn verify_tray_session(
    api: &Api,
    caller: &Caller<'_>,
    app_id: &str,
) -> std::result::Result<Option<String>, akbuzat_core::rpc::RpcError> {
    let sessions = api.sessions.read().unwrap();
    if caller.admin() && caller.app() != Some(app_id) {
        if !sessions.contains_key(app_id) {
            return Err(UNKNOWN_APP);
        }
        return Ok(None);
    }
    let session = sessions.get(app_id).ok_or(UNKNOWN_APP)?.lock().unwrap();
    let Some(active) = session.token.as_deref() else {
        return Err(APP_STOPPED);
    };
    if !ct_eq(active.as_bytes(), caller.token.as_bytes()) {
        return Err(PERMISSION_DENIED);
    }
    Ok(Some(caller.token.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{runtime::process::Registry, state::session::SharedSession, tray::TrayManager};
    use akbuzat_tunnel::GrantStore;
    use std::{collections::HashMap, path::PathBuf};
    use tokio::sync::broadcast;

    fn test_api(permissions: Vec<String>) -> (Api, SharedSession) {
        let session = SharedSession::default();
        {
            let mut s = session.lock().unwrap();
            s.token = Some("app-secret".into());
            s.permissions = permissions;
        }
        let tray = TrayManager::noop(&[
            ("demo".into(), PathBuf::from("."), None),
            ("other".into(), PathBuf::from("."), None),
        ]);
        let api = Api {
            grants: GrantStore::new(Default::default()),
            reg: Registry::default(),
            sessions: std::sync::RwLock::new(HashMap::from([
                ("demo".into(), session.clone()),
                ("other".into(), SharedSession::default()),
            ])),
            admin: "operator".into(),
            services: std::sync::RwLock::new(HashMap::new()),
            pending: Default::default(),
            events: broadcast::channel(8).0,
            client: reqwest::Client::new(),
            shortcuts_changed: Default::default(),
            shortcut_capabilities: Default::default(),
            power: crate::api::power::PowerManager::new(),
            metrics: crate::runtime::metrics::MetricsCollector::new(),
            tray,
            autostart: crate::runtime::autostart::AutostartManager::new(Default::default(), false),
            allowed_ui_hosts: Default::default(),
            control: None,
            hub_config: Default::default(),
            remote_status: Default::default(),
            ephemeral_proxies: Default::default(),
        };
        (api, session)
    }

    #[tokio::test]
    async fn tray_rpc_enforces_permissions_and_app_scoping() {
        let (api, _) = test_api(vec![]);
        let app = api.identify("app-secret").unwrap();
        assert_eq!(
            api.dispatch(&app, "tray.set", &json!({"title": "Demo"}))
                .await,
            Err(PERMISSION_DENIED)
        );
        assert_eq!(
            api.dispatch(&app, "tray.list", &json!({})).await,
            Err(PERMISSION_DENIED)
        );

        let (api, session) = test_api(vec!["tray.manage".into()]);
        let app = api.identify("app-secret").unwrap();
        assert_eq!(
            api.dispatch(
                &app,
                "tray.set",
                &json!({"app": "other", "title": "Hijack"})
            )
            .await,
            Err(PERMISSION_DENIED)
        );
        let res = api
            .dispatch(
                &app,
                "tray.set",
                &json!({
                    "title": "Demo",
                    "tooltip": "Ready",
                    "items": [{"id": "open", "label": "Open", "action": {"type": "open_url", "path": "/"}}]
                }),
            )
            .await
            .unwrap();
        assert_eq!(res["active"], true);
        assert_eq!(res["dynamic"], true);
        assert_eq!(res["tray"]["title"], "Demo");

        let op = api.identify("operator").unwrap();
        let list = api.dispatch(&op, "tray.list", &json!({})).await.unwrap();
        assert_eq!(list["apps"].as_array().unwrap().len(), 1);

        assert_eq!(
            api.dispatch(&app, "tray.clear", &json!({})).await.unwrap(),
            json!(true)
        );
        session.lock().unwrap().reset();
        assert!(api.identify("app-secret").is_none());
    }
}
