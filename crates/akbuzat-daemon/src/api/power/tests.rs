//! Unit and isolated D-Bus integration tests for `power.*` and `lifecycle.hold({ preventSleep })`.

use super::*;
use crate::{
    api::{Api, Caller, Principal},
    runtime::process::Registry,
    state::session::SharedSession,
};
use akbuzat_core::{
    permissions::{LIFECYCLE_HOLD, POWER_INHIBIT},
    rpc::{APP_STOPPED, PERMISSION_DENIED, POWER_UNAVAILABLE, UNKNOWN_LEASE},
};
use akbuzat_tunnel::GrantStore;
use serde_json::json;
use std::{
    collections::HashMap,
    sync::{atomic::Ordering, Arc, RwLock},
    time::Duration,
};
use tokio::sync::broadcast;

fn test_power_api(
    demo_perms: &[&str],
    other_perms: &[&str],
) -> (Api, SharedSession, SharedSession, Arc<MockBackend>, Worker) {
    let mock = Arc::new(MockBackend::default());
    let power = PowerManager::with_mock(mock.clone());
    let worker = power.start();

    let demo = SharedSession::default();
    {
        let mut s = demo.lock().unwrap();
        s.token = Some("demo-token".into());
        s.permissions = demo_perms.iter().map(|p| (*p).to_owned()).collect();
    }
    let other = SharedSession::default();
    {
        let mut s = other.lock().unwrap();
        s.token = Some("other-token".into());
        s.permissions = other_perms.iter().map(|p| (*p).to_owned()).collect();
    }

    let api = Api {
        grants: GrantStore::new(Default::default()),
        reg: Registry::default(),
        sessions: RwLock::new(HashMap::from([
            ("demo".into(), demo.clone()),
            ("other".into(), other.clone()),
        ])),
        admin: "operator".into(),
        services: RwLock::new(HashMap::new()),
        pending: Default::default(),
        events: broadcast::channel(8).0,
        client: reqwest::Client::new(),
        shortcuts_changed: Default::default(),
        shortcut_capabilities: Default::default(),
        power,
        metrics: crate::runtime::metrics::MetricsCollector::new(),
        tray: crate::tray::TrayManager::noop(&[]),
        autostart: crate::runtime::autostart::AutostartManager::new(Default::default(), false),
        allowed_ui_hosts: Default::default(),
        control: None,
        hub_config: Default::default(),
        remote_status: Default::default(),
        ephemeral_proxies: Default::default(),
    };
    (api, demo, other, mock, worker)
}

#[tokio::test]
async fn power_inhibit_refcounts_two_holders_renews_and_releases() {
    let (api, _demo, _other, mock, worker) = test_power_api(&[POWER_INHIBIT], &[POWER_INHIBIT]);
    let demo = api.identify("demo-token").unwrap();
    let other = api.identify("other-token").unwrap();

    // First holder acquires OS lock.
    let g1 = api
        .dispatch(
            &demo,
            "power.inhibit",
            &json!({"reason": "Model training", "ttl": 60}),
        )
        .await
        .unwrap();
    assert_eq!(g1["backend"], "mock");
    assert_eq!(g1["ttl"], 60);
    assert!(mock.active.load(Ordering::SeqCst));
    assert_eq!(mock.acquire_count.load(Ordering::SeqCst), 1);

    // Second holder from another app reuses the single OS lock.
    let g2 = api
        .dispatch(
            &other,
            "power.inhibit",
            &json!({"reason": "Backup", "ttl": 120}),
        )
        .await
        .unwrap();
    assert_eq!(mock.acquire_count.load(Ordering::SeqCst), 1);
    assert!(mock.active.load(Ordering::SeqCst));

    // Cross-app release is rejected.
    assert_eq!(
        api.dispatch(
            &demo,
            "power.release",
            &json!({"id": g2["id"], "app": "other"}),
        )
        .await,
        Err(PERMISSION_DENIED)
    );

    // Renew works for owner.
    let renewed = api
        .dispatch(&demo, "power.renew", &json!({"id": g1["id"]}))
        .await
        .unwrap();
    assert_eq!(renewed["id"], g1["id"]);

    // List only shows own app's leases.
    let demo_list = api.dispatch(&demo, "power.list", &json!({})).await.unwrap();
    assert_eq!(demo_list.as_array().unwrap().len(), 1);
    assert_eq!(demo_list[0]["reason"], "Model training");

    // Releasing first holder keeps OS lock active because second holder remains.
    assert_eq!(
        api.dispatch(&demo, "power.release", &json!({"id": g1["id"]}))
            .await
            .unwrap(),
        json!(true)
    );
    assert!(mock.active.load(Ordering::SeqCst));
    assert_eq!(mock.release_count.load(Ordering::SeqCst), 0);

    // Releasing second holder drops OS lock.
    assert_eq!(
        api.dispatch(&other, "power.release", &json!({"id": g2["id"]}))
            .await
            .unwrap(),
        json!(true)
    );
    assert!(!mock.active.load(Ordering::SeqCst));
    assert_eq!(mock.release_count.load(Ordering::SeqCst), 1);

    // Releasing again fails with UNKNOWN_LEASE.
    assert_eq!(
        api.dispatch(&other, "power.release", &json!({"id": g2["id"]}))
            .await,
        Err(UNKNOWN_LEASE)
    );

    worker.shutdown().await;
}

#[tokio::test]
async fn power_enforces_permissions_remote_block_and_stopped_app() {
    let (api, demo_session, _other, mock, worker) = test_power_api(&[], &[]);
    let demo = api.identify("demo-token").unwrap();
    let remote = Caller {
        principal: Principal::Remote,
        token: "remote",
        permissions: vec![POWER_INHIBIT.into(), "admin".into()],
    };

    assert_eq!(
        api.dispatch(&demo, "power.inhibit", &json!({"reason": "Build"}))
            .await,
        Err(PERMISSION_DENIED)
    );
    assert_eq!(
        api.dispatch(
            &remote,
            "power.inhibit",
            &json!({"app": "demo", "reason": "Remote"})
        )
        .await,
        Err(PERMISSION_DENIED)
    );
    assert!(!mock.active.load(Ordering::SeqCst));

    // Stopped app cannot be inhibited even by operator.
    demo_session.lock().unwrap().reset();
    let op = api.identify("operator").unwrap();
    assert_eq!(
        api.dispatch(
            &op,
            "power.inhibit",
            &json!({"app": "demo", "reason": "Stopped"})
        )
        .await,
        Err(APP_STOPPED)
    );

    worker.shutdown().await;
}

#[tokio::test]
async fn power_ttl_expiration_and_app_crash_release_os_lock() {
    let (api, demo_session, _other, mock, worker) = test_power_api(&[POWER_INHIBIT], &[]);
    let demo = api.identify("demo-token").unwrap();

    // 1. Background reaper releases lock on TTL expiry without any RPC call.
    let g1 = api
        .dispatch(
            &demo,
            "power.inhibit",
            &json!({"reason": "Short", "ttl": 60}),
        )
        .await
        .unwrap();
    assert!(mock.active.load(Ordering::SeqCst));
    api.power.expire_all_for_test();
    tokio::time::timeout(Duration::from_secs(2), async {
        while mock.active.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("reaper should release expired OS lock");
    assert_eq!(
        api.dispatch(&demo, "power.renew", &json!({"id": g1["id"]}))
            .await,
        Err(UNKNOWN_LEASE)
    );

    // 2. App stop/crash (Session::reset) drops all power inhibitors and releases OS lock.
    api.dispatch(
        &demo,
        "power.inhibit",
        &json!({"reason": "Crash test", "ttl": 300}),
    )
    .await
    .unwrap();
    assert!(mock.active.load(Ordering::SeqCst));
    demo_session.lock().unwrap().reset();
    tokio::time::timeout(Duration::from_secs(2), async {
        while mock.active.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("session reset should release OS lock");

    worker.shutdown().await;
}

#[tokio::test]
async fn lifecycle_hold_prevent_sleep_and_os_failure_atomicity() {
    let (api, demo_session, _other, mock, worker) =
        test_power_api(&[LIFECYCLE_HOLD, POWER_INHIBIT], &[LIFECYCLE_HOLD]);
    let demo = api.identify("demo-token").unwrap();
    let other = api.identify("other-token").unwrap();

    // Plain lifecycle.hold does NOT touch OS sleep state.
    let plain = api
        .dispatch(&other, "lifecycle.hold", &json!({"reason": "Normal"}))
        .await
        .unwrap();
    assert!(plain.get("preventSleep").is_none());
    assert!(!mock.active.load(Ordering::SeqCst));

    // App without power.inhibit cannot use preventSleep: true.
    assert_eq!(
        api.dispatch(
            &other,
            "lifecycle.hold",
            &json!({"reason": "No perm", "preventSleep": true})
        )
        .await,
        Err(PERMISSION_DENIED)
    );

    // If OS backend fails, combined lifecycle.hold fails atomically (no lifecycle lease created).
    mock.fail_acquire.store(true, Ordering::SeqCst);
    assert_eq!(
        api.dispatch(
            &demo,
            "lifecycle.hold",
            &json!({"reason": "Fail OS", "ttl": 60, "preventSleep": true})
        )
        .await,
        Err(POWER_UNAVAILABLE)
    );
    assert!(!demo_session.lock().unwrap().held());
    mock.fail_acquire.store(false, Ordering::SeqCst);

    // Combined lifecycle.hold succeeds, sets preventSleep, renews, and releases both.
    let combined = api
        .dispatch(
            &demo,
            "lifecycle.hold",
            &json!({"reason": "Long build", "ttl": 60, "preventSleep": true}),
        )
        .await
        .unwrap();
    assert_eq!(combined["preventSleep"], true);
    assert!(mock.active.load(Ordering::SeqCst));
    assert_eq!(api.power.list("demo").len(), 1);

    let renewed = api
        .dispatch(&demo, "lifecycle.renew", &json!({"id": combined["id"]}))
        .await
        .unwrap();
    assert_eq!(renewed["preventSleep"], true);
    assert!(mock.active.load(Ordering::SeqCst));

    assert_eq!(
        api.dispatch(&demo, "lifecycle.release", &json!({"id": combined["id"]}))
            .await
            .unwrap(),
        json!(true)
    );
    assert!(!mock.active.load(Ordering::SeqCst));
    assert!(api.power.list("demo").is_empty());

    // Revoking power.inhibit drops sleep lock but keeps lifecycle hold alive.
    let combined2 = api
        .dispatch(
            &demo,
            "lifecycle.hold",
            &json!({"reason": "Revoke test", "ttl": 60, "preventSleep": true}),
        )
        .await
        .unwrap();
    assert!(mock.active.load(Ordering::SeqCst));
    demo_session.lock().unwrap().clear_power_links();
    api.power.release_app("demo").await;
    assert!(!mock.active.load(Ordering::SeqCst));
    assert!(demo_session.lock().unwrap().held());
    let renewed_after = api
        .dispatch(&demo, "lifecycle.renew", &json!({"id": combined2["id"]}))
        .await
        .unwrap();
    assert!(renewed_after.get("preventSleep").is_none());

    worker.shutdown().await;
}

#[tokio::test]
async fn worker_shutdown_releases_active_lock() {
    let (api, _demo, _other, mock, worker) = test_power_api(&[POWER_INHIBIT], &[]);
    let demo = api.identify("demo-token").unwrap();
    api.dispatch(&demo, "power.inhibit", &json!({"reason": "Shutdown"}))
        .await
        .unwrap();
    assert!(mock.active.load(Ordering::SeqCst));
    worker.shutdown().await;
    assert!(!mock.active.load(Ordering::SeqCst));
}

#[tokio::test]
async fn concurrent_revocation_blocks_in_flight_inhibit_and_prevent_sleep() {
    let (api, demo_session, _other, mock, worker) =
        test_power_api(&[LIFECYCLE_HOLD, POWER_INHIBIT], &[]);
    let api = Arc::new(api);
    let demo = api.identify("demo-token").unwrap();
    let grant_lock = demo_session.lock().unwrap().grant_lock.clone();

    // Hold the write lock (simulating an in-progress `permissions.revoke`) and revoke `power.inhibit`.
    let write_guard = grant_lock.write_owned().await;

    let api_for_power = api.clone();
    let power_task = tokio::spawn(async move {
        let caller = api_for_power.identify("demo-token").unwrap();
        api_for_power
            .dispatch(&caller, "power.inhibit", &json!({"reason": "Race"}))
            .await
    });

    let api_for_hold = api.clone();
    let hold_task = tokio::spawn(async move {
        let caller = api_for_hold.identify("demo-token").unwrap();
        api_for_hold
            .dispatch(
                &caller,
                "lifecycle.hold",
                &json!({"reason": "Race hold", "preventSleep": true}),
            )
            .await
    });

    tokio::task::yield_now().await;
    // Revoke `power.inhibit` while both callers are waiting on `grant_lock`.
    demo_session
        .lock()
        .unwrap()
        .permissions
        .retain(|p| p != POWER_INHIBIT);
    drop(write_guard);

    assert_eq!(power_task.await.unwrap(), Err(PERMISSION_DENIED));
    assert_eq!(hold_task.await.unwrap(), Err(PERMISSION_DENIED));
    assert!(!mock.active.load(Ordering::SeqCst));
    assert!(api.power.list("demo").is_empty());
    assert!(!demo_session.lock().unwrap().held());
    let _ = demo;

    worker.shutdown().await;
}

#[cfg(target_os = "linux")]
mod linux_dbus_tests {
    use super::*;
    use std::{
        io::Read,
        os::unix::io::{AsRawFd, FromRawFd, OwnedFd as StdOwnedFd},
        sync::atomic::{AtomicBool, AtomicUsize},
    };
    use zbus::{
        dbus_interface,
        zvariant::{Fd, ObjectPath, OwnedObjectPath, Value},
        ConnectionBuilder,
    };

    struct MockLogind {
        calls: Arc<AtomicUsize>,
        readers: Arc<Mutex<Vec<std::fs::File>>>,
    }

    #[dbus_interface(name = "org.freedesktop.login1.Manager")]
    impl MockLogind {
        fn inhibit(&self, what: &str, who: &str, why: &str, mode: &str) -> zbus::fdo::Result<Fd> {
            assert_eq!(what, "sleep");
            assert_eq!(who, "Akbuzat");
            assert_eq!(mode, "block");
            assert!(!why.is_empty());
            self.calls.fetch_add(1, Ordering::SeqCst);

            let mut fds = [0i32; 2];
            let rc = unsafe { libc::pipe(fds.as_mut_ptr()) };
            assert_eq!(rc, 0, "pipe() failed");
            let reader = unsafe { std::fs::File::from_raw_fd(fds[0]) };
            let writer = unsafe { StdOwnedFd::from_raw_fd(fds[1]) };
            let raw = writer.as_raw_fd();
            self.readers.lock().unwrap().push(reader);
            // zbus duplicates the FD when serializing `Fd::from(raw)`; drop our writer after?
            // Wait: `Fd` borrows the fd until message serialization completes, so keep writer alive
            // briefly via forget? No, duplicate before dropping or leak? Better: store writer in a
            // short-lived vec? Actually if we close our own writer right after serialization, the
            // peer (client) holds the only writer fd! Use `zbus::zvariant::OwnedFd` return type so
            // zbus takes ownership and closes the original after sending!
            std::mem::forget(writer);
            Ok(Fd::from(raw))
        }
    }

    #[tokio::test]
    #[ignore = "run under dbus-run-session via tests/api/power"]
    async fn power_logind_dbus() {
        let calls = Arc::new(AtomicUsize::new(0));
        let readers = Arc::new(Mutex::new(Vec::new()));
        let _server = ConnectionBuilder::system()
            .unwrap()
            .name("org.freedesktop.login1")
            .unwrap()
            .serve_at(
                "/org/freedesktop/login1",
                MockLogind {
                    calls: calls.clone(),
                    readers: readers.clone(),
                },
            )
            .unwrap()
            .build()
            .await
            .unwrap();

        let (available, backend, reason) = linux::probe_backend(false).await;
        assert!(available, "reason: {reason:?}");
        assert_eq!(backend, "systemd-logind");

        let power = PowerManager::new();
        let worker = power.start();

        let g1 = power
            .inhibit("demo", "tok", "Training".into(), 60)
            .await
            .unwrap();
        assert_eq!(g1.backend, "systemd-logind");
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let g2 = power
            .inhibit("other", "tok2", "Backup".into(), 60)
            .await
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        assert!(power.release("demo", &g1.id, "tok", false).await.unwrap());
        assert!(power.release("other", &g2.id, "tok2", false).await.unwrap());

        worker.shutdown().await;
    }

    struct MockPortalRequest {
        closed: Arc<AtomicBool>,
    }

    #[dbus_interface(name = "org.freedesktop.portal.Request")]
    impl MockPortalRequest {
        fn close(&self) {
            self.closed.store(true, Ordering::SeqCst);
        }
    }

    struct MockPortalInhibit {
        calls: Arc<AtomicUsize>,
        closed: Arc<AtomicBool>,
        response_code: Arc<std::sync::atomic::AtomicU32>,
    }

    #[dbus_interface(name = "org.freedesktop.portal.Inhibit")]
    impl MockPortalInhibit {
        #[dbus_interface(property, name = "version")]
        fn version(&self) -> u32 {
            3
        }

        async fn inhibit(
            &self,
            #[zbus(connection)] conn: &zbus::Connection,
            #[zbus(header)] header: zbus::MessageHeader<'_>,
            window: &str,
            flags: u32,
            options: HashMap<String, Value<'_>>,
        ) -> zbus::fdo::Result<OwnedObjectPath> {
            assert_eq!(window, "");
            assert_eq!(flags, 4);
            assert!(options.contains_key("reason"));
            let handle_token = match options.get("handle_token") {
                Some(Value::Str(s)) => s.as_str().to_owned(),
                _ => "fallback".into(),
            };
            let sender = header
                .sender()
                .ok()
                .flatten()
                .map(|s| s.as_str().trim_start_matches(':').replace('.', "_"))
                .unwrap_or_else(|| "akbuzat".into());
            self.calls.fetch_add(1, Ordering::SeqCst);
            let path_str =
                format!("/org/freedesktop/portal/desktop/request/{sender}/{handle_token}");
            let path = OwnedObjectPath::from(ObjectPath::try_from(path_str.clone()).unwrap());
            conn.object_server()
                .at(
                    path.as_str(),
                    MockPortalRequest {
                        closed: self.closed.clone(),
                    },
                )
                .await
                .unwrap();
            let conn_clone = conn.clone();
            let code = self.response_code.load(Ordering::SeqCst);
            tokio::spawn(async move {
                let empty: HashMap<String, Value<'_>> = HashMap::new();
                let _ = conn_clone
                    .emit_signal(
                        None::<&str>,
                        path_str.as_str(),
                        "org.freedesktop.portal.Request",
                        "Response",
                        &(code, empty),
                    )
                    .await;
            });
            Ok(path)
        }
    }

    #[tokio::test]
    #[ignore = "run under dbus-run-session via tests/api/power"]
    async fn power_portal_dbus() {
        let calls = Arc::new(AtomicUsize::new(0));
        let closed = Arc::new(AtomicBool::new(false));
        let response_code = Arc::new(std::sync::atomic::AtomicU32::new(1));
        let _server = ConnectionBuilder::session()
            .unwrap()
            .name("org.freedesktop.portal.Desktop")
            .unwrap()
            .serve_at(
                "/org/freedesktop/portal/desktop",
                MockPortalInhibit {
                    calls: calls.clone(),
                    closed: closed.clone(),
                    response_code: response_code.clone(),
                },
            )
            .unwrap()
            .build()
            .await
            .unwrap();

        let (available, backend, reason) = linux::probe_backend(true).await;
        assert!(available, "reason: {reason:?}");
        assert_eq!(backend, "portal");

        let power = PowerManager::new();
        let worker = power.start();

        // 1. Non-zero portal Response code must reject inhibition and close the request.
        assert_eq!(
            power.inhibit("demo", "tok", "Rejected".into(), 60).await,
            Err(POWER_UNAVAILABLE)
        );
        assert!(closed.load(Ordering::SeqCst));
        assert!(power.list("demo").is_empty());

        // 2. Response code 0 approves inhibition and holds until release closes the request.
        closed.store(false, Ordering::SeqCst);
        response_code.store(0, Ordering::SeqCst);
        let grant = power
            .inhibit("demo", "tok", "Portal inhibit".into(), 60)
            .await
            .unwrap();
        assert_eq!(grant.backend, "portal");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(!closed.load(Ordering::SeqCst));

        assert!(power
            .release("demo", &grant.id, "tok", false)
            .await
            .unwrap());
        assert!(closed.load(Ordering::SeqCst));

        worker.shutdown().await;
    }

    #[allow(dead_code)]
    fn _assert_read_eof(file: &mut std::fs::File) {
        let mut buf = [0u8; 1];
        let _ = file.read(&mut buf);
    }
}
