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
            "permissions.list" | "permissions.grant" | "permissions.revoke"
            | "permissions.deny" => self.permissions_operator(caller, method, params).await,
            "permissions.query" => self.permissions_query(caller, params),
            "permissions.request" => self.permissions_request(caller, params),
            "clients.list" => self.clients_list(caller).await,
            "clients.pair" => self.clients_pair(caller, params).await,
            "clients.revoke" => self.clients_revoke(caller, params).await,
            "clients.qr" => {
                self.clients_qr(caller, required_string(params, "id")?)
                    .await
            }
            "hub.config" => self.hub_config(caller),
            "proxy.session.create" => Err(PERMISSION_DENIED),
            "desktop.install" | "desktop.uninstall" => self.desktop(caller, method, params).await,
            "apps.list" => self.apps_list(caller),
            "apps.get" | "apps.open" | "apps.start" | "apps.stop" => {
                self.apps_control(caller, method, params).await
            }
            "apps.logs" => self.apps_logs(caller, params).await,
            "apps.metrics" => self.apps_metrics(caller, params).await,
            "apps.add" => self.apps_add(caller, params).await,
            "apps.remove" => self.apps_remove(caller, params).await,
            "autostart.status" => self.autostart_status(caller).await,
            "autostart.run" => self.autostart_run(caller, params).await,
            "autostart.set" => self.autostart_set(caller, params).await,
            "config.reload" => self.config_reload(caller).await,
            m if m.starts_with("lifecycle.") => self.lifecycle_command(caller, m, params).await,
            "power.list" | "power.inhibit" | "power.renew" | "power.release" => {
                self.power_rpc(caller, method, params).await
            }
            "services.list" => self.services_list(caller),
            "services.cancel" => self.services_cancel(caller, required_string(params, "id")?),
            "services.call" => self.services_call(caller, params).await,
            "events.emit" => self.events_emit(caller, params),
            "secrets.available" | "secrets.get" | "secrets.set" | "secrets.delete" => {
                self.secrets_rpc(caller, method, params).await
            }
            "notifications.show" | "notifications.close" => {
                self.notifications_rpc(caller, method, params).await
            }
            "shortcuts.capabilities"
            | "shortcuts.list"
            | "shortcuts.register"
            | "shortcuts.unregister" => self.shortcuts_rpc(caller, method, params),
            "storage.info" | "storage.getUserFolder" | "storage.getAppFolder" => {
                self.storage_rpc(caller, method, params).await
            }
            "system.info" | "system.capabilities" => self.system_rpc(caller, method).await,
            "dialogs.pickDirectory" | "dialogs.openFiles" | "dialogs.saveFile" => {
                self.dialogs_rpc(caller, method, params).await
            }
            "shell.openExternal"
            | "shell.openPath"
            | "shell.showItemInFolder"
            | "shell.trashItem" => self.shell_rpc(caller, method, params).await,
            "launch.info"
            | "launch.isProtocolRegistered"
            | "launch.registerProtocol"
            | "launch.unregisterProtocol"
            | "launch.dispatch" => self.launch_rpc(caller, method, params).await,
            "tray.list" => self.tray_list(caller),
            "tray.get" => self.tray_get(caller, params),
            "tray.set" => self.tray_set(caller, params),
            "tray.clear" => self.tray_clear(caller, params),
            "windows.open" => self.windows_rpc(caller, method, params).await,
            _ => Err(STREAM_REQUIRED),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{runtime::process::Registry, state::session::SharedSession};
    use akbuzat_tunnel::GrantStore;
    use std::{collections::HashMap, sync::RwLock};
    use tokio::sync::broadcast;

    pub(crate) fn test_api(permissions: &[&str]) -> (Api, SharedSession) {
        let session = SharedSession::default();
        {
            let mut s = session.lock().unwrap();
            s.token = Some("app-secret".into());
            s.permissions = permissions.iter().map(|p| p.to_string()).collect();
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
            shortcuts_changed: Default::default(),
            shortcut_capabilities: Default::default(),
            power: crate::api::power::PowerManager::new(),
            metrics: crate::runtime::metrics::MetricsCollector::new(),
            tray: crate::tray::TrayManager::noop(&[]),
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
    async fn local_admin_keeps_app_identity_and_expires_with_session() {
        let (api, session) = test_api(&["admin"]);
        let caller = api.identify("app-secret").unwrap();
        assert_eq!(
            api.dispatch(&caller, "self.get", &json!({})).await.unwrap(),
            json!({"app":"demo", "admin":true, "permissions":["admin"]})
        );
        let mut events = api.events.subscribe();
        api.dispatch(&caller, "events.emit", &json!({"topic":"demo.done"}))
            .await
            .unwrap();
        assert_eq!(events.try_recv().unwrap()["source"], "demo");
        api.dispatch(&caller, "hub.config", &json!({}))
            .await
            .unwrap();
        session.lock().unwrap().reset();
        assert!(api.identify("app-secret").is_none());

        let remote = Caller {
            principal: crate::api::Principal::Remote,
            token: "remote",
            permissions: vec![
                "admin".into(),
                "apps.get.*".into(),
                "apps.start.worker".into(),
            ],
        };
        for method in [
            "permissions.list",
            "permissions.grant",
            "permissions.revoke",
            "permissions.deny",
        ] {
            for principal in [&caller, &remote] {
                assert_eq!(
                    api.dispatch(principal, method, &json!({})).await,
                    Err(PERMISSION_DENIED)
                );
            }
        }
        for method in ["permissions.query", "permissions.request"] {
            assert_eq!(
                api.dispatch(&remote, method, &json!({"name": "tray.manage"}))
                    .await,
                Err(PERMISSION_DENIED)
            );
        }
        for method in ["apps.open", "desktop.install", "desktop.uninstall"] {
            for principal in [&caller, &remote] {
                assert_eq!(
                    api.dispatch(principal, method, &json!({"id":"demo"})).await,
                    Err(PERMISSION_DENIED)
                );
            }
        }
        assert!(!remote.admin());
        assert!(!remote.allows("services.echo.copy"));
        assert!(!remote.allows_target("apps.get", "worker"));
        assert!(remote.allows_target("apps.start", "worker"));
        assert_eq!(
            api.dispatch(&remote, "hub.config", &json!({})).await,
            Err(PERMISSION_DENIED)
        );
    }

    #[tokio::test]
    async fn grants_are_limited_to_the_named_action_and_target() {
        let (api, _) = test_api(&[
            "apps.get.*",
            "apps.stop.worker",
            "apps.logs.worker",
            "autostart.status",
            "hub.config",
            "apps.add",
            "clients.pair",
            "apps.*",
            "*",
        ]);
        let caller = api.identify("app-secret").unwrap();
        for method in ["autostart.status", "hub.config"] {
            api.dispatch(&caller, method, &json!({})).await.unwrap();
        }
        for (method, params) in [
            ("apps.stop", json!({"id":"worker2"})),
            ("apps.start", json!({"id":"worker"})),
            ("apps.logs", json!({"id":"demo"})),
            ("apps.list", json!({})),
            ("apps.add", json!({"config":{}})),
            ("apps.remove", json!({"id":"worker"})),
            (
                "clients.pair",
                json!({"id":"phone","hub":"x","publicKey":"y"}),
            ),
            ("clients.list", json!({})),
            ("clients.revoke", json!({"id":"phone"})),
            ("autostart.run", json!({})),
            ("autostart.set", json!({"id":"worker","enabled":true})),
            ("config.reload", json!({})),
            ("tray.list", json!({})),
        ] {
            assert_eq!(
                api.dispatch(&caller, method, &params).await,
                Err(PERMISSION_DENIED),
                "{method}"
            );
        }
        for method in ["apps.get", "apps.stop", "apps.logs"] {
            assert_eq!(
                api.dispatch(&caller, method, &json!({"id":"worker"})).await,
                Err(akbuzat_core::rpc::UNKNOWN_APP),
                "{method}"
            );
        }
    }

    #[tokio::test]
    async fn application_is_scoped_to_one_generation() {
        let (api, session) = test_api(&["lifecycle.hold"]);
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
