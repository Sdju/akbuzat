//! RPC handlers for `clients.*` pairing, revocation, listing, and QR generation.

use crate::api::{Api, Caller};
use akbuzat_core::{
    id::valid_id,
    peer::Grant,
    qr::qr_data_url,
    rpc::{
        required_string, Reply, INTERNAL_ERROR, INVALID_PARAMS, PERMISSION_DENIED, UNKNOWN_CLIENT,
    },
};
use serde_json::{json, Value};

impl Api {
    pub(crate) async fn clients_list(&self, caller: &Caller<'_>) -> Reply {
        if !caller.allows("clients.list") {
            return Err(PERMISSION_DENIED);
        }
        let store = self.grants.clone();
        let list = tokio::task::spawn_blocking(move || store.list())
            .await
            .map_err(|_| INTERNAL_ERROR)?
            .map_err(|_| INTERNAL_ERROR)?;
        let statuses = self.remote_status.read().unwrap().clone();
        Ok(json!(list
            .into_iter()
            .map(|(id, grant)| {
                let mut summary = grant.summary(id.clone());
                if let Some(status) = statuses.get(&id) {
                    if let Some(obj) = summary.as_object_mut() {
                        obj.insert("status".into(), json!(status));
                    }
                }
                summary
            })
            .collect::<Vec<_>>()))
    }

    pub(crate) fn hub_config(&self, caller: &Caller<'_>) -> Reply {
        if !caller.allows("hub.config") {
            return Err(PERMISSION_DENIED);
        }
        let cfg = self.hub_config.read().unwrap();
        Ok(json!({
            "url": cfg.normalized_url(),
            "hasToken": cfg.resolved_token().is_some(),
        }))
    }

    pub(crate) async fn clients_pair(&self, caller: &Caller<'_>, params: &Value) -> Reply {
        if !caller.admin() {
            return Err(PERMISSION_DENIED);
        }
        let id = required_string(params, "id")?.to_owned();
        let hub = required_string(params, "hub")?.to_owned();
        let key = required_string(params, "publicKey")?.to_owned();
        let permissions = match params.get("permissions") {
            None => vec![],
            Some(v) => v
                .as_array()
                .ok_or(INVALID_PARAMS)?
                .iter()
                .map(|item| {
                    item.as_str()
                        .filter(|s| !s.is_empty() && s.len() <= 256)
                        .map(str::to_owned)
                        .ok_or(INVALID_PARAMS)
                })
                .collect::<std::result::Result<Vec<_>, _>>()?,
        };
        let store = self.grants.clone();
        tokio::task::spawn_blocking(move || {
            let grant = store
                .pair(&id, &hub, &key, permissions)
                .map_err(|_| INVALID_PARAMS)?;
            let qr_data_url = qr_data_url(&grant).ok();
            Ok(json!({
                "invitation": grant.invitation(),
                "qrDataUrl": qr_data_url,
            }))
        })
        .await
        .map_err(|_| INTERNAL_ERROR)?
    }

    pub(crate) async fn clients_revoke(&self, caller: &Caller<'_>, params: &Value) -> Reply {
        let id = required_string(params, "id")?;
        if !caller.allows_target("clients.revoke", id) {
            return Err(PERMISSION_DENIED);
        }
        let id = id.to_owned();
        let store = self.grants.clone();
        tokio::task::spawn_blocking(move || store.revoke(&id).map_err(|_| UNKNOWN_CLIENT))
            .await
            .map_err(|_| INTERNAL_ERROR)??;
        Ok(json!(true))
    }

    pub(crate) async fn clients_qr(&self, caller: &Caller<'_>, id: &str) -> Reply {
        if !valid_id(id) {
            return Err(INVALID_PARAMS);
        }
        if !caller.allows_target("clients.qr", id) {
            return Err(PERMISSION_DENIED);
        }
        let path = self.grants.path_for(id);
        tokio::task::spawn_blocking(move || {
            let bytes = std::fs::read(path).map_err(|e| match e.kind() {
                std::io::ErrorKind::NotFound => UNKNOWN_CLIENT,
                _ => INTERNAL_ERROR,
            })?;
            let grant: Grant = serde_json::from_slice(&bytes).map_err(|_| INTERNAL_ERROR)?;
            Ok(json!({"dataUrl": qr_data_url(&grant)?}))
        })
        .await
        .map_err(|_| INTERNAL_ERROR)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{api::Principal, runtime::process::Registry};
    use akbuzat_core::crypto::token;
    use akbuzat_tunnel::GrantStore;
    use std::collections::HashMap;
    use tokio::sync::broadcast;

    #[tokio::test]
    async fn application_can_only_request_its_granted_id() {
        let api = Api {
            grants: GrantStore::new(std::env::temp_dir().join(token().unwrap())),
            reg: Registry::default(),
            sessions: std::sync::RwLock::new(HashMap::new()),
            admin: "operator".into(),
            pending: Default::default(),
            services: std::sync::RwLock::new(HashMap::new()),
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
        let caller = Caller {
            principal: Principal::App("demo".into()),
            token: "demo",
            permissions: vec!["clients.qr.phone".into()],
        };
        for (id, expected) in [
            ("phone", UNKNOWN_CLIENT),
            ("tablet", PERMISSION_DENIED),
            ("../phone", INVALID_PARAMS),
        ] {
            assert_eq!(
                api.dispatch(&caller, "clients.qr", &json!({"id": id}))
                    .await,
                Err(expected)
            );
        }
    }
}
