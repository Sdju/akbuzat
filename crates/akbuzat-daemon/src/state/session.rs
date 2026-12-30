//! Per-instance runtime session, token generation scoping, and lifecycle leases.

use crate::approvals::PendingPermissionRequest;
use akbuzat_core::{
    crypto::token,
    rpc::{
        required_string, Reply, APP_STOPPED, INTERNAL_ERROR, INVALID_PARAMS, LEASE_LIMIT,
        UNKNOWN_LEASE,
    },
};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::Instant;

pub type SharedSession = Arc<Mutex<Session>>;

#[derive(Default)]
pub struct Session {
    #[cfg(target_os = "linux")]
    pub(crate) notifications: Option<tokio::sync::mpsc::Sender<crate::api::notifications::Request>>,
    pub(crate) dialog_cancel: Option<(u64, tokio::sync::oneshot::Sender<()>)>,
    pub(crate) next_dialog_id: u64,
    pub(crate) dialog_granted_paths: Vec<(PathBuf, bool)>,
    pub(crate) launch: crate::api::launch::LaunchState,
    pub(crate) shortcuts: crate::api::shortcuts::Bindings,
    pub(crate) power_owner: Option<(Arc<crate::api::power::PowerManager>, String)>,
    pub grant_lock: Arc<tokio::sync::RwLock<()>>,
    pub secret_scope: Option<String>,
    pub token: Option<String>,
    pub permissions: Vec<String>,
    pub pending_permission_requests: Vec<PendingPermissionRequest>,
    pub denied_permissions: HashSet<String>,
    leases: HashMap<String, Lease>,
    pub calls: usize,
    remote_until: Option<Instant>,
}

struct Lease {
    owner: String,
    reason: String,
    ttl: u64,
    expires: Instant,
    power_id: Option<String>,
}

impl Session {
    pub fn reset(&mut self) {
        self.launch.reset();
        self.shortcuts.reset();
        if let Some((power, app_id)) = self.power_owner.take() {
            power.release_app_sync(&app_id);
        }
        #[cfg(target_os = "linux")]
        self.notifications.take();
        self.dialog_cancel.take();
        self.dialog_granted_paths.clear();
        self.secret_scope = None;
        self.token = None;
        self.pending_permission_requests.clear();
        self.denied_permissions.clear();
        self.leases.clear();
        self.calls = 0;
        self.remote_until = None;
    }

    /// Records a host path explicitly selected by the user through `dialogs.*` for this session.
    pub fn record_dialog_path(&mut self, canonical: PathBuf, is_dir_scope: bool) {
        const MAX_GRANTED_PATHS: usize = 512;
        if let Some(existing) = self
            .dialog_granted_paths
            .iter_mut()
            .find(|(p, _)| *p == canonical)
        {
            existing.1 |= is_dir_scope;
            return;
        }
        if self.dialog_granted_paths.len() >= MAX_GRANTED_PATHS {
            self.dialog_granted_paths.remove(0);
        }
        self.dialog_granted_paths.push((canonical, is_dir_scope));
    }

    pub fn touch_remote(&mut self, ttl_secs: u64) {
        let next = Instant::now() + Duration::from_secs(ttl_secs);
        self.remote_until = Some(match self.remote_until {
            Some(existing) if existing > next => existing,
            _ => next,
        });
    }

    fn expire(&mut self) {
        self.leases
            .retain(|_, lease| lease.expires > Instant::now());
        if self.remote_until.is_some_and(|t| t <= Instant::now()) {
            self.remote_until = None;
        }
    }

    pub fn held(&mut self) -> bool {
        self.expire();
        self.calls > 0 || !self.leases.is_empty() || self.remote_until.is_some()
    }

    pub fn list(&mut self) -> Value {
        self.expire();
        json!(self
            .leases
            .iter()
            .map(|(id, lease)| json!({
                "id": id,
                "reason": lease.reason,
                "ttl": lease.ttl,
                "preventSleep": lease.power_id.is_some(),
                "remainingMs": lease
                    .expires
                    .saturating_duration_since(Instant::now())
                    .as_millis()
            }))
            .collect::<Vec<_>>())
    }

    pub fn clear_power_links(&mut self) {
        for lease in self.leases.values_mut() {
            lease.power_id = None;
        }
    }

    pub fn insert_hold(
        &mut self,
        owner: &str,
        reason: &str,
        ttl: u64,
        power_id: Option<String>,
    ) -> Reply {
        self.expire();
        if self.token.is_none() {
            return Err(APP_STOPPED);
        }
        if self.leases.len() >= 256 {
            return Err(LEASE_LIMIT);
        }
        let id = token().map_err(|_| INTERNAL_ERROR)?;
        let prevent_sleep = power_id.is_some();
        self.leases.insert(
            id.clone(),
            Lease {
                owner: owner.into(),
                reason: reason.into(),
                ttl,
                expires: Instant::now() + Duration::from_secs(ttl),
                power_id,
            },
        );
        if prevent_sleep {
            Ok(json!({"id": id, "ttl": ttl, "preventSleep": true}))
        } else {
            Ok(json!({"id": id, "ttl": ttl}))
        }
    }

    pub fn renew_hold(
        &mut self,
        id: &str,
        owner: &str,
        admin: bool,
    ) -> Result<(Value, Option<String>), akbuzat_core::rpc::RpcError> {
        self.expire();
        if self.token.is_none() {
            return Err(APP_STOPPED);
        }
        let lease = self
            .leases
            .get_mut(id)
            .filter(|lease| admin || lease.owner == owner)
            .ok_or(UNKNOWN_LEASE)?;
        lease.expires = Instant::now() + Duration::from_secs(lease.ttl);
        let power_id = lease.power_id.clone();
        let reply = if power_id.is_some() {
            json!({"id": id, "ttl": lease.ttl, "preventSleep": true})
        } else {
            json!({"id": id, "ttl": lease.ttl})
        };
        Ok((reply, power_id))
    }

    pub fn release_hold(
        &mut self,
        id: &str,
        owner: &str,
        admin: bool,
    ) -> Result<Option<String>, akbuzat_core::rpc::RpcError> {
        self.expire();
        if self.token.is_none() {
            return Err(APP_STOPPED);
        }
        let allowed = self
            .leases
            .get(id)
            .is_some_and(|lease| admin || lease.owner == owner);
        if !allowed {
            return Err(UNKNOWN_LEASE);
        }
        let removed = self.leases.remove(id).ok_or(UNKNOWN_LEASE)?;
        Ok(removed.power_id)
    }

    pub fn clear_lease_power_id(&mut self, id: &str) {
        if let Some(lease) = self.leases.get_mut(id) {
            lease.power_id = None;
        }
    }

    pub fn update(&mut self, method: &str, params: &Value, owner: &str, admin: bool) -> Reply {
        self.expire();
        if self.token.is_none() {
            return Err(APP_STOPPED);
        }
        if method == "lifecycle.list" {
            return Ok(self.list());
        }
        if method == "lifecycle.hold" {
            let reason = required_string(params, "reason")?;
            let ttl = params
                .get("ttl")
                .map_or(Some(60), Value::as_u64)
                .filter(|x| (1..=3600).contains(x))
                .ok_or(INVALID_PARAMS)?;
            return self.insert_hold(owner, reason, ttl, None);
        }
        let id = required_string(params, "id")?;
        if method == "lifecycle.release" {
            self.release_hold(id, owner, admin)?;
            return Ok(json!(true));
        }
        let (reply, _) = self.renew_hold(id, owner, admin)?;
        Ok(reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expired_lease_cannot_be_revived() {
        let mut session = Session {
            token: Some("token".into()),
            ..Session::default()
        };
        let grant = session
            .update(
                "lifecycle.hold",
                &json!({"reason": "index"}),
                "token",
                false,
            )
            .unwrap();
        session.leases.values_mut().next().unwrap().expires = Instant::now();
        assert!(session
            .update(
                "lifecycle.renew",
                &json!({"id": grant["id"]}),
                "token",
                false
            )
            .is_err());
        assert!(!session.held());
    }
}
