use super::*;
use akbuzat_core::Result;
use futures_util::StreamExt;
use zbus::{zvariant::OwnedObjectPath, Connection, Proxy};

const SERVICE: &str = "org.kde.kglobalaccel";

pub(super) async fn probe(bus: &Connection) -> bool {
    let Ok(dbus) = zbus::fdo::DBusProxy::new(bus).await else {
        return false;
    };
    let Ok(name) = zbus::names::BusName::try_from(SERVICE) else {
        return false;
    };
    dbus.name_has_owner(name).await.unwrap_or(false)
}

async fn release(proxy: &Proxy<'_>, component: &str, name: &str) {
    if let Err(err) = proxy
        .call::<_, _, bool>("unregister", &(component, name))
        .await
    {
        eprintln!("KGlobalAccel unregister {name}: {err}");
    }
}

async fn sync(
    api: &Api,
    proxy: &Proxy<'_>,
    component: &str,
    active: &mut BTreeMap<String, Binding>,
) -> Result<bool> {
    let mut retry = false;
    let desired = desired_bindings(api).await?;
    let unchanged = |name: &String, old: &Binding| {
        desired
            .get(name)
            .is_some_and(|b| b.spec.keys == old.spec.keys && b.spec.mode == old.spec.mode)
    };
    for (name, old) in active.iter() {
        if !unchanged(name, old) {
            old.release_if_held(api, "lost");
            release(proxy, component, name).await;
        }
    }
    active.retain(|name, old| unchanged(name, old));
    for (name, b) in desired {
        let key = b.spec.validate()?;
        let action = vec![component, &name, "Akbuzat", &name];
        if !active.contains_key(&name) {
            let current: Vec<i32> = proxy.call("shortcut", &(action.clone(),)).await?;
            if !current.contains(&key)
                && !proxy
                    .call::<_, _, bool>("isGlobalShortcutAvailable", &(key, ""))
                    .await?
            {
                retry = true;
                b.status("conflict");
                continue;
            }
            proxy
                .call::<_, _, ()>("doRegister", &(action.clone(),))
                .await?;
            // SetPresent | NoAutoloading. TOML is authoritative over cached KDE assignments.
            let assigned: Vec<i32> = proxy
                .call("setShortcut", &(action, vec![key], 6u32))
                .await?;
            if assigned != [key] {
                release(proxy, component, &name).await;
                b.status("rejected");
                continue;
            }
        }
        active.insert(name, b);
    }
    Ok(retry)
}

pub(super) async fn serve(api: &Arc<Api>, stop: &mut oneshot::Receiver<()>) -> Result<()> {
    let bus = Connection::session().await?;
    let proxy = Proxy::new(&bus, SERVICE, "/kglobalaccel", "org.kde.KGlobalAccel").await?;
    let mut owner = proxy.receive_owner_changed().await?;
    let dir = api
        .control
        .as_ref()
        .map(|c| c.runtime_dir.as_os_str().as_encoded_bytes())
        .unwrap_or_default();
    let component = format!("akbuzat_{}", &akbuzat_credentials::fingerprint(dir)[..16]);
    let mut active = BTreeMap::new();
    let slots = Arc::new(tokio::sync::Semaphore::new(32));
    loop {
        let retry = sync(api, &proxy, &component, &mut active).await?;
        let deadline = Instant::now() + Duration::from_secs(15);
        if active.is_empty() {
            tokio::select! {
                _ = &mut *stop => return Ok(()),
                _ = api.shortcuts_changed.notified() => continue,
                _ = tokio::time::sleep(Duration::from_secs(15)), if !snapshot(api).is_empty() => continue,
            }
        }
        let path: OwnedObjectPath = proxy.call("getComponent", &(component.as_str(),)).await?;
        let target = Proxy::new(&bus, SERVICE, path, "org.kde.kglobalaccel.Component").await?;
        let mut pressed = target.receive_signal("globalShortcutPressed").await?;
        let mut released = target.receive_signal("globalShortcutReleased").await?;
        for binding in active.values() {
            binding.status("active");
        }
        loop {
            tokio::select! {
                _ = &mut *stop => {
                    for (name, binding) in &active {
                        binding.release_if_held(api, "lost");
                        release(&proxy, &component, name).await;
                    }
                    return Ok(());
                },
                _ = tokio::time::sleep_until(deadline), if retry => break,
                _ = owner.next() => {
                    for binding in active.values() {
                        binding.release_if_held(api, "lost");
                    }
                    active.clear();
                    break;
                },
                _ = api.shortcuts_changed.notified() => break,
                msg = pressed.next() => {
                    let msg = msg.ok_or("shortcut stream closed")?;
                    let (source, id, _): (String, String, i64) = msg.body()?;
                    if source != component { continue; }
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
                msg = released.next() => {
                    let msg = msg.ok_or("shortcut release stream closed")?;
                    let (source, id, _): (String, String, i64) = msg.body()?;
                    if source != component { continue; }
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
    }
}

#[tokio::test]
async fn conflicts_and_denied_events_do_not_replace_static_bindings() {
    let (api, session) = crate::api::dispatch::tests::test_api(&[SHORTCUTS_MANAGE]);
    let caller = api.identify("app-secret").unwrap();
    api.dispatch(
        &caller,
        "shortcuts.register",
        &json!({"id":"dynamic","keys":"Ctrl+Alt+P"}),
    )
    .await
    .unwrap();
    let other = SharedSession::default();
    other.lock().unwrap().shortcuts.configure(&[
        Shortcut {
            id: "start".into(),
            keys: "Alt+Ctrl+p".into(),
            action: TrayAction::AppStart,
            mode: ShortcutMode::Trigger,
        },
        Shortcut {
            id: "event".into(),
            keys: "Alt+Space".into(),
            action: TrayAction::Event {
                id: "test".into(),
                data: None,
            },
            mode: ShortcutMode::Trigger,
        },
    ]);
    api.sessions
        .write()
        .unwrap()
        .insert("other".into(), other.clone());
    let desired = desired_bindings(&api).await.unwrap();
    assert_eq!(desired.len(), 1);
    assert!(desired.contains_key("other:start"));
    assert_eq!(
        other.lock().unwrap().shortcuts.entries["event"].status,
        "denied"
    );
    assert_eq!(
        session.lock().unwrap().shortcuts.entries["dynamic"].status,
        "conflict"
    );
    api.sessions.write().unwrap().remove("other");
    assert!(desired_bindings(&api)
        .await
        .unwrap()
        .contains_key("demo:dynamic"));
}
