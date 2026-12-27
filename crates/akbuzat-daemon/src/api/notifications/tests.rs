use super::*;
use crate::api::{dispatch::tests::test_api, Principal};
use serde_json::json;

#[tokio::test]
async fn permissions_and_validation() {
    let show = json!({"id":"job","title":"Ready"});
    let (api, _) = test_api(&[]);
    for token in ["operator", "app-secret"] {
        let caller = api.identify(token).unwrap();
        assert_eq!(
            api.dispatch(&caller, "notifications.show", &show).await,
            Err(PERMISSION_DENIED)
        );
    }
    let (api, session) = test_api(&[NOTIFICATIONS_SHOW]);
    let remote = Caller {
        principal: Principal::Remote,
        token: "",
        permissions: vec![NOTIFICATIONS_SHOW.into()],
    };
    assert_eq!(
        api.dispatch(&remote, "notifications.show", &show).await,
        Err(PERMISSION_DENIED)
    );
    let caller = api.identify("app-secret").unwrap();
    for bad in [
        json!({"app":"other"}),
        json!({"title":" "}),
        json!({"id":""}),
        json!({"body":"x".repeat(2049)}),
        json!({"action":{"type":"app_stop"}}),
        json!({"action":{"type":"open_url","path":"//evil"}}),
        json!({"action":{"type":"open_url","path":"https://example.org"}}),
    ] {
        let mut params = show.clone();
        params
            .as_object_mut()
            .unwrap()
            .extend(bad.as_object().unwrap().clone());
        assert_eq!(
            api.dispatch(&caller, "notifications.show", &params).await,
            Err(INVALID_PARAMS)
        );
    }
    session.lock().unwrap().permissions.clear();
    assert_eq!(
        api.dispatch(&caller, "notifications.show", &show).await,
        Err(PERMISSION_DENIED)
    );
    session.lock().unwrap().reset();
    assert_eq!(
        api.dispatch(&caller, "notifications.close", &json!({"id":"job"}))
            .await,
        Err(PERMISSION_DENIED)
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "run tests/api/notifications with a private bus and xdg-open stub"]
async fn notifications_dbus() -> akbuzat_core::Result<()> {
    use std::sync::Arc;
    use tokio::sync::mpsc;
    use zbus::{dbus_interface, zvariant::OwnedValue, ConnectionBuilder};
    struct Desktop(mpsc::UnboundedSender<Value>, u32);
    #[dbus_interface(name = "org.freedesktop.Notifications")]
    impl Desktop {
        #[allow(clippy::too_many_arguments)]
        fn notify(
            &mut self,
            app: String,
            old: u32,
            _icon: String,
            _title: String,
            body: String,
            actions: Vec<String>,
            _hints: std::collections::HashMap<String, OwnedValue>,
            _expire: i32,
        ) -> u32 {
            self.0.send(json!([app, old, body, actions])).unwrap();
            if old != 0 {
                return old;
            }
            self.1 += 1;
            self.1
        }
        fn close_notification(&self, id: u32) {
            self.0.send(json!(id)).unwrap();
        }
    }
    let (tx, mut rx) = mpsc::unbounded_channel();
    let capture = std::env::var("AKBUZAT_TEST_URL")?;
    let bus = ConnectionBuilder::session()?
        .serve_at("/org/freedesktop/Notifications", Desktop(tx, 0))?
        .name("org.freedesktop.Notifications")?
        .build()
        .await?;
    let (api, session) = test_api(&[NOTIFICATIONS_SHOW]);
    use crate::runtime::{endpoint::Endpoint, process::Instance};
    let app = toml::from_str("id='demo'\ntransport='none'\nargv=['true']")?;
    let endpoint = Endpoint::new_for_app(&app, &std::env::temp_dir(), 1)?;
    let domains = akbuzat_core::domain::AppDomains::default_for_app("demo");
    let mut instance = Instance::new(app, endpoint, Some(domains));
    instance.session = session.clone();
    api.reg
        .write()
        .unwrap()
        .insert("demo".into(), Arc::new(tokio::sync::Mutex::new(instance)));
    let (_, other) = test_api(&[NOTIFICATIONS_SHOW]);
    other.lock().unwrap().token = Some("secret2".into());
    api.sessions.write().unwrap().insert("second".into(), other);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}/api/v1/rpc", listener.local_addr()?);
    let router = crate::api::transport::router(Arc::new(api));
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let client = reqwest::Client::builder().no_proxy().build()?;
    let call = |token: &str, method: &str, params: Value| {
        let req = client
            .post(&url)
            .bearer_auth(token)
            .json(&akbuzat_core::rpc::request_envelope(method, params));
        async move { req.send().await.unwrap().json::<Value>().await.unwrap() }
    };
    let show = json!({"id":"job","title":"Done","body":"<b>&","action":{"type":"open_url","path":"/jobs/42"}});
    for (token, app, old) in [
        ("app-secret", "demo", 0),
        ("app-secret", "demo", 1),
        ("secret2", "second", 0),
    ] {
        let response = call(token, "notifications.show", show.clone()).await;
        assert_eq!(response["result"], true, "{response}");
        assert_eq!(
            rx.recv().await,
            Some(json!([app, old, "&lt;b&gt;&amp;", ["default", "Open"]]))
        );
    }
    let cli = tokio::process::Command::new("akbuzat")
        .env("AKBUZAT_API", &url)
        .env("AKBUZAT_TOKEN", "app-secret")
        .args([
            "notifications",
            "show",
            "job",
            "Ready",
            "--path",
            "/jobs/43",
        ])
        .output()
        .await?;
    assert!(cli.status.success(), "{cli:?}");
    assert_eq!(
        rx.recv().await,
        Some(json!(["demo", 1, "", ["default", "Open"]]))
    );
    bus.emit_signal(
        None::<&str>,
        "/org/freedesktop/Notifications",
        "org.freedesktop.Notifications",
        "ActionInvoked",
        &(1u32, "default"),
    )
    .await?;
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        while std::fs::read_to_string(&capture)
            .unwrap_or_default()
            .is_empty()
        {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await?;
    assert_eq!(
        std::fs::read_to_string(capture)?,
        "https://demo.ak.localhost:8443/jobs/43\n"
    );
    for expected in [true, false] {
        assert_eq!(
            call("secret2", "notifications.close", json!({"id":"job"})).await["result"],
            expected
        );
    }
    assert_eq!(rx.recv().await, Some(json!(2)));
    session.lock().unwrap().reset();
    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv()).await?,
        Some(json!(1))
    );
    server.abort();
    Ok(())
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "shows a temporary notification in the desktop session"]
async fn notifications_desktop() {
    let (api, _) = test_api(&[NOTIFICATIONS_SHOW]);
    let caller = api.identify("app-secret").unwrap();
    for body in ["Проверка уведомлений", "Уведомление обновлено"]
    {
        assert_eq!(
            api.dispatch(
                &caller,
                "notifications.show",
                &json!({
                    "id":"akbuzat-test","title":"Akbuzat","body":body
                })
            )
            .await,
            Ok(json!(true))
        );
        tokio::time::sleep(std::time::Duration::from_millis(850)).await;
    }
    assert_eq!(
        api.dispatch(
            &caller,
            "notifications.close",
            &json!({"id":"akbuzat-test"})
        )
        .await,
        Ok(json!(true))
    );
}

#[tokio::test]
#[ignore = "run with AKBUZAT_NO_NOTIFICATIONS=1 or without a desktop"]
async fn notifications_disabled() {
    let (api, _) = test_api(&[NOTIFICATIONS_SHOW]);
    let caller = api.identify("app-secret").unwrap();
    assert_eq!(
        api.dispatch(
            &caller,
            "notifications.show",
            &json!({"id":"test","title":"Akbuzat"})
        )
        .await,
        Err(NOTIFICATIONS_UNAVAILABLE)
    );
}
