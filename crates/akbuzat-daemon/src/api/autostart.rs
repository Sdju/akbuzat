//! RPC handlers for `autostart.*` (`autostart.status`, `autostart.run`, `autostart.set`).

use crate::{
    api::{Api, Caller},
    config::RestartPolicy,
};
use akbuzat_core::rpc::{
    required_string, Reply, CONFIG_INVALID, INTERNAL_ERROR, INVALID_PARAMS, PERMISSION_DENIED,
    RELOAD_FAILED, UNKNOWN_APP,
};
use serde_json::{json, Value};

impl Api {
    pub(crate) async fn autostart_status(&self, caller: &Caller<'_>) -> Reply {
        if !caller.allows("autostart.status") {
            return Err(PERMISSION_DENIED);
        }
        Ok(self.autostart.status_json(&self.reg).await)
    }

    pub(crate) async fn autostart_run(&self, caller: &Caller<'_>, params: &Value) -> Reply {
        if !caller.allows("autostart.run") {
            return Err(PERMISSION_DENIED);
        }
        let force = match params.get("force") {
            None => true,
            Some(v) => v.as_bool().ok_or(INVALID_PARAMS)?,
        };
        let res = self
            .autostart
            .trigger(self.reg.clone(), Some(self.events.clone()), force)
            .await;
        serde_json::to_value(res).map_err(|_| INTERNAL_ERROR)
    }

    pub(crate) async fn autostart_set(&self, caller: &Caller<'_>, params: &Value) -> Reply {
        let id = required_string(params, "id")?;
        if !caller.allows_target("autostart.set", id) {
            return Err(PERMISSION_DENIED);
        }
        let control = self.control.as_ref().ok_or(INTERNAL_ERROR)?;
        let persist = match params.get("persist") {
            None => true,
            Some(v) => v.as_bool().ok_or(INVALID_PARAMS)?,
        };

        let enabled = match params.get("enabled") {
            None => None,
            Some(v) => Some(v.as_bool().ok_or(INVALID_PARAMS)?),
        };
        let order = match params.get("order") {
            None => None,
            Some(v) => {
                let n = v.as_i64().ok_or(INVALID_PARAMS)?;
                Some(i32::try_from(n).map_err(|_| INVALID_PARAMS)?)
            }
        };
        let delay_seconds = match params.get("delaySeconds") {
            None => None,
            Some(v) => Some(v.as_u64().ok_or(INVALID_PARAMS)?),
        };
        let restart = match params.get("restart") {
            None => None,
            Some(v) => {
                let s = v.as_str().ok_or(INVALID_PARAMS)?;
                let parsed: RestartPolicy = serde_json::from_value(Value::String(s.to_owned()))
                    .map_err(|_| INVALID_PARAMS)?;
                Some(parsed)
            }
        };
        let restart_delay_seconds = match params.get("restartDelaySeconds") {
            None => None,
            Some(v) => {
                let n = v.as_u64().ok_or(INVALID_PARAMS)?;
                if n == 0 {
                    return Err(INVALID_PARAMS);
                }
                Some(n)
            }
        };
        let max_restarts: Option<Option<u32>> = match params.get("maxRestarts") {
            None => None,
            Some(Value::Null) => Some(None),
            Some(v) => {
                let n = v.as_u64().ok_or(INVALID_PARAMS)?;
                Some(Some(u32::try_from(n).map_err(|_| INVALID_PARAMS)?))
            }
        };

        let mut next_config = control.config.read().unwrap().clone();
        let app_cfg = next_config
            .apps
            .iter_mut()
            .find(|a| a.id == id)
            .ok_or(UNKNOWN_APP)?;

        if let Some(v) = enabled {
            app_cfg.autostart = v;
        }
        if let Some(v) = order {
            app_cfg.autostart_order = v;
        }
        if let Some(v) = delay_seconds {
            app_cfg.autostart_delay_seconds = v;
        }
        if let Some(v) = restart {
            app_cfg.restart = v;
        }
        if let Some(v) = restart_delay_seconds {
            app_cfg.restart_delay_seconds = v;
        }
        if let Some(v) = max_restarts {
            app_cfg.max_restarts = v;
        }

        let updated_app = app_cfg.clone();
        next_config.validate().map_err(|_| CONFIG_INVALID)?;

        if persist {
            next_config
                .save(&control.config_path)
                .map_err(|_| RELOAD_FAILED)?;
        }

        let inst = self.reg.read().unwrap().get(id).cloned();
        if let Some(inst) = inst {
            let mut guard = inst.lock().await;
            guard.app.autostart = updated_app.autostart;
            guard.app.autostart_order = updated_app.autostart_order;
            guard.app.autostart_delay_seconds = updated_app.autostart_delay_seconds;
            guard.app.restart = updated_app.restart;
            guard.app.restart_delay_seconds = updated_app.restart_delay_seconds;
            guard.app.max_restarts = updated_app.max_restarts;
        }
        *control.config.write().unwrap() = next_config;

        Ok(json!({
            "id": id,
            "autostart": updated_app.autostart,
            "autostartOrder": updated_app.autostart_order,
            "autostartDelaySeconds": updated_app.autostart_delay_seconds,
            "restart": updated_app.restart.as_str(),
            "restartDelaySeconds": updated_app.restart_delay_seconds,
            "maxRestarts": updated_app.max_restarts,
            "persisted": persist,
        }))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        api::{Api, RuntimeControl},
        config::{AppConfig, Config, RestartPolicy},
        runtime::{
            autostart::AutostartManager,
            endpoint::Endpoint,
            process::{new_registry, Instance},
        },
    };
    use akbuzat_tunnel::GrantStore;
    use serde_json::json;
    use std::{
        collections::HashMap,
        sync::{atomic::AtomicUsize, Arc, RwLock},
    };
    use tokio::{
        sync::{broadcast, Mutex},
        time::{sleep, Duration},
    };

    async fn worker_api(name: &str) -> (Api, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("ak-{name}-api-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let cfg_path = dir.join("akbuzat.toml");

        let config: Config = toml::from_str(
            r#"
            [[apps]]
            id = "worker"
            argv = ["node", "-e", "setTimeout(() => {}, 5000)"]
            transport = "none"
            ready_check = "none"
            "#,
        )
        .unwrap();
        let domains = config.validate().unwrap();
        config.save(&cfg_path).unwrap();

        let app_cfg: AppConfig = config.apps[0].clone();
        let endpoint = Endpoint::new_for_app(&app_cfg, &dir, 0).unwrap();
        let inst = Arc::new(Mutex::new(Instance::new(app_cfg, endpoint, None)));
        let session = inst.lock().await.session.clone();
        let reg = new_registry(HashMap::from([("worker".into(), inst.clone())]));

        let control = Arc::new(RuntimeControl {
            config_path: cfg_path.clone(),
            runtime_dir: dir.clone(),
            runtime_tag: "test".into(),
            api_url: "http://127.0.0.1:1/api/v1/rpc".into(),
            api_addr: "127.0.0.1:1".parse().unwrap(),
            caddy_admin_addr: None,
            auth_address: String::new(),
            auth_secret: String::new(),
            container_api_bridge_port: None,
            config: RwLock::new(config),
            domains: Arc::new(RwLock::new(domains)),
            next_endpoint_index: AtomicUsize::new(1),
        });

        let api = Api {
            grants: GrantStore::new(dir.join("clients")),
            reg: reg.clone(),
            sessions: RwLock::new(HashMap::from([("worker".into(), session)])),
            admin: "op-token".into(),
            services: RwLock::new(HashMap::new()),
            pending: Default::default(),
            events: broadcast::channel(32).0,
            client: reqwest::Client::new(),
            shortcuts_changed: Default::default(),
            shortcut_capabilities: Default::default(),
            power: crate::api::power::PowerManager::new(),
            metrics: crate::runtime::metrics::MetricsCollector::new(),
            tray: crate::tray::TrayManager::noop(&[]),
            autostart: AutostartManager::new(Default::default(), false),
            allowed_ui_hosts: Default::default(),
            control: Some(control),
            hub_config: Default::default(),
            remote_status: Default::default(),
            ephemeral_proxies: Default::default(),
        };

        (api, dir)
    }

    #[tokio::test]
    async fn reload_rejects_unsigned_requests_and_revokes_previous_token() {
        let (api, dir) = worker_api("permissions").await;
        let path = dir.join("akbuzat.toml");
        let mut config = Config::load(&path).unwrap();
        let operator = api.identify("op-token").unwrap();
        for (token, permissions) in [("first", vec!["admin".to_string()]), ("second", vec![])] {
            config.apps[0].permissions = permissions.clone();
            config.save(&path).unwrap();
            let result = api
                .dispatch(&operator, "config.reload", &json!({}))
                .await
                .unwrap();
            assert_eq!(result["updated"], json!(["worker"]));
            assert!(api.identify("first").is_none());
            let session = api.sessions.read().unwrap()["worker"].clone();
            session.lock().unwrap().token = Some(token.into());
            let caller = api.identify(token).unwrap();
            assert!(!caller.admin());
            assert!(caller.permissions.is_empty());
        }

        let manager = crate::api::Caller {
            principal: crate::api::Principal::App("manager".into()),
            token: "manager-token",
            permissions: vec!["apps.stop.worker".into()],
        };
        let status = api
            .dispatch(&manager, "apps.stop", &json!({"id":"worker"}))
            .await
            .unwrap();
        assert_eq!(status, json!({"id":"worker","running":false}));
        assert!(api.identify("second").is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn autostart_set_run_and_status_roundtrip() {
        let (api, dir) = worker_api("autostart").await;
        let cfg_path = dir.join("akbuzat.toml");
        let inst = api.reg.read().unwrap()["worker"].clone();
        let caller = api.identify("op-token").unwrap();

        let updated = api
            .dispatch(
                &caller,
                "autostart.set",
                &json!({
                    "id": "worker",
                    "enabled": true,
                    "order": -5,
                    "restart": "on-failure",
                    "restartDelaySeconds": 3,
                    "maxRestarts": 4,
                    "persist": true,
                }),
            )
            .await
            .unwrap();
        assert_eq!(updated["autostart"], true);
        assert_eq!(updated["autostartOrder"], -5);
        assert_eq!(updated["restart"], "on-failure");
        assert_eq!(updated["maxRestarts"], 4);

        // Verify persisted TOML on disk.
        let reloaded = Config::load(&cfg_path).unwrap();
        assert!(reloaded.apps[0].autostart);
        assert_eq!(reloaded.apps[0].autostart_order, -5);
        assert_eq!(reloaded.apps[0].restart, RestartPolicy::OnFailure);
        assert_eq!(reloaded.apps[0].max_restarts, Some(4));

        // Trigger autostart.run and wait for worker to come up.
        let run = api
            .dispatch(&caller, "autostart.run", &json!({}))
            .await
            .unwrap();
        assert_eq!(run["started"], true);
        assert_eq!(run["queued"], json!(["worker"]));

        for _ in 0..50 {
            let st = api
                .dispatch(&caller, "autostart.status", &json!({}))
                .await
                .unwrap();
            if st["running"] == false {
                assert_eq!(st["apps"][0]["id"], "worker");
                assert_eq!(st["apps"][0]["phase"], "running");
                assert_eq!(st["apps"][0]["running"], true);
                break;
            }
            sleep(Duration::from_millis(50)).await;
        }

        inst.lock().await.stop().await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
