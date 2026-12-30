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
        mode: ShortcutMode::Trigger,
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

#[tokio::test]
async fn shortcuts_capabilities_requires_permission_and_reports_state() {
    let (api, _) = test_api(&[]);
    let app = api.identify("app-secret").unwrap();
    let op = api.identify("operator").unwrap();
    assert_eq!(
        api.dispatch(&app, "shortcuts.capabilities", &json!({}))
            .await,
        Err(PERMISSION_DENIED)
    );
    let op_caps = api
        .dispatch(&op, "shortcuts.capabilities", &json!({}))
        .await
        .unwrap();
    assert_eq!(op_caps["available"], false);
    assert_eq!(op_caps["backend"], "none");

    let (api, _) = test_api(&[SHORTCUTS_MANAGE]);
    api.set_shortcut_capabilities(ShortcutCapabilities::kglobalaccel());
    let app = api.identify("app-secret").unwrap();
    let caps = api
        .dispatch(&app, "shortcuts.capabilities", &json!({}))
        .await
        .unwrap();
    assert_eq!(caps["available"], true);
    assert_eq!(caps["backend"], "kglobalaccel");
    assert_eq!(caps["features"]["register"], true);
    assert_eq!(caps["features"]["hold"], true);
    assert_eq!(caps["features"]["capture"], false);
    assert_eq!(caps["features"]["mouse"], false);
    assert_eq!(caps["features"]["scancodes"], false);
}

#[tokio::test]
async fn hold_mode_suppresses_autorepeat_and_emits_synthetic_release_on_loss() {
    let (api, session) = test_api(&[SHORTCUTS_MANAGE]);
    let api = Arc::new(api);
    let caller = api.identify("app-secret").unwrap();

    // Invalid mode is rejected.
    assert_eq!(
        api.dispatch(
            &caller,
            "shortcuts.register",
            &json!({"id":"dictate","keys":"Ctrl+Alt+Space","mode":"bogus"}),
        )
        .await,
        Err(INVALID_PARAMS)
    );

    api.dispatch(
        &caller,
        "shortcuts.register",
        &json!({"id":"dictate","keys":"Ctrl+Alt+Space","mode":"hold"}),
    )
    .await
    .unwrap();
    let rows = api
        .dispatch(&caller, "shortcuts.list", &json!({}))
        .await
        .unwrap();
    assert_eq!(rows[0]["mode"], "hold");
    assert_eq!(rows[0]["held"], false);

    let binding = snapshot(&api).pop().unwrap();
    binding.status("active");

    // Press twice (simulating OS key auto-repeat) -> only one pressed event queued.
    let until = Instant::now() + Duration::from_secs(10);
    binding.clone().fire(api.clone(), until).await;
    binding.clone().fire(api.clone(), until).await;
    assert_eq!(session.lock().unwrap().shortcuts.queue.len(), 1);
    let pressed = api.next_shortcut("app-secret", "demo").await.unwrap();
    assert_eq!(pressed["data"]["id"], "dictate");
    assert_eq!(pressed["data"]["phase"], "pressed");
    assert_eq!(
        api.dispatch(&caller, "shortcuts.list", &json!({}))
            .await
            .unwrap()[0]["held"],
        true
    );

    // Release -> one released event; duplicate release is ignored.
    binding
        .clone()
        .release(api.clone(), until, "released")
        .await;
    binding
        .clone()
        .release(api.clone(), until, "released")
        .await;
    assert_eq!(session.lock().unwrap().shortcuts.queue.len(), 1);
    let released = api.next_shortcut("app-secret", "demo").await.unwrap();
    assert_eq!(released["data"]["phase"], "released");
    assert_eq!(released["data"]["reason"], "released");

    // Press again, then reassign keys -> synthetic released event with reason="reassigned".
    binding.clone().fire(api.clone(), until).await;
    let _ = api.next_shortcut("app-secret", "demo").await.unwrap();
    api.dispatch(
        &caller,
        "shortcuts.register",
        &json!({"id":"dictate","keys":"Ctrl+Alt+D","mode":"hold"}),
    )
    .await
    .unwrap();
    let reassigned = api.next_shortcut("app-secret", "demo").await.unwrap();
    assert_eq!(reassigned["data"]["phase"], "released");
    assert_eq!(reassigned["data"]["reason"], "reassigned");

    // Activate new binding, press, then unregister -> synthetic released event with reason="unregistered".
    let binding2 = snapshot(&api).pop().unwrap();
    binding2.status("active");
    binding2.clone().fire(api.clone(), until).await;
    let _ = api.next_shortcut("app-secret", "demo").await.unwrap();
    api.dispatch(&caller, "shortcuts.unregister", &json!({"id":"dictate"}))
        .await
        .unwrap();
    let unregistered = api.next_shortcut("app-secret", "demo").await.unwrap();
    assert_eq!(unregistered["data"]["phase"], "released");
    assert_eq!(unregistered["data"]["reason"], "unregistered");
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "run under dbus-run-session with an isolated session bus"]
async fn shortcut_kde_hold_press_release_and_owner_loss() -> akbuzat_core::Result<()> {
    use zbus::{dbus_interface, zvariant::OwnedObjectPath, ConnectionBuilder, SignalContext};

    struct Accelerator;
    struct Component;

    #[dbus_interface(name = "org.kde.KGlobalAccel")]
    impl Accelerator {
        #[dbus_interface(name = "shortcut")]
        fn shortcut(&self, _action: Vec<String>) -> Vec<i32> {
            vec![]
        }
        #[dbus_interface(name = "isGlobalShortcutAvailable")]
        fn available(&self, _key: i32, _component: String) -> bool {
            true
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

    #[dbus_interface(name = "org.kde.kglobalaccel.Component")]
    impl Component {
        #[dbus_interface(signal, name = "globalShortcutPressed")]
        async fn pressed(
            ctx: &SignalContext<'_>,
            component: &str,
            id: &str,
            timestamp: i64,
        ) -> zbus::Result<()>;

        #[dbus_interface(signal, name = "globalShortcutReleased")]
        async fn released(
            ctx: &SignalContext<'_>,
            component: &str,
            id: &str,
            timestamp: i64,
        ) -> zbus::Result<()>;
    }

    let service = ConnectionBuilder::session()?
        .serve_at("/kglobalaccel", Accelerator)?
        .serve_at("/component", Component)?
        .name("org.kde.kglobalaccel")?
        .build()
        .await?;

    let (api, session) = test_api(&[SHORTCUTS_MANAGE]);
    let api = Arc::new(api);
    let caller = api.identify("app-secret").unwrap();
    let worker = start(api.clone());

    api.dispatch(
        &caller,
        "shortcuts.register",
        &json!({"id":"dictate","keys":"Ctrl+Alt+Space","mode":"hold"}),
    )
    .await
    .map_err(|e| e.1)?;

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if session.lock().unwrap().shortcuts.entries["dictate"].status == "active" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await?;

    let caps = api
        .dispatch(&caller, "shortcuts.capabilities", &json!({}))
        .await
        .map_err(|e| e.1)?;
    assert_eq!(caps["available"], true);
    assert_eq!(caps["backend"], "kglobalaccel");
    assert_eq!(caps["features"]["hold"], true);

    let component = format!("akbuzat_{}", &akbuzat_credentials::fingerprint(b"")[..16]);
    let ctx = SignalContext::new(&service, "/component")?;

    // Emit press twice (auto-repeat) and release once.
    Component::pressed(&ctx, &component, "demo:dictate", 1).await?;
    Component::pressed(&ctx, &component, "demo:dictate", 2).await?;
    let ev1 = tokio::time::timeout(
        Duration::from_secs(3),
        api.next_shortcut("app-secret", "demo"),
    )
    .await?
    .ok_or("missing pressed event")?;
    assert_eq!(ev1["data"]["phase"], "pressed");

    Component::released(&ctx, &component, "demo:dictate", 3).await?;
    let ev2 = tokio::time::timeout(
        Duration::from_secs(3),
        api.next_shortcut("app-secret", "demo"),
    )
    .await?
    .ok_or("missing released event")?;
    assert_eq!(ev2["data"]["phase"], "released");
    assert_eq!(ev2["data"]["reason"], "released");

    // Press again and drop KGlobalAccel service -> synthetic released with reason="lost".
    Component::pressed(&ctx, &component, "demo:dictate", 4).await?;
    let ev3 = tokio::time::timeout(
        Duration::from_secs(3),
        api.next_shortcut("app-secret", "demo"),
    )
    .await?
    .ok_or("missing second pressed event")?;
    assert_eq!(ev3["data"]["phase"], "pressed");

    service.release_name("org.kde.kglobalaccel").await?;
    let ev4 = tokio::time::timeout(
        Duration::from_secs(5),
        api.next_shortcut("app-secret", "demo"),
    )
    .await?
    .ok_or("missing lost release event")?;
    assert_eq!(ev4["data"]["phase"], "released");
    assert_eq!(ev4["data"]["reason"], "lost");

    worker.shutdown().await;
    Ok(())
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "run under dbus-run-session with an isolated session bus"]
async fn shortcut_portal_hold_press_release() -> akbuzat_core::Result<()> {
    use std::collections::HashMap;
    use zbus::{
        dbus_interface,
        zvariant::{OwnedObjectPath, OwnedValue, Value},
        ConnectionBuilder, SignalContext,
    };

    struct PortalRequest;
    #[dbus_interface(name = "org.freedesktop.portal.Request")]
    impl PortalRequest {
        #[dbus_interface(signal, name = "Response")]
        async fn response(
            ctx: &SignalContext<'_>,
            response: u32,
            results: HashMap<String, Value<'_>>,
        ) -> zbus::Result<()>;
    }

    struct PortalSession;
    #[dbus_interface(name = "org.freedesktop.portal.Session")]
    impl PortalSession {
        #[dbus_interface(name = "Close")]
        fn close(&self) {}
    }

    struct GlobalShortcutsPortal {
        conn: std::sync::Arc<std::sync::Mutex<Option<zbus::Connection>>>,
    }

    #[dbus_interface(name = "org.freedesktop.portal.GlobalShortcuts")]
    impl GlobalShortcutsPortal {
        #[dbus_interface(property, name = "version")]
        fn version(&self) -> u32 {
            1
        }

        #[dbus_interface(name = "CreateSession")]
        async fn create_session(
            &self,
            #[zbus(header)] header: zbus::MessageHeader<'_>,
            options: HashMap<String, OwnedValue>,
        ) -> zbus::fdo::Result<OwnedObjectPath> {
            let sender = header
                .sender()?
                .map(|s| s.as_str().trim_start_matches(':').replace('.', "_"))
                .unwrap_or_default();
            let token = options
                .get("handle_token")
                .and_then(|v| String::try_from(v.clone()).ok())
                .unwrap_or_else(|| "tok".into());
            let req_path = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
            let session_path = "/org/freedesktop/portal/desktop/session/test/s1".to_owned();
            let conn = self.conn.lock().unwrap().clone().unwrap();
            let req_path_clone = req_path.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(20)).await;
                let ctx = SignalContext::new(&conn, req_path_clone.as_str()).unwrap();
                let mut res = HashMap::new();
                res.insert("session_handle".to_owned(), Value::from(session_path));
                let _ = PortalRequest::response(&ctx, 0, res).await;
            });
            Ok(OwnedObjectPath::try_from(req_path).unwrap())
        }

        #[dbus_interface(name = "BindShortcuts")]
        async fn bind_shortcuts(
            &self,
            #[zbus(header)] header: zbus::MessageHeader<'_>,
            _session_handle: OwnedObjectPath,
            shortcuts: Vec<(String, HashMap<String, OwnedValue>)>,
            _parent_window: String,
            options: HashMap<String, OwnedValue>,
        ) -> zbus::fdo::Result<OwnedObjectPath> {
            let sender = header
                .sender()?
                .map(|s| s.as_str().trim_start_matches(':').replace('.', "_"))
                .unwrap_or_default();
            let token = options
                .get("handle_token")
                .and_then(|v| String::try_from(v.clone()).ok())
                .unwrap_or_else(|| "tok".into());
            let req_path = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
            let conn = self.conn.lock().unwrap().clone().unwrap();
            let req_path_clone = req_path.clone();
            let bound: Vec<(String, HashMap<String, Value<'static>>)> = shortcuts
                .into_iter()
                .map(|(id, _)| (id, HashMap::new()))
                .collect();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(20)).await;
                let ctx = SignalContext::new(&conn, req_path_clone.as_str()).unwrap();
                let mut res = HashMap::new();
                res.insert("shortcuts".to_owned(), Value::from(bound));
                let _ = PortalRequest::response(&ctx, 0, res).await;
            });
            Ok(OwnedObjectPath::try_from(req_path).unwrap())
        }

        #[dbus_interface(signal, name = "Activated")]
        async fn activated(
            ctx: &SignalContext<'_>,
            session_handle: OwnedObjectPath,
            shortcut_id: &str,
            timestamp: u64,
            options: HashMap<String, Value<'_>>,
        ) -> zbus::Result<()>;

        #[dbus_interface(signal, name = "Deactivated")]
        async fn deactivated(
            ctx: &SignalContext<'_>,
            session_handle: OwnedObjectPath,
            shortcut_id: &str,
            timestamp: u64,
            options: HashMap<String, Value<'_>>,
        ) -> zbus::Result<()>;
    }

    let conn_slot = Arc::new(std::sync::Mutex::new(None));
    let service = ConnectionBuilder::session()?
        .serve_at(
            "/org/freedesktop/portal/desktop",
            GlobalShortcutsPortal {
                conn: conn_slot.clone(),
            },
        )?
        .serve_at(
            "/org/freedesktop/portal/desktop/session/test/s1",
            PortalSession,
        )?
        .name("org.freedesktop.portal.Desktop")?
        .build()
        .await?;
    *conn_slot.lock().unwrap() = Some(service.clone());

    let (api, session) = test_api(&[SHORTCUTS_MANAGE]);
    let api = Arc::new(api);
    let caller = api.identify("app-secret").unwrap();
    let worker = start(api.clone());

    api.dispatch(
        &caller,
        "shortcuts.register",
        &json!({"id":"dictate","keys":"Ctrl+Alt+Space","mode":"hold"}),
    )
    .await
    .map_err(|e| e.1)?;

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if session.lock().unwrap().shortcuts.entries["dictate"].status == "active" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await?;

    let caps = api
        .dispatch(&caller, "shortcuts.capabilities", &json!({}))
        .await
        .map_err(|e| e.1)?;
    assert_eq!(caps["available"], true);
    assert_eq!(caps["backend"], "portal");
    assert_eq!(caps["features"]["hold"], true);

    let sess_path = OwnedObjectPath::try_from("/org/freedesktop/portal/desktop/session/test/s1")?;
    let ctx = SignalContext::new(&service, "/org/freedesktop/portal/desktop")?;
    GlobalShortcutsPortal::activated(&ctx, sess_path.clone(), "demo:dictate", 10, HashMap::new())
        .await?;
    GlobalShortcutsPortal::activated(&ctx, sess_path.clone(), "demo:dictate", 11, HashMap::new())
        .await?;
    let ev1 = tokio::time::timeout(
        Duration::from_secs(3),
        api.next_shortcut("app-secret", "demo"),
    )
    .await?
    .ok_or("missing portal pressed event")?;
    assert_eq!(ev1["data"]["phase"], "pressed");

    GlobalShortcutsPortal::deactivated(&ctx, sess_path, "demo:dictate", 12, HashMap::new()).await?;
    let ev2 = tokio::time::timeout(
        Duration::from_secs(3),
        api.next_shortcut("app-secret", "demo"),
    )
    .await?
    .ok_or("missing portal released event")?;
    assert_eq!(ev2["data"]["phase"], "released");
    assert_eq!(ev2["data"]["reason"], "released");

    worker.shutdown().await;
    Ok(())
}
