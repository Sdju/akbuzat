//! Explicit operator actions. Registration and reload never write to the user's menu.
use super::{Api, Caller, Principal};
use akbuzat_core::{
    id::is_valid_app_id,
    rpc::{required_string, Reply, DESKTOP_UNAVAILABLE, INVALID_PARAMS, PERMISSION_DENIED},
};
use serde_json::Value;

#[cfg(target_os = "linux")]
mod linux;

impl Api {
    pub(super) async fn desktop(&self, caller: &Caller<'_>, method: &str, params: &Value) -> Reply {
        if !matches!(caller.principal, Principal::Operator) {
            return Err(PERMISSION_DENIED);
        }
        let id = required_string(params, "id")?;
        if !is_valid_app_id(id) {
            return Err(INVALID_PARAMS);
        }
        #[cfg(target_os = "linux")]
        {
            use akbuzat_core::rpc::{CONFIG_INVALID, UNKNOWN_APP};
            let control = self.control.as_ref().ok_or(DESKTOP_UNAVAILABLE)?;
            let app = if method == "desktop.install" {
                let cfg = control.config.read().unwrap();
                let app = cfg.apps.iter().find(|a| a.id == id).ok_or(UNKNOWN_APP)?;
                if !app.desktop.as_ref().is_some_and(|d| d.enabled)
                    || control
                        .domains
                        .read()
                        .unwrap()
                        .apps
                        .get(id)
                        .and_then(|d| d.primary_url("/"))
                        .is_none()
                {
                    return Err(CONFIG_INVALID);
                }
                Some(app.clone())
            } else {
                None
            };
            let id = id.to_owned();
            let dir = control.runtime_dir.clone();
            let base = control
                .config_path
                .parent()
                .ok_or(CONFIG_INVALID)?
                .to_owned();
            tokio::task::spawn_blocking(move || linux::manage(&id, &dir, &base, app.as_ref()))
                .await
                .map_err(|_| DESKTOP_UNAVAILABLE)?
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = method;
            Err(DESKTOP_UNAVAILABLE)
        }
    }
}
