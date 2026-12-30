//! XDG Desktop Portal (`org.freedesktop.portal.GlobalShortcuts`) backend for Linux.

use super::*;
use akbuzat_core::{crypto::token, Result};
use futures_util::StreamExt;
use std::collections::HashMap;
use zbus::{
    zvariant::{OwnedObjectPath, OwnedValue, Value},
    Connection, Proxy,
};

const PORTAL_SERVICE: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const GLOBAL_SHORTCUTS_IFACE: &str = "org.freedesktop.portal.GlobalShortcuts";
const REQUEST_IFACE: &str = "org.freedesktop.portal.Request";
const SESSION_IFACE: &str = "org.freedesktop.portal.Session";

pub(super) async fn probe(bus: &Connection) -> bool {
    let Ok(dbus) = zbus::fdo::DBusProxy::new(bus).await else {
        return false;
    };
    let Ok(name) = zbus::names::BusName::try_from(PORTAL_SERVICE) else {
        return false;
    };
    if !dbus.name_has_owner(name).await.unwrap_or(false) {
        return false;
    }
    let Ok(props) = Proxy::new(
        bus,
        PORTAL_SERVICE,
        PORTAL_PATH,
        "org.freedesktop.DBus.Properties",
    )
    .await
    else {
        return false;
    };
    props
        .call::<_, _, OwnedValue>("Get", &(GLOBAL_SHORTCUTS_IFACE, "version"))
        .await
        .is_ok()
}

fn sender_segment(bus: &Connection) -> Result<String> {
    let name = bus
        .unique_name()
        .ok_or("D-Bus connection has no unique name")?
        .as_str();
    Ok(name.trim_start_matches(':').replace('.', "_"))
}

async fn portal_request<'a, B>(
    bus: &Connection,
    proxy: &Proxy<'a>,
    method: &str,
    build_body: impl FnOnce(String) -> B,
) -> Result<(u32, HashMap<String, OwnedValue>)>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    let handle_token = format!("akbuzat_{}", &token()?[..16]);
    let expected_path = format!(
        "/org/freedesktop/portal/desktop/request/{}/{}",
        sender_segment(bus)?,
        handle_token
    );
    let req_proxy = Proxy::new(bus, PORTAL_SERVICE, expected_path.as_str(), REQUEST_IFACE).await?;
    let mut responses = req_proxy.receive_signal("Response").await?;
    let returned_path: OwnedObjectPath = proxy.call(method, &build_body(handle_token)).await?;
    if returned_path.as_str() != expected_path {
        let alt_proxy = Proxy::new(bus, PORTAL_SERVICE, returned_path, REQUEST_IFACE).await?;
        responses = alt_proxy.receive_signal("Response").await?;
    }
    let msg = tokio::time::timeout(Duration::from_secs(30), responses.next())
        .await
        .map_err(|_| "GlobalShortcuts portal request timed out")?
        .ok_or("GlobalShortcuts portal request stream closed")?;
    let (code, results): (u32, HashMap<String, OwnedValue>) = msg.body()?;
    Ok((code, results))
}

async fn close_session(bus: &Connection, session_path: &str) {
    if let Ok(session_proxy) = Proxy::new(bus, PORTAL_SERVICE, session_path, SESSION_IFACE).await {
        let _ = tokio::time::timeout(
            Duration::from_secs(2),
            session_proxy.call::<_, _, ()>("Close", &()),
        )
        .await;
    }
}

pub(super) async fn serve(api: &Arc<Api>, stop: &mut oneshot::Receiver<()>) -> Result<()> {
    let bus = Connection::session().await?;
    let proxy = Proxy::new(&bus, PORTAL_SERVICE, PORTAL_PATH, GLOBAL_SHORTCUTS_IFACE).await?;
    let mut owner = proxy.receive_owner_changed().await?;

    let session_token = format!("akbuzat_{}", &token()?[..16]);
    let (code, results) = portal_request(&bus, &proxy, "CreateSession", |handle_token| {
        let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
        opts.insert("handle_token", Value::from(handle_token));
        opts.insert("session_handle_token", Value::from(session_token.clone()));
        (opts,)
    })
    .await?;
    if code != 0 {
        return Err(format!("GlobalShortcuts CreateSession failed with code {code}").into());
    }
    let session_handle_str: String = results
        .get("session_handle")
        .and_then(|v| String::try_from(v.clone()).ok())
        .ok_or("GlobalShortcuts CreateSession missing session_handle")?;
    let session_handle = OwnedObjectPath::try_from(session_handle_str.as_str())?;

    let mut activated = proxy.receive_signal("Activated").await?;
    let mut deactivated = proxy.receive_signal("Deactivated").await?;
    let mut active: BTreeMap<String, Binding> = BTreeMap::new();
    let slots = Arc::new(tokio::sync::Semaphore::new(32));

    let result: Result<()> = 'outer: loop {
        let desired = desired_bindings(api).await?;
        let unchanged = desired.len() == active.len()
            && desired.iter().all(|(name, b)| {
                active
                    .get(name)
                    .is_some_and(|old| old.spec.keys == b.spec.keys && old.spec.mode == b.spec.mode)
            });
        if !unchanged {
            for (name, old) in &active {
                if !desired
                    .get(name)
                    .is_some_and(|b| b.spec.keys == old.spec.keys && b.spec.mode == old.spec.mode)
                {
                    old.release_if_held(api, "lost");
                }
            }
            active.clear();
            if !desired.is_empty() {
                let specs: Vec<(String, HashMap<String, Value<'static>>)> = desired
                    .iter()
                    .map(|(name, b)| {
                        let mut props = HashMap::new();
                        props.insert(
                            "description".to_owned(),
                            Value::from(format!("Akbuzat {} ({})", b.app, b.spec.id)),
                        );
                        if let Some(trigger) = b.spec.xdg_trigger() {
                            props.insert("preferred_trigger".to_owned(), Value::from(trigger));
                        }
                        (name.clone(), props)
                    })
                    .collect();
                let (bind_code, bind_results) =
                    portal_request(&bus, &proxy, "BindShortcuts", |handle_token| {
                        let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
                        opts.insert("handle_token", Value::from(handle_token));
                        (session_handle.clone(), specs, "", opts)
                    })
                    .await?;
                if bind_code == 0 {
                    // Check if portal returned explicit bound shortcut IDs; otherwise treat all desired as active.
                    let returned_ids: Option<HashSet<String>> = bind_results
                        .get("shortcuts")
                        .and_then(|v| {
                            Vec::<(String, HashMap<String, OwnedValue>)>::try_from(v.clone()).ok()
                        })
                        .map(|list| list.into_iter().map(|(id, _)| id).collect());
                    for (name, b) in desired {
                        if returned_ids
                            .as_ref()
                            .is_none_or(|ids| ids.is_empty() || ids.contains(&name))
                        {
                            b.status("active");
                            active.insert(name, b);
                        } else {
                            b.status("rejected");
                        }
                    }
                } else {
                    for b in desired.values() {
                        b.status("rejected");
                    }
                }
            }
        }

        if active.is_empty() {
            tokio::select! {
                _ = &mut *stop => break Ok(()),
                _ = owner.next() => break Err("GlobalShortcuts portal owner changed".into()),
                _ = api.shortcuts_changed.notified() => continue,
                _ = tokio::time::sleep(Duration::from_secs(15)), if !snapshot(api).is_empty() => continue,
            }
        }

        loop {
            tokio::select! {
                _ = &mut *stop => break 'outer Ok(()),
                _ = owner.next() => {
                    for binding in active.values() {
                        binding.release_if_held(api, "lost");
                    }
                    active.clear();
                    break 'outer Err("GlobalShortcuts portal owner changed".into());
                },
                _ = api.shortcuts_changed.notified() => break,
                msg = activated.next() => {
                    let msg = msg.ok_or("portal Activated stream closed")?;
                    let (sess, id, _ts, _opts): (OwnedObjectPath, String, u64, HashMap<String, OwnedValue>) = msg.body()?;
                    if sess != session_handle {
                        continue;
                    }
                    if let Some(binding) = active.get(&id).cloned() {
                        let Ok(slot) = slots.clone().try_acquire_owned() else {
                            eprintln!("shortcut queue full");
                            continue;
                        };
                        let api = api.clone();
                        let until = Instant::now() + Duration::from_secs(30);
                        tokio::spawn(async move {
                            let _slot = slot;
                            binding.fire(api, until).await;
                        });
                    }
                },
                msg = deactivated.next() => {
                    let msg = msg.ok_or("portal Deactivated stream closed")?;
                    let (sess, id, _ts, _opts): (OwnedObjectPath, String, u64, HashMap<String, OwnedValue>) = msg.body()?;
                    if sess != session_handle {
                        continue;
                    }
                    if let Some(binding) = active.get(&id).cloned() {
                        let Ok(slot) = slots.clone().try_acquire_owned() else {
                            eprintln!("shortcut queue full");
                            continue;
                        };
                        let api = api.clone();
                        let until = Instant::now() + Duration::from_secs(30);
                        tokio::spawn(async move {
                            let _slot = slot;
                            binding.release(api, until, "released").await;
                        });
                    }
                }
            }
        }
    };

    for binding in active.values() {
        binding.release_if_held(api, "lost");
    }
    close_session(&bus, &session_handle_str).await;
    result
}
