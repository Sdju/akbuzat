//! Host system information and session capability diagnostics (`system.info`, `system.capabilities`).

use super::{Api, Caller, Principal};
use akbuzat_core::{
    crypto::ct_eq,
    permissions::{
        DIALOGS_OPEN, LAUNCH_RECEIVE, NOTIFICATIONS_SHOW, POWER_INHIBIT, SECRETS_READ,
        SECRETS_WRITE, SHELL_OPEN_EXTERNAL, SHELL_OPEN_PATH, SHELL_SHOW_ITEM_IN_FOLDER,
        SHELL_TRASH_ITEM, SHORTCUTS_MANAGE, STORAGE_APP_FOLDERS, STORAGE_USER_FOLDERS,
        TRAY_MANAGE, WINDOWS_OPEN,
    },
    rpc::{Reply, RpcError, PERMISSION_DENIED},
    system::{normalize_locale_tag, CapabilityStatus, SystemCapabilities, SystemInfo},
};
use serde_json::json;
use std::{
    collections::BTreeMap,
    env,
    path::{Path, PathBuf},
};

#[allow(dead_code)]
#[derive(Debug, Default, Clone)]
struct SystemEnv {
    lc_all: Option<String>,
    lc_messages: Option<String>,
    lang: Option<String>,
    language: Option<String>,
    wayland_display: Option<String>,
    display: Option<String>,
    xdg_session_type: Option<String>,
    xdg_current_desktop: Option<String>,
    desktop_session: Option<String>,
    no_notifications: bool,
    no_dialogs: bool,
    no_shell: bool,
    no_windows: bool,
    home: Option<PathBuf>,
    xdg_data_home: Option<PathBuf>,
    xdg_config_home: Option<PathBuf>,
    local_app_data: Option<PathBuf>,
    app_data: Option<PathBuf>,
    user_profile: Option<PathBuf>,
    path: Option<std::ffi::OsString>,
}

impl SystemEnv {
    fn from_process() -> Self {
        Self {
            lc_all: non_empty_env("LC_ALL"),
            lc_messages: non_empty_env("LC_MESSAGES"),
            lang: non_empty_env("LANG"),
            language: non_empty_env("LANGUAGE"),
            wayland_display: non_empty_env("WAYLAND_DISPLAY"),
            display: non_empty_env("DISPLAY"),
            xdg_session_type: non_empty_env("XDG_SESSION_TYPE"),
            xdg_current_desktop: non_empty_env("XDG_CURRENT_DESKTOP"),
            desktop_session: non_empty_env("DESKTOP_SESSION"),
            no_dialogs: super::dialogs::disabled(),
            no_shell: super::shell::disabled(),
            no_windows: super::windows::disabled(),
            no_notifications: env::var_os("AKBUZAT_NO_NOTIFICATIONS").is_some_and(|v| v == "1"),
            home: abs_env("HOME"),
            xdg_data_home: abs_env("XDG_DATA_HOME"),
            xdg_config_home: abs_env("XDG_CONFIG_HOME"),
            local_app_data: abs_env("LOCALAPPDATA"),
            app_data: abs_env("APPDATA"),
            user_profile: abs_env("USERPROFILE"),
            path: env::var_os("PATH"),
        }
    }

    fn graphical_session(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.wayland_display.is_some() || self.display.is_some()
        }
        #[cfg(not(target_os = "linux"))]
        {
            true
        }
    }

    fn session_type(&self) -> Option<String> {
        #[cfg(target_os = "linux")]
        {
            if self.wayland_display.is_some() {
                Some("wayland".into())
            } else if self.display.is_some() {
                Some("x11".into())
            } else {
                self.xdg_session_type
                    .as_deref()
                    .map(|s| s.to_ascii_lowercase())
            }
        }
        #[cfg(target_os = "macos")]
        {
            Some("aqua".into())
        }
        #[cfg(windows)]
        {
            Some("win32".into())
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        {
            None
        }
    }

    fn desktop(&self) -> Option<String> {
        #[cfg(target_os = "linux")]
        {
            self.xdg_current_desktop
                .clone()
                .or_else(|| self.desktop_session.clone())
        }
        #[cfg(not(target_os = "linux"))]
        {
            None
        }
    }

    fn locales(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut push_unique = |raw: &str| {
            if let Some(tag) = normalize_locale_tag(raw) {
                if !out.contains(&tag) {
                    out.push(tag);
                }
            }
        };

        if let Some(lc_all) = self.lc_all.as_deref() {
            // POSIX specifies that LC_ALL overrides LANGUAGE, LC_MESSAGES, and LANG.
            push_unique(lc_all);
            return out;
        }

        if let Some(language) = self.language.as_deref() {
            for item in language.split(':') {
                push_unique(item);
            }
        }
        if let Some(lc_messages) = self.lc_messages.as_deref() {
            push_unique(lc_messages);
        }
        if let Some(lang) = self.lang.as_deref() {
            push_unique(lang);
        }
        out
    }

    fn has_xdg_data_dir(&self) -> bool {
        self.xdg_data_home.is_some() || self.home.is_some()
    }

    fn has_xdg_data_and_config_dirs(&self) -> bool {
        (self.xdg_data_home.is_some() || self.home.is_some())
            && (self.xdg_config_home.is_some() || self.home.is_some())
    }

    fn has_storage_base(&self) -> bool {
        #[cfg(windows)]
        {
            self.local_app_data.is_some() || self.app_data.is_some() || self.user_profile.is_some()
        }
        #[cfg(target_os = "macos")]
        {
            self.home.is_some()
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            self.home.is_some() || self.xdg_data_home.is_some() || self.xdg_config_home.is_some()
        }
    }

    fn find_executable(&self, binary: &str) -> bool {
        let Some(path_var) = self.path.as_deref() else {
            return false;
        };
        env::split_paths(path_var).any(|dir| is_executable_file(&dir.join(binary)))
    }
}

fn non_empty_env(key: &str) -> Option<String> {
    env::var(key)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

fn abs_env(key: &str) -> Option<PathBuf> {
    env::var_os(key)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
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

#[derive(Debug, Default, Clone)]
struct LinuxDbusProbe {
    notifications: bool,
    secrets: bool,
    portal: bool,
    file_manager: bool,
    power_available: bool,
    power_backend: &'static str,
    power_reason: Option<String>,
}

#[cfg(target_os = "linux")]
async fn probe_linux_dbus(env: &SystemEnv) -> LinuxDbusProbe {
    use std::collections::HashSet;
    use std::time::Duration;
    use tokio::time::timeout;
    use zbus::Connection;

    const PROBE_TIMEOUT: Duration = Duration::from_millis(1000);

    let mut probe = LinuxDbusProbe::default();
    let (power_available, power_backend, power_reason) =
        super::power::probe_backend(env.graphical_session()).await;
    probe.power_available = power_available;
    probe.power_backend = power_backend;
    probe.power_reason = power_reason;

    let Ok(Ok(bus)) = timeout(PROBE_TIMEOUT, Connection::session()).await else {
        return probe;
    };
    let Ok(Ok(dbus)) = timeout(PROBE_TIMEOUT, zbus::fdo::DBusProxy::new(&bus)).await else {
        return probe;
    };

    let activatable: HashSet<String> = timeout(PROBE_TIMEOUT, dbus.list_activatable_names())
        .await
        .ok()
        .and_then(Result::ok)
        .map(|names| names.into_iter().map(|n| n.as_str().to_owned()).collect())
        .unwrap_or_default();

    for (service, slot) in [
        ("org.freedesktop.Notifications", &mut probe.notifications),
        ("org.freedesktop.secrets", &mut probe.secrets),
        (
            super::shell::linux::FILE_MANAGER_SERVICE,
            &mut probe.file_manager,
        ),
    ] {
        if activatable.contains(service) {
            *slot = true;
            continue;
        }
        if let Ok(name) = service.try_into() {
            if matches!(
                timeout(PROBE_TIMEOUT, dbus.name_has_owner(name)).await,
                Ok(Ok(true))
            ) {
                *slot = true;
            }
        }
    }
    if env.graphical_session() && !env.no_dialogs {
        probe.portal = super::dialogs::linux::portal_available(&bus).await;
    }
    probe
}

#[cfg(not(target_os = "linux"))]
async fn probe_linux_dbus(_env: &SystemEnv) -> LinuxDbusProbe {
    LinuxDbusProbe::default()
}

#[derive(Clone, Copy)]
enum CallerScope {
    /// Only local operator can call this capability.
    OperatorOnly,
    /// Only local apps with at least one of the listed scopes can call this capability.
    AppOnly,
    /// Local operator or local apps with at least one of the listed scopes can call this capability.
    OperatorOrApp,
}

enum ResolvedCaller {
    Operator,
    App {
        permissions: Vec<String>,
        has_secret_scope: bool,
    },
}

impl ResolvedCaller {
    fn eval(&self, scope: CallerScope, required: &[&str]) -> (bool, Vec<String>, Vec<String>) {
        let permissions: Vec<String> = required.iter().map(|s| (*s).to_owned()).collect();
        match (self, scope) {
            (Self::Operator, CallerScope::OperatorOnly) => (true, permissions, vec![]),
            (Self::Operator, CallerScope::AppOnly) => (false, permissions, vec![]),
            (Self::Operator, CallerScope::OperatorOrApp) => {
                (true, permissions.clone(), permissions)
            }
            (Self::App { .. }, CallerScope::OperatorOnly) => (false, permissions, vec![]),
            (
                Self::App {
                    permissions: app_perms,
                    ..
                },
                CallerScope::AppOnly | CallerScope::OperatorOrApp,
            ) => {
                let admin = app_perms.iter().any(|p| p == "admin");
                let granted: Vec<String> = permissions
                    .iter()
                    .filter(|req| admin || app_perms.iter().any(|p| p == *req))
                    .cloned()
                    .collect();
                let permitted = !granted.is_empty();
                (permitted, permissions, granted)
            }
        }
    }
}

fn dialog_cli_backend() -> Option<&'static str> {
    #[cfg(target_os = "linux")]
    return super::dialogs::linux::pick_cli_tool().map(|(tool, _)| tool.binary());
    #[cfg(not(target_os = "linux"))]
    None
}

fn build_system_info(env: &SystemEnv) -> SystemInfo {
    let locales = env.locales();
    let locale = locales.first().cloned();
    SystemInfo {
        os: env::consts::OS.to_owned(),
        arch: env::consts::ARCH.to_owned(),
        locale,
        locales,
        graphical_session: env.graphical_session(),
        session_type: env.session_type(),
        desktop: env.desktop(),
    }
}

impl Api {
    fn verify_local_caller(&self, caller: &Caller<'_>) -> Result<ResolvedCaller, RpcError> {
        match &caller.principal {
            Principal::Operator => Ok(ResolvedCaller::Operator),
            Principal::Remote => Err(PERMISSION_DENIED),
            Principal::App(id) => {
                let sessions = self.sessions.read().unwrap();
                let session = sessions.get(id).ok_or(PERMISSION_DENIED)?;
                let guard = session.lock().unwrap();
                if !guard
                    .token
                    .as_ref()
                    .is_some_and(|t| ct_eq(t.as_bytes(), caller.token.as_bytes()))
                {
                    return Err(PERMISSION_DENIED);
                }
                Ok(ResolvedCaller::App {
                    permissions: guard.permissions.clone(),
                    has_secret_scope: guard.secret_scope.is_some(),
                })
            }
        }
    }

    pub(super) async fn system_rpc(&self, caller: &Caller<'_>, method: &str) -> Reply {
        self.verify_local_caller(caller)?;
        let env = SystemEnv::from_process();
        match method {
            "system.info" => Ok(json!(build_system_info(&env))),
            "system.capabilities" => {
                let dbus = probe_linux_dbus(&env).await;
                let resolved = self.verify_local_caller(caller)?;
                let caps = self.build_system_capabilities(&resolved, &env, &dbus);
                Ok(json!(caps))
            }
            _ => Err(PERMISSION_DENIED),
        }
    }

    fn build_system_capabilities(
        &self,
        caller: &ResolvedCaller,
        env: &SystemEnv,
        dbus: &LinuxDbusProbe,
    ) -> SystemCapabilities {
        let graphical = env.graphical_session();
        let mut capabilities = BTreeMap::new();

        // 1. tray
        {
            let os_supported = cfg!(any(target_os = "linux", target_os = "macos", windows));
            let adapter_available = self.tray.available();
            let backend = self.tray.backend_name().to_owned();
            let reason = if !os_supported {
                Some("unsupported operating system".into())
            } else if !adapter_available {
                Some("tray backend unavailable or disabled in current session".into())
            } else {
                None
            };
            let (permitted, perms, granted) =
                caller.eval(CallerScope::OperatorOrApp, &[TRAY_MANAGE]);
            capabilities.insert(
                "tray".into(),
                CapabilityStatus::new(
                    os_supported,
                    adapter_available,
                    permitted,
                    backend,
                    perms,
                    granted,
                    reason,
                ),
            );
        }

        // 2. shortcuts
        {
            let os_supported = cfg!(target_os = "linux");
            let sc = self.shortcut_capabilities.read().unwrap().clone();
            let (adapter_available, backend, reason) = if !os_supported {
                (
                    false,
                    "none".into(),
                    Some("unsupported operating system".into()),
                )
            } else {
                (sc.available, sc.backend, sc.reason)
            };
            let (permitted, perms, granted) =
                caller.eval(CallerScope::OperatorOrApp, &[SHORTCUTS_MANAGE]);
            capabilities.insert(
                "shortcuts".into(),
                CapabilityStatus::new(
                    os_supported,
                    adapter_available,
                    permitted,
                    backend,
                    perms,
                    granted,
                    reason,
                ),
            );
        }

        // 3. notifications
        {
            let os_supported = cfg!(target_os = "linux");
            let (adapter_available, backend, reason) = if !os_supported {
                (false, "none", Some("unsupported operating system".into()))
            } else if env.no_notifications {
                (
                    false,
                    "none",
                    Some("disabled by AKBUZAT_NO_NOTIFICATIONS".into()),
                )
            } else if dbus.notifications {
                (true, "freedesktop-notifications", None)
            } else {
                (
                    false,
                    "none",
                    Some("org.freedesktop.Notifications unavailable on session D-Bus".into()),
                )
            };
            let (permitted, perms, granted) =
                caller.eval(CallerScope::AppOnly, &[NOTIFICATIONS_SHOW]);
            capabilities.insert(
                "notifications".into(),
                CapabilityStatus::new(
                    os_supported,
                    adapter_available,
                    permitted,
                    backend,
                    perms,
                    granted,
                    reason,
                ),
            );
        }

        // 4. secrets
        {
            let os_supported = cfg!(any(target_os = "linux", target_os = "macos", windows));
            let (adapter_available, backend, reason) = if matches!(
                caller,
                ResolvedCaller::App {
                    has_secret_scope: false,
                    ..
                }
            ) && os_supported
            {
                (
                    false,
                    "none",
                    Some("application secret scope unavailable".into()),
                )
            } else if cfg!(target_os = "linux") {
                if dbus.secrets {
                    (true, "secret-service", None)
                } else {
                    (
                        false,
                        "none",
                        Some("org.freedesktop.secrets unavailable on session D-Bus".into()),
                    )
                }
            } else if cfg!(target_os = "macos") {
                (true, "keychain", None)
            } else if cfg!(windows) {
                (true, "credential-manager", None)
            } else {
                (false, "none", Some("unsupported operating system".into()))
            };
            let (permitted, perms, granted) =
                caller.eval(CallerScope::AppOnly, &[SECRETS_READ, SECRETS_WRITE]);
            capabilities.insert(
                "secrets".into(),
                CapabilityStatus::new(
                    os_supported,
                    adapter_available,
                    permitted,
                    backend,
                    perms,
                    granted,
                    reason,
                ),
            );
        }

        // 5. desktop (system menu shortcuts)
        {
            let os_supported = cfg!(target_os = "linux");
            let (adapter_available, backend, reason) = if !os_supported {
                (false, "none", Some("unsupported operating system".into()))
            } else if self.control.is_none() {
                (
                    false,
                    "none",
                    Some("daemon runtime control is not initialized".into()),
                )
            } else if !env.has_xdg_data_dir() {
                (
                    false,
                    "none",
                    Some("XDG_DATA_HOME or HOME is not set".into()),
                )
            } else {
                (true, "xdg-desktop", None)
            };
            let (permitted, perms, granted) = caller.eval(CallerScope::OperatorOnly, &[]);
            capabilities.insert(
                "desktop".into(),
                CapabilityStatus::new(
                    os_supported,
                    adapter_available,
                    permitted,
                    backend,
                    perms,
                    granted,
                    reason,
                ),
            );
        }

        // 6. dialogs
        {
            let os_supported = cfg!(target_os = "linux");
            let (adapter_available, backend, reason) = if !os_supported {
                (false, "none", Some("unsupported operating system".into()))
            } else if env.no_dialogs {
                (false, "none", Some("disabled by AKBUZAT_NO_DIALOGS".into()))
            } else if !graphical {
                (
                    false,
                    "none",
                    Some("no graphical session (DISPLAY/WAYLAND_DISPLAY not set)".into()),
                )
            } else if dbus.portal {
                (true, "portal", None)
            } else if let Some(binary) = dialog_cli_backend() {
                (true, binary, None)
            } else {
                (
                    false,
                    "none",
                    Some("neither XDG Desktop Portal nor kdialog/zenity/yad is available".into()),
                )
            };
            let (permitted, perms, granted) = caller.eval(CallerScope::AppOnly, &[DIALOGS_OPEN]);
            capabilities.insert(
                "dialogs".into(),
                CapabilityStatus::new(
                    os_supported,
                    adapter_available,
                    permitted,
                    backend,
                    perms,
                    granted,
                    reason,
                ),
            );
        }

        // 7. Shell operations have different session and executable requirements.
        {
            let supported = cfg!(target_os = "linux");
            let enabled = supported && !env.no_shell;
            let open = enabled && graphical && env.find_executable("xdg-open");
            let show = enabled && graphical && dbus.file_manager;
            let gio = enabled && env.find_executable("gio");
            let trash = enabled && (gio || env.has_xdg_data_dir());
            let operations = [
                (SHELL_OPEN_EXTERNAL, open, "xdg-open"),
                (SHELL_OPEN_PATH, open, "xdg-open"),
                (
                    SHELL_SHOW_ITEM_IN_FOLDER,
                    show || open,
                    if show { "FileManager1" } else { "xdg-open" },
                ),
                (
                    SHELL_TRASH_ITEM,
                    trash,
                    if gio { "gio" } else { "xdg-trash" },
                ),
            ];
            let scopes = operations.map(|(name, _, _)| name);
            let (permitted, perms, granted) = caller.eval(CallerScope::AppOnly, &scopes);
            let mut any_adapter = false;
            let mut usable = false;
            let mut reason = None;
            for (name, ready, backend) in operations {
                let (allowed, required, grants) = caller.eval(CallerScope::AppOnly, &[name]);
                let why = if ready {
                    None
                } else if !supported {
                    Some("unsupported operating system")
                } else if env.no_shell {
                    Some("disabled by AKBUZAT_NO_SHELL")
                } else if name == SHELL_TRASH_ITEM {
                    Some("neither gio nor an XDG trash directory is available")
                } else if !graphical {
                    Some("no graphical session (DISPLAY/WAYLAND_DISPLAY not set)")
                } else if name == SHELL_SHOW_ITEM_IN_FOLDER {
                    Some("neither FileManager1 nor xdg-open is available")
                } else {
                    Some("xdg-open not found in PATH")
                };
                any_adapter |= ready;
                usable |= ready && allowed;
                if allowed || !permitted {
                    reason = why.map(str::to_owned);
                }
                capabilities.insert(
                    name.into(),
                    CapabilityStatus::new(
                        supported,
                        ready,
                        allowed,
                        if ready { backend } else { "none" },
                        required,
                        grants,
                        why.map(str::to_owned),
                    ),
                );
            }
            // With grants, report readiness for the operations the app can use.
            let ready = if permitted { usable } else { any_adapter };
            capabilities.insert(
                "shell".into(),
                CapabilityStatus::new(
                    supported,
                    ready,
                    permitted,
                    if ready { "xdg-shell" } else { "none" },
                    perms,
                    granted,
                    if ready { None } else { reason },
                ),
            );
        }

        // 8. storage
        {
            let os_supported = true;
            let adapter_available = env.has_storage_base();
            let backend = if !adapter_available {
                "none"
            } else if cfg!(windows) {
                "windows-dirs"
            } else if cfg!(target_os = "macos") {
                "macos-dirs"
            } else {
                "xdg-dirs"
            };
            let reason = if adapter_available {
                None
            } else {
                Some("user home or XDG base directory is not set".into())
            };
            let (permitted, perms, granted) = caller.eval(
                CallerScope::AppOnly,
                &[STORAGE_APP_FOLDERS, STORAGE_USER_FOLDERS],
            );
            capabilities.insert(
                "storage".into(),
                CapabilityStatus::new(
                    os_supported,
                    adapter_available,
                    permitted,
                    backend,
                    perms,
                    granted,
                    reason,
                ),
            );
        }

        // 9. launch
        {
            let os_supported = true;
            let backend = if cfg!(target_os = "linux") && env.has_xdg_data_and_config_dirs() {
                "xdg-scheme-handler"
            } else {
                "daemon"
            };
            let (permitted, perms, granted) =
                caller.eval(CallerScope::OperatorOrApp, &[LAUNCH_RECEIVE]);
            capabilities.insert(
                "launch".into(),
                CapabilityStatus::new(os_supported, true, permitted, backend, perms, granted, None),
            );
        }

        // 10. windows
        {
            let os_supported = cfg!(any(target_os = "linux", target_os = "macos", windows));
            let chromium =
                super::windows::find_chromium_browser_in_path("auto", env.path.as_ref());
            let system_launcher = if cfg!(target_os = "linux") {
                env.find_executable("xdg-open")
            } else {
                os_supported
            };
            let (adapter_available, backend, reason) = if !os_supported {
                (
                    false,
                    "none".into(),
                    Some("unsupported operating system".into()),
                )
            } else if env.no_windows {
                (
                    false,
                    "none".into(),
                    Some("disabled by AKBUZAT_NO_WINDOWS".into()),
                )
            } else if !graphical {
                (
                    false,
                    "none".into(),
                    Some("no graphical session (DISPLAY/WAYLAND_DISPLAY not set)".into()),
                )
            } else if let Some((name, _)) = chromium {
                (true, name, None)
            } else if system_launcher {
                (true, super::windows::system_browser_name().into(), None)
            } else {
                (
                    false,
                    "none".into(),
                    Some("neither a Chromium browser nor xdg-open was found in PATH".into()),
                )
            };
            let (permitted, perms, granted) =
                caller.eval(CallerScope::OperatorOrApp, &[WINDOWS_OPEN]);
            capabilities.insert(
                "windows".into(),
                CapabilityStatus::new(
                    os_supported,
                    adapter_available,
                    permitted,
                    backend,
                    perms,
                    granted,
                    reason,
                ),
            );
        }

        // 11. power
        {
            let os_supported = cfg!(target_os = "linux");
            let (adapter_available, backend, reason) = if !os_supported {
                (
                    false,
                    "none",
                    Some("unsupported operating system".into()),
                )
            } else {
                let backend = if dbus.power_backend.is_empty() {
                    "none"
                } else {
                    dbus.power_backend
                };
                (dbus.power_available, backend, dbus.power_reason.clone())
            };
            let (permitted, perms, granted) =
                caller.eval(CallerScope::OperatorOrApp, &[POWER_INHIBIT]);
            capabilities.insert(
                "power".into(),
                CapabilityStatus::new(
                    os_supported,
                    adapter_available,
                    permitted,
                    backend,
                    perms,
                    granted,
                    reason,
                ),
            );
        }

        SystemCapabilities {
            graphical_session: graphical,
            capabilities,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::dispatch::tests::test_api;
    use akbuzat_core::{rpc::INVALID_PARAMS, shortcut::ShortcutCapabilities};

    #[test]
    fn locale_resolution_follows_posix_precedence() {
        let env = SystemEnv {
            lc_all: Some("ru_RU.UTF-8".into()),
            language: Some("en_US:de_DE".into()),
            lang: Some("fr_FR.UTF-8".into()),
            ..Default::default()
        };
        assert_eq!(env.locales(), vec!["ru-RU"]);

        let c_override = SystemEnv {
            lc_all: Some("C".into()),
            language: Some("ru_RU".into()),
            lang: Some("en_US.UTF-8".into()),
            ..Default::default()
        };
        assert!(c_override.locales().is_empty());

        let language_list = SystemEnv {
            language: Some("ru_RU:en_US:ru_RU:POSIX".into()),
            lc_messages: Some("de_DE.UTF-8".into()),
            lang: Some("fr_FR.UTF-8".into()),
            ..Default::default()
        };
        assert_eq!(
            language_list.locales(),
            vec!["ru-RU", "en-US", "de-DE", "fr-FR"]
        );
    }

    #[test]
    fn system_info_handles_headless_and_graphical_sessions() {
        let headless = SystemEnv {
            lang: Some("en_US.UTF-8".into()),
            xdg_session_type: Some("tty".into()),
            ..Default::default()
        };
        let info = build_system_info(&headless);
        assert_eq!(info.os, env::consts::OS);
        assert_eq!(info.arch, env::consts::ARCH);
        assert_eq!(info.locale.as_deref(), Some("en-US"));
        assert_eq!(info.locales, vec!["en-US"]);
        #[cfg(target_os = "linux")]
        {
            assert!(!info.graphical_session);
            assert_eq!(info.session_type.as_deref(), Some("tty"));
            assert_eq!(info.desktop, None);
        }

        let wayland = SystemEnv {
            lang: Some("ru_RU.UTF-8".into()),
            wayland_display: Some("wayland-0".into()),
            xdg_current_desktop: Some("KDE".into()),
            ..Default::default()
        };
        let info = build_system_info(&wayland);
        assert!(info.graphical_session);
        #[cfg(target_os = "linux")]
        {
            assert_eq!(info.session_type.as_deref(), Some("wayland"));
            assert_eq!(info.desktop.as_deref(), Some("KDE"));
        }
    }

    #[test]
    fn capabilities_separate_os_adapter_and_permission_axes() {
        let (api, _) = test_api(&[STORAGE_APP_FOLDERS, SHELL_OPEN_EXTERNAL]);
        api.set_shortcut_capabilities(ShortcutCapabilities::kglobalaccel());

        let headless_env = SystemEnv {
            home: Some(PathBuf::from("/tmp/akbuzat-home")),
            no_notifications: true,
            ..Default::default()
        };
        let dbus = LinuxDbusProbe {
            notifications: true,
            secrets: false,
            portal: true,
            file_manager: false,
            power_available: true,
            power_backend: "systemd-logind",
            power_reason: None,
        };

        let app_caller = ResolvedCaller::App {
            has_secret_scope: true,
            permissions: vec![STORAGE_APP_FOLDERS.into(), SHELL_OPEN_EXTERNAL.into()],
        };
        let caps = api.build_system_capabilities(&app_caller, &headless_env, &dbus);

        // Storage: OS supported, adapter available, permitted -> available = true
        let storage = &caps.capabilities["storage"];
        assert!(storage.os_supported);
        assert!(storage.adapter_available);
        assert!(storage.permitted);
        assert!(storage.available);
        assert_eq!(storage.granted_permissions, vec![STORAGE_APP_FOLDERS]);

        // Shortcuts: OS supported (Linux), adapter available (kglobalaccel), NOT permitted -> available = false
        let shortcuts = &caps.capabilities["shortcuts"];
        assert!(!shortcuts.permitted);
        assert!(!shortcuts.available);
        #[cfg(target_os = "linux")]
        {
            assert!(shortcuts.os_supported);
            assert!(shortcuts.adapter_available);
            assert_eq!(shortcuts.backend, "kglobalaccel");
        }

        // Shell: permitted (shell.openExternal), but headless on Linux -> adapter_available = false
        let shell = &caps.capabilities["shell"];
        assert!(shell.permitted);
        assert_eq!(shell.granted_permissions, vec![SHELL_OPEN_EXTERNAL]);
        #[cfg(target_os = "linux")]
        {
            assert!(shell.os_supported);
            assert!(!shell.adapter_available);
            assert!(!shell.available);
            assert!(shell.reason.as_deref().unwrap().contains("graphical"));
        }

        // Notifications: disabled by AKBUZAT_NO_NOTIFICATIONS
        let notifications = &caps.capabilities["notifications"];
        #[cfg(target_os = "linux")]
        {
            assert!(!notifications.adapter_available);
            assert!(notifications
                .reason
                .as_deref()
                .unwrap()
                .contains("AKBUZAT_NO_NOTIFICATIONS"));
        }

        // Desktop: operator-only -> app is not permitted
        let desktop = &caps.capabilities["desktop"];
        assert!(!desktop.permitted);
        assert!(!desktop.available);

        // Operator caller sees desktop permitted and app-only capabilities not permitted
        let op_caps =
            api.build_system_capabilities(&ResolvedCaller::Operator, &headless_env, &dbus);
        assert!(op_caps.capabilities["desktop"].permitted);
        assert!(op_caps.capabilities["shortcuts"].permitted);
        assert!(op_caps.capabilities["tray"].permitted);
        assert!(op_caps.capabilities["launch"].permitted);
        assert!(!op_caps.capabilities["storage"].permitted);
        assert!(!op_caps.capabilities["dialogs"].permitted);
        assert!(!op_caps.capabilities["shell"].permitted);
        assert!(!op_caps.capabilities["notifications"].permitted);
        assert!(!op_caps.capabilities["secrets"].permitted);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn file_manager_without_xdg_open_and_missing_secret_scope() {
        let (api, session) = test_api(&[SHELL_SHOW_ITEM_IN_FOLDER, SECRETS_READ]);
        let app = api.identify("app-secret").unwrap();
        let env = SystemEnv {
            display: Some(":1".into()),
            ..Default::default()
        };
        let dbus = LinuxDbusProbe {
            file_manager: true,
            secrets: true,
            ..Default::default()
        };
        let report = || {
            api.build_system_capabilities(&api.verify_local_caller(&app).unwrap(), &env, &dbus)
                .capabilities
        };
        let caps = report();
        assert!(caps["shell"].available);
        assert!(caps[SHELL_SHOW_ITEM_IN_FOLDER].available);
        assert!(!caps[SHELL_OPEN_PATH].adapter_available);
        assert!(caps["secrets"].permitted);
        assert!(!caps["secrets"].available);
        session.lock().unwrap().secret_scope = Some("demo".into());
        assert!(report()["secrets"].available);
    }

    #[tokio::test]
    async fn rpc_allows_local_app_and_operator_and_rejects_remote_and_expired_sessions() {
        let (api, session) = test_api(&[]);
        let app = api.identify("app-secret").unwrap();
        let operator = api.identify("operator").unwrap();
        let remote = Caller {
            principal: Principal::Remote,
            token: "remote",
            permissions: vec!["admin".into()],
        };

        for method in ["system.info", "system.capabilities"] {
            assert!(api.dispatch(&app, method, &json!({})).await.is_ok());
            assert!(api.dispatch(&operator, method, &json!({})).await.is_ok());
            assert_eq!(
                api.dispatch(&remote, method, &json!({})).await,
                Err(PERMISSION_DENIED)
            );
            assert_eq!(
                api.dispatch(&app, method, &json!({"unexpected": true}))
                    .await,
                Err(INVALID_PARAMS)
            );
        }

        // Live permission update is immediately reflected in system.capabilities
        let before: SystemCapabilities = serde_json::from_value(
            api.dispatch(&app, "system.capabilities", &json!({}))
                .await
                .unwrap(),
        )
        .unwrap();
        assert!(!before.capabilities["storage"].permitted);

        session
            .lock()
            .unwrap()
            .permissions
            .push(STORAGE_APP_FOLDERS.into());

        let after: SystemCapabilities = serde_json::from_value(
            api.dispatch(&app, "system.capabilities", &json!({}))
                .await
                .unwrap(),
        )
        .unwrap();
        assert!(after.capabilities["storage"].permitted);
        assert_eq!(
            after.capabilities["storage"].granted_permissions,
            vec![STORAGE_APP_FOLDERS]
        );

        // Session reset invalidates the caller
        session.lock().unwrap().reset();
        for method in ["system.info", "system.capabilities"] {
            assert_eq!(
                api.dispatch(&app, method, &json!({})).await,
                Err(PERMISSION_DENIED)
            );
        }
    }

    #[tokio::test]
    #[ignore = "run via tests/api/system"]
    async fn system_http_cli() {
        use akbuzat_sdk::AkbuzatClient;
        use tokio::process::Command;

        let (api, session) = test_api(&[STORAGE_APP_FOLDERS, LAUNCH_RECEIVE]);
        api.set_shortcut_capabilities(ShortcutCapabilities::kglobalaccel());
        let api = std::sync::Arc::new(api);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = crate::api::transport::router(api);
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let url = format!("http://{addr}/api/v1/rpc");

        let app_client = AkbuzatClient::connect(&url, "app-secret").unwrap();
        let info = app_client.system_info().await.unwrap();
        assert_eq!(info.os, env::consts::OS);
        assert_eq!(info.arch, env::consts::ARCH);
        assert_eq!(info.locale.as_deref(), Some("ru-RU"));
        assert_eq!(info.locales, vec!["ru-RU", "en-US"]);
        assert!(!info.graphical_session);
        assert_eq!(info.session_type.as_deref(), Some("tty"));
        assert_eq!(info.desktop, None);

        let caps = app_client.system_capabilities().await.unwrap();
        assert!(!caps.graphical_session);
        assert!(caps.capabilities["storage"].available);
        assert!(caps.capabilities["launch"].available);
        assert!(!caps.capabilities["shortcuts"].permitted);
        assert!(caps.capabilities["shortcuts"].adapter_available);
        assert!(!caps.capabilities["dialogs"].adapter_available);
        assert!(!caps.capabilities[SHELL_OPEN_EXTERNAL].adapter_available);
        assert!(!caps.capabilities["shell"].available);

        // Live permission grant reflected via CLI
        session
            .lock()
            .unwrap()
            .permissions
            .push(SHORTCUTS_MANAGE.into());

        let cli_info = Command::new("akbuzat")
            .args([
                "--api",
                &url,
                "--token",
                "app-secret",
                "--json",
                "system",
                "info",
            ])
            .output()
            .await
            .unwrap();
        assert!(
            cli_info.status.success(),
            "cli system info failed: {}",
            String::from_utf8_lossy(&cli_info.stderr)
        );
        let cli_info_json: serde_json::Value = serde_json::from_slice(&cli_info.stdout).unwrap();
        assert_eq!(cli_info_json["locale"], "ru-RU");
        assert_eq!(cli_info_json["graphicalSession"], false);

        let cli_caps = Command::new("akbuzat")
            .args([
                "--api",
                &url,
                "--token",
                "app-secret",
                "--json",
                "system",
                "capabilities",
            ])
            .output()
            .await
            .unwrap();
        assert!(
            cli_caps.status.success(),
            "cli system capabilities failed: {}",
            String::from_utf8_lossy(&cli_caps.stderr)
        );
        let cli_caps_json: serde_json::Value = serde_json::from_slice(&cli_caps.stdout).unwrap();
        assert_eq!(
            cli_caps_json["capabilities"]["shortcuts"]["permitted"],
            true
        );
        assert_eq!(
            cli_caps_json["capabilities"]["shortcuts"]["available"],
            true
        );
        assert_eq!(cli_caps_json["capabilities"]["desktop"]["permitted"], false);

        // Operator CLI also succeeds
        let op_caps = Command::new("akbuzat")
            .args([
                "--api",
                &url,
                "--token",
                "operator",
                "--json",
                "system",
                "capabilities",
            ])
            .output()
            .await
            .unwrap();
        assert!(
            op_caps.status.success(),
            "operator cli system capabilities failed: {}",
            String::from_utf8_lossy(&op_caps.stderr)
        );
        let op_caps_json: serde_json::Value = serde_json::from_slice(&op_caps.stdout).unwrap();
        assert_eq!(op_caps_json["capabilities"]["desktop"]["permitted"], true);

        server.abort();
    }
}
