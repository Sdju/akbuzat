use super::*;
use akbuzat_core::Result;
use futures_util::StreamExt;
use std::collections::HashSet;
use zbus::{zvariant::OwnedObjectPath, Connection, Proxy};

const SERVICE: &str = "org.kde.kglobalaccel";

async fn release(proxy: &Proxy<'_>, component: &str, name: &str) {
    if let Err(err) = proxy
        .call::<_, _, bool>("unregister", &(component, name))
        .await
    {
        eprintln!("KGlobalAccel unregister {name}: {err}");
    }
}

// Static events may start a stopped app, so check the signed grant even before
// the app has a session token. Built-in actions come directly from operator TOML.
async fn desired_bindings(api: &Api) -> Result<BTreeMap<String, Binding>> {
    let bindings = snapshot(api);
    let mut grants = HashSet::new();
    if bindings
        .iter()
        .any(|b| !b.dynamic && matches!(b.spec.action, TrayAction::Event { .. }))
    {
        grants = approved_apps(api.control.clone()).await?;
    }
    let mut desired = BTreeMap::new();
    let mut used = HashSet::new();
    for b in bindings {
        if !b.dynamic
            && matches!(b.spec.action, TrayAction::Event { .. })
            && !grants.contains(&b.app)
        {
            b.status("denied");
            continue;
        }
        let code = b.spec.validate()?;
        if !used.insert(code) {
            b.status("conflict");
            continue;
        }
        desired.insert(format!("{}:{}", b.app, b.spec.id), b);
    }
    Ok(desired)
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
            .is_some_and(|b| b.spec.keys == old.spec.keys)
    };
    for (name, old) in active.iter() {
        if !unchanged(name, old) {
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
        for binding in active.values() {
            binding.status("active");
        }
        loop {
            tokio::select! {
                _ = &mut *stop => {
                    for name in active.keys() {
                        release(&proxy, &component, name).await;
                    }
                    return Ok(());
                },
                _ = tokio::time::sleep_until(deadline), if retry => break,
                _ = owner.next() => {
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
        },
        Shortcut {
            id: "event".into(),
            keys: "Alt+Space".into(),
            action: TrayAction::Event {
                id: "test".into(),
                data: None,
            },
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
