use super::*;
use crate::api::{dispatch::tests::test_api, Principal};
#[cfg(target_os = "linux")]
use akbuzat_core::dialog::FileFilter;
use serde_json::json;

#[tokio::test]
async fn permissions_validation_and_remote_rejection() {
    let pick = json!({"title": "Choose project"});
    let (api, _) = test_api(&[]);
    for token in ["operator", "app-secret"] {
        let caller = api.identify(token).unwrap();
        for method in [
            "dialogs.pickDirectory",
            "dialogs.openFiles",
            "dialogs.saveFile",
        ] {
            assert_eq!(
                api.dispatch(&caller, method, &pick).await,
                Err(PERMISSION_DENIED),
                "{token} {method}"
            );
        }
    }

    let (api, session) = test_api(&[DIALOGS_OPEN]);
    let remote = Caller {
        principal: Principal::Remote,
        token: "",
        permissions: vec![DIALOGS_OPEN.into(), "admin".into()],
    };
    for method in [
        "dialogs.pickDirectory",
        "dialogs.openFiles",
        "dialogs.saveFile",
    ] {
        assert_eq!(
            api.dispatch(&remote, method, &pick).await,
            Err(PERMISSION_DENIED),
            "remote {method}"
        );
    }

    let caller = api.identify("app-secret").unwrap();
    for (method, bad) in [
        ("dialogs.pickDirectory", json!({"title": "   "})),
        ("dialogs.pickDirectory", json!({"defaultPath": "relative"})),
        ("dialogs.pickDirectory", json!({"unknown": true})),
        (
            "dialogs.openFiles",
            json!({"filters": [{"name": "Bad", "extensions": ["*.png"]}]}),
        ),
        (
            "dialogs.openFiles",
            json!({"filters": [{"name": "", "extensions": ["png"]}]}),
        ),
        ("dialogs.saveFile", json!({"defaultName": "../escape.txt"})),
        ("dialogs.saveFile", json!({"defaultName": "dir/file.txt"})),
        ("dialogs.saveFile", json!({"defaultPath": "relative/dir"})),
    ] {
        assert_eq!(
            api.dispatch(&caller, method, &bad).await,
            Err(INVALID_PARAMS),
            "{method} {bad}"
        );
    }

    // Revoking permission in session denies subsequent calls even with cached Caller.
    session.lock().unwrap().permissions.clear();
    assert_eq!(
        api.dispatch(&caller, "dialogs.pickDirectory", &pick).await,
        Err(PERMISSION_DENIED)
    );

    // Stopping session denies calls.
    session.lock().unwrap().reset();
    assert_eq!(
        api.dispatch(&caller, "dialogs.pickDirectory", &pick).await,
        Err(PERMISSION_DENIED)
    );
}

#[tokio::test]
async fn concurrent_dialog_returns_busy_and_slot_releases_on_drop() {
    let (api, session) = test_api(&[DIALOGS_OPEN]);
    let caller = api.identify("app-secret").unwrap();

    // Simulate an already-open dialog for this app.
    let (tx, _rx) = tokio::sync::oneshot::channel();
    session.lock().unwrap().dialog_cancel = Some((1, tx));

    assert_eq!(
        api.dispatch(&caller, "dialogs.pickDirectory", &json!({}))
            .await,
        Err(DIALOG_BUSY)
    );

    // Clearing active dialog releases the slot.
    session.lock().unwrap().dialog_cancel = None;
}

#[cfg(target_os = "linux")]
#[test]
fn linux_uri_decoding_and_cli_formatting() {
    use linux::{build_cli_args, decode_file_uri, parse_cli_output, CliTool};

    assert_eq!(
        decode_file_uri("file:///home/user/My%20Projects/%D0%BF%D1%80%D0%BE%D0%B5%D0%BA%D1%82"),
        Some("/home/user/My Projects/проект".into())
    );
    assert_eq!(decode_file_uri("https://example.com/file.txt"), None);

    let open_req = DialogRequest::OpenFiles(OpenFilesRequest {
        title: Some("Pick files".into()),
        default_path: Some("/tmp/my dir".into()),
        multiple: true,
        filters: vec![FileFilter {
            name: "Images".into(),
            extensions: vec!["png".into(), "jpg".into()],
        }],
    });
    let kdialog_args = build_cli_args(CliTool::Kdialog, &open_req);
    assert!(kdialog_args.contains(&"--getopenfilename".to_string()));
    assert!(kdialog_args.contains(&"--multiple".to_string()));
    assert!(kdialog_args.contains(&"--separate-output".to_string()));
    assert!(kdialog_args.contains(&"Images (*.png *.jpg)".to_string()));

    let zenity_args = build_cli_args(CliTool::Zenity, &open_req);
    assert!(zenity_args.contains(&"--file-selection".to_string()));
    assert!(zenity_args.contains(&"--multiple".to_string()));
    assert!(zenity_args.contains(&"Images | *.png *.jpg".to_string()));

    let parsed = parse_cli_output(&open_req, b"/tmp/a b.png\n/tmp/\xd0\xb2.jpg\n").unwrap();
    assert_eq!(
        parsed,
        json!({
            "canceled": false,
            "paths": ["/tmp/a b.png", "/tmp/в.jpg"]
        })
    );

    let canceled = parse_cli_output(&open_req, b"\n").unwrap();
    assert_eq!(canceled, json!({"canceled": true, "paths": []}));
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "run tests/api/dialogs with a private bus and CLI stub"]
async fn dialogs_portal_dbus() -> akbuzat_core::Result<()> {
    use akbuzat_core::rpc::OPERATION_CANCELLED;
    use std::{
        collections::HashMap,
        sync::{Arc, Mutex},
    };
    use tokio::sync::mpsc;
    use zbus::{
        dbus_interface,
        zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value as ZValue},
        ConnectionBuilder, SignalContext,
    };

    #[derive(Clone)]
    enum PortalBehavior {
        Respond(u32, Vec<String>),
        HangUntilClosed,
        SlowStart(Arc<tokio::sync::Notify>),
    }

    struct PortalState {
        next: Vec<PortalBehavior>,
        closed: mpsc::UnboundedSender<String>,
        seen_calls: Vec<String>,
        filters: Vec<OwnedValue>,
    }

    struct FakeRequest {
        path: String,
        closed: mpsc::UnboundedSender<String>,
    }

    #[dbus_interface(name = "org.freedesktop.portal.Request")]
    impl FakeRequest {
        fn close(&self) {
            let _ = self.closed.send(self.path.clone());
        }

        #[dbus_interface(signal)]
        async fn response(
            ctxt: &SignalContext<'_>,
            response: u32,
            results: HashMap<&str, ZValue<'_>>,
        ) -> zbus::Result<()>;
    }

    struct FakeChooser {
        state: Arc<Mutex<PortalState>>,
    }

    #[dbus_interface(name = "org.freedesktop.portal.FileChooser")]
    impl FakeChooser {
        #[dbus_interface(property, name = "version")]
        fn version(&self) -> u32 {
            3
        }

        async fn open_file(
            &self,
            #[zbus(header)] header: zbus::MessageHeader<'_>,
            #[zbus(connection)] conn: &zbus::Connection,
            _parent_window: &str,
            title: &str,
            options: HashMap<String, OwnedValue>,
        ) -> zbus::fdo::Result<OwnedObjectPath> {
            self.handle("OpenFile", header, conn, title, options).await
        }

        async fn save_file(
            &self,
            #[zbus(header)] header: zbus::MessageHeader<'_>,
            #[zbus(connection)] conn: &zbus::Connection,
            _parent_window: &str,
            title: &str,
            options: HashMap<String, OwnedValue>,
        ) -> zbus::fdo::Result<OwnedObjectPath> {
            self.handle("SaveFile", header, conn, title, options).await
        }
    }

    impl FakeChooser {
        async fn handle(
            &self,
            method: &str,
            header: zbus::MessageHeader<'_>,
            conn: &zbus::Connection,
            title: &str,
            options: HashMap<String, OwnedValue>,
        ) -> zbus::fdo::Result<OwnedObjectPath> {
            let sender = header
                .sender()
                .ok()
                .flatten()
                .map(|s| s.as_str().trim_start_matches(':').replace('.', "_"))
                .unwrap_or_else(|| "unknown".into());
            let token = options
                .get("handle_token")
                .and_then(|v| String::try_from(v.clone()).ok())
                .unwrap_or_else(|| "t".into());
            let req_path = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
            let (behavior, closed_tx) = {
                let mut st = self.state.lock().unwrap();
                if let Some(filters) = options.get("filters") {
                    st.filters.push(filters.clone());
                }
                st.seen_calls.push(format!("{method}:{title}"));
                let b = if st.next.is_empty() {
                    PortalBehavior::Respond(1, vec![])
                } else {
                    st.next.remove(0)
                };
                (b, st.closed.clone())
            };

            let obj_path = ObjectPath::try_from(req_path.as_str()).unwrap();
            let _ = conn
                .object_server()
                .at(
                    obj_path.clone(),
                    FakeRequest {
                        path: req_path.clone(),
                        closed: closed_tx,
                    },
                )
                .await;

            if let PortalBehavior::SlowStart(ready) = &behavior {
                ready.notify_one();
                tokio::time::sleep(std::time::Duration::from_secs(4)).await;
            }
            if let PortalBehavior::Respond(code, uris) = behavior {
                let conn_clone = conn.clone();
                let path_clone = req_path.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                    let ctxt = SignalContext::new(&conn_clone, path_clone.as_str()).unwrap();
                    let mut results: HashMap<&str, ZValue<'_>> = HashMap::new();
                    if !uris.is_empty() {
                        results.insert("uris", ZValue::from(uris));
                    }
                    let _ = FakeRequest::response(&ctxt, code, results).await;
                });
            }

            Ok(OwnedObjectPath::from(obj_path))
        }
    }

    let (closed_tx, mut closed_rx) = mpsc::unbounded_channel();
    let ready = Arc::new(tokio::sync::Notify::new());
    let state = Arc::new(Mutex::new(PortalState {
        filters: vec![],
        next: vec![
            PortalBehavior::Respond(
                0,
                vec!["file:///tmp/My%20Project/%D0%BF%D0%B0%D0%BF%D0%BA%D0%B0".into()],
            ),
            PortalBehavior::Respond(1, vec![]),
            PortalBehavior::Respond(
                0,
                vec![
                    "file:///tmp/file%201.txt".into(),
                    "file:///tmp/%D1%84%D0%B0%D0%B9%D0%BB.md".into(),
                ],
            ),
            PortalBehavior::Respond(0, vec!["file:///tmp/export%20report.pdf".into()]),
            PortalBehavior::Respond(2, vec![]),
            PortalBehavior::Respond(0, vec![]),
            PortalBehavior::Respond(
                0,
                vec!["file:///tmp/a".into(), "https://example.org/b".into()],
            ),
            PortalBehavior::SlowStart(ready.clone()),
            PortalBehavior::HangUntilClosed,
        ],
        closed: closed_tx,
        seen_calls: Vec::new(),
    }));

    let _bus = ConnectionBuilder::session()?
        .serve_at(
            "/org/freedesktop/portal/desktop",
            FakeChooser {
                state: state.clone(),
            },
        )?
        .name("org.freedesktop.portal.Desktop")?
        .build()
        .await?;

    let (api, session) = test_api(&[DIALOGS_OPEN]);
    let api = Arc::new(api);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}/api/v1/rpc", listener.local_addr()?);
    let router = crate::api::transport::router(api.clone());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let client = reqwest::Client::builder().no_proxy().build()?;
    let call = |method: &str, params: Value| {
        let req = client
            .post(&url)
            .bearer_auth("app-secret")
            .json(&akbuzat_core::rpc::request_envelope(method, params));
        async move { req.send().await.unwrap().json::<Value>().await.unwrap() }
    };

    let caps = call("system.capabilities", json!({})).await;
    assert_eq!(
        caps["result"]["capabilities"]["dialogs"]["backend"],
        "portal"
    );

    // 1. pickDirectory with spaces & Unicode
    let res = call("dialogs.pickDirectory", json!({"title": "Choose project"})).await;
    assert_eq!(
        res["result"],
        json!({"canceled": false, "path": "/tmp/My Project/папка"})
    );

    // 2. pickDirectory canceled by user
    let res = call("dialogs.pickDirectory", json!({})).await;
    assert_eq!(res["result"], json!({"canceled": true, "path": null}));

    // 3. openFiles multiple with filters + Unicode
    let res = call(
        "dialogs.openFiles",
        json!({
            "title": "Select docs",
            "multiple": true,
            "filters": [{"name": "Text", "extensions": ["txt", "md"]}]
        }),
    )
    .await;
    assert_eq!(
        res["result"],
        json!({"canceled": false, "paths": ["/tmp/file 1.txt", "/tmp/файл.md"]})
    );

    // 4. saveFile via CLI (`akbuzat dialogs save-file`)
    let cli_out = tokio::process::Command::new("akbuzat")
        .args([
            "--api",
            &url,
            "--token",
            "app-secret",
            "--json",
            "dialogs",
            "save-file",
            "--title",
            "Export PDF",
            "--default-name",
            "report.pdf",
            "--filter",
            "PDF=pdf",
        ])
        .output()
        .await?;
    assert!(
        cli_out.status.success(),
        "cli stderr: {}",
        String::from_utf8_lossy(&cli_out.stderr)
    );
    let cli_json: Value = serde_json::from_slice(&cli_out.stdout)?;
    assert_eq!(
        cli_json,
        json!({"canceled": false, "path": "/tmp/export report.pdf"})
    );

    let filters = std::mem::take(&mut state.lock().unwrap().filters);
    assert_eq!(filters.len(), 2);
    for (actual, name, patterns) in [
        (&filters[0], "Text", vec![(0u32, "*.txt"), (0, "*.md")]),
        (&filters[1], "PDF", vec![(0u32, "*.pdf")]),
    ] {
        assert_eq!(**actual, ZValue::from(vec![(name, patterns)]));
    }

    for _ in 0..3 {
        let res = call("dialogs.openFiles", json!({"multiple": true})).await;
        assert_eq!(res["error"]["code"], DIALOGS_UNAVAILABLE.0);
    }

    // Cancel after the portal registers the request but before it replies.
    let starting = tokio::spawn(call("dialogs.pickDirectory", json!({})));
    tokio::time::timeout(std::time::Duration::from_secs(2), ready.notified()).await?;
    session.lock().unwrap().dialog_cancel.take();
    let res = tokio::time::timeout(std::time::Duration::from_secs(2), starting).await??;
    assert_eq!(res["error"]["code"], OPERATION_CANCELLED.0);
    assert!(
        tokio::time::timeout(std::time::Duration::from_secs(2), closed_rx.recv())
            .await?
            .is_some()
    );

    // 5. Concurrent dialog returns DIALOG_BUSY, and stopping app cancels active dialog & closes Portal request.
    let hanging = tokio::spawn({
        let url = url.clone();
        let client = client.clone();
        async move {
            client
                .post(&url)
                .bearer_auth("app-secret")
                .json(&akbuzat_core::rpc::request_envelope(
                    "dialogs.pickDirectory",
                    json!({"title": "Blocking"}),
                ))
                .send()
                .await
                .unwrap()
                .json::<Value>()
                .await
                .unwrap()
        }
    });

    // Wait until the dialog is registered in session.
    for _ in 0..50 {
        if state.lock().unwrap().next.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(session.lock().unwrap().dialog_cancel.is_some());

    let busy = call("dialogs.pickDirectory", json!({})).await;
    assert_eq!(busy["error"]["code"], DIALOG_BUSY.0);

    // Simulate app stopping while dialog is open.
    session.lock().unwrap().reset();
    let cancelled = hanging.await?;
    assert_eq!(cancelled["error"]["code"], OPERATION_CANCELLED.0);

    let closed_path = tokio::time::timeout(std::time::Duration::from_secs(2), closed_rx.recv())
        .await?
        .expect("expected Portal Request.Close call");
    assert!(closed_path.starts_with("/org/freedesktop/portal/desktop/request/"));

    server.abort();
    Ok(())
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "run tests/api/dialogs with CLI stub and no portal"]
async fn dialogs_cli_fallback_stub() -> akbuzat_core::Result<()> {
    // Owning the desktop portal name does not imply FileChooser support.
    struct OtherPortal;
    #[zbus::dbus_interface(name = "org.freedesktop.portal.Settings")]
    impl OtherPortal {
        fn ping(&self) {}
    }
    let _portal = zbus::ConnectionBuilder::session()?
        .serve_at("/org/freedesktop/portal/desktop", OtherPortal)?
        .name("org.freedesktop.portal.Desktop")?
        .build()
        .await?;
    let (api, _session) = test_api(&[DIALOGS_OPEN]);
    let caller = api.identify("app-secret").unwrap();

    let caps = api
        .dispatch(&caller, "system.capabilities", &json!({}))
        .await
        .unwrap();
    assert_eq!(caps["capabilities"]["dialogs"]["backend"], "zenity");
    let res = api
        .dispatch(
            &caller,
            "dialogs.pickDirectory",
            &json!({"title": "Fallback Dir"}),
        )
        .await
        .expect("fallback should succeed");
    assert_eq!(
        res,
        json!({"canceled": false, "path": "/tmp/fallback dir/проект"})
    );
    Ok(())
}

#[test]
fn stale_dialog_cannot_grant_paths_to_another_run() {
    let (_, session) = test_api(&[DIALOGS_OPEN]);
    let slot = DialogSlotGuard {
        session: session.clone(),
        dialog_id: 1,
    };
    let record = || slot.record_paths("app-secret", vec!["/tmp/project".into()], true);
    session.lock().unwrap().dialog_cancel = Some((2, tokio::sync::oneshot::channel().0));
    assert_eq!(record(), Err(PERMISSION_DENIED));
    {
        let mut guard = session.lock().unwrap();
        guard.dialog_cancel = Some((1, tokio::sync::oneshot::channel().0));
        guard.token = Some("new-run".into());
    }
    assert_eq!(record(), Err(PERMISSION_DENIED));
    assert!(session.lock().unwrap().dialog_granted_paths.is_empty());
}
