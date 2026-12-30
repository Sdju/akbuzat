use crate::{
    api::{Caller, Principal},
    config::AppRuntime,
    runtime::metrics::{MetricsCollector, MetricsTarget},
};
use akbuzat_core::{metrics::MetricsSource, rpc::PERMISSION_DENIED};
use serde_json::json;
use std::path::PathBuf;

#[tokio::test]
async fn static_and_stopped_metrics_report_unavailable() {
    let collector = MetricsCollector::new();
    let static_m = collector
        .sample(MetricsTarget {
            app_id: "site".into(),
            runtime: AppRuntime::Static,
            running: true,
            instance_id: None,
            root_pid: None,
            container_name: None,
            compose_project: None,
            compose_engine: None,
            compose_files: Vec::new(),
            compose_profiles: Vec::new(),
            cwd: PathBuf::from("."),
        })
        .await;
    assert!(static_m.running);
    assert!(!static_m.available);
    assert_eq!(static_m.source, MetricsSource::None);
    assert_eq!(static_m.cpu_percent, None);
    assert_eq!(static_m.memory_bytes, None);
    assert_eq!(static_m.process_count, None);
    assert_eq!(static_m.reason.as_deref(), Some("static_app"));

    let stopped_m = collector
        .sample(MetricsTarget {
            app_id: "worker".into(),
            runtime: AppRuntime::Process,
            running: false,
            instance_id: None,
            root_pid: None,
            container_name: None,
            compose_project: None,
            compose_engine: None,
            compose_files: Vec::new(),
            compose_profiles: Vec::new(),
            cwd: PathBuf::from("."),
        })
        .await;
    assert!(!stopped_m.running);
    assert!(!stopped_m.available);
    assert_eq!(stopped_m.process_count, Some(0));
    assert_eq!(stopped_m.reason.as_deref(), Some("stopped"));
}

#[tokio::test]
async fn permissions_enforce_self_target_wildcard_and_reject_remote() {
    let (api, _) = crate::api::dispatch::tests::test_api(&["apps.metrics.worker"]);
    let app_caller = api.identify("app-secret").unwrap();
    // Self is allowed (hits UNKNOWN_APP because demo isn't in empty registry)
    assert_eq!(
        api.dispatch(&app_caller, "apps.metrics", &json!({ "id": "demo" }))
            .await,
        Err(akbuzat_core::rpc::UNKNOWN_APP)
    );
    // Explicitly granted target is allowed
    assert_eq!(
        api.dispatch(&app_caller, "apps.metrics", &json!({ "id": "worker" }))
            .await,
        Err(akbuzat_core::rpc::UNKNOWN_APP)
    );
    // Ungranted target is denied
    assert_eq!(
        api.dispatch(&app_caller, "apps.metrics", &json!({ "id": "other" }))
            .await,
        Err(PERMISSION_DENIED)
    );
    // Remote Hub caller is denied even with explicit scope
    let remote = Caller {
        principal: Principal::Remote,
        token: "remote",
        permissions: vec!["apps.metrics.worker".into(), "admin".into()],
    };
    assert_eq!(
        api.dispatch(&remote, "apps.metrics", &json!({ "id": "worker" }))
            .await,
        Err(PERMISSION_DENIED)
    );
}

#[cfg(target_os = "linux")]
mod linux_e2e {
    use crate::{
        api::router,
        config::AppConfig,
        runtime::{
            autostart::AutostartManager,
            endpoint::Endpoint,
            process::{new_registry, Instance},
        },
        tray::TrayManager,
    };
    use akbuzat_core::metrics::{AppMetrics, MetricsSource};
    use akbuzat_sdk::AkbuzatClient;
    use serde_json::json;
    use std::{
        collections::{HashMap, HashSet},
        fs,
        os::unix::fs::PermissionsExt,
        path::PathBuf,
        sync::Arc,
        time::Duration,
    };
    use tokio::sync::Mutex;

    fn make_temp_dir(prefix: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "{prefix}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[tokio::test]
    #[ignore = "run via tests/api/metrics with built akbuzat CLI and fake docker in PATH"]
    async fn metrics_http_cli_e2e() {
        let dir = make_temp_dir("ak-metrics-e2e");
        let child_pid_file = dir.join("child.pid");
        let script_path = dir.join("worker.sh");
        fs::write(
            &script_path,
            format!(
                r#"#!/bin/sh
python3 -c '
import os, time
with open("{}", "w") as f:
    f.write(str(os.getpid()))
buf = bytearray(8 * 1024 * 1024)
for i in range(0, len(buf), 4096):
    buf[i] = 1
end = time.monotonic() + 10.0
x = 0
while time.monotonic() < end:
    x = (x + 1) & 0xffff
' &
wait
exec sleep 30
"#,
                child_pid_file.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&script_path, fs::Permissions::from_mode(0o755)).unwrap();

        let proc_app: AppConfig = toml::from_str(&format!(
            r#"
            id = "worker"
            argv = ["/bin/sh", {:?}]
            cwd = {:?}
            transport = "none"
            ready_check = "none"
            lifetime = "manual"
            grace_seconds = 5
            "#,
            script_path, dir
        ))
        .unwrap();

        let static_app: AppConfig = toml::from_str(&format!(
            r#"
            id = "docs"
            runtime = "static"
            cwd = {:?}
            [static]
            root = "."
            "#,
            dir
        ))
        .unwrap();

        let docker_app: AppConfig = toml::from_str(&format!(
            r#"
            id = "box"
            runtime = "docker"
            cwd = {:?}
            transport = "none"
            ready_check = "none"
            lifetime = "manual"
            grace_seconds = 5
            [container]
            image = "fake:latest"
            "#,
            dir
        ))
        .unwrap();

        let mut reg_map = HashMap::new();
        let mut sessions = HashMap::new();
        for (idx, cfg) in [proc_app, static_app, docker_app].into_iter().enumerate() {
            let id = cfg.id.clone();
            let ep = Endpoint::new_for_app(&cfg, &dir, idx).unwrap();
            let mut inst = Instance::new(cfg, ep, None);
            inst.runtime_dir = Some(dir.clone());
            sessions.insert(id.clone(), inst.session.clone());
            reg_map.insert(id, Arc::new(Mutex::new(inst)));
        }

        let reg = new_registry(reg_map);
        let admin_token = "metrics-admin-token".to_owned();
        let bundle = router(
            reg.clone(),
            sessions,
            HashMap::new(),
            TrayManager::noop(&[]),
            AutostartManager::new(Default::default(), true),
            HashSet::new(),
            None,
            &dir,
            admin_token.clone(),
        )
        .unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let api_url = format!("http://{addr}/api/v1/rpc");
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, bundle.local_router).await;
        });

        fs::write(
            dir.join("client.json"),
            serde_json::to_string(&json!({ "url": api_url, "token": admin_token })).unwrap(),
        )
        .unwrap();

        let client = AkbuzatClient::connect(&api_url, &admin_token).unwrap();

        // 1. Static app
        let static_m = client.apps_metrics("docs").await.unwrap();
        assert!(static_m.running);
        assert!(!static_m.available);
        assert_eq!(static_m.reason.as_deref(), Some("static_app"));

        // 2. Stopped process app
        let stopped_m = client.apps_metrics("worker").await.unwrap();
        assert!(!stopped_m.running);
        assert!(!stopped_m.available);
        assert_eq!(stopped_m.process_count, Some(0));
        assert_eq!(stopped_m.reason.as_deref(), Some("stopped"));

        // 3. Start worker, wait for child python process to appear
        client.apps_start("worker").await.unwrap();
        let mut child_pid = None;
        for _ in 0..40 {
            if let Ok(text) = fs::read_to_string(&child_pid_file) {
                if let Ok(pid) = text.trim().parse::<u32>() {
                    child_pid = Some(pid);
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let child_pid = child_pid.expect("python child should write pid");
        tokio::time::sleep(Duration::from_millis(150)).await;

        // First sample: warming up, cpuPercent is null, memory & processCount populated
        let first = client.apps_metrics("worker").await.unwrap();
        assert!(first.running);
        assert!(first.available);
        assert_eq!(first.source, MetricsSource::Procfs);
        assert_eq!(first.cpu_percent, None);
        assert_eq!(first.reason.as_deref(), Some("warming_up"));
        assert!(first.memory_bytes.unwrap_or(0) >= 4 * 1024 * 1024);
        assert!(first.process_count.unwrap_or(0) >= 2);

        // Wait past warmup TTL so CPU delta is computed
        tokio::time::sleep(Duration::from_millis(400)).await;
        let second = client.apps_metrics("worker").await.unwrap();
        assert!(second.available);
        assert_eq!(second.reason, None);
        assert!(second.cpu_percent.unwrap_or(0.0) > 0.0);
        assert!(second.process_count.unwrap_or(0) >= 2);

        // Kill child process and wait past cache TTL; processCount should drop
        unsafe {
            libc::kill(child_pid as i32, libc::SIGKILL);
        }
        tokio::time::sleep(Duration::from_millis(1100)).await;
        let after_child_exit = client.apps_metrics("worker").await.unwrap();
        assert_eq!(after_child_exit.process_count, Some(1));

        // Stop & restart worker -> baseline resets to warming_up
        client.apps_stop("worker").await.unwrap();
        let _ = fs::remove_file(&child_pid_file);
        client.apps_start("worker").await.unwrap();
        let after_restart = client.apps_metrics("worker").await.unwrap();
        assert_eq!(after_restart.cpu_percent, None);
        assert_eq!(after_restart.reason.as_deref(), Some("warming_up"));

        // 4. CLI check (`akbuzat apps metrics worker`)
        let cli_out = tokio::process::Command::new("akbuzat")
            .args([
                "--api",
                &api_url,
                "--token",
                &admin_token,
                "apps",
                "metrics",
                "worker",
            ])
            .output()
            .await
            .expect("run akbuzat CLI");
        assert!(
            cli_out.status.success(),
            "cli failed: {}",
            String::from_utf8_lossy(&cli_out.stderr)
        );
        let cli_metrics: AppMetrics = serde_json::from_slice(&cli_out.stdout).unwrap();
        assert_eq!(cli_metrics.id, "worker");
        assert!(cli_metrics.available);

        // 5. Fake docker container metrics
        client.apps_start("box").await.unwrap();
        let box_m = client.apps_metrics("box").await.unwrap();
        assert!(box_m.running);
        assert!(box_m.available);
        assert_eq!(box_m.source, MetricsSource::Docker);
        assert_eq!(box_m.cpu_percent, Some(14.5));
        assert_eq!(box_m.memory_bytes, Some(32 * 1024 * 1024));
        assert_eq!(box_m.process_count, Some(3));

        // Cleanup
        client.apps_stop("worker").await.unwrap();
        client.apps_stop("box").await.unwrap();
        server.abort();
        bundle.shortcuts.shutdown().await;
        bundle.power.shutdown().await;
        let _ = fs::remove_dir_all(&dir);
    }
}
