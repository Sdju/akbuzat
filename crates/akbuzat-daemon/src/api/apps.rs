//! RPC handlers for `apps.*` and `lifecycle.*` methods.

use crate::api::{Api, Caller};
use akbuzat_core::{
    crypto::ct_eq,
    permissions::{app_get_scope, app_method_scope, APPS_LIST, LIFECYCLE_HOLD},
    rpc::{required_string, Reply, INVALID_PARAMS, PERMISSION_DENIED, START_FAILED, UNKNOWN_APP},
};
use serde_json::{json, Value};

impl Api {
    pub(crate) fn apps_list(&self, caller: &Caller<'_>) -> Reply {
        if !caller.remote() && !caller.allows(APPS_LIST) {
            return Err(PERMISSION_DENIED);
        }
        let mut ids = self
            .reg
            .keys()
            .filter(|id| !caller.remote() || caller.allows(&app_get_scope(id)))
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
        if caller.remote() {
            if !caller.allows(&app_method_scope(method, id)) {
                return Err(PERMISSION_DENIED);
            }
        } else if !(caller.admin() || (method == "apps.get" && caller.app() == Some(id))) {
            return Err(PERMISSION_DENIED);
        }
        let mut app = self.reg.get(id).ok_or(UNKNOWN_APP)?.lock().await;
        if method == "apps.start" && !app.running() {
            app.ensure(true).await.map_err(|_| START_FAILED)?;
        }
        if method == "apps.stop" {
            app.stop().await;
        }
        if caller.remote() {
            return Ok(json!({"id": id, "running": app.running()}));
        }
        Ok(json!({
            "id": id,
            "running": app.running(),
            "url": app.domains.primary_url("/"),
            "domains": app.domains.pattern_strings(),
            "leases": app.session.lock().unwrap().list(),
        }))
    }

    pub(crate) fn lifecycle_command(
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
        if !caller.admin() && (caller.app() != Some(id) || !caller.allows(LIFECYCLE_HOLD)) {
            return Err(PERMISSION_DENIED);
        }
        let mut session = self.sessions.get(id).ok_or(UNKNOWN_APP)?.lock().unwrap();
        if !caller.admin()
            && !session
                .token
                .as_deref()
                .is_some_and(|tok| ct_eq(tok.as_bytes(), caller.token.as_bytes()))
        {
            return Err(PERMISSION_DENIED);
        }
        session.update(method, params, caller.token, caller.admin())
    }
}
