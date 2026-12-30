use super::Request;
use crate::runtime::process::Instance;
use akbuzat_core::{
    notification::NotificationAction,
    rpc::{Reply, NOTIFICATIONS_UNAVAILABLE, NOTIFICATION_LIMIT},
};
use futures_util::StreamExt;
use serde_json::json;
use std::{collections::HashMap, sync::Weak, time::Duration};
use tokio::{
    sync::{mpsc, Mutex},
    time::timeout,
};
use zbus::{Connection, Proxy};

const SERVICE: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const WAIT: Duration = Duration::from_secs(5);
type Active = HashMap<String, (u32, Option<NotificationAction>)>;

// A restarted notification server can reuse numeric IDs. Never send an old
// replacement or CloseNotification to a different owner.
async fn connect() -> zbus::Result<(Proxy<'static>, zbus::SignalStream<'static>)> {
    let bus = Connection::session().await?;
    let owner = zbus::fdo::DBusProxy::new(&bus)
        .await?
        .get_name_owner(SERVICE.try_into()?)
        .await?;
    let proxy = Proxy::new_owned(bus, owner, PATH, SERVICE).await?;
    let signals = proxy.receive_all_signals().await?;
    Ok((proxy, signals))
}

async fn apply(proxy: &Proxy<'_>, app: &str, active: &mut Active, req: &mut Request) -> Reply {
    let old = active.get(&req.id).map_or(0, |entry| entry.0);
    let Some(message) = req.show.take() else {
        if old == 0 {
            return Ok(json!(false));
        }
        proxy
            .call::<_, _, ()>("CloseNotification", &(old,))
            .await
            .map_err(|_| NOTIFICATIONS_UNAVAILABLE)?;
        active.remove(&req.id);
        return Ok(json!(true));
    };
    if old == 0 && active.len() >= 32 {
        return Err(NOTIFICATION_LIMIT);
    }
    let actions = if message.action.is_some() {
        vec!["default", "Open"]
    } else {
        vec![]
    };
    let identity = format!("akbuzat-{app}");
    let hints = HashMap::from([(
        "desktop-entry",
        zbus::zvariant::Value::from(identity.as_str()),
    )]);
    let body = message
        .body
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let native: u32 = proxy
        .call(
            "Notify",
            &(
                app,
                old,
                "dialog-information",
                message.title,
                body,
                actions,
                hints,
                -1i32,
            ),
        )
        .await
        .map_err(|_| NOTIFICATIONS_UNAVAILABLE)?;
    if native == 0 {
        return Err(NOTIFICATIONS_UNAVAILABLE);
    }
    active.insert(req.id.clone(), (native, message.action));
    Ok(json!(true))
}

fn signal(active: &mut Active, msg: &zbus::Message) -> Option<NotificationAction> {
    match msg.member()?.as_str() {
        "NotificationClosed" => {
            let (id, _reason) = msg.body::<(u32, u32)>().ok()?;
            active.retain(|_, entry| entry.0 != id);
            None
        }
        "ActionInvoked" => {
            let (id, key) = msg.body::<(u32, String)>().ok()?;
            if key != "default" {
                return None;
            }
            let entry = active.values_mut().find(|entry| entry.0 == id)?;
            entry.1.take()
        }
        _ => None,
    }
}

pub(super) async fn run(
    app: String,
    instance: Weak<Mutex<Instance>>,
    mut rx: mpsc::Receiver<Request>,
) {
    let Ok(Ok((proxy, mut signals))) = timeout(WAIT, connect()).await else {
        return;
    };
    let mut active = Active::new();
    loop {
        tokio::select! {
            request = rx.recv() => {
                let Some(mut req) = request else { break };
                if rx.is_closed() { break; }
                let reply = timeout(WAIT, apply(&proxy, &app, &mut active, &mut req))
                    .await.unwrap_or(Err(NOTIFICATIONS_UNAVAILABLE));
                let failed = reply == Err(NOTIFICATIONS_UNAVAILABLE);
                if failed { rx.close(); }
                let _ = req.reply.send(reply);
                if failed { break; }
            }
            message = signals.next() => {
                let Some(msg) = message else { break };
                let Some(action) = signal(&mut active, &msg) else { continue };
                let Some(instance) = instance.upgrade() else { break };
                let guard = instance.lock().await;
                if rx.is_closed() { break; }
                match action {
                    NotificationAction::OpenUrl { path } => {
                        if let Some(url) = guard.domains.as_ref().and_then(|d| d.primary_url(&path)) {
                            crate::tray::open::open_url(&url);
                        }
                    }
                    NotificationAction::OpenWindow { path } => {
                        if let Some(url) = guard.domains.as_ref().and_then(|d| d.primary_url(&path)) {
                            crate::api::windows::open_app_window_detached(
                                &guard.app,
                                url,
                                guard.runtime_dir.as_deref(),
                            );
                        }
                    }
                }
            }
        }
    }
    rx.close();
    let _ = timeout(
        WAIT,
        futures_util::future::join_all(active.values().map(|(id, _)| async {
            let _ = proxy.call::<_, _, ()>("CloseNotification", &(*id,)).await;
        })),
    )
    .await;
}

#[test]
fn click_is_consumed_once_and_close_forgets_id() {
    let mut active = Active::from([(
        "job".into(),
        (
            7,
            Some(NotificationAction::OpenUrl {
                path: "/jobs/42".into(),
            }),
        ),
    )]);
    let click = zbus::Message::signal(
        None::<&str>,
        None::<&str>,
        PATH,
        SERVICE,
        "ActionInvoked",
        &(7u32, "default"),
    )
    .unwrap();
    assert_eq!(
        signal(&mut active, &click),
        Some(NotificationAction::OpenUrl {
            path: "/jobs/42".into()
        })
    );
    assert_eq!(signal(&mut active, &click), None);
    let close = zbus::Message::signal(
        None::<&str>,
        None::<&str>,
        PATH,
        SERVICE,
        "NotificationClosed",
        &(7u32, 2u32),
    )
    .unwrap();
    signal(&mut active, &close);
    assert!(active.is_empty());
}
