//! Linux sleep inhibition backends: `systemd-logind` (system bus) with XDG Desktop Portal fallback.

use akbuzat_core::{
    crypto::token,
    rpc::{RpcError, POWER_UNAVAILABLE},
};
use futures_util::StreamExt;
use std::{collections::HashMap, time::Duration};
use tokio::time::timeout;
use zbus::{
    zvariant::{OwnedFd, OwnedObjectPath, OwnedValue, Value},
    Connection, Proxy,
};

const LOGIND_SERVICE: &str = "org.freedesktop.login1";
const LOGIND_PATH: &str = "/org/freedesktop/login1";
const LOGIND_IFACE: &str = "org.freedesktop.login1.Manager";

const PORTAL_SERVICE: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const PORTAL_INHIBIT_IFACE: &str = "org.freedesktop.portal.Inhibit";
const PORTAL_REQUEST_IFACE: &str = "org.freedesktop.portal.Request";
/// `org.freedesktop.portal.Inhibit` bitmask flag `4` = Suspend.
const PORTAL_FLAG_SUSPEND: u32 = 4;

const DBUS_TIMEOUT: Duration = Duration::from_secs(2);
const PROBE_TIMEOUT: Duration = Duration::from_millis(1000);

pub(super) enum ActiveInhibitor {
    Logind(OwnedFd),
    Portal {
        bus: Connection,
        request_path: String,
    },
}

impl ActiveInhibitor {
    pub(super) fn backend_name(&self) -> &'static str {
        match self {
            Self::Logind(_) => "systemd-logind",
            Self::Portal { .. } => "portal",
        }
    }

    pub(super) async fn release(self) {
        match self {
            Self::Logind(fd) => {
                drop(fd);
            }
            Self::Portal { bus, request_path } => {
                close_portal_request(&bus, &request_path).await;
            }
        }
    }
}

fn has_graphical_session() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
        || std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty())
}

async fn close_portal_request(bus: &Connection, path: &str) {
    let Ok(proxy) = Proxy::new(bus, PORTAL_SERVICE, path, PORTAL_REQUEST_IFACE).await else {
        return;
    };
    let _ = timeout(DBUS_TIMEOUT, proxy.call::<_, _, ()>("Close", &())).await;
}

async fn acquire_logind(reason: &str) -> Option<ActiveInhibitor> {
    let bus = timeout(DBUS_TIMEOUT, Connection::system())
        .await
        .ok()?
        .ok()?;
    let proxy = timeout(
        DBUS_TIMEOUT,
        Proxy::new(&bus, LOGIND_SERVICE, LOGIND_PATH, LOGIND_IFACE),
    )
    .await
    .ok()?
    .ok()?;
    let fd: OwnedFd = timeout(
        DBUS_TIMEOUT,
        proxy.call("Inhibit", &("sleep", "Akbuzat", reason, "block")),
    )
    .await
    .ok()?
    .ok()?;
    Some(ActiveInhibitor::Logind(fd))
}

async fn acquire_portal(reason: &str) -> Option<ActiveInhibitor> {
    if !has_graphical_session() {
        return None;
    }
    let bus = timeout(DBUS_TIMEOUT, Connection::session())
        .await
        .ok()?
        .ok()?;
    let unique = bus.unique_name()?;
    let sender = unique.as_str().trim_start_matches(':').replace('.', "_");
    let raw_token = token().ok()?;
    let handle_token = format!(
        "akbuzat_power_{}",
        raw_token
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(24)
            .collect::<String>()
    );
    let expected_path = format!("/org/freedesktop/portal/desktop/request/{sender}/{handle_token}");

    let req_proxy = timeout(
        DBUS_TIMEOUT,
        Proxy::new(
            &bus,
            PORTAL_SERVICE,
            expected_path.as_str(),
            PORTAL_REQUEST_IFACE,
        ),
    )
    .await
    .ok()?
    .ok()?;
    let mut responses = timeout(DBUS_TIMEOUT, req_proxy.receive_signal("Response"))
        .await
        .ok()?
        .ok()?;

    let proxy = timeout(
        DBUS_TIMEOUT,
        Proxy::new(&bus, PORTAL_SERVICE, PORTAL_PATH, PORTAL_INHIBIT_IFACE),
    )
    .await
    .ok()?
    .ok()?;
    let mut options: HashMap<&str, Value<'_>> = HashMap::new();
    options.insert("handle_token", Value::from(handle_token.as_str()));
    options.insert("reason", Value::from(reason));
    let request_path: OwnedObjectPath = timeout(
        DBUS_TIMEOUT,
        proxy.call("Inhibit", &("", PORTAL_FLAG_SUSPEND, options)),
    )
    .await
    .ok()?
    .ok()?;
    let active_path = request_path.as_str().to_owned();

    if active_path != expected_path {
        let Ok(Ok(alt_proxy)) = timeout(
            DBUS_TIMEOUT,
            Proxy::new(
                &bus,
                PORTAL_SERVICE,
                active_path.as_str(),
                PORTAL_REQUEST_IFACE,
            ),
        )
        .await
        else {
            close_portal_request(&bus, &active_path).await;
            return None;
        };
        let Ok(Ok(alt_stream)) = timeout(DBUS_TIMEOUT, alt_proxy.receive_signal("Response")).await
        else {
            close_portal_request(&bus, &active_path).await;
            return None;
        };
        responses = alt_stream;
    }

    let response = timeout(DBUS_TIMEOUT, responses.next()).await.ok().flatten();
    let approved = response
        .and_then(|msg| msg.body::<(u32, HashMap<String, OwnedValue>)>().ok())
        .is_some_and(|(code, _)| code == 0);
    if !approved {
        close_portal_request(&bus, &active_path).await;
        return None;
    }

    Some(ActiveInhibitor::Portal {
        bus,
        request_path: active_path,
    })
}

pub(super) async fn acquire(reason: &str) -> Result<ActiveInhibitor, RpcError> {
    if super::disabled() {
        return Err(POWER_UNAVAILABLE);
    }
    if let Some(lock) = acquire_logind(reason).await {
        return Ok(lock);
    }
    if let Some(lock) = acquire_portal(reason).await {
        return Ok(lock);
    }
    Err(POWER_UNAVAILABLE)
}

async fn logind_available() -> bool {
    let Ok(Ok(bus)) = timeout(PROBE_TIMEOUT, Connection::system()).await else {
        return false;
    };
    let Ok(Ok(dbus)) = timeout(PROBE_TIMEOUT, zbus::fdo::DBusProxy::new(&bus)).await else {
        return false;
    };
    if let Ok(Ok(names)) = timeout(PROBE_TIMEOUT, dbus.list_activatable_names()).await {
        if names.iter().any(|n| n.as_str() == LOGIND_SERVICE) {
            return true;
        }
    }
    if let Ok(name) = LOGIND_SERVICE.try_into() {
        if matches!(
            timeout(PROBE_TIMEOUT, dbus.name_has_owner(name)).await,
            Ok(Ok(true))
        ) {
            return true;
        }
    }
    false
}

async fn portal_inhibit_available() -> bool {
    let Ok(Ok(bus)) = timeout(PROBE_TIMEOUT, Connection::session()).await else {
        return false;
    };
    let Ok(Ok(proxy)) = timeout(
        PROBE_TIMEOUT,
        Proxy::new(&bus, PORTAL_SERVICE, PORTAL_PATH, PORTAL_INHIBIT_IFACE),
    )
    .await
    else {
        return false;
    };
    matches!(
        timeout(PROBE_TIMEOUT, proxy.get_property::<u32>("version")).await,
        Ok(Ok(v)) if v >= 1
    )
}

pub(crate) async fn probe_backend(graphical: bool) -> (bool, &'static str, Option<String>) {
    if super::disabled() {
        return (false, "none", Some("disabled by AKBUZAT_NO_POWER".into()));
    }
    if logind_available().await {
        return (true, "systemd-logind", None);
    }
    if graphical && portal_inhibit_available().await {
        return (true, "portal", None);
    }
    let reason = if graphical {
        "neither systemd-logind nor XDG Desktop Portal Inhibit is available"
    } else {
        "systemd-logind is unavailable on system D-Bus"
    };
    (false, "none", Some(reason.into()))
}
