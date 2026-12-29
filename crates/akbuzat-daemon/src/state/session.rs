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
}

impl Session {
    pub fn reset(&mut self) {
        self.launch.reset();
        self.shortcuts.reset();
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
                "remainingMs": lease
                    .expires
                    .saturating_duration_since(Instant::now())
                    .as_millis()
            }))
            .collect::<Vec<_>>())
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
            if self.leases.len() >= 256 {
                return Err(LEASE_LIMIT);
            }
            let id = token().map_err(|_| INTERNAL_ERROR)?;
            self.leases.insert(
                id.clone(),
                Lease {
                    owner: owner.into(),
                    reason: reason.into(),
                    ttl,
                    expires: Instant::now() + Duration::from_secs(ttl),
                },
            );
            return Ok(json!({"id": id, "ttl": ttl}));
        }
        let id = required_string(params, "id")?;
        let lease = self
            .leases
            .get_mut(id)
            .filter(|lease| admin || lease.owner == owner)
            .ok_or(UNKNOWN_LEASE)?;
        if method == "lifecycle.release" {
            self.leases.remove(id);
            return Ok(json!(true));
        }
        lease.expires = Instant::now() + Duration::from_secs(lease.ttl);
        Ok(json!({"id": id, "ttl": lease.ttl}))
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
