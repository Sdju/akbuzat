//! Application window opening (`windows.open`, `apps.open`, and `open_window` actions).

use super::{Api, Caller, Principal};
use crate::config::AppConfig;
use akbuzat_core::{
    crypto::ct_eq,
    id::is_valid_app_id,
    permissions::WINDOWS_OPEN,
    rpc::{
        Reply, RpcError, APP_STOPPED, CONFIG_INVALID, INVALID_PARAMS, PERMISSION_DENIED,
        START_FAILED, UNKNOWN_APP, WINDOWS_UNAVAILABLE,
    },
    window::{
        normalize_window_browser, WindowConfig, WindowMode, WindowOpenOptions, WindowOpenResult,
    },
};
use serde_json::{json, Value};
use std::{
    env,
    ffi::OsString,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub(crate) fn disabled() -> bool {
    env::var_os("AKBUZAT_NO_WINDOWS").is_some_and(|v| v == "1")
}

pub(crate) fn has_graphical_session() -> bool {
    #[cfg(target_os = "linux")]
    {
        env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
            || env::var_os("DISPLAY").is_some_and(|v| !v.is_empty())
    }
    #[cfg(not(target_os = "linux"))]
    {
        true
    }
}

pub(crate) fn system_browser_name() -> &'static str {
    #[cfg(target_os = "linux")]
    {
        "xdg-open"
    }
    #[cfg(target_os = "macos")]
    {
        "open"
    }
    #[cfg(windows)]
    {
        "rundll32"
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        "none"
    }
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        (meta.permissions().mode() & 0o111) != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn find_in_path(path_var: Option<&OsString>, binary: &str) -> Option<PathBuf> {
    let path_var = path_var?;
    for dir in env::split_paths(path_var) {
        let candidate = dir.join(binary);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn candidate_binaries(family: &str) -> &'static [&'static str] {
    match family {
        "chromium" => &["chromium", "chromium-browser"],
        "chrome" => &["google-chrome", "google-chrome-stable"],
        "brave" => &["brave-browser", "brave"],
        "edge" => &["microsoft-edge", "microsoft-edge-stable"],
        "vivaldi" => &["vivaldi", "vivaldi-stable"],
        _ => &[],
    }
}

#[cfg(target_os = "macos")]
fn candidate_paths(family: &str) -> &'static [&'static str] {
    match family {
        "chromium" => &["/Applications/Chromium.app/Contents/MacOS/Chromium"],
        "chrome" => &["/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"],
        "brave" => &["/Applications/Brave Browser.app/Contents/MacOS/Brave Browser"],
        "edge" => &["/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge"],
        "vivaldi" => &["/Applications/Vivaldi.app/Contents/MacOS/Vivaldi"],
        _ => &[],
    }
}

#[cfg(windows)]
fn candidate_binaries(family: &str) -> &'static [&'static str] {
    match family {
        "chromium" => &["chromium.exe", "chrome.exe"],
        "chrome" => &["chrome.exe"],
        "brave" => &["brave.exe"],
        "edge" => &["msedge.exe"],
        "vivaldi" => &["vivaldi.exe"],
        _ => &[],
    }
}

const AUTO_FAMILIES: &[&str] = &["chromium", "chrome", "brave", "edge", "vivaldi"];

pub(crate) fn find_chromium_browser_in_path(
    browser_pref: &str,
    path_var: Option<&OsString>,
) -> Option<(String, PathBuf)> {
    let normalized = normalize_window_browser(browser_pref)?;
    if normalized == "system" {
        return None;
    }
    let families: &[&str] = if normalized == "auto" {
        AUTO_FAMILIES
    } else {
        std::slice::from_ref(&normalized)
    };

    for &family in families {
        #[cfg(target_os = "linux")]
        {
            for &bin in candidate_binaries(family) {
                if let Some(found) = find_in_path(path_var, bin) {
                    return Some((bin.to_owned(), found));
                }
            }
        }
        #[cfg(target_os = "macos")]
        {
            for &abs in candidate_paths(family) {
                let p = PathBuf::from(abs);
                if is_executable_file(&p) {
                    return Some((family.to_owned(), p));
                }
            }
            if let Some(found) = find_in_path(path_var, family) {
                return Some((family.to_owned(), found));
            }
        }
        #[cfg(windows)]
        {
            for &bin in candidate_binaries(family) {
                if let Some(found) = find_in_path(path_var, bin) {
                    return Some((family.to_owned(), found));
                }
            }
            let rels: &[&str] = match family {
                "chrome" => &[r"Google\Chrome\Application\chrome.exe"],
                "chromium" => &[r"Chromium\Application\chrome.exe"],
                "brave" => &[r"BraveSoftware\Brave-Browser\Application\brave.exe"],
                "edge" => &[r"Microsoft\Edge\Application\msedge.exe"],
                "vivaldi" => &[r"Vivaldi\Application\vivaldi.exe"],
                _ => &[],
            };
            for env_key in ["PROGRAMFILES", "PROGRAMFILES(X86)", "LOCALAPPDATA"] {
                if let Some(base) = env::var_os(env_key).map(PathBuf::from) {
                    for rel in rels {
                        let candidate = base.join(rel);
                        if is_executable_file(&candidate) {
                            return Some((family.to_owned(), candidate));
                        }
                    }
                }
            }
        }
    }
    None
}

pub(crate) fn find_chromium_browser(browser_pref: &str) -> Option<(String, PathBuf)> {
    let path_var = env::var_os("PATH");
    find_chromium_browser_in_path(browser_pref, path_var.as_ref())
}

#[derive(Debug, Clone)]
pub(crate) struct ResolvedOpenRequest {
    pub(crate) app_id: String,
    pub(crate) url: String,
    pub(crate) mode: WindowMode,
    pub(crate) browser: String,
    pub(crate) width: Option<u32>,
    pub(crate) height: Option<u32>,
    pub(crate) profile: Option<String>,
    pub(crate) isolated_profile_dir: Option<PathBuf>,
}

impl ResolvedOpenRequest {
    pub(crate) fn build(
        app_id: &str,
        url: String,
        app_window: Option<&WindowConfig>,
        opts: &WindowOpenOptions,
        default_mode: WindowMode,
        runtime_dir: Option<&Path>,
    ) -> Result<Self, RpcError> {
        opts.validate().map_err(|_| INVALID_PARAMS)?;
        let mode = opts
            .mode
            .or_else(|| app_window.map(|w| w.mode))
            .unwrap_or(default_mode);
        let raw_browser = opts
            .browser
            .as_deref()
            .or_else(|| app_window.map(|w| w.browser.as_str()))
            .unwrap_or("auto");
        let browser = normalize_window_browser(raw_browser)
            .ok_or(INVALID_PARAMS)?
            .to_owned();
        let (width, height) = if opts.width.is_some() || opts.height.is_some() {
            (opts.width, opts.height)
        } else if let Some(w) = app_window {
            (w.width, w.height)
        } else {
            (None, None)
        };
        let profile = opts
            .profile
            .clone()
            .or_else(|| app_window.and_then(|w| w.profile.clone()));
        let isolated_profile_dir = runtime_dir.map(|dir| dir.join("window-profiles").join(app_id));

        Ok(Self {
            app_id: app_id.to_owned(),
            url,
            mode,
            browser,
            width,
            height,
            profile,
            isolated_profile_dir,
        })
    }
}

fn ensure_private_dir(path: &Path) -> std::io::Result<()> {
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "window profile path is not a regular directory",
            ));
        }
    } else {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(path)?;
        }
        #[cfg(not(unix))]
        {
            std::fs::create_dir_all(path)?;
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

pub(crate) fn build_chromium_args(req: &ResolvedOpenRequest) -> std::io::Result<Vec<OsString>> {
    let mut args: Vec<OsString> = Vec::new();
    args.push(OsString::from(format!("--app={}", req.url)));
    if let (Some(w), Some(h)) = (req.width, req.height) {
        args.push(OsString::from(format!("--window-size={w},{h}")));
    }
    if let Some(profile) = req.profile.as_deref() {
        if profile.eq_ignore_ascii_case("isolated") {
            let dir = req.isolated_profile_dir.as_deref().ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "isolated profile requires runtime_dir",
                )
            })?;
            if let Some(parent) = dir.parent() {
                ensure_private_dir(parent)?;
            }
            ensure_private_dir(dir)?;
            let mut flag = OsString::from("--user-data-dir=");
            flag.push(dir.as_os_str());
            args.push(flag);
        } else {
            args.push(OsString::from(format!("--profile-directory={profile}")));
        }
    }
    #[cfg(target_os = "linux")]
    {
        args.push(OsString::from(format!("--class=akbuzat-{}", req.app_id)));
    }
    Ok(args)
}

fn spawn_detached(program: &Path, args: &[OsString]) -> std::io::Result<()> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    std::thread::Builder::new().spawn(move || {
        let _ = child.wait();
    })?;
    Ok(())
}

/// Launches the requested application URL in an app window or system browser tab.
pub(crate) fn open_window(req: &ResolvedOpenRequest) -> std::io::Result<WindowOpenResult> {
    if disabled() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "disabled by AKBUZAT_NO_WINDOWS",
        ));
    }
    if req.mode == WindowMode::App && req.browser != "system" {
        if let Some((browser_name, binary)) = find_chromium_browser(&req.browser) {
            if let Ok(args) = build_chromium_args(req) {
                if spawn_detached(&binary, &args).is_ok() {
                    return Ok(WindowOpenResult {
                        id: req.app_id.clone(),
                        url: req.url.clone(),
                        mode: WindowMode::App,
                        requested_mode: WindowMode::App,
                        browser: browser_name,
                        fallback: false,
                    });
                }
            }
        }
        crate::tray::open::spawn_browser(&req.url)?;
        return Ok(WindowOpenResult {
            id: req.app_id.clone(),
            url: req.url.clone(),
            mode: WindowMode::Tab,
            requested_mode: WindowMode::App,
            browser: system_browser_name().to_owned(),
            fallback: true,
        });
    }

    crate::tray::open::spawn_browser(&req.url)?;
    Ok(WindowOpenResult {
        id: req.app_id.clone(),
        url: req.url.clone(),
        mode: WindowMode::Tab,
        requested_mode: req.mode,
        browser: system_browser_name().to_owned(),
        fallback: req.mode == WindowMode::App,
    })
}

/// Helper for fire-and-forget `open_window` actions from tray, shortcuts, and notifications.
pub(crate) fn open_app_window_detached(app: &AppConfig, url: String, runtime_dir: Option<&Path>) {
    let opts = WindowOpenOptions {
        mode: Some(WindowMode::App),
        ..Default::default()
    };
    let Ok(req) = ResolvedOpenRequest::build(
        &app.id,
        url,
        app.window.as_ref(),
        &opts,
        WindowMode::App,
        runtime_dir,
    ) else {
        return;
    };
    if let Err(err) = open_window(&req) {
        eprintln!("open_window failed for {}: {err}", req.url);
    }
}

pub(crate) fn parse_window_options(params: &Value) -> Result<WindowOpenOptions, RpcError> {
    let opts: WindowOpenOptions =
        serde_json::from_value(params.clone()).map_err(|_| INVALID_PARAMS)?;
    opts.validate().map_err(|_| INVALID_PARAMS)?;
    Ok(opts)
}

impl Api {
    pub(super) async fn windows_rpc(
        &self,
        caller: &Caller<'_>,
        method: &str,
        params: &Value,
    ) -> Reply {
        if method != "windows.open" {
            return Err(PERMISSION_DENIED);
        }
        let target_app = match &caller.principal {
            Principal::Remote => return Err(PERMISSION_DENIED),
            Principal::Operator => {
                let id = params
                    .get("app")
                    .and_then(Value::as_str)
                    .filter(|s| is_valid_app_id(s))
                    .ok_or(INVALID_PARAMS)?;
                id.to_owned()
            }
            Principal::App(own) => {
                if let Some(requested) = params.get("app").and_then(Value::as_str) {
                    if !is_valid_app_id(requested) {
                        return Err(INVALID_PARAMS);
                    }
                    if requested != own {
                        return Err(PERMISSION_DENIED);
                    }
                } else if params.get("app").is_some_and(|v| !v.is_null()) {
                    return Err(INVALID_PARAMS);
                }
                let sessions = self.sessions.read().unwrap();
                let session = sessions.get(own).ok_or(PERMISSION_DENIED)?;
                let guard = session.lock().unwrap();
                if !guard
                    .token
                    .as_ref()
                    .is_some_and(|t| ct_eq(t.as_bytes(), caller.token.as_bytes()))
                {
                    return Err(PERMISSION_DENIED);
                }
                let permitted = guard
                    .permissions
                    .iter()
                    .any(|p| p == WINDOWS_OPEN || p == "admin");
                if !permitted {
                    return Err(PERMISSION_DENIED);
                }
                own.clone()
            }
        };

        let opts = parse_window_options(params)?;
        if disabled() || !has_graphical_session() {
            return Err(WINDOWS_UNAVAILABLE);
        }

        let instance = self
            .reg
            .read()
            .unwrap()
            .get(&target_app)
            .cloned()
            .ok_or(UNKNOWN_APP)?;

        let rel_path = opts.path.as_deref().unwrap_or("/");
        let (url, app_window, instance_runtime_dir, is_running, needs_start) = {
            let mut guard = instance.lock().await;
            let url = guard
                .domains
                .as_ref()
                .and_then(|d| d.primary_url(rel_path))
                .ok_or(CONFIG_INVALID)?;
            let running = guard.running();
            let needs_start = !running
                || (guard.app.runtime == crate::config::AppRuntime::Static
                    && !guard.app.depends_on.is_empty());
            (
                url,
                guard.app.window.clone(),
                guard.runtime_dir.clone(),
                running,
                needs_start,
            )
        };

        if matches!(caller.principal, Principal::App(_)) && !is_running {
            return Err(APP_STOPPED);
        }
        if matches!(caller.principal, Principal::Operator) && needs_start {
            {
                let mut guard = instance.lock().await;
                if !guard.running() {
                    guard.reset_restart_state();
                }
            }
            crate::runtime::process::ensure_with_deps(&self.reg, &target_app, true)
                .await
                .map_err(|_| START_FAILED)?;
        }

        let runtime_dir = self
            .control
            .as_ref()
            .map(|c| c.runtime_dir.clone())
            .or(instance_runtime_dir);
        let req = ResolvedOpenRequest::build(
            &target_app,
            url,
            app_window.as_ref(),
            &opts,
            WindowMode::App,
            runtime_dir.as_deref(),
        )?;
        let result = open_window(&req).map_err(|_| WINDOWS_UNAVAILABLE)?;
        Ok(json!(result))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_config_and_overrides_and_builds_chromium_args() {
        let cfg = WindowConfig {
            mode: WindowMode::App,
            browser: "chrome".into(),
            width: Some(1280),
            height: Some(900),
            profile: Some("Profile 1".into()),
        };
        let opts = WindowOpenOptions {
            path: Some("/settings".into()),
            width: Some(800),
            height: Some(600),
            ..Default::default()
        };
        let req = ResolvedOpenRequest::build(
            "projector",
            "https://projector.ak.localhost:8443/settings".into(),
            Some(&cfg),
            &opts,
            WindowMode::Tab,
            Some(Path::new("/tmp/ak-rt")),
        )
        .unwrap();
        assert_eq!(req.mode, WindowMode::App);
        assert_eq!(req.browser, "chrome");
        assert_eq!(req.width, Some(800));
        assert_eq!(req.height, Some(600));
        assert_eq!(req.profile.as_deref(), Some("Profile 1"));

        let args = build_chromium_args(&req).unwrap();
        let rendered: Vec<String> = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(rendered.contains(&"--app=https://projector.ak.localhost:8443/settings".to_owned()));
        assert!(rendered.contains(&"--window-size=800,600".to_owned()));
        assert!(rendered.contains(&"--profile-directory=Profile 1".to_owned()));
        #[cfg(target_os = "linux")]
        assert!(rendered.contains(&"--class=akbuzat-projector".to_owned()));
    }

    fn make_temp_dir(prefix: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!(
            "akbuzat-{prefix}-{}-{}",
            std::process::id(),
            akbuzat_core::crypto::token().unwrap()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn isolated_profile_uses_user_data_dir() {
        let tmp = make_temp_dir("win-profile");
        let req = ResolvedOpenRequest::build(
            "demo",
            "https://demo.ak.localhost:8443/".into(),
            None,
            &WindowOpenOptions {
                mode: Some(WindowMode::App),
                profile: Some("isolated".into()),
                ..Default::default()
            },
            WindowMode::App,
            Some(&tmp),
        )
        .unwrap();
        let args = build_chromium_args(&req).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let profile_dir = tmp.join("window-profiles").join("demo");
            let mode = std::fs::metadata(&profile_dir)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o700);
        }

        // Without runtime_dir, isolated profile must NOT fall back to /tmp/akbuzat-window-profiles.
        let req_no_rt = ResolvedOpenRequest::build(
            "demo",
            "https://demo.ak.localhost:8443/".into(),
            None,
            &WindowOpenOptions {
                mode: Some(WindowMode::App),
                profile: Some("isolated".into()),
                ..Default::default()
            },
            WindowMode::App,
            None,
        )
        .unwrap();
        assert!(req_no_rt.isolated_profile_dir.is_none());
        assert!(build_chromium_args(&req_no_rt).is_err());
        let expected_dir = tmp.join("window-profiles").join("demo");
        assert!(expected_dir.is_dir());
        assert!(args.iter().any(|a| {
            a.to_string_lossy() == format!("--user-data-dir={}", expected_dir.display())
        }));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn discovers_chromium_in_custom_path() {
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::PermissionsExt;
            let tmp = make_temp_dir("win-path");
            let bin = tmp.join("brave-browser");
            std::fs::write(&bin, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
            let path_var = OsString::from(tmp.as_os_str());
            let (name, found) = find_chromium_browser_in_path("auto", Some(&path_var)).unwrap();
            assert_eq!(name, "brave-browser");
            assert_eq!(found, bin);
            assert!(find_chromium_browser_in_path("chrome", Some(&path_var)).is_none());
            assert!(find_chromium_browser_in_path("system", Some(&path_var)).is_none());
            let _ = std::fs::remove_dir_all(&tmp);
        }
    }

    #[tokio::test]
    async fn windows_open_enforces_permissions_validation_and_remote_block() {
        use crate::api::dispatch::tests::test_api;
        use crate::runtime::{endpoint::Endpoint, process::Instance};
        use std::sync::Arc;

        let (api, session) = test_api(&[]);
        let app_cfg: AppConfig = toml::from_str(
            r#"
            id = "demo"
            runtime = "static"
            [window]
            mode = "app"
            browser = "auto"
            width = 1280
            height = 900
            "#,
        )
        .unwrap();
        let endpoint = Endpoint::new_for_app(&app_cfg, &env::temp_dir(), 1).unwrap();
        let domains = akbuzat_core::domain::AppDomains::default_for_app("demo");
        let mut instance = Instance::new(app_cfg, endpoint, Some(domains));
        instance.session = session.clone();
        api.reg
            .write()
            .unwrap()
            .insert("demo".into(), Arc::new(tokio::sync::Mutex::new(instance)));

        let app_caller = api.identify("app-secret").unwrap();
        let operator = api.identify("operator").unwrap();
        let remote = Caller {
            principal: Principal::Remote,
            token: "remote",
            permissions: vec!["admin".into()],
        };

        // Remote callers are always rejected
        assert_eq!(
            api.dispatch(&remote, "windows.open", &json!({"app": "demo"}))
                .await,
            Err(PERMISSION_DENIED)
        );
        // App without windows.open permission is rejected
        assert_eq!(
            api.dispatch(&app_caller, "windows.open", &json!({})).await,
            Err(PERMISSION_DENIED)
        );

        // Grant windows.open
        session
            .lock()
            .unwrap()
            .permissions
            .push(WINDOWS_OPEN.into());
        let app_caller = api.identify("app-secret").unwrap();

        // Cross-app request is rejected
        assert_eq!(
            api.dispatch(&app_caller, "windows.open", &json!({"app": "other"}))
                .await,
            Err(PERMISSION_DENIED)
        );
        // Operator must provide app id
        assert_eq!(
            api.dispatch(&operator, "windows.open", &json!({})).await,
            Err(INVALID_PARAMS)
        );
        // Invalid path / browser / half dimensions / bad profile are rejected
        for bad in [
            json!({"path": "//evil.example"}),
            json!({"path": "relative"}),
            json!({"browser": "/bin/sh"}),
            json!({"width": 800}),
            json!({"width": 100, "height": 100}),
            json!({"profile": "../escape"}),
        ] {
            assert_eq!(
                api.dispatch(&app_caller, "windows.open", &bad).await,
                Err(INVALID_PARAMS),
                "expected INVALID_PARAMS for {bad}"
            );
        }
    }

    #[tokio::test]
    #[ignore = "run via tests/api/windows"]
    async fn windows_http_cli() {
        use crate::api::dispatch::tests::test_api;
        use crate::runtime::{endpoint::Endpoint, process::Instance};
        use akbuzat_sdk::{AkbuzatClient, WindowMode, WindowOpenOptions};
        use std::sync::Arc;
        use std::time::Duration;
        use tokio::process::Command;

        let log_path = PathBuf::from(env::var("AKBUZAT_TEST_WIN_LOG").unwrap());
        let bin_dir = PathBuf::from(env::var("AKBUZAT_TEST_WIN_BIN").unwrap());

        let (api, session) = test_api(&[WINDOWS_OPEN]);
        let app_cfg: AppConfig = toml::from_str(
            r#"
            id = "demo"
            runtime = "process"
            transport = "none"
            argv = ["sleep", "30"]
            [window]
            mode = "app"
            browser = "auto"
            width = 1280
            height = 900
            profile = "Profile 1"
            "#,
        )
        .unwrap();
        let endpoint = Endpoint::new_for_app(&app_cfg, &env::temp_dir(), 1).unwrap();
        let domains = akbuzat_core::domain::AppDomains::default_for_app("demo");
        let mut instance = Instance::new(app_cfg, endpoint, Some(domains));
        instance.session = session.clone();
        let inst = Arc::new(tokio::sync::Mutex::new(instance));
        api.reg.write().unwrap().insert("demo".into(), inst.clone());

        let api = Arc::new(api);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = crate::api::transport::router(api);
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let url = format!("http://{addr}/api/v1/rpc");

        let op_client = AkbuzatClient::connect(&url, "operator").unwrap();
        let app_client = AkbuzatClient::connect(&url, "app-secret").unwrap();

        // 1. apps.open on stopped app starts it and opens in app window mode with configured size & profile
        let opened = op_client
            .apps_open_with(
                "demo",
                &WindowOpenOptions {
                    path: Some("/settings".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(opened.id, "demo");
        assert_eq!(opened.url, "https://demo.ak.localhost:8443/settings");
        assert_eq!(opened.mode, WindowMode::App);
        assert_eq!(opened.requested_mode, WindowMode::App);
        assert_eq!(opened.browser, "chromium");
        assert!(!opened.fallback);
        assert!(inst.lock().await.running());

        // 2. CLI `apps open demo --path /docs --browser` forces system browser tab
        let cli_tab = Command::new("akbuzat")
            .args([
                "--api",
                &url,
                "--token",
                "operator",
                "--json",
                "apps",
                "open",
                "demo",
                "--path",
                "/docs",
                "--browser",
            ])
            .output()
            .await
            .unwrap();
        assert!(
            cli_tab.status.success(),
            "cli apps open --browser failed: {}",
            String::from_utf8_lossy(&cli_tab.stderr)
        );
        let cli_tab_json: Value = serde_json::from_slice(&cli_tab.stdout).unwrap();
        assert_eq!(cli_tab_json["mode"], "tab");
        assert_eq!(cli_tab_json["fallback"], false);
        assert_eq!(cli_tab_json["url"], "https://demo.ak.localhost:8443/docs");

        // 3. App calls windows.open via SDK (running app has fresh token in session)
        let runtime_dir = make_temp_dir("win-rt");
        inst.lock().await.runtime_dir = Some(runtime_dir.clone());
        let running_token = session.lock().unwrap().token.clone().unwrap();
        let running_app_client = AkbuzatClient::connect(&url, &running_token).unwrap();
        let win = running_app_client
            .windows_open(&WindowOpenOptions {
                path: Some("/editor".into()),
                width: Some(800),
                height: Some(600),
                profile: Some("isolated".into()),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(win.mode, WindowMode::App);
        assert_eq!(win.browser, "chromium");
        assert!(!win.fallback);

        // 4. CLI `windows open` as app
        let cli_win = Command::new("akbuzat")
            .args([
                "--api",
                &url,
                "--token",
                &running_token,
                "--json",
                "windows",
                "open",
                "--path",
                "/prefs",
            ])
            .output()
            .await
            .unwrap();
        assert!(
            cli_win.status.success(),
            "cli windows open failed: {}",
            String::from_utf8_lossy(&cli_win.stderr)
        );
        let cli_win_json: Value = serde_json::from_slice(&cli_win.stdout).unwrap();
        assert_eq!(cli_win_json["url"], "https://demo.ak.localhost:8443/prefs");
        assert_eq!(cli_win_json["mode"], "app");

        // 5. Fallback to system browser when chromium is removed from PATH
        std::fs::remove_file(bin_dir.join("chromium")).unwrap();
        let fallback_res = running_app_client
            .windows_open(&WindowOpenOptions {
                path: Some("/fallback".into()),
                mode: Some(WindowMode::App),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(fallback_res.mode, WindowMode::Tab);
        assert_eq!(fallback_res.requested_mode, WindowMode::App);
        assert_eq!(fallback_res.browser, "xdg-open");
        assert!(fallback_res.fallback);

        // 6. Revoking windows.open denies subsequent calls
        session.lock().unwrap().permissions.clear();
        let denied = running_app_client
            .windows_open(&WindowOpenOptions::default())
            .await
            .unwrap_err();
        assert!(denied.is_permission_denied());
        let _ = app_client;

        // Wait briefly for detached mock scripts to flush log
        let mut log = String::new();
        for _ in 0..30 {
            log = std::fs::read_to_string(&log_path).unwrap_or_default();
            if log.lines().count() >= 5 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            log.contains("chromium: --app=https://demo.ak.localhost:8443/settings --window-size=1280,900 --profile-directory=Profile 1 --class=akbuzat-demo"),
            "unexpected log:\n{log}"
        );
        assert!(
            log.contains("xdg-open: https://demo.ak.localhost:8443/docs"),
            "unexpected log:\n{log}"
        );
        assert!(
            log.contains("--app=https://demo.ak.localhost:8443/editor --window-size=800,600 --user-data-dir="),
            "unexpected log:\n{log}"
        );
        assert!(
            log.contains("xdg-open: https://demo.ak.localhost:8443/fallback"),
            "unexpected log:\n{log}"
        );

        inst.lock().await.stop().await;
        server.abort();
    }
}
