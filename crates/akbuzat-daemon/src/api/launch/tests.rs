use super::*;
use crate::api::dispatch::tests::test_api;
use akbuzat_core::rpc::{APP_STOPPED, INVALID_PARAMS, PERMISSION_DENIED, UNKNOWN_APP};
use serde_json::json;
use std::env;

#[tokio::test]
async fn launch_info_and_dispatch_enforces_permissions_and_isolation() {
    let (api, session) = test_api(&[]);
    session
        .lock()
        .unwrap()
        .launch
        .mark_started("run-1".into(), None);
    let app_caller = api.identify("app-secret").unwrap();
    let op_caller = api.identify("operator").unwrap();
    let remote = Caller {
        principal: Principal::Remote,
        token: "remote",
        permissions: vec!["admin".into(), "launch.receive".into()],
    };

    // App without launch.receive cannot read launch.info or receive dispatch.
    assert_eq!(
        api.dispatch(&app_caller, "launch.info", &json!({})).await,
        Err(PERMISSION_DENIED)
    );
    assert_eq!(
        api.dispatch(
            &op_caller,
            "launch.dispatch",
            &json!({"id": "demo", "url": "projector://open?path=/tmp"})
        )
        .await,
        Err(PERMISSION_DENIED)
    );

    // Grant launch.receive to the session.
    session.lock().unwrap().permissions = vec![LAUNCH_RECEIVE.into()];
    let app_caller = api.identify("app-secret").unwrap();

    // App cannot inspect another app's launch.info or call operator-only methods.
    assert_eq!(
        api.dispatch(&app_caller, "launch.info", &json!({"app": "other"}))
            .await,
        Err(PERMISSION_DENIED)
    );
    for (method, params) in [
        (
            "launch.registerProtocol",
            json!({"id": "demo", "scheme": "projector"}),
        ),
        (
            "launch.unregisterProtocol",
            json!({"id": "demo", "scheme": "projector"}),
        ),
        (
            "launch.dispatch",
            json!({"id": "demo", "url": "projector://open"}),
        ),
    ] {
        assert_eq!(
            api.dispatch(&app_caller, method, &params).await,
            Err(PERMISSION_DENIED),
            "{method}"
        );
        assert_eq!(
            api.dispatch(&remote, method, &params).await,
            Err(PERMISSION_DENIED),
            "remote {method}"
        );
    }
    assert_eq!(
        api.dispatch(&remote, "launch.info", &json!({"app": "demo"}))
            .await,
        Err(PERMISSION_DENIED)
    );

    // Operator and app can read launch.info (no daemon CLI exposed).
    let info = api
        .dispatch(&app_caller, "launch.info", &json!({}))
        .await
        .unwrap();
    assert_eq!(info["app"], "demo");
    assert_eq!(info["instanceId"], "run-1");
    assert!(info["startedAt"].as_u64().unwrap() > 0);
    assert!(info.get("initial").is_none());
    assert!(info.get("argv").is_none());

    let op_info = api
        .dispatch(&op_caller, "launch.info", &json!({"app": "demo"}))
        .await
        .unwrap();
    assert_eq!(op_info["app"], "demo");
    assert_eq!(
        api.dispatch(&op_caller, "launch.info", &json!({})).await,
        Err(INVALID_PARAMS)
    );
    assert_eq!(
        api.dispatch(&op_caller, "launch.info", &json!({"app": "missing"}))
            .await,
        Err(UNKNOWN_APP)
    );
}

#[tokio::test]
async fn launch_dispatch_validates_urls_files_and_delivers_fifo() {
    let (api, session) = test_api(&[LAUNCH_RECEIVE]);
    session
        .lock()
        .unwrap()
        .launch
        .mark_started("run-1".into(), None);
    let op = api.identify("operator").unwrap();

    // Invalid payloads are rejected.
    for bad in [
        json!({"id": "demo"}),
        json!({"id": "demo", "url": "https://example.com"}),
        json!({"id": "demo", "url": "file:///etc/passwd"}),
        json!({"id": "demo", "url": "javascript:alert(1)"}),
        json!({"id": "demo", "url": "not-a-url"}),
        json!({"id": "demo", "files": ["relative/path.txt"]}),
        json!({"id": "demo", "files": ["/nonexistent/akbuzat-missing-file.txt"]}),
        json!({"id": "demo", "args": ["bad\narg"]}),
    ] {
        assert_eq!(
            api.dispatch(&op, "launch.dispatch", &bad).await,
            Err(INVALID_PARAMS),
            "expected INVALID_PARAMS for {bad}"
        );
    }

    // Create a real temp file for file delivery validation.
    let tmp = env::temp_dir().join(format!(
        "ak-launch-file-{}.txt",
        akbuzat_core::crypto::token().unwrap()
    ));
    fs::write(&tmp, "hello").unwrap();
    let canonical = fs::canonicalize(&tmp).unwrap();

    // Two rapid dispatches are queued in FIFO order.
    let r1 = api
        .dispatch(
            &op,
            "launch.dispatch",
            &json!({
                "id": "demo",
                "url": "projector://open?path=/tmp/one",
                "files": [tmp.to_string_lossy()],
                "args": ["--focus"]
            }),
        )
        .await
        .unwrap();
    let r2 = api
        .dispatch(
            &op,
            "launch.dispatch",
            &json!({
                "id": "demo",
                "url": "projector://open?path=/tmp/two"
            }),
        )
        .await
        .unwrap();
    assert_ne!(r1["id"], r2["id"]);

    let ev1 = api.next_launch("app-secret", "demo").await.unwrap();
    let ev2 = api.next_launch("app-secret", "demo").await.unwrap();
    assert_eq!(ev1["topic"], "launch.received.demo");
    assert_eq!(ev1["source"], "@launch");
    assert_eq!(ev1["data"]["id"], r1["id"]);
    assert_eq!(ev1["data"]["url"], "projector://open?path=/tmp/one");
    assert_eq!(
        ev1["data"]["files"][0],
        canonical.to_string_lossy().as_ref()
    );
    assert_eq!(ev1["data"]["args"][0], "--focus");
    assert_eq!(ev2["data"]["id"], r2["id"]);
    assert_eq!(ev2["data"]["url"], "projector://open?path=/tmp/two");

    // Revoking permission clears queue and stops delivery.
    api.dispatch(
        &op,
        "launch.dispatch",
        &json!({"id": "demo", "url": "projector://open?path=/tmp/three"}),
    )
    .await
    .unwrap();
    {
        let mut s = session.lock().unwrap();
        s.permissions.clear();
        s.launch.clear_queue();
    }
    assert!(api.next_launch("app-secret", "demo").await.is_none());

    // Stopped app returns APP_STOPPED.
    session.lock().unwrap().reset();
    assert_eq!(
        api.dispatch(&op, "launch.info", &json!({"app": "demo"}))
            .await,
        Err(APP_STOPPED)
    );

    let _ = fs::remove_file(tmp);
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "tests/api/launch runs this alone with isolated XDG dirs and mock keyring"]
async fn launch_http_cli() -> akbuzat_core::Result<()> {
    use crate::{
        api::RuntimeControl,
        config::{AppConfig, Config, ResolvedDomains},
        runtime::{endpoint::Endpoint, process::Instance},
    };
    use keyring::{
        credential::{Credential, CredentialApi, CredentialBuilderApi},
        mock::MockCredential,
    };
    use std::{
        any::Any,
        collections::HashMap,
        path::PathBuf,
        sync::{atomic::AtomicUsize, Mutex, RwLock},
    };

    #[derive(Default)]
    struct Store(Mutex<HashMap<(String, String), Arc<MockCredential>>>);
    struct Record(Arc<MockCredential>);
    impl CredentialBuilderApi for Store {
        fn build(
            &self,
            _: Option<&str>,
            service: &str,
            user: &str,
        ) -> keyring::Result<Box<Credential>> {
            let record = self
                .0
                .lock()
                .unwrap()
                .entry((service.into(), user.into()))
                .or_default()
                .clone();
            Ok(Box::new(Record(record)))
        }
        fn as_any(&self) -> &dyn Any {
            self
        }
    }
    impl CredentialApi for Record {
        fn set_secret(&self, value: &[u8]) -> keyring::Result<()> {
            self.0.set_secret(value)
        }
        fn get_secret(&self) -> keyring::Result<Vec<u8>> {
            self.0.get_secret()
        }
        fn delete_credential(&self) -> keyring::Result<()> {
            self.0.delete_credential()
        }
        fn as_any(&self) -> &dyn Any {
            self
        }
    }
    keyring::set_default_credential_builder(Box::<Store>::default());

    let root = env::temp_dir().join(format!(
        "ak-launch-e2e-{}",
        akbuzat_core::crypto::token().unwrap()
    ));
    let runtime_dir = root.join("runtime");
    fs::create_dir_all(&runtime_dir)?;

    let config_path = root.join("akbuzat.toml");
    let app_cfg: AppConfig = serde_json::from_value(json!({
        "id": "demo",
        "argv": ["sh", "-c", "sleep 60"],
        "transport": "none",
        "ready_check": "none",
        "permissions": ["launch.receive"],
        "launch": { "protocols": ["projector"], "open_browser": false }
    }))?;
    let cfg: Config = serde_json::from_value(json!({ "apps": [&app_cfg] }))?;
    cfg.save(&config_path)?;

    // Approve launch.receive in the runtime directory so cold-start checks succeed.
    let list = crate::approvals::manage(&runtime_dir, &cfg.apps, "permissions.list", &json!({}))
        .map_err(|(_, m)| m)?;
    let rev = list[0]["revision"].as_str().unwrap().to_owned();
    crate::approvals::manage(
        &runtime_dir,
        &cfg.apps,
        "permissions.grant",
        &json!({"id": "demo", "revision": rev, "permissions": ["launch.receive"]}),
    )
    .map_err(|(_, m)| m)?;

    let mut inst = Instance::new(app_cfg.clone(), Endpoint::None, None);
    inst.runtime_dir = Some(runtime_dir.clone());
    let session = inst.session.clone();

    let (mut api, _) = test_api(&[]);
    api.sessions
        .write()
        .unwrap()
        .insert("demo".into(), session.clone());
    api.reg
        .write()
        .unwrap()
        .insert("demo".into(), Arc::new(tokio::sync::Mutex::new(inst)));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let url = format!("http://{addr}/api/v1/rpc");

    api.control = Some(Arc::new(RuntimeControl {
        config_path,
        runtime_dir: runtime_dir.clone(),
        runtime_tag: "test".into(),
        api_url: url.clone(),
        api_addr: addr,
        caddy_admin_addr: None,
        auth_address: String::new(),
        auth_secret: String::new(),
        container_api_bridge_port: None,
        config: RwLock::new(cfg),
        domains: Arc::new(RwLock::new(ResolvedDomains {
            base: "ak.localhost".into(),
            port: 8443,
            api_hosts: vec![],
            ui_hosts: vec![],
            apps: HashMap::new(),
        })),
        next_endpoint_index: AtomicUsize::new(0),
    }));

    let api = Arc::new(api);
    let router = crate::api::transport::router(api.clone());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    // Seed mimeapps.list with a third-party scheme handler to test conflict + preservation.
    let config_home = PathBuf::from(env::var_os("XDG_CONFIG_HOME").unwrap());
    fs::create_dir_all(&config_home)?;
    let mimeapps = config_home.join("mimeapps.list");
    fs::write(
        &mimeapps,
        "[Default Applications]\nx-scheme-handler/taken=foreign.desktop\nx-scheme-handler/other=keep.desktop\n",
    )?;

    let op_client = akbuzat_sdk::AkbuzatClient::connect(&url, "operator")?;

    // Claiming a scheme owned by a third-party handler fails with PROTOCOL_CONFLICT (-32026).
    let conflict = op_client
        .launch_register_protocol("demo", "taken")
        .await
        .unwrap_err();
    assert_eq!(
        conflict.rpc_code(),
        Some(akbuzat_sdk::rpc_code::PROTOCOL_CONFLICT)
    );

    // Registering a custom scheme via CLI succeeds.
    let out = tokio::process::Command::new("akbuzat")
        .env("AKBUZAT_API", &url)
        .env("AKBUZAT_TOKEN", "operator")
        .args(["launch", "register-protocol", "demo", "projector", "--json"])
        .output()
        .await?;
    assert!(out.status.success(), "{out:?}");
    let reg: Value = serde_json::from_slice(&out.stdout)?;
    assert_eq!(reg["registered"], true);
    assert_eq!(reg["changed"], true);

    assert!(
        op_client
            .launch_is_protocol_registered("projector", Some("demo"))
            .await?
            .registered
    );

    // A desktop-specific default takes precedence over our generic entry.
    let apps = PathBuf::from(env::var_os("XDG_DATA_HOME").unwrap()).join("applications");
    fs::write(apps.join("foreign.desktop"),
        "[Desktop Entry]\nType=Application\nName=Foreign\nExec=/bin/true %u\nMimeType=x-scheme-handler/projector;\n")?;
    let kde = config_home.join("kde-mimeapps.list");
    fs::write(
        &kde,
        "[Default Applications]\nx-scheme-handler/projector=foreign.desktop;\n",
    )?;
    assert!(
        !op_client
            .launch_is_protocol_registered("projector", Some("demo"))
            .await?
            .registered
    );
    assert_eq!(
        op_client
            .launch_register_protocol("demo", "projector")
            .await
            .unwrap_err()
            .rpc_code(),
        Some(-32026)
    );
    let generic = fs::read_to_string(&mimeapps)?;
    fs::write(
        &mimeapps,
        generic.replace(
            "x-scheme-handler/projector=akbuzat-scheme-projector.desktop;\n",
            "",
        ),
    )?;
    fs::write(
        &kde,
        "[Default Applications]\nx-scheme-handler/projector=akbuzat-scheme-projector.desktop;\n",
    )?;
    assert!(
        op_client
            .launch_is_protocol_registered("projector", Some("demo"))
            .await?
            .registered
    );
    fs::write(&mimeapps, generic)?;
    fs::remove_file(kde)?;

    // Prepare a real file to pass in the cold-start launch.
    let sample_file = root.join("project.txt");
    fs::write(&sample_file, "demo")?;
    let sample_str = sample_file.to_str().unwrap();

    let early_info = tokio::spawn({
        let api = api.clone();
        let session = session.clone();
        async move {
            loop {
                let token = session.lock().unwrap().token.clone();
                if let Some(token) = token {
                    let caller = api.identify(&token).unwrap();
                    return api.launch_info(&caller, &json!({})).unwrap();
                }
                tokio::task::yield_now().await;
            }
        }
    });

    // 1) Cold-start dispatch via CLI starts the stopped app, sets initial, and queues event #1.
    let out = tokio::process::Command::new("akbuzat")
        .env("AKBUZAT_API", &url)
        .env("AKBUZAT_TOKEN", "operator")
        .args([
            "launch",
            "dispatch",
            "demo",
            "--url",
            "projector://open?path=/tmp/one",
            "--file",
            sample_str,
            "--arg",
            "--cold",
            "--json",
        ])
        .output()
        .await?;
    assert!(out.status.success(), "{out:?}");
    let d1: Value = serde_json::from_slice(&out.stdout)?;
    assert_eq!(d1["coldStart"], true);
    let startup = early_info.await?;
    assert_eq!(startup["initial"]["id"], d1["id"]);

    // 2) Second rapid dispatch hits the already-running instance (coldStart: false).
    let d2 = op_client
        .launch_dispatch(&akbuzat_sdk::LaunchDispatchRequest {
            id: "demo".into(),
            url: Some("projector://open?path=/tmp/two".into()),
            files: vec![],
            args: vec!["--warm".into()],
        })
        .await?;
    assert_eq!(d2["coldStart"], false);

    // Connect as the started app using its live session token.
    let app_token = session.lock().unwrap().token.clone().unwrap();
    let app_client = akbuzat_sdk::AkbuzatClient::from_credentials(
        akbuzat_sdk::Credentials::direct(&url, &app_token)?.with_app_id("demo"),
    )?;

    // App reads launch.info(): sees initial cold-start payload and configured protocols.
    let info = app_client.launch_info(None).await?;
    assert_eq!(info.app, "demo");
    assert_eq!(info.protocols, vec!["projector"]);
    let initial = info.initial.expect("cold-start initial payload");
    assert!(initial.cold_start);
    assert_eq!(initial.id, d1["id"].as_str().unwrap());
    assert_eq!(
        initial.url.as_deref(),
        Some("projector://open?path=/tmp/one")
    );
    assert_eq!(
        initial.files,
        vec![fs::canonicalize(&sample_file)?
            .to_string_lossy()
            .to_string()]
    );
    assert_eq!(initial.args, vec!["--cold"]);

    // App subscribes to launch.received.demo over WebSocket and receives both queued events FIFO.
    let mut sub = app_client.launch_subscribe().await?;
    let ev1 = tokio::time::timeout(Duration::from_secs(5), sub.next())
        .await??
        .expect("ev1");
    let ev2 = tokio::time::timeout(Duration::from_secs(5), sub.next())
        .await??
        .expect("ev2");
    assert_eq!(ev1.data.id, d1["id"].as_str().unwrap());
    assert!(ev1.data.cold_start);
    assert_eq!(ev2.data.id, d2["id"].as_str().unwrap());
    assert!(!ev2.data.cold_start);
    assert_eq!(
        ev2.data.url.as_deref(),
        Some("projector://open?path=/tmp/two")
    );
    sub.close().await?;

    // Revoke launch.receive on a socket multiplexing two subscriptions.
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::{connect_async, tungstenite::client::IntoClientRequest};
    let mut request = url.replacen("http:", "ws:", 1).into_client_request()?;
    request
        .headers_mut()
        .insert("Authorization", format!("Bearer {app_token}").parse()?);
    let (mut ws, _) = connect_async(request).await?;
    for topic in ["launch.received.demo", "permissions.changed.demo"] {
        let msg =
            json!({"jsonrpc":"2.0","method":"events.subscribe","params":{"topic":topic},"id":1});
        ws.send(msg.to_string().into()).await?;
        let reply = tokio::time::timeout(Duration::from_secs(3), ws.next())
            .await?
            .unwrap()?;
        assert_eq!(
            serde_json::from_str::<Value>(reply.to_text()?)?["result"],
            true
        );
    }
    let list: Value = op_client.rpc("permissions.list", json!({})).await?;
    let _: Value = op_client
        .rpc(
            "permissions.revoke",
            json!({
                "id":"demo", "revision":list[0]["revision"], "permissions":["launch.receive"]
            }),
        )
        .await?;
    let changed = tokio::time::timeout(Duration::from_secs(3), ws.next())
        .await?
        .unwrap()?;
    let event: Value = serde_json::from_str(changed.to_text()?)?;
    assert_eq!(event["params"]["topic"], "permissions.changed.demo");
    assert_eq!(
        event["params"]["data"]["revoked"],
        json!(["launch.receive"])
    );
    ws.send(
        json!({"jsonrpc":"2.0","method":"self.get","id":2,"params":{}})
            .to_string()
            .into(),
    )
    .await?;
    let reply = tokio::time::timeout(Duration::from_secs(3), ws.next())
        .await?
        .unwrap()?;
    assert_eq!(serde_json::from_str::<Value>(reply.to_text()?)?["id"], 2);
    assert!(app_client
        .launch_info(None)
        .await
        .unwrap_err()
        .is_permission_denied());
    ws.close(None).await?;

    // Unregister via CLI removes our handler and preserves third-party associations.
    let out = tokio::process::Command::new("akbuzat")
        .env("AKBUZAT_API", &url)
        .env("AKBUZAT_TOKEN", "operator")
        .args([
            "launch",
            "unregister-protocol",
            "demo",
            "projector",
            "--json",
        ])
        .output()
        .await?;
    assert!(out.status.success(), "{out:?}");
    let unreg: Value = serde_json::from_slice(&out.stdout)?;
    assert_eq!(unreg["registered"], false);
    assert_eq!(unreg["changed"], true);

    let mimeapps_after = fs::read_to_string(&mimeapps)?;
    assert!(!mimeapps_after.contains("x-scheme-handler/projector"));
    assert!(mimeapps_after.contains("x-scheme-handler/taken=foreign.desktop"));
    assert!(mimeapps_after.contains("x-scheme-handler/other=keep.desktop"));

    // Cleanly stop the spawned demo process and HTTP server.
    let inst = api.reg.read().unwrap().get("demo").cloned();
    if let Some(inst) = inst {
        inst.lock().await.stop().await;
    }
    server.abort();
    let _ = fs::remove_dir_all(root);
    Ok(())
}
