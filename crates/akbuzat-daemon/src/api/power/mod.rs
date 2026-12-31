//! System sleep inhibition manager (`power.inhibit`, `power.renew`, `power.release`, `power.list`)
//! and integration with `lifecycle.hold({ preventSleep: true })`.

#[cfg(target_os = "linux")]
pub(crate) mod linux;
#[cfg(test)]
mod tests;

use super::{Api, Caller};
#[cfg(any(not(target_os = "linux"), test))]
use akbuzat_core::rpc::POWER_UNAVAILABLE;
use akbuzat_core::{
    crypto::token,
    permissions::POWER_INHIBIT,
    power::{
        validate_reason, validate_ttl, PowerGrant, PowerLeaseInfo, DEFAULT_POWER_TTL_SECS,
        MAX_POWER_LEASES_PER_APP,
    },
    rpc::{
        required_string, Reply, RpcError, APP_STOPPED, INTERNAL_ERROR, INVALID_PARAMS, LEASE_LIMIT,
        PERMISSION_DENIED, UNKNOWN_APP, UNKNOWN_LEASE,
    },
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    sync::{oneshot, Notify},
    time::Instant,
};

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn disabled() -> bool {
    std::env::var_os("AKBUZAT_NO_POWER").is_some_and(|v| v == "1")
}

struct PowerLease {
    app: String,
    owner: String,
    reason: String,
    ttl: u64,
    expires: Instant,
    backend: String,
}

#[derive(Default)]
struct PowerState {
    leases: HashMap<String, PowerLease>,
}

impl PowerState {
    fn expire(&mut self, now: Instant) -> bool {
        let before = self.leases.len();
        self.leases.retain(|_, lease| lease.expires > now);
        self.leases.len() != before
    }

    fn earliest_expiry(&self) -> Option<Instant> {
        self.leases.values().map(|l| l.expires).min()
    }

    fn count_for_app(&self, app: &str) -> usize {
        self.leases.values().filter(|l| l.app == app).count()
    }
}

enum ActiveLock {
    #[cfg(target_os = "linux")]
    Linux(linux::ActiveInhibitor),
    #[cfg(test)]
    Mock(Arc<MockBackend>),
}

impl ActiveLock {
    #[allow(unreachable_patterns)]
    fn backend_name(&self) -> &'static str {
        match self {
            #[cfg(target_os = "linux")]
            Self::Linux(lock) => lock.backend_name(),
            #[cfg(test)]
            Self::Mock(_) => "mock",
            #[cfg(not(any(target_os = "linux", test)))]
            _ => "none",
        }
    }

    #[allow(unreachable_patterns)]
    async fn release(self) {
        match self {
            #[cfg(target_os = "linux")]
            Self::Linux(lock) => lock.release().await,
            #[cfg(test)]
            Self::Mock(mock) => mock.on_release(),
            #[cfg(not(any(target_os = "linux", test)))]
            _ => {}
        }
    }
}

#[cfg(test)]
#[derive(Default)]
pub(crate) struct MockBackend {
    pub(crate) fail_acquire: std::sync::atomic::AtomicBool,
    pub(crate) active: std::sync::atomic::AtomicBool,
    pub(crate) acquire_count: std::sync::atomic::AtomicUsize,
    pub(crate) release_count: std::sync::atomic::AtomicUsize,
}

#[cfg(test)]
impl MockBackend {
    fn on_acquire(&self) -> Result<(), RpcError> {
        use std::sync::atomic::Ordering;
        if self.fail_acquire.load(Ordering::SeqCst) {
            return Err(POWER_UNAVAILABLE);
        }
        self.acquire_count.fetch_add(1, Ordering::SeqCst);
        self.active.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn on_release(&self) {
        use std::sync::atomic::Ordering;
        self.release_count.fetch_add(1, Ordering::SeqCst);
        self.active.store(false, Ordering::SeqCst);
    }
}

enum Backend {
    Os,
    #[cfg(test)]
    Mock(Arc<MockBackend>),
}

impl Backend {
    async fn acquire(&self, reason: &str) -> Result<ActiveLock, RpcError> {
        match self {
            Self::Os => {
                #[cfg(target_os = "linux")]
                {
                    linux::acquire(reason).await.map(ActiveLock::Linux)
                }
                #[cfg(not(target_os = "linux"))]
                {
                    let _ = reason;
                    Err(POWER_UNAVAILABLE)
                }
            }
            #[cfg(test)]
            Self::Mock(mock) => {
                mock.on_acquire()?;
                Ok(ActiveLock::Mock(mock.clone()))
            }
        }
    }
}

pub(crate) struct PowerManager {
    state: Mutex<PowerState>,
    active_lock: tokio::sync::Mutex<Option<ActiveLock>>,
    changed: Notify,
    backend: Backend,
}

impl Default for PowerManager {
    fn default() -> Self {
        Self {
            state: Mutex::new(PowerState::default()),
            active_lock: tokio::sync::Mutex::new(None),
            changed: Notify::new(),
            backend: Backend::Os,
        }
    }
}

pub(crate) struct Worker {
    shutdown_tx: Option<oneshot::Sender<()>>,
    handle: Option<tokio::task::JoinHandle<()>>,
}

impl Worker {
    pub(crate) async fn shutdown(mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.await;
        }
    }
}

impl PowerManager {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    #[cfg(test)]
    pub(crate) fn with_mock(mock: Arc<MockBackend>) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(PowerState::default()),
            active_lock: tokio::sync::Mutex::new(None),
            changed: Notify::new(),
            backend: Backend::Mock(mock),
        })
    }

    pub(crate) fn start(self: &Arc<Self>) -> Worker {
        let manager = self.clone();
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel();
        let handle = tokio::spawn(async move {
            loop {
                let next_expiry = {
                    let mut state = manager.state.lock().unwrap();
                    state.expire(Instant::now());
                    state.earliest_expiry()
                };
                if next_expiry.is_none() {
                    manager.reconcile_backend().await;
                }
                match next_expiry {
                    Some(deadline) => {
                        tokio::select! {
                            biased;
                            _ = &mut shutdown_rx => break,
                            _ = tokio::time::sleep_until(deadline) => {
                                let mut state = manager.state.lock().unwrap();
                                state.expire(Instant::now());
                            }
                            _ = manager.changed.notified() => {}
                        }
                    }
                    None => {
                        tokio::select! {
                            biased;
                            _ = &mut shutdown_rx => break,
                            _ = manager.changed.notified() => {}
                        }
                    }
                }
            }
            manager.shutdown_all().await;
        });
        Worker {
            shutdown_tx: Some(shutdown_tx),
            handle: Some(handle),
        }
    }

    async fn reconcile_backend(&self) {
        let mut active = self.active_lock.lock().await;
        let empty = {
            let mut state = self.state.lock().unwrap();
            state.expire(Instant::now());
            state.leases.is_empty()
        };
        if empty {
            if let Some(lock) = active.take() {
                lock.release().await;
            }
        }
    }

    pub(crate) async fn shutdown_all(&self) {
        let mut active = self.active_lock.lock().await;
        {
            let mut state = self.state.lock().unwrap();
            state.leases.clear();
        }
        if let Some(lock) = active.take() {
            lock.release().await;
        }
    }

    pub(crate) async fn inhibit(
        &self,
        app: &str,
        owner: &str,
        reason: String,
        ttl: u64,
    ) -> Result<PowerGrant, RpcError> {
        let id = token().map_err(|_| INTERNAL_ERROR)?;
        // Fast check before acquiring the OS backend lock.
        {
            let mut state = self.state.lock().unwrap();
            state.expire(Instant::now());
            if state.count_for_app(app) >= MAX_POWER_LEASES_PER_APP {
                return Err(LEASE_LIMIT);
            }
        }

        let mut active = self.active_lock.lock().await;
        let acquired_now = if active.is_none() {
            let lock = self.backend.acquire(&reason).await?;
            *active = Some(lock);
            true
        } else {
            false
        };
        let backend_name = active
            .as_ref()
            .map(ActiveLock::backend_name)
            .unwrap_or("none")
            .to_owned();

        let insert_result = {
            let mut state = self.state.lock().unwrap();
            state.expire(Instant::now());
            if state.count_for_app(app) >= MAX_POWER_LEASES_PER_APP {
                Err(LEASE_LIMIT)
            } else {
                state.leases.insert(
                    id.clone(),
                    PowerLease {
                        app: app.to_owned(),
                        owner: owner.to_owned(),
                        reason,
                        ttl,
                        expires: Instant::now() + Duration::from_secs(ttl),
                        backend: backend_name.clone(),
                    },
                );
                Ok(())
            }
        };

        if let Err(err) = insert_result {
            if acquired_now {
                let empty = self.state.lock().unwrap().leases.is_empty();
                if empty {
                    if let Some(lock) = active.take() {
                        lock.release().await;
                    }
                }
            }
            return Err(err);
        }

        drop(active);
        self.changed.notify_one();
        Ok(PowerGrant {
            id,
            ttl,
            backend: backend_name,
        })
    }

    pub(crate) fn renew(
        &self,
        app: &str,
        id: &str,
        owner: &str,
        admin: bool,
    ) -> Result<PowerGrant, RpcError> {
        let mut state = self.state.lock().unwrap();
        let now = Instant::now();
        state.expire(now);
        let lease = state
            .leases
            .get_mut(id)
            .filter(|l| l.app == app && (admin || l.owner == owner))
            .ok_or(UNKNOWN_LEASE)?;
        lease.expires = now + Duration::from_secs(lease.ttl);
        let grant = PowerGrant {
            id: id.to_owned(),
            ttl: lease.ttl,
            backend: lease.backend.clone(),
        };
        drop(state);
        self.changed.notify_one();
        Ok(grant)
    }

    pub(crate) async fn release(
        &self,
        app: &str,
        id: &str,
        owner: &str,
        admin: bool,
    ) -> Result<bool, RpcError> {
        let removed = {
            let mut state = self.state.lock().unwrap();
            state.expire(Instant::now());
            let allowed = state
                .leases
                .get(id)
                .is_some_and(|l| l.app == app && (admin || l.owner == owner));
            if !allowed {
                return Err(UNKNOWN_LEASE);
            }
            state.leases.remove(id).is_some()
        };
        self.reconcile_backend().await;
        self.changed.notify_one();
        Ok(removed)
    }

    /// Drops a specific lease by ID without owner check (used by linked `lifecycle.release`).
    pub(crate) async fn release_by_id(&self, app: &str, id: &str) {
        {
            let mut state = self.state.lock().unwrap();
            state.expire(Instant::now());
            if state.leases.get(id).is_some_and(|l| l.app == app) {
                state.leases.remove(id);
            }
        }
        self.reconcile_backend().await;
        self.changed.notify_one();
    }

    /// Synchronous cleanup invoked from `Session::reset()` when an app stops or crashes.
    pub(crate) fn release_app_sync(&self, app: &str) {
        let removed = {
            let mut state = self.state.lock().unwrap();
            let before = state.leases.len();
            state.leases.retain(|_, l| l.app != app);
            state.leases.len() != before
        };
        if removed {
            self.changed.notify_one();
        }
    }

    /// Async cleanup invoked when `power.inhibit` permission is revoked.
    pub(crate) async fn release_app(&self, app: &str) {
        {
            let mut state = self.state.lock().unwrap();
            state.leases.retain(|_, l| l.app != app);
        }
        self.reconcile_backend().await;
        self.changed.notify_one();
    }

    pub(crate) fn list(&self, app: &str) -> Vec<PowerLeaseInfo> {
        let mut state = self.state.lock().unwrap();
        let now = Instant::now();
        state.expire(now);
        let mut entries: Vec<PowerLeaseInfo> = state
            .leases
            .iter()
            .filter(|(_, l)| l.app == app)
            .map(|(id, l)| PowerLeaseInfo {
                id: id.clone(),
                reason: l.reason.clone(),
                ttl: l.ttl,
                remaining_ms: l.expires.saturating_duration_since(now).as_millis() as u64,
                backend: l.backend.clone(),
            })
            .collect();
        entries.sort_by(|a, b| a.id.cmp(&b.id));
        entries
    }

    #[cfg(test)]
    pub(crate) fn expire_all_for_test(&self) {
        let mut state = self.state.lock().unwrap();
        let past = Instant::now();
        for lease in state.leases.values_mut() {
            lease.expires = past;
        }
        drop(state);
        self.changed.notify_one();
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) async fn probe_backend(graphical: bool) -> (bool, &'static str, Option<String>) {
    #[cfg(target_os = "linux")]
    {
        linux::probe_backend(graphical).await
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = graphical;
        (false, "none", Some("unsupported operating system".into()))
    }
}

impl Api {
    pub(super) async fn power_rpc(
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
        let delegated =
            caller.admin() || (method == "power.list" && caller.allows_target(method, id));
        if !delegated && (caller.app() != Some(id) || !caller.allows(POWER_INHIBIT)) {
            return Err(PERMISSION_DENIED);
        }
        let session = self
            .sessions
            .read()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or(UNKNOWN_APP)?;

        // Verify app is running and caller token matches the active generation.
        {
            let guard = session.lock().unwrap();
            if guard.token.is_none() {
                return Err(APP_STOPPED);
            }
            if !delegated
                && !guard.token.as_deref().is_some_and(|tok| {
                    akbuzat_core::crypto::ct_eq(tok.as_bytes(), caller.token.as_bytes())
                })
            {
                return Err(PERMISSION_DENIED);
            }
        }

        match method {
            "power.list" => Ok(json!(self.power.list(id))),
            "power.inhibit" => {
                let raw_reason = required_string(params, "reason")?;
                let reason = validate_reason(raw_reason).ok_or(INVALID_PARAMS)?;
                let ttl = match params.get("ttl") {
                    None => DEFAULT_POWER_TTL_SECS,
                    Some(v) => v.as_u64().and_then(validate_ttl).ok_or(INVALID_PARAMS)?,
                };
                let grant_lock = session.lock().unwrap().grant_lock.clone();
                let _grant = grant_lock.read_owned().await;
                // Re-check running state and current permissions under grant_lock before D-Bus.
                {
                    let guard = session.lock().unwrap();
                    if guard.token.is_none() {
                        return Err(APP_STOPPED);
                    }
                    if !delegated {
                        let token_ok = guard.token.as_deref().is_some_and(|tok| {
                            akbuzat_core::crypto::ct_eq(tok.as_bytes(), caller.token.as_bytes())
                        });
                        let perm_ok = guard
                            .permissions
                            .iter()
                            .any(|p| akbuzat_core::permissions::scope_matches(p, POWER_INHIBIT));
                        if !token_ok || !perm_ok {
                            return Err(PERMISSION_DENIED);
                        }
                    }
                }
                let grant = self.power.inhibit(id, caller.token, reason, ttl).await?;
                // Re-verify the app is still running and still holds `power.inhibit` after D-Bus.
                let post_check = {
                    let mut guard = session.lock().unwrap();
                    if guard.token.is_none() {
                        Err(APP_STOPPED)
                    } else if !delegated
                        && (!guard.token.as_deref().is_some_and(|tok| {
                            akbuzat_core::crypto::ct_eq(tok.as_bytes(), caller.token.as_bytes())
                        }) || !guard
                            .permissions
                            .iter()
                            .any(|p| akbuzat_core::permissions::scope_matches(p, POWER_INHIBIT)))
                    {
                        Err(PERMISSION_DENIED)
                    } else {
                        guard.power_owner = Some((self.power.clone(), id.to_owned()));
                        Ok(())
                    }
                };
                if let Err(err) = post_check {
                    self.power.release_by_id(id, &grant.id).await;
                    return Err(err);
                }
                Ok(json!(grant))
            }
            "power.renew" => {
                let lease_id = required_string(params, "id")?;
                let grant = self
                    .power
                    .renew(id, lease_id, caller.token, caller.admin())?;
                Ok(json!(grant))
            }
            "power.release" => {
                let lease_id = required_string(params, "id")?;
                let released = self
                    .power
                    .release(id, lease_id, caller.token, caller.admin())
                    .await?;
                Ok(json!(released))
            }
            _ => Err(PERMISSION_DENIED),
        }
    }
}
