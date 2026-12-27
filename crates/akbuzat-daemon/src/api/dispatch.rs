//! Central JSON-RPC method dispatcher delegating to domain handlers.

use crate::api::{Api, Caller};
use akbuzat_core::{
    permissions::is_remote_rpc_method_allowed,
    rpc::{
        find_method, required_string, validate_method_params, Reply, METHODS, METHOD_NOT_FOUND,
        PERMISSION_DENIED, STREAM_REQUIRED,
    },
};
use serde_json::{json, Value};

impl Api {
    pub(crate) async fn dispatch(
        &self,
        caller: &Caller<'_>,
        method: &str,
        params: &Value,
    ) -> Reply {
        if caller.remote() && !is_remote_rpc_method_allowed(method) {
            return Err(PERMISSION_DENIED);
        }
        validate_method_params(method, params)?;
        match method {
            "api.methods" => Ok(json!(METHODS.iter().map(|m| m.0).collect::<Vec<_>>())),
            "api.schema" => Ok(json!({
                "version": 1,
                "methods": METHODS
                    .iter()
                    .map(|(m, a)| json!({"method": m, "params": a}))
                    .collect::<Vec<_>>()
            })),
            "api.describe" => {
                let name = required_string(params, "method")?;
                let (_, args) = find_method(name).ok_or(METHOD_NOT_FOUND)?;
                Ok(json!({"method": name, "params": args}))
            }
            "self.get" => Ok(json!({
                "app": caller.app(),
                "admin": caller.admin(),
                "permissions": caller.permissions,
            })),
            "clients.list" => self.clients_list(caller).await,
            "clients.pair" => self.clients_pair(caller, params).await,
            "clients.revoke" => self.clients_revoke(caller, params).await,
            "clients.qr" => {
                self.clients_qr(caller, required_string(params, "id")?)
                    .await
            }
            "hub.config" => self.hub_config(caller),
            "proxy.session.create" => Err(PERMISSION_DENIED),
            "apps.list" => self.apps_list(caller),
            "apps.get" | "apps.start" | "apps.stop" => {
                self.apps_control(caller, method, params).await
            }
            "apps.logs" => self.apps_logs(caller, params).await,
            "apps.add" => self.apps_add(caller, params).await,
            "apps.remove" => self.apps_remove(caller, params).await,
            "autostart.status" => self.autostart_status(caller).await,
            "autostart.run" => self.autostart_run(caller, params).await,
            "autostart.set" => self.autostart_set(caller, params).await,
            "config.reload" => self.config_reload(caller).await,
            m if m.starts_with("lifecycle.") => self.lifecycle_command(caller, m, params),
            "services.list" => self.services_list(caller),
            "services.cancel" => self.services_cancel(caller, required_string(params, "id")?),
            "services.call" => self.services_call(caller, params).await,
            "events.emit" => self.events_emit(caller, params),
            "tray.list" => self.tray_list(caller),
            "tray.get" => self.tray_get(caller, params),
            "tray.set" => self.tray_set(caller, params),
            "tray.clear" => self.tray_clear(caller, params),
            _ => Err(STREAM_REQUIRED),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{runtime::process::Registry, state::session::SharedSession};
    use akbuzat_tunnel::GrantStore;
    use std::{collections::HashMap, sync::RwLock};
    use tokio::sync::broadcast;

    #[tokio::test]
    async fn application_is_scoped_to_one_generation() {
        let session = SharedSession::default();
        {
            let mut s = session.lock().unwrap();
            s.token = Some("app-secret".into());
            s.permissions = vec!["lifecycle.hold".into()];
        }
        let api = Api {
            grants: GrantStore::new(Default::default()),
            reg: Registry::default(),
            sessions: RwLock::new(HashMap::from([("demo".into(), session.clone())])),
            admin: "operator".into(),
            services: RwLock::new(HashMap::new()),
            pending: Default::default(),
            events: broadcast::channel(8).0,
            client: reqwest::Client::new(),
            tray: crate::tray::TrayManager::noop(&[]),
            autostart: crate::runtime::autostart::AutostartManager::new(Default::default(), false),
            allowed_ui_hosts: Default::default(),
            control: None,
            hub_config: Default::default(),
            remote_status: Default::default(),
            ephemeral_proxies: Default::default(),
        };
        let caller = api.identify("app-secret").unwrap();
        for (method, params) in [
            ("apps.stop", json!({"id": "demo"})),
            ("lifecycle.hold", json!({"app": "other", "reason": "foo"})),
            ("services.call", json!({"method": "other.run"})),
            ("events.emit", json!({"topic": "admin"})),
        ] {
            assert_eq!(
                api.dispatch(&caller, method, &params).await,
                Err(PERMISSION_DENIED)
            );
        }
        let grant = api
            .dispatch(
                &caller,
                "lifecycle.hold",
                &json!({"reason": "build", "ttl": 1}),
            )
            .await
            .unwrap();
        assert!(session.lock().unwrap().held());
        session.lock().unwrap().reset();
        assert!(!session.lock().unwrap().held());
        assert!(api.identify("app-secret").is_none());
        assert_eq!(
            api.dispatch(&caller, "lifecycle.renew", &json!({"id": grant["id"]}))
                .await,
            Err(PERMISSION_DENIED)
        );
    }
}
