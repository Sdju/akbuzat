use super::{Api, Caller};
use akbuzat_core::{
    crypto::ct_eq,
    notification::{valid_id, Notification},
    permissions::NOTIFICATIONS_SHOW,
    rpc::{required_string, Reply, INVALID_PARAMS, NOTIFICATIONS_UNAVAILABLE, PERMISSION_DENIED},
};
use serde_json::Value;

#[cfg(target_os = "linux")]
mod linux;

#[cfg(target_os = "linux")]
pub(crate) struct Request {
    id: String,
    show: Option<Notification>,
    reply: tokio::sync::oneshot::Sender<Reply>,
}

impl Api {
    pub(super) async fn notifications_rpc(
        &self,
        caller: &Caller<'_>,
        method: &str,
        params: &Value,
    ) -> Reply {
        let app = caller
            .app()
            .filter(|_| caller.allows(NOTIFICATIONS_SHOW))
            .ok_or(PERMISSION_DENIED)?;
        let session = self
            .sessions
            .read()
            .unwrap()
            .get(app)
            .cloned()
            .ok_or(PERMISSION_DENIED)?;
        let id = required_string(params, "id")?;
        if !valid_id(id) {
            return Err(INVALID_PARAMS);
        }
        let show = if method == "notifications.show" {
            let message: Notification =
                serde_json::from_value(params.clone()).map_err(|_| INVALID_PARAMS)?;
            if !message.valid() {
                return Err(INVALID_PARAMS);
            }
            Some(message)
        } else {
            None
        };
        #[cfg(target_os = "linux")]
        let instance = self
            .reg
            .read()
            .unwrap()
            .get(app)
            .map(std::sync::Arc::downgrade)
            .unwrap_or_default();
        #[cfg(target_os = "linux")]
        let (reply, result) = tokio::sync::oneshot::channel();
        {
            let guard = session.lock().unwrap();
            if !guard
                .token
                .as_ref()
                .is_some_and(|t| ct_eq(t.as_bytes(), caller.token.as_bytes()))
                || !guard
                    .permissions
                    .iter()
                    .any(|p| p == NOTIFICATIONS_SHOW || p == "admin")
            {
                return Err(PERMISSION_DENIED);
            }
            if std::env::var_os("AKBUZAT_NO_NOTIFICATIONS").is_some_and(|v| v == "1") {
                return Err(NOTIFICATIONS_UNAVAILABLE);
            }
            #[cfg(target_os = "linux")]
            {
                use tokio::sync::mpsc;
                let mut guard = guard;
                if guard
                    .notifications
                    .as_ref()
                    .is_none_or(mpsc::Sender::is_closed)
                {
                    if show.is_none() {
                        return Ok(Value::Bool(false));
                    }
                    let (tx, rx) = mpsc::channel(32);
                    tokio::spawn(linux::run(app.to_owned(), instance, rx));
                    guard.notifications = Some(tx);
                }
                guard
                    .notifications
                    .as_ref()
                    .unwrap()
                    .try_send(Request {
                        id: id.into(),
                        show,
                        reply,
                    })
                    .map_err(|_| akbuzat_core::rpc::NOTIFICATION_LIMIT)?;
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = show;
                return Err(NOTIFICATIONS_UNAVAILABLE);
            }
        }
        #[cfg(target_os = "linux")]
        result.await.unwrap_or(Err(NOTIFICATIONS_UNAVAILABLE))
    }
}

#[cfg(test)]
mod tests;
