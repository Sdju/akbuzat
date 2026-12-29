use super::*;
use crate::{
    api::{dispatch::tests::test_api, Caller, Principal},
    config::{AppConfig, ShellConfig},
    runtime::{endpoint::Endpoint, process::Instance},
};
use akbuzat_core::rpc::{INVALID_PARAMS, PERMISSION_DENIED, SHELL_UNAVAILABLE};
use serde_json::json;
use std::{
    ffi::{OsStr, OsString},
    os::unix::fs::{symlink, PermissionsExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::sync::Mutex as AsyncMutex;

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct EnvGuard {
    saved: Vec<(String, Option<OsString>)>,
}

impl EnvGuard {
    fn new() -> Self {
        Self { saved: Vec::new() }
    }

    fn set(&mut self, key: &str, val: Option<&OsStr>) {
        if !self.saved.iter().any(|(k, _)| k == key) {
            self.saved.push((key.to_string(), std::env::var_os(key)));
        }
        match val {
            Some(v) => std::env::set_var(key, v),
            None => std::env::remove_var(key),
        }
    }

    fn prepend_path(&mut self, dir: &Path) {
        let mut next = OsString::from(dir.as_os_str());
        if let Some(existing) = std::env::var_os("PATH") {
            if !existing.is_empty() {
                next.push(":");
                next.push(existing);
            }
        }
        self.set("PATH", Some(&next));
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (k, v) in self.saved.iter().rev() {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
    }
}

fn temp_dir(prefix: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "akbuzat-shell-test-{prefix}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_fake_bin(dir: &Path, name: &str, script: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, script).unwrap();
    let mut perms = fs::metadata(&path).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&path, perms).unwrap();
    path
}

fn attach_shell_config(api: &Api, app_id: &str, shell: ShellConfig) {
    let mut app: AppConfig = toml::from_str(&format!(
        r#"
        id = "{app_id}"
        argv = ["true"]
        "#
    ))
    .unwrap();
    app.shell = Some(shell);
    let inst = Arc::new(AsyncMutex::new(Instance::new(app, Endpoint::None, None)));
    api.reg.write().unwrap().insert(app_id.to_string(), inst);
}

#[tokio::test]
async fn requires_matching_scope_and_rejects_remote_and_operator() {
    let (api, _) = test_api(&["shell.openExternal"]);
    let app_caller = api.identify("app-secret").unwrap();
    let operator = Caller {
        principal: Principal::Operator,
        token: "operator",
        permissions: vec!["admin".into()],
    };
    let remote = Caller {
        principal: Principal::Remote,
        token: "remote",
        permissions: vec![
            "shell.openExternal".into(),
            "shell.openPath".into(),
            "shell.showItemInFolder".into(),
            "shell.trashItem".into(),
        ],
    };

    for (method, params) in [
        ("shell.openPath", json!({"path": "/tmp/a.txt"})),
        ("shell.showItemInFolder", json!({"path": "/tmp/a.txt"})),
        ("shell.trashItem", json!({"path": "/tmp/a.txt"})),
    ] {
        assert_eq!(
            api.dispatch(&app_caller, method, &params).await,
            Err(PERMISSION_DENIED),
            "app without scope must be denied for {method}"
        );
    }

    for (method, params) in [
        ("shell.openExternal", json!({"url": "https://example.com"})),
        ("shell.openPath", json!({"path": "/tmp/a.txt"})),
        ("shell.showItemInFolder", json!({"path": "/tmp/a.txt"})),
        ("shell.trashItem", json!({"path": "/tmp/a.txt"})),
    ] {
        assert_eq!(
            api.dispatch(&operator, method, &params).await,
            Err(PERMISSION_DENIED),
            "operator must not call app-only {method}"
        );
        assert_eq!(
            api.dispatch(&remote, method, &params).await,
            Err(PERMISSION_DENIED),
            "remote must not call {method}"
        );
    }
}

#[tokio::test]
async fn open_external_validates_schemes_custom_config_and_invokes_xdg_open() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = temp_dir("open-external");
    let bin_dir = tmp.join("bin");
    fs::create_dir_all(&bin_dir).unwrap();
    let log_file = tmp.join("xdg-open.log");
    write_fake_bin(
        &bin_dir,
        "xdg-open",
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$1\" >> '{}'\nexit 0\n",
            log_file.display()
        ),
    );

    let mut env = EnvGuard::new();
    env.prepend_path(&bin_dir);
    env.set("DISPLAY", Some(OsStr::new(":99")));
    env.set("WAYLAND_DISPLAY", None);
    env.set("AKBUZAT_NO_SHELL", None);

    let (api, session) = test_api(&["shell.openExternal"]);
    let caller = api.identify("app-secret").unwrap();

    // Default allowed scheme succeeds.
    let res = api
        .dispatch(
            &caller,
            "shell.openExternal",
            &json!({"url": "https://example.com/report"}),
        )
        .await
        .unwrap();
    assert_eq!(res, json!(true));
    assert_eq!(
        fs::read_to_string(&log_file).unwrap().trim(),
        "https://example.com/report"
    );

    // Unknown or dangerous schemes rejected.
    for bad in [
        "file:///etc/passwd",
        "javascript:alert(1)",
        "vscode://file/tmp/x",
        "not-a-url",
    ] {
        assert_eq!(
            api.dispatch(&caller, "shell.openExternal", &json!({"url": bad}))
                .await,
            Err(INVALID_PARAMS),
            "expected INVALID_PARAMS for {bad}"
        );
    }

    // Custom scheme configured in [apps.shell].allowed_schemes is permitted.
    attach_shell_config(
        &api,
        "demo",
        ShellConfig {
            allowed_paths: vec![],
            allowed_schemes: vec!["vscode".into()],
        },
    );
    assert_eq!(
        api.dispatch(
            &caller,
            "shell.openExternal",
            &json!({"url": "vscode://file/tmp/project"})
        )
        .await
        .unwrap(),
        json!(true)
    );

    // Missing graphical session -> SHELL_UNAVAILABLE.
    env.set("DISPLAY", None);
    assert_eq!(
        api.dispatch(
            &caller,
            "shell.openExternal",
            &json!({"url": "https://example.com"})
        )
        .await,
        Err(SHELL_UNAVAILABLE)
    );

    // AKBUZAT_NO_SHELL=1 -> SHELL_UNAVAILABLE.
    env.set("DISPLAY", Some(OsStr::new(":99")));
    env.set("AKBUZAT_NO_SHELL", Some(OsStr::new("1")));
    assert_eq!(
        api.dispatch(
            &caller,
            "shell.openExternal",
            &json!({"url": "https://example.com"})
        )
        .await,
        Err(SHELL_UNAVAILABLE)
    );

    env.set("AKBUZAT_NO_SHELL", None);
    write_fake_bin(&bin_dir, "xdg-open", "#!/bin/sh\nexec sleep 3\n");
    assert_eq!(
        api.dispatch(
            &caller,
            "shell.openExternal",
            &json!({"url":"https://example.com"})
        )
        .await,
        Err(SHELL_UNAVAILABLE)
    );

    // Revoking permission blocks subsequent calls immediately.
    env.set("AKBUZAT_NO_SHELL", None);
    session.lock().unwrap().permissions.clear();
    assert_eq!(
        api.dispatch(
            &caller,
            "shell.openExternal",
            &json!({"url": "https://example.com"})
        )
        .await,
        Err(PERMISSION_DENIED)
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn open_path_enforces_allowed_roots_symlink_escape_and_executables() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = temp_dir("open-path");
    let bin_dir = tmp.join("bin");
    let data_home = tmp.join("xdg-data");
    let app_data = data_home.join("akbuzat/apps/demo/data");
    let configured_dir = tmp.join("configured");
    let dialog_dir = tmp.join("dialog-picked");
    let outside_dir = tmp.join("outside");
    for d in [
        &bin_dir,
        &app_data,
        &configured_dir,
        &dialog_dir,
        &outside_dir,
    ] {
        fs::create_dir_all(d).unwrap();
    }

    let log_file = tmp.join("xdg-open.log");
    write_fake_bin(
        &bin_dir,
        "xdg-open",
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$1\" >> '{}'\nexit 0\n",
            log_file.display()
        ),
    );

    let mut env = EnvGuard::new();
    env.prepend_path(&bin_dir);
    env.set("XDG_DATA_HOME", Some(data_home.as_os_str()));
    env.set("DISPLAY", Some(OsStr::new(":99")));
    env.set("WAYLAND_DISPLAY", None);
    env.set("AKBUZAT_NO_SHELL", None);

    let (api, session) = test_api(&["shell.openPath", "shell.showItemInFolder"]);
    attach_shell_config(
        &api,
        "demo",
        ShellConfig {
            allowed_paths: vec![configured_dir.clone()],
            allowed_schemes: vec![],
        },
    );
    session
        .lock()
        .unwrap()
        .record_dialog_path(dialog_dir.clone(), true);

    let caller = api.identify("app-secret").unwrap();

    // 1. File in app data folder succeeds.
    let report = app_data.join("report.txt");
    fs::write(&report, "ok").unwrap();
    assert_eq!(
        api.dispatch(&caller, "shell.openPath", &json!({"path": report}))
            .await
            .unwrap(),
        json!(true)
    );

    // 2. File in configured allowed_paths succeeds.
    let configured_file = configured_dir.join("notes.md");
    fs::write(&configured_file, "# hi").unwrap();
    assert_eq!(
        api.dispatch(&caller, "shell.openPath", &json!({"path": configured_file}))
            .await
            .unwrap(),
        json!(true)
    );

    // 3. File in dialog-picked folder succeeds.
    let dialog_file = dialog_dir.join("export.csv");
    fs::write(&dialog_file, "a,b\n").unwrap();
    assert_eq!(
        api.dispatch(&caller, "shell.openPath", &json!({"path": dialog_file}))
            .await
            .unwrap(),
        json!(true)
    );

    // 4. File outside allowed directories is denied.
    let outside_file = outside_dir.join("secret.txt");
    fs::write(&outside_file, "secret").unwrap();
    assert_eq!(
        api.dispatch(&caller, "shell.openPath", &json!({"path": outside_file}))
            .await,
        Err(PERMISSION_DENIED)
    );

    // 5. Symlink inside allowed directory pointing outside is denied.
    let escape_link = app_data.join("escape.txt");
    symlink(&outside_file, &escape_link).unwrap();
    assert_eq!(
        api.dispatch(&caller, "shell.openPath", &json!({"path": escape_link}))
            .await,
        Err(PERMISSION_DENIED)
    );

    // 6. Executable bit on regular file is denied.
    let exec_file = app_data.join("tool");
    fs::write(&exec_file, "#!/bin/sh\necho hi\n").unwrap();
    let mut perms = fs::metadata(&exec_file).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&exec_file, perms).unwrap();
    assert_eq!(
        api.dispatch(&caller, "shell.openPath", &json!({"path": exec_file}))
            .await,
        Err(PERMISSION_DENIED)
    );

    // 7. Blocked executable extension (.desktop) is denied even without +x.
    let desktop_file = app_data.join("evil.desktop");
    fs::write(&desktop_file, "[Desktop Entry]\n").unwrap();
    assert_eq!(
        api.dispatch(&caller, "shell.openPath", &json!({"path": desktop_file}))
            .await,
        Err(PERMISSION_DENIED)
    );

    // 8. Directory inside allowed root is permitted (even though dirs have +x).
    let subdir = app_data.join("exports.app");
    fs::create_dir_all(&subdir).unwrap();
    assert_eq!(
        api.dispatch(&caller, "shell.openPath", &json!({"path": subdir}))
            .await
            .unwrap(),
        json!(true)
    );

    let real_data = tmp.join("orig-data");
    fs::rename(&app_data, &real_data).unwrap();
    symlink(&real_data, &app_data).unwrap();
    assert_eq!(
        api.dispatch(&caller, "shell.openPath", &json!({"path": report}))
            .await,
        Err(PERMISSION_DENIED)
    );
    fs::remove_file(&app_data).unwrap();
    fs::rename(&real_data, &app_data).unwrap();

    // 9. Missing handler (xdg-open returns non-zero) -> SHELL_UNAVAILABLE.
    write_fake_bin(&bin_dir, "xdg-open", "#!/bin/sh\nexit 3\n");
    assert_eq!(
        api.dispatch(&caller, "shell.openPath", &json!({"path": report}))
            .await,
        Err(SHELL_UNAVAILABLE)
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn trash_item_moves_to_xdg_trash_and_preserves_file_when_unavailable() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = temp_dir("trash-item");
    let bin_dir = tmp.join("bin");
    let data_home = tmp.join("xdg-data");
    let app_data = data_home.join("akbuzat/apps/demo/data");
    fs::create_dir_all(&bin_dir).unwrap();
    fs::create_dir_all(&app_data).unwrap();

    // Keep system PATH intact so parallel tests can still spawn interpreters.
    let mut env = EnvGuard::new();
    env.prepend_path(&bin_dir);
    env.set("XDG_DATA_HOME", Some(data_home.as_os_str()));
    env.set("DISPLAY", None);
    env.set("WAYLAND_DISPLAY", None);
    env.set("AKBUZAT_NO_SHELL", None);

    let (api, _) = test_api(&["shell.trashItem"]);
    let caller = api.identify("app-secret").unwrap();

    // 1. Pure-Rust XDG Trash spec implementation moves file + writes .trashinfo + allows restore.
    let target = app_data.join("old report.txt");
    fs::write(&target, "recoverable").unwrap();
    linux::xdg_trash_move_to(&target, &data_home.join("Trash")).unwrap();
    assert!(!target.exists());
    let trashed_file = data_home.join("Trash/files/old report.txt");
    let trash_info = data_home.join("Trash/info/old report.txt.trashinfo");
    assert_eq!(fs::read_to_string(&trashed_file).unwrap(), "recoverable");
    let info_text = fs::read_to_string(&trash_info).unwrap();
    assert!(info_text.contains("[Trash Info]"));
    assert!(info_text.contains("old%20report.txt"));

    // Restore from trash works.
    fs::rename(&trashed_file, &target).unwrap();
    assert_eq!(fs::read_to_string(&target).unwrap(), "recoverable");

    // 2. App data root itself cannot be trashed.
    assert_eq!(
        api.dispatch(&caller, "shell.trashItem", &json!({"path": app_data}))
            .await,
        Err(PERMISSION_DENIED)
    );

    let link = app_data.join("link");
    symlink(&target, &link).unwrap();
    assert_eq!(
        api.dispatch(&caller, "shell.trashItem", &json!({"path": link}))
            .await,
        Err(PERMISSION_DENIED)
    );
    assert!(link.is_symlink());
    assert_eq!(fs::read_to_string(&target).unwrap(), "recoverable");

    // 3. When trash fails (failing gio binary), error is returned and file is preserved.
    write_fake_bin(&bin_dir, "gio", "#!/bin/sh\nexit 1\n");
    assert_eq!(
        api.dispatch(&caller, "shell.trashItem", &json!({"path": target}))
            .await,
        Err(SHELL_UNAVAILABLE)
    );
    assert_eq!(fs::read_to_string(&target).unwrap(), "recoverable");

    let _ = fs::remove_dir_all(&tmp);
}

#[tokio::test]
#[ignore = "tests/api/shell runs this with isolated XDG_* directories and stubbed xdg-open"]
async fn shell_http_cli() -> akbuzat_core::Result<()> {
    let mut env = EnvGuard::new();
    let bin = std::env::var_os("AKBUZAT_SHELL_TEST_BIN").expect("run tests/api/shell");
    env.set("PATH", Some(&bin));
    let (api, session) = test_api(&[
        akbuzat_core::permissions::STORAGE_APP_FOLDERS,
        SHELL_OPEN_EXTERNAL,
        SHELL_OPEN_PATH,
        SHELL_SHOW_ITEM_IN_FOLDER,
        SHELL_TRASH_ITEM,
    ]);
    let (_, other) = test_api(&[SHELL_OPEN_PATH]);
    other.lock().unwrap().token = Some("other".into());
    api.sessions.write().unwrap().insert("second".into(), other);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}/api/v1/rpc", listener.local_addr()?);
    let router = crate::api::transport::router(Arc::new(api));
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let client = akbuzat_sdk::AkbuzatClient::connect(&url, "app-secret")?;
    let second = akbuzat_sdk::AkbuzatClient::connect(&url, "other")?;

    let demo_data = client
        .storage_get_app_folder(akbuzat_core::storage::AppFolder::Data)
        .await?;
    let report = PathBuf::from(&demo_data).join("export report.txt");
    fs::write(&report, "hello shell")?;
    let report_str = report.to_str().unwrap();

    env.set("AKBUZAT_NO_SHELL", Some(OsStr::new("1")));
    env.set("AKBUZAT_NO_DIALOGS", Some(OsStr::new("1")));
    let caps = client.system_capabilities().await?.capabilities;
    for name in ["shell", SHELL_OPEN_EXTERNAL, SHELL_TRASH_ITEM, "dialogs"] {
        assert!(!caps[name].adapter_available);
        assert!(caps[name]
            .reason
            .as_deref()
            .unwrap()
            .contains("AKBUZAT_NO_"));
    }
    assert!(client.shell_open_path(report_str).await.is_err());
    env.set("AKBUZAT_NO_SHELL", None);
    env.set("AKBUZAT_NO_DIALOGS", None);

    // SDK calls succeed for demo.
    assert!(client.shell_open_external("https://example.com/ok").await?);
    assert!(client.shell_open_path(report_str).await?);
    assert!(client.shell_show_item_in_folder(report_str).await?);

    // Second app cannot open demo's file.
    let err = second.shell_open_path(report_str).await.unwrap_err();
    assert!(err.is_permission_denied());

    // CLI calls work against the same live HTTP endpoint.
    let out = tokio::process::Command::new("akbuzat")
        .env("AKBUZAT_API", &url)
        .env("AKBUZAT_TOKEN", "app-secret")
        .args(["shell", "open-external", "mailto:ops@example.com", "--json"])
        .output()
        .await?;
    assert!(out.status.success(), "{out:?}");
    assert_eq!(serde_json::from_slice::<bool>(&out.stdout)?, true);

    let out = tokio::process::Command::new("akbuzat")
        .env("AKBUZAT_API", &url)
        .env("AKBUZAT_TOKEN", "app-secret")
        .args(["shell", "show-item-in-folder", report_str, "--json"])
        .output()
        .await?;
    assert!(out.status.success(), "{out:?}");
    assert_eq!(serde_json::from_slice::<bool>(&out.stdout)?, true);

    env.set("DISPLAY", None);
    let caps = client.system_capabilities().await?.capabilities;
    assert!(!caps[SHELL_OPEN_PATH].available);
    assert!(caps[SHELL_TRASH_ITEM].available);
    assert_eq!(caps[SHELL_TRASH_ITEM].backend, "xdg-trash");
    assert!(caps["shell"].available);
    assert!(!second.system_capabilities().await?.capabilities["shell"].available);

    let out = tokio::process::Command::new("akbuzat")
        .env("AKBUZAT_API", &url)
        .env("AKBUZAT_TOKEN", "app-secret")
        .args(["shell", "trash-item", report_str, "--json"])
        .output()
        .await?;
    assert!(out.status.success(), "{out:?}");
    assert_eq!(serde_json::from_slice::<bool>(&out.stdout)?, true);
    assert!(!report.exists());

    // Verify trashed file can be restored from XDG_DATA_HOME/Trash.
    let data_home = PathBuf::from(std::env::var_os("XDG_DATA_HOME").unwrap());
    let trashed = data_home.join("Trash/files/export report.txt");
    assert_eq!(fs::read_to_string(&trashed)?, "hello shell");
    fs::rename(&trashed, &report)?;
    assert_eq!(fs::read_to_string(&report)?, "hello shell");

    // Live revocation immediately blocks subsequent SDK calls.
    session.lock().unwrap().permissions.clear();
    let err = client.shell_open_path(report_str).await.unwrap_err();
    assert!(err.is_permission_denied());

    server.abort();
    Ok(())
}

#[tokio::test]
async fn revocation_wins_before_shell_action() {
    let (api, session) = test_api(&[SHELL_OPEN_EXTERNAL]);
    let caller = api.identify("app-secret").unwrap();
    let lock = session.lock().unwrap().grant_lock.clone();
    let writer = lock.write().await;
    let params = json!({"url":"invalid"});
    let request = api.shell_rpc(&caller, SHELL_OPEN_EXTERNAL, &params);
    tokio::pin!(request);
    tokio::select! {
        biased;
        _ = &mut request => panic!("shell action did not wait for permission change"),
        _ = tokio::task::yield_now() => {}
    }
    session.lock().unwrap().permissions.clear();
    drop(writer);
    assert_eq!(request.await, Err(PERMISSION_DENIED));
}
