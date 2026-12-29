//! Linux native file dialog backends: XDG Desktop Portal (`zbus`) with `kdialog`/`zenity`/`yad` fallback.

use super::DialogRequest;
use akbuzat_core::{
    crypto::token,
    dialog::{FileFilter, OpenFilesResult, PickDirectoryResult, SaveFileResult},
    rpc::{Reply, DIALOGS_UNAVAILABLE, OPERATION_CANCELLED},
};
use futures_util::StreamExt;
use serde_json::json;
use std::{
    collections::HashMap,
    ffi::OsStr,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{process::Command, sync::oneshot, time::timeout};
use zbus::{
    zvariant::{OwnedObjectPath, OwnedValue, Value},
    Connection, Proxy,
};

const PORTAL_SERVICE: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const FILE_CHOOSER_IFACE: &str = "org.freedesktop.portal.FileChooser";
const REQUEST_IFACE: &str = "org.freedesktop.portal.Request";
const CONNECT_WAIT: Duration = Duration::from_secs(5);
const DIALOG_TIMEOUT: Duration = Duration::from_secs(300);

fn has_graphical_session() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
        || std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty())
}

pub(super) async fn run(request: DialogRequest, mut cancel_rx: oneshot::Receiver<()>) -> Reply {
    if !has_graphical_session() {
        return Err(DIALOGS_UNAVAILABLE);
    }
    let mut pending = None;
    let result = tokio::select! {
        biased;
        _ = &mut cancel_rx => Err(OPERATION_CANCELLED),
        _ = tokio::time::sleep(DIALOG_TIMEOUT) => Err(OPERATION_CANCELLED),
        reply = async {
            match run_portal(&request, &mut pending).await {
                PortalAttempt::Done(reply) => reply,
                PortalAttempt::Unavailable => run_cli_fallback(&request).await,
            }
        } => reply,
    };
    if let Some(mut guard) = pending {
        close_portal_request(&guard.bus, &guard.path).await;
        guard.disarm();
    }
    result
}

enum PortalAttempt {
    Done(Reply),
    Unavailable,
}

struct PortalCloseGuard {
    bus: Connection,
    path: String,
    armed: bool,
}

impl PortalCloseGuard {
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for PortalCloseGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let bus = self.bus.clone();
        let path = self.path.clone();
        tokio::spawn(async move {
            let _ = close_portal_request(&bus, &path).await;
        });
    }
}

async fn close_portal_request(bus: &Connection, path: &str) {
    let Ok(proxy) = Proxy::new(bus, PORTAL_SERVICE, path, REQUEST_IFACE).await else {
        return;
    };
    let _ = timeout(Duration::from_secs(2), proxy.call::<_, _, ()>("Close", &())).await;
}

fn portal_folder_bytes(path: &str) -> Vec<u8> {
    let mut bytes = path.as_bytes().to_vec();
    bytes.push(0);
    bytes
}

fn build_portal_filters(filters: &[FileFilter]) -> Option<Value<'static>> {
    if filters.is_empty() {
        return None;
    }
    // FileChooser filters have the D-Bus signature a(sa(us)). Type 0 means glob.
    let entries = filters
        .iter()
        .map(|filter| {
            let patterns = filter
                .extensions
                .iter()
                .map(|ext| (0u32, format!("*.{ext}")))
                .collect::<Vec<_>>();
            (filter.name.clone(), patterns)
        })
        .collect::<Vec<_>>();
    Some(Value::from(entries))
}

pub(crate) fn decode_file_uri(uri: &str) -> Option<String> {
    let parsed = url::Url::parse(uri).ok()?;
    if parsed.scheme() != "file" {
        return None;
    }
    let path = parsed.to_file_path().ok()?;
    path.into_os_string().into_string().ok()
}

fn build_reply_from_paths(request: &DialogRequest, paths: Vec<String>) -> Reply {
    if paths.is_empty() {
        return Ok(canceled_reply(request));
    }
    match request {
        DialogRequest::PickDirectory(_) => Ok(json!(PickDirectoryResult::selected(
            paths.into_iter().next().unwrap()
        ))),
        DialogRequest::OpenFiles(req) => {
            let out = if req.multiple {
                paths
            } else {
                paths.into_iter().take(1).collect()
            };
            Ok(json!(OpenFilesResult::selected(out)))
        }
        DialogRequest::SaveFile(_) => Ok(json!(SaveFileResult::selected(
            paths.into_iter().next().unwrap()
        ))),
    }
}

fn canceled_reply(request: &DialogRequest) -> serde_json::Value {
    match request {
        DialogRequest::PickDirectory(_) => json!(PickDirectoryResult::canceled()),
        DialogRequest::OpenFiles(_) => json!(OpenFilesResult::canceled()),
        DialogRequest::SaveFile(_) => json!(SaveFileResult::canceled()),
    }
}

pub(in crate::api) async fn portal_available(bus: &Connection) -> bool {
    timeout(Duration::from_secs(1), probe_file_chooser(bus))
        .await
        .unwrap_or(false)
}

async fn probe_file_chooser(bus: &Connection) -> bool {
    let Ok(dbus) = zbus::fdo::DBusProxy::new(bus).await else {
        return false;
    };
    let Ok(name) = PORTAL_SERVICE.try_into() else {
        return false;
    };
    if !dbus.name_has_owner(name).await.unwrap_or(false) {
        return false;
    }
    // A running desktop portal may have no FileChooser implementation.
    let Ok(proxy) = Proxy::new(bus, PORTAL_SERVICE, PORTAL_PATH, FILE_CHOOSER_IFACE).await else {
        return false;
    };
    proxy.get_property::<u32>("version").await.is_ok()
}

async fn run_portal(
    request: &DialogRequest,
    pending: &mut Option<PortalCloseGuard>,
) -> PortalAttempt {
    let Ok(Ok(bus)) = timeout(CONNECT_WAIT, Connection::session()).await else {
        return PortalAttempt::Unavailable;
    };
    if !portal_available(&bus).await {
        return PortalAttempt::Unavailable;
    }

    let Some(unique) = bus.unique_name() else {
        return PortalAttempt::Unavailable;
    };
    let sender = unique.as_str().trim_start_matches(':').replace('.', "_");
    let raw_token = token().unwrap_or_else(|_| "akbuzat".into());
    let handle_token: String = format!(
        "akbuzat_{}",
        raw_token
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(24)
            .collect::<String>()
    );
    let expected_path = format!("/org/freedesktop/portal/desktop/request/{sender}/{handle_token}");

    let Ok(request_proxy) =
        Proxy::new(&bus, PORTAL_SERVICE, expected_path.as_str(), REQUEST_IFACE).await
    else {
        return PortalAttempt::Unavailable;
    };
    let Ok(mut responses) = request_proxy.receive_signal("Response").await else {
        return PortalAttempt::Unavailable;
    };

    let Ok(chooser) = Proxy::new(&bus, PORTAL_SERVICE, PORTAL_PATH, FILE_CHOOSER_IFACE).await
    else {
        return PortalAttempt::Unavailable;
    };

    let mut options: HashMap<&str, Value<'static>> = HashMap::new();
    options.insert("handle_token", Value::from(handle_token));
    options.insert("modal", Value::from(true));

    let (method, title) = match request {
        DialogRequest::PickDirectory(req) => {
            options.insert("directory", Value::from(true));
            if let Some(dir) = &req.default_path {
                options.insert("current_folder", Value::from(portal_folder_bytes(dir)));
            }
            (
                "OpenFile",
                req.title.as_deref().unwrap_or("Select Folder").to_owned(),
            )
        }
        DialogRequest::OpenFiles(req) => {
            options.insert("multiple", Value::from(req.multiple));
            if let Some(dir) = &req.default_path {
                options.insert("current_folder", Value::from(portal_folder_bytes(dir)));
            }
            if let Some(filters) = build_portal_filters(&req.filters) {
                options.insert("filters", filters);
            }
            (
                "OpenFile",
                req.title.as_deref().unwrap_or("Open File").to_owned(),
            )
        }
        DialogRequest::SaveFile(req) => {
            if let Some(dir) = &req.default_path {
                options.insert("current_folder", Value::from(portal_folder_bytes(dir)));
            }
            if let Some(name) = &req.default_name {
                options.insert("current_name", Value::from(name.clone()));
            }
            if let Some(filters) = build_portal_filters(&req.filters) {
                options.insert("filters", filters);
            }
            (
                "SaveFile",
                req.title.as_deref().unwrap_or("Save File").to_owned(),
            )
        }
    };

    // The request may already exist before FileChooser returns its handle.
    *pending = Some(PortalCloseGuard {
        bus: bus.clone(),
        path: expected_path.clone(),
        armed: true,
    });
    let call_res = timeout(
        CONNECT_WAIT,
        chooser.call::<_, _, OwnedObjectPath>(method, &("", title.as_str(), options)),
    )
    .await;
    let returned_path = match call_res {
        Ok(Ok(path)) => path,
        Ok(Err(_)) => {
            pending.take().unwrap().disarm();
            return PortalAttempt::Unavailable;
        }
        Err(_) => return PortalAttempt::Done(Err(DIALOGS_UNAVAILABLE)),
    };

    let active_path = returned_path.as_str().to_owned();
    if active_path != expected_path {
        pending.as_mut().unwrap().path = active_path.clone();
        let Ok(proxy) = Proxy::new(&bus, PORTAL_SERVICE, active_path.as_str(), REQUEST_IFACE).await
        else {
            return PortalAttempt::Done(Err(DIALOGS_UNAVAILABLE));
        };
        let Ok(stream) = proxy.receive_signal("Response").await else {
            return PortalAttempt::Done(Err(DIALOGS_UNAVAILABLE));
        };
        responses = stream;
    }

    let Some(msg) = responses.next().await else {
        return PortalAttempt::Done(Err(DIALOGS_UNAVAILABLE));
    };
    pending.take().unwrap().disarm();
    let Ok((code, mut results)) = msg.body::<(u32, HashMap<String, OwnedValue>)>() else {
        return PortalAttempt::Done(Err(DIALOGS_UNAVAILABLE));
    };
    let reply = match code {
        0 => results
            .remove("uris")
            .and_then(|v| Vec::<String>::try_from(v).ok())
            .filter(|uris| !uris.is_empty())
            .and_then(|uris| {
                uris.iter()
                    .map(|uri| decode_file_uri(uri))
                    .collect::<Option<Vec<_>>>()
            })
            .ok_or(DIALOGS_UNAVAILABLE)
            .and_then(|paths| build_reply_from_paths(request, paths)),
        1 => Ok(canceled_reply(request)),
        _ => Err(DIALOGS_UNAVAILABLE),
    };
    PortalAttempt::Done(reply)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CliTool {
    Kdialog,
    Zenity,
    Yad,
}

impl CliTool {
    pub(in crate::api) fn binary(self) -> &'static str {
        match self {
            Self::Kdialog => "kdialog",
            Self::Zenity => "zenity",
            Self::Yad => "yad",
        }
    }
}

fn find_in_path(binary: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(binary);
        if candidate.is_file() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if candidate
                    .metadata()
                    .map(|m| m.permissions().mode() & 0o111 != 0)
                    .unwrap_or(false)
                {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

pub(in crate::api) fn pick_cli_tool() -> Option<(CliTool, PathBuf)> {
    let prefer_kde = std::env::var("XDG_CURRENT_DESKTOP")
        .ok()
        .is_some_and(|v| v.to_ascii_lowercase().contains("kde"));
    let order = if prefer_kde {
        [CliTool::Kdialog, CliTool::Zenity, CliTool::Yad]
    } else {
        [CliTool::Zenity, CliTool::Kdialog, CliTool::Yad]
    };
    order
        .into_iter()
        .find_map(|tool| find_in_path(tool.binary()).map(|path| (tool, path)))
}

fn join_save_target(default_path: Option<&str>, default_name: Option<&str>) -> Option<String> {
    match (default_path, default_name) {
        (Some(dir), Some(name)) => Some(Path::new(dir).join(name).to_string_lossy().into_owned()),
        (Some(dir), None) => Some(dir.to_owned()),
        (None, Some(name)) => std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join(name).to_string_lossy().into_owned())
            .or_else(|| Some(name.to_owned())),
        (None, None) => None,
    }
}

fn kdialog_filters(filters: &[FileFilter]) -> Option<String> {
    if filters.is_empty() {
        return None;
    }
    let parts: Vec<String> = filters
        .iter()
        .map(|f| {
            let exts = f
                .extensions
                .iter()
                .map(|e| format!("*.{e}"))
                .collect::<Vec<_>>()
                .join(" ");
            format!("{} ({exts})", f.name)
        })
        .collect();
    Some(parts.join("\n"))
}

pub(crate) fn build_cli_args(tool: CliTool, request: &DialogRequest) -> Vec<String> {
    let mut args = Vec::new();
    match tool {
        CliTool::Kdialog => match request {
            DialogRequest::PickDirectory(req) => {
                args.push("--getexistingdirectory".into());
                args.push(req.default_path.clone().unwrap_or_else(|| ".".into()));
                if let Some(title) = &req.title {
                    args.push("--title".into());
                    args.push(title.clone());
                }
            }
            DialogRequest::OpenFiles(req) => {
                args.push("--getopenfilename".into());
                args.push(req.default_path.clone().unwrap_or_else(|| ".".into()));
                if let Some(filter) = kdialog_filters(&req.filters) {
                    args.push(filter);
                }
                if req.multiple {
                    args.push("--multiple".into());
                    args.push("--separate-output".into());
                }
                if let Some(title) = &req.title {
                    args.push("--title".into());
                    args.push(title.clone());
                }
            }
            DialogRequest::SaveFile(req) => {
                args.push("--getsavefilename".into());
                args.push(
                    join_save_target(req.default_path.as_deref(), req.default_name.as_deref())
                        .unwrap_or_else(|| ".".into()),
                );
                if let Some(filter) = kdialog_filters(&req.filters) {
                    args.push(filter);
                }
                if let Some(title) = &req.title {
                    args.push("--title".into());
                    args.push(title.clone());
                }
            }
        },
        CliTool::Zenity | CliTool::Yad => {
            args.push(if tool == CliTool::Zenity {
                "--file-selection".into()
            } else {
                "--file".into()
            });
            match request {
                DialogRequest::PickDirectory(req) => {
                    args.push("--directory".into());
                    if let Some(title) = &req.title {
                        args.push("--title".into());
                        args.push(title.clone());
                    }
                    if let Some(dir) = &req.default_path {
                        let with_slash = if dir.ends_with('/') {
                            dir.clone()
                        } else {
                            format!("{dir}/")
                        };
                        args.push("--filename".into());
                        args.push(with_slash);
                    }
                }
                DialogRequest::OpenFiles(req) => {
                    if req.multiple {
                        args.push("--multiple".into());
                        args.push("--separator=\n".into());
                    }
                    if let Some(title) = &req.title {
                        args.push("--title".into());
                        args.push(title.clone());
                    }
                    if let Some(dir) = &req.default_path {
                        let with_slash = if dir.ends_with('/') {
                            dir.clone()
                        } else {
                            format!("{dir}/")
                        };
                        args.push("--filename".into());
                        args.push(with_slash);
                    }
                    for f in &req.filters {
                        let pats = f
                            .extensions
                            .iter()
                            .map(|e| format!("*.{e}"))
                            .collect::<Vec<_>>()
                            .join(" ");
                        args.push("--file-filter".into());
                        args.push(format!("{} | {pats}", f.name));
                    }
                }
                DialogRequest::SaveFile(req) => {
                    args.push("--save".into());
                    args.push("--confirm-overwrite".into());
                    if let Some(title) = &req.title {
                        args.push("--title".into());
                        args.push(title.clone());
                    }
                    if let Some(target) =
                        join_save_target(req.default_path.as_deref(), req.default_name.as_deref())
                    {
                        args.push("--filename".into());
                        args.push(target);
                    }
                    for f in &req.filters {
                        let pats = f
                            .extensions
                            .iter()
                            .map(|e| format!("*.{e}"))
                            .collect::<Vec<_>>()
                            .join(" ");
                        args.push("--file-filter".into());
                        args.push(format!("{} | {pats}", f.name));
                    }
                }
            }
        }
    }
    args
}

pub(crate) fn parse_cli_output(request: &DialogRequest, stdout: &[u8]) -> Reply {
    let text = String::from_utf8_lossy(stdout);
    let trimmed = text.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() {
        return Ok(canceled_reply(request));
    }
    let paths = match request {
        DialogRequest::OpenFiles(req) if req.multiple => trimmed
            .split('\n')
            .map(|line| line.trim_end_matches('\r'))
            .filter(|line| !line.is_empty())
            .map(ToOwned::to_owned)
            .collect(),
        _ => vec![trimmed.to_owned()],
    };
    build_reply_from_paths(request, paths)
}

async fn run_cli_fallback(request: &DialogRequest) -> Reply {
    let Some((tool, binary)) = pick_cli_tool() else {
        return Err(DIALOGS_UNAVAILABLE);
    };
    let args = build_cli_args(tool, request);
    let output = Command::new(OsStr::new(&binary))
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|_| DIALOGS_UNAVAILABLE)?;
    match output.status.code() {
        Some(0) => parse_cli_output(request, &output.stdout),
        Some(1) | Some(252) => Ok(canceled_reply(request)),
        _ => Err(DIALOGS_UNAVAILABLE),
    }
}
