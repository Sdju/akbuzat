use super::*;
use crate::api::dispatch::tests::test_api;

#[tokio::test]
async fn shortcut_permissions_and_lifetime() {
    let params = json!({"id":"palette","keys":"Ctrl+Alt+P"});
    let (api, _) = test_api(&[]);
    let caller = api.identify("app-secret").unwrap();
    assert_eq!(
        api.dispatch(&caller, "shortcuts.register", &params).await,
        Err(PERMISSION_DENIED)
    );
    let (api, session) = test_api(&[SHORTCUTS_MANAGE]);
    let caller = api.identify("app-secret").unwrap();
    let spec = Shortcut {
        id: "open".into(),
        keys: "Super+O".into(),
        action: TrayAction::AppStart,
    };
    session.lock().unwrap().shortcuts.configure(&[spec]);
    assert_eq!(
        api.dispatch(&caller, "shortcuts.unregister", &json!({"id":"open"}))
            .await,
        Err(PERMISSION_DENIED)
    );
    assert_eq!(
        api.dispatch(
            &caller,
            "shortcuts.register",
            &json!({"id":"test","keys":"A"})
        )
        .await,
        Err(INVALID_PARAMS)
    );
    assert_eq!(
        api.dispatch(
            &caller,
            "shortcuts.register",
            &json!({"id":"test","keys":"Ctrl+A","app":"other"})
        )
        .await,
        Err(INVALID_PARAMS)
    );
    for _ in 0..2 {
        api.dispatch(&caller, "shortcuts.register", &params)
            .await
            .unwrap();
    }
    assert_eq!(snapshot(&api).len(), 2);
    session.lock().unwrap().reset();
    assert_eq!(snapshot(&api).len(), 1);
    assert_eq!(
        api.dispatch(&caller, "shortcuts.register", &params).await,
        Err(PERMISSION_DENIED)
    );
}

#[tokio::test]
async fn queued_input_is_claimed_once_and_does_not_cross_sessions() {
    let (api, session) = test_api(&[SHORTCUTS_MANAGE]);
    let api = Arc::new(api);
    let caller = api.identify("app-secret").unwrap();
    api.dispatch(
        &caller,
        "shortcuts.register",
        &json!({"id":"palette","keys":"Ctrl+Space"}),
    )
    .await
    .unwrap();
    let binding = snapshot(&api).pop().unwrap();
    binding.status("active");
    binding
        .clone()
        .fire(api.clone(), Instant::now() + Duration::from_secs(10))
        .await;
    let event = api.next_shortcut("app-secret", "demo").await.unwrap();
    assert_eq!(event["data"]["id"], "palette");
    assert!(session.lock().unwrap().shortcuts.queue.is_empty());
    session.lock().unwrap().reset();
    session.lock().unwrap().token = Some("new".into());
    binding
        .fire(api.clone(), Instant::now() + Duration::from_secs(10))
        .await;
    assert!(session.lock().unwrap().shortcuts.queue.is_empty());
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "requires a KDE session and temporarily binds Ctrl+Alt+Shift+F11"]
async fn shortcut_kde_roundtrip() -> akbuzat_core::Result<()> {
    use zbus::{zvariant::OwnedObjectPath, Connection, Proxy};
    let (api, _) = test_api(&[SHORTCUTS_MANAGE]);
    let api = Arc::new(api);
    let caller = api.identify("app-secret").unwrap();
    api.dispatch(
        &caller,
        "shortcuts.register",
        &json!({"id":"test","keys":"Ctrl+Alt+Shift+F11"}),
    )
    .await
    .map_err(|e| e.1)?;
    let worker = start(api.clone());
    let test = async {
        let bus = Connection::session().await?;
        let proxy = Proxy::new(
            &bus,
            "org.kde.kglobalaccel",
            "/kglobalaccel",
            "org.kde.KGlobalAccel",
        )
        .await?;
        let component = format!("akbuzat_{}", &akbuzat_credentials::fingerprint(b"")[..16]);
        loop {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let rows = api
                .dispatch(&caller, "shortcuts.list", &json!({}))
                .await
                .map_err(|e| e.1)?;
            if rows[0]["status"] == "pending" {
                continue;
            }
            if rows[0]["status"] != "active" {
                return Err(format!("KDE registration: {rows}").into());
            }
            break;
        }
        let path: OwnedObjectPath = proxy.call("getComponent", &(component.as_str(),)).await?;
        let target = Proxy::new(
            &bus,
            "org.kde.kglobalaccel",
            path,
            "org.kde.kglobalaccel.Component",
        )
        .await?;
        target
            .call::<_, _, ()>("invokeShortcut", &("demo:test",))
            .await?;
        let event = api
            .next_shortcut("app-secret", "demo")
            .await
            .ok_or("no event")?;
        if event["data"]["id"] != "test" {
            return Err("incorrect event".into());
        }
        api.dispatch(&caller, "shortcuts.unregister", &json!({"id":"test"}))
            .await
            .map_err(|e| e.1)?;
        let action = vec![component.as_str(), "demo:test", "Akbuzat", "demo:test"];
        loop {
            let keys: Vec<i32> = proxy.call("shortcut", &(action.clone(),)).await?;
            if keys.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        Ok::<_, akbuzat_core::Error>(())
    };
    let result = tokio::time::timeout(Duration::from_secs(5), test).await;
    worker.shutdown().await;
    result?
}

#[tokio::test]
async fn shortcut_cold_start_delivers_to_late_sdk_subscriber() -> akbuzat_core::Result<()> {
    use crate::{
        config::AppConfig,
        runtime::{endpoint::Endpoint, process::Instance},
    };
    let (api, _) = test_api(&[]);
    let api = Arc::new(api);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let mut app: AppConfig = toml::from_str(
        r#"
        id="demo"
        transport="none"
        ready_check="none"
        argv=["node","--input-type=module","-e", """
            import {createClient} from './src/index.ts'
            await new Promise(resolve => setTimeout(resolve, 150))
            await createClient().shortcuts.onAction(e => console.log(e.id))
        """]
        [[shortcuts]]
        id="palette"
        keys="Ctrl+Alt+Space"
        action={type="event",id="palette.toggle"}
    "#,
    )?;
    app.cwd = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sdk/ts");
    app.validate()?;
    let endpoint = Endpoint::new_for_app(&app, &std::env::temp_dir(), 1)?;
    let mut instance = Instance::new(app, endpoint, None);
    instance.api_url = format!("http://{}/api/v1/rpc", listener.local_addr()?);
    // Inject a grant in the fixture without writing to the user's keyring.
    instance.session.lock().unwrap().permissions = vec![SHORTCUTS_MANAGE.into()];
    api.sessions
        .write()
        .unwrap()
        .insert("demo".into(), instance.session.clone());
    let instance = Arc::new(tokio::sync::Mutex::new(instance));
    api.reg
        .write()
        .unwrap()
        .insert("demo".into(), instance.clone());
    let router = crate::api::transport::router(api.clone());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let binding = snapshot(&api).pop().unwrap();
    binding.status("active");
    // A stale active binding and stale session permissions cannot authorize a launch.
    binding
        .clone()
        .fire(api.clone(), Instant::now() + Duration::from_secs(10))
        .await;
    assert!(!instance.lock().await.running());

    for expected in 1..=2 {
        if expected == 2 {
            // Leave the dead child and its credential in the instance until ensure runs.
            instance.lock().await.kill_child_for_test().await?;
            assert!(binding.session.lock().unwrap().token.is_some());
        }
        binding
            .clone()
            .fire_with_grants(
                api.clone(),
                Instant::now() + Duration::from_secs(10),
                async { Ok(["demo".to_owned()].into()) },
            )
            .await;
        let guard = instance.lock().await;
        for _ in 0..100 {
            if guard
                .logs
                .tail(10)
                .iter()
                .filter(|line| line.line == "palette.toggle")
                .count()
                == expected
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut guard = instance.lock().await;
    let lines = guard.logs.tail(10);
    guard.stop().await;
    server.abort();
    assert_eq!(
        lines
            .iter()
            .filter(|l| l.line == "palette.toggle")
            .map(|l| l.line.as_str())
            .collect::<Vec<_>>(),
        ["palette.toggle", "palette.toggle"]
    );
    Ok(())
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "run under dbus-run-session with an isolated session bus"]
async fn shortcut_retries_external_conflict_with_active_binding() -> akbuzat_core::Result<()> {
    use std::sync::atomic::{AtomicBool, Ordering};
    use zbus::{dbus_interface, zvariant::OwnedObjectPath, ConnectionBuilder};

    struct Accelerator(Arc<AtomicBool>);

    #[dbus_interface(name = "org.kde.KGlobalAccel")]
    impl Accelerator {
        #[dbus_interface(name = "shortcut")]
        fn shortcut(&self, _action: Vec<String>) -> Vec<i32> {
            vec![]
        }
        #[dbus_interface(name = "isGlobalShortcutAvailable")]
        fn available(&self, key: i32, _component: String) -> bool {
            key != 0x04000042 || self.0.load(Ordering::SeqCst)
        }
        #[dbus_interface(name = "doRegister")]
        fn register(&self, _action: Vec<String>) {}
        #[dbus_interface(name = "setShortcut")]
        fn set(&self, _action: Vec<String>, keys: Vec<i32>, _flags: u32) -> Vec<i32> {
            keys
        }
        #[dbus_interface(name = "getComponent")]
        fn component(&self, _name: String) -> OwnedObjectPath {
            "/component".try_into().unwrap()
        }
        #[dbus_interface(name = "unregister")]
        fn unregister(&self, _component: String, _id: String) -> bool {
            true
        }
    }

    let available = Arc::new(AtomicBool::new(false));
    let _service = ConnectionBuilder::session()?
        .serve_at("/kglobalaccel", Accelerator(available.clone()))?
        .name("org.kde.kglobalaccel")?
        .build()
        .await?;
    let (api, session) = test_api(&[SHORTCUTS_MANAGE]);
    let api = Arc::new(api);
    let caller = api.identify("app-secret").unwrap();
    for id in ["A", "B"] {
        api.dispatch(
            &caller,
            "shortcuts.register",
            &json!({"id":id,"keys":format!("Ctrl+{id}")}),
        )
        .await
        .map_err(|e| e.1)?;
    }
    // Drain the registration notification so that only the timer can trigger a retry.
    api.shortcuts_changed.notified().await;
    let worker = start(api.clone());
    let session = &session;
    let wait_for = |status| async move {
        loop {
            {
                let s = session.lock().unwrap();
                if s.shortcuts.entries["A"].status == "active"
                    && s.shortcuts.entries["B"].status == status
                {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(3), wait_for("conflict")).await?;
    available.store(true, Ordering::SeqCst);
    tokio::time::timeout(Duration::from_secs(18), wait_for("active")).await?;
    worker.shutdown().await;
    Ok(())
}
