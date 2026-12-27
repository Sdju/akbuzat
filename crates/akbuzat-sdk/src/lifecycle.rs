//! Lifecycle lease guard with automatic background renewal.

use crate::{client::AkbuzatClient, error::SdkResult, types::LeaseGrant};
use std::time::Duration;
use tokio::sync::watch;

/// Active lifecycle lease that automatically renews every `ttl / 3` seconds.
///
/// Call [`Lease::release`] explicitly to await release confirmation. If dropped
/// without calling `release`, the background renewal task is stopped immediately
/// and a best-effort async release is spawned on the Tokio runtime.
pub struct Lease {
    client: AkbuzatClient,
    id: String,
    ttl: u64,
    reason: String,
    app: Option<String>,
    released: bool,
    stop_tx: watch::Sender<bool>,
    lost_rx: watch::Receiver<Option<String>>,
    renew_task: Option<tokio::task::JoinHandle<()>>,
}

impl Lease {
    pub(crate) fn start(
        client: AkbuzatClient,
        grant: LeaseGrant,
        reason: String,
        app: Option<String>,
    ) -> Self {
        let (stop_tx, mut stop_rx) = watch::channel(false);
        let (lost_tx, lost_rx) = watch::channel(None);
        let renew_client = client.clone();
        let renew_id = grant.id.clone();
        let renew_app = app.clone();
        let interval = Duration::from_millis((grant.ttl.saturating_mul(333)).max(100));

        let handle = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = stop_rx.changed() => {
                        if *stop_rx.borrow() {
                            break;
                        }
                    }
                    _ = tokio::time::sleep(interval) => {
                        if *stop_rx.borrow() {
                            break;
                        }
                        if let Err(err) = renew_client
                            .lifecycle_renew(&renew_id, renew_app.as_deref())
                            .await
                        {
                            let _ = lost_tx.send(Some(err.to_string()));
                            break;
                        }
                    }
                }
            }
        });

        Self {
            client,
            id: grant.id,
            ttl: grant.ttl,
            reason,
            app,
            released: false,
            stop_tx,
            lost_rx,
            renew_task: Some(handle),
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn ttl(&self) -> u64 {
        self.ttl
    }

    pub fn reason(&self) -> &str {
        &self.reason
    }

    /// Returns `true` if automatic renewal failed and the lease may have expired.
    pub fn is_lost(&self) -> bool {
        self.lost_rx.borrow().is_some()
    }

    /// Returns a watch receiver that becomes `Some(error_message)` if renewal fails.
    pub fn lost_watcher(&self) -> watch::Receiver<Option<String>> {
        self.lost_rx.clone()
    }

    /// Manually renews the lease immediately.
    pub async fn renew(&self) -> SdkResult<LeaseGrant> {
        self.client
            .lifecycle_renew(&self.id, self.app.as_deref())
            .await
    }

    /// Stops automatic renewal and releases the lease on the daemon.
    pub async fn release(mut self) -> SdkResult<bool> {
        self.released = true;
        let _ = self.stop_tx.send(true);
        if let Some(handle) = self.renew_task.take() {
            handle.abort();
        }
        self.client
            .lifecycle_release(&self.id, self.app.as_deref())
            .await
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if self.released {
            return;
        }
        self.released = true;
        let _ = self.stop_tx.send(true);
        if let Some(handle) = self.renew_task.take() {
            handle.abort();
        }
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            let client = self.client.clone();
            let id = self.id.clone();
            let app = self.app.clone();
            rt.spawn(async move {
                let _ = client.lifecycle_release(&id, app.as_deref()).await;
            });
        }
    }
}
