//! Linux XDG URL scheme handler registration (`x-scheme-handler/<scheme>`).
//!
//! Writes a dedicated hidden `.desktop` handler under `$XDG_DATA_HOME/applications/`
//! with an integrity/ownership marker (`X-Akbuzat-Owner=...`) and registers it in
//! `$XDG_CONFIG_HOME/mimeapps.list` under `[Default Applications]`.
//! Existing third-party handlers are never overwritten or removed.

use akbuzat_core::{
    launch::{ProtocolRegistration, ProtocolStatus},
    rpc::{RpcError, CONFIG_INVALID, LAUNCH_UNAVAILABLE, PROTOCOL_CONFLICT},
};
use akbuzat_credentials::fingerprint;
use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::Command,
    sync::Mutex,
};

static LOCK: Mutex<()> = Mutex::new(());
const LIMIT: u64 = 1024 * 1024;
type Result<T> = std::result::Result<T, RpcError>;

fn xdg_dirs() -> Result<(PathBuf, PathBuf)> {
    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute());
    let data = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| home.as_ref().map(|h| h.join(".local/share")))
        .ok_or(LAUNCH_UNAVAILABLE)?;
    let config = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| home.as_ref().map(|h| h.join(".config")))
        .ok_or(LAUNCH_UNAVAILABLE)?;
    Ok((data, config))
}

fn desktop_filename(scheme: &str) -> String {
    format!("akbuzat-scheme-{scheme}.desktop")
}

fn mime_key(scheme: &str) -> String {
    format!("x-scheme-handler/{scheme}")
}

// Exec quoting is parsed after desktop string escapes. Never invoke a shell.
fn quote(path: &Path) -> Result<String> {
    let s = path.to_str().ok_or(CONFIG_INVALID)?;
    if s.chars().any(char::is_control) {
        return Err(CONFIG_INVALID);
    }
    let mut arg = String::from("\"");
    for c in s.chars() {
        if matches!(c, '"' | '\\' | '$' | '`') {
            arg.push('\\');
        }
        if c == '%' {
            arg.push('%');
        }
        arg.push(c);
    }
    arg.push('"');
    Ok(arg.replace('\\', "\\\\"))
}

fn render_desktop(id: &str, scheme: &str, exe: &Path, runtime: &Path) -> Result<String> {
    let exe = quote(exe)?;
    let runtime = quote(runtime)?;
    let mime = mime_key(scheme);
    Ok(format!(
        "[Desktop Entry]\nType=Application\nName=Akbuzat URL Handler ({id}: {scheme})\nExec={exe} --runtime {runtime} launch dispatch {id} --url %u\nTerminal=false\nNoDisplay=true\nMimeType={mime};\n"
    ))
}

fn marker(runtime: &Path, id: &str, scheme: &str, body: &str) -> String {
    let owner = fingerprint(runtime.as_os_str().as_encoded_bytes());
    let entry = fingerprint(body.as_bytes());
    format!("X-Akbuzat-Owner={owner}-{id}-{scheme}-{entry}\n")
}

fn existing_regular(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() && m.len() <= LIMIT => {
            fs::read(path).map(Some).map_err(|_| LAUNCH_UNAVAILABLE)
        }
        Ok(_) => Err(PROTOCOL_CONFLICT),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(LAUNCH_UNAVAILABLE),
    }
}

// Publish complete files without following destination symlinks.
fn publish(path: &Path, bytes: Option<&[u8]>, replace: bool) -> io::Result<()> {
    let Some(bytes) = bytes else {
        return if replace {
            fs::remove_file(path)
        } else {
            Ok(())
        };
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension(format!(
        "tmp-{}",
        akbuzat_core::crypto::token().map_err(|_| io::ErrorKind::Other)?
    ));
    let mut file = fs::File::create_new(&temp)?;
    let result = file.write_all(bytes).and_then(|_| {
        if replace {
            fs::rename(&temp, path)
        } else {
            fs::hard_link(&temp, path)
        }
    });
    if !replace || result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

fn verify_owned_desktop(bytes: &[u8], runtime: &Path, id: &str, scheme: &str) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let Some((body, _)) = text.rsplit_once("X-Akbuzat-Owner=") else {
        return false;
    };
    text.ends_with(&marker(runtime, id, scheme, body))
}

/// Returns the first non-empty handler assigned to `key` under `[Default Applications]`.
fn mimeapps_default(text: &str, key: &str) -> Option<String> {
    let mut in_default = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('[') && line.ends_with(']') {
            in_default = line == "[Default Applications]";
            continue;
        }
        if !in_default || line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            if k.trim() == key {
                let first = v
                    .split(';')
                    .map(str::trim)
                    .find(|item| !item.is_empty())
                    .map(str::to_owned);
                return first;
            }
        }
    }
    None
}

/// Updates `[Default Applications]` in `mimeapps.list` while preserving all other sections and keys.
fn update_mimeapps_text(text: &str, key: &str, handler: &str, register: bool) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let mut section_start: Option<usize> = None;
    let mut section_end: usize = lines.len();
    let mut key_index: Option<usize> = None;

    for (idx, raw) in lines.iter().enumerate() {
        let line = raw.trim();
        if line.starts_with('[') && line.ends_with(']') {
            if section_start.is_some() {
                section_end = idx;
                break;
            }
            if line == "[Default Applications]" {
                section_start = Some(idx);
            }
            continue;
        }
        if section_start.is_some() && !line.is_empty() && !line.starts_with('#') {
            if let Some((k, _)) = line.split_once('=') {
                if k.trim() == key {
                    key_index = Some(idx);
                }
            }
        }
    }

    if register {
        // Conflict checks already established that any existing default is ours.
        if mimeapps_default(text, key).is_some() {
            return text.to_owned();
        }
        let entry = format!("{key}={handler};");
        if let Some(idx) = key_index {
            lines[idx] = entry;
        } else if section_start.is_some() {
            lines.insert(section_end, entry);
        } else {
            if !lines.is_empty() && !lines.last().unwrap().is_empty() {
                lines.push(String::new());
            }
            lines.push("[Default Applications]".to_owned());
            lines.push(entry);
        }
    } else {
        let Some(idx) = key_index else {
            return text.to_owned();
        };
        let (_, value) = lines[idx].split_once('=').unwrap();
        let mut handlers: Vec<_> = value
            .split(';')
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .collect();
        if !handlers.contains(&handler) {
            return text.to_owned();
        }
        handlers.retain(|v| *v != handler);
        if handlers.is_empty() {
            lines.remove(idx);
        } else {
            lines[idx] = format!("{key}={};", handlers.join(";"));
        }
    }

    if lines.is_empty() {
        String::new()
    } else {
        let mut out = lines.join("\n");
        out.push('\n');
        out
    }
}

fn refresh_desktop_db(applications_dir: &Path) {
    let _ = Command::new("update-desktop-database")
        .arg(applications_dir)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

// Ask the desktop resolver about higher-priority overrides and system defaults.
fn effective_handler(scheme: &str) -> Result<Option<String>> {
    let key = mime_key(scheme);
    let output = Command::new("gio")
        .args(["mime", &key])
        .env("LC_ALL", "C")
        .output();
    if let Ok(out) = output {
        let text = String::from_utf8_lossy(&out.stdout);
        if out.status.success() {
            let first = text.lines().next().unwrap_or_default();
            if first.starts_with("No default applications for ") {
                return Ok(None);
            }
            if let Some((_, id)) = first.split_once(": ") {
                return Ok(Some(id.trim().to_owned()));
            }
        }
    }
    let out = Command::new("xdg-mime")
        .args(["query", "default", &key])
        .output()
        .map_err(|_| LAUNCH_UNAVAILABLE)?;
    if !out.status.success() {
        return Err(LAUNCH_UNAVAILABLE);
    }
    let id = String::from_utf8(out.stdout).map_err(|_| LAUNCH_UNAVAILABLE)?;
    Ok((!id.trim().is_empty()).then(|| id.trim().to_owned()))
}

pub(super) fn register_protocol(
    id: &str,
    scheme: &str,
    runtime: &Path,
) -> Result<ProtocolRegistration> {
    let (data, config) = xdg_dirs()?;
    let runtime = runtime.canonicalize().map_err(|_| LAUNCH_UNAVAILABLE)?;
    let exe = {
        let sibling = env::current_exe()
            .map_err(|_| LAUNCH_UNAVAILABLE)?
            .with_file_name("akbuzat");
        #[cfg(test)]
        let resolved = if sibling.is_file() {
            sibling
        } else {
            env::var_os("AKBUZAT_LAUNCH_TEST_BIN")
                .map(PathBuf::from)
                .filter(|p| p.is_file())
                .ok_or(LAUNCH_UNAVAILABLE)?
        };
        #[cfg(not(test))]
        let resolved = sibling;
        resolved
    };
    if !exe.is_file() {
        return Err(LAUNCH_UNAVAILABLE);
    }
    if effective_handler(scheme)?.is_some_and(|id| id != desktop_filename(scheme)) {
        return Err(PROTOCOL_CONFLICT);
    }
    register_in(id, scheme, &data, &config, &runtime, &exe)
}

pub(super) fn unregister_protocol(
    id: &str,
    scheme: &str,
    runtime: &Path,
) -> Result<ProtocolRegistration> {
    let (data, config) = xdg_dirs()?;
    let runtime = runtime.canonicalize().map_err(|_| LAUNCH_UNAVAILABLE)?;
    unregister_in(id, scheme, &data, &config, &runtime)
}

pub(super) fn is_protocol_registered(
    id: &str,
    scheme: &str,
    runtime: &Path,
) -> Result<ProtocolStatus> {
    let (data, _) = xdg_dirs()?;
    let runtime = runtime.canonicalize().map_err(|_| LAUNCH_UNAVAILABLE)?;
    let _guard = LOCK.lock().map_err(|_| LAUNCH_UNAVAILABLE)?;
    let registered = owns_handler(id, scheme, &data, &runtime)?
        && effective_handler(scheme)? == Some(desktop_filename(scheme));
    Ok(ProtocolStatus {
        app: id.to_owned(),
        scheme: scheme.to_owned(),
        registered,
    })
}

pub(crate) fn register_in(
    id: &str,
    scheme: &str,
    data: &Path,
    config: &Path,
    runtime: &Path,
    exe: &Path,
) -> Result<ProtocolRegistration> {
    let _guard = LOCK.lock().map_err(|_| LAUNCH_UNAVAILABLE)?;
    let apps_dir = data.join("applications");
    let filename = desktop_filename(scheme);
    let entry_path = apps_dir.join(&filename);
    let mimeapps_path = config.join("mimeapps.list");
    let legacy_mimeapps_path = apps_dir.join("mimeapps.list");
    let key = mime_key(scheme);

    let prev_desktop = existing_regular(&entry_path)?;
    if let Some(bytes) = &prev_desktop {
        if !verify_owned_desktop(bytes, runtime, id, scheme) {
            return Err(PROTOCOL_CONFLICT);
        }
    }

    let prev_mimeapps = existing_regular(&mimeapps_path)?;
    let prev_mimeapps_text = match &prev_mimeapps {
        Some(bytes) => std::str::from_utf8(bytes)
            .map_err(|_| PROTOCOL_CONFLICT)?
            .to_owned(),
        None => String::new(),
    };
    if let Some(current) = mimeapps_default(&prev_mimeapps_text, &key) {
        if current != filename {
            return Err(PROTOCOL_CONFLICT);
        }
    }
    if let Some(legacy_bytes) = existing_regular(&legacy_mimeapps_path)? {
        if let Ok(legacy_text) = std::str::from_utf8(&legacy_bytes) {
            if let Some(current) = mimeapps_default(legacy_text, &key) {
                if current != filename {
                    return Err(PROTOCOL_CONFLICT);
                }
            }
        }
    }

    let mut body = render_desktop(id, scheme, exe, runtime)?;
    body.push_str(&marker(runtime, id, scheme, &body));
    let next_desktop = body.into_bytes();

    let next_mimeapps_text = update_mimeapps_text(&prev_mimeapps_text, &key, &filename, true);
    let next_mimeapps = next_mimeapps_text.into_bytes();

    let desktop_changed = prev_desktop.as_deref() != Some(next_desktop.as_slice());
    let mimeapps_changed = prev_mimeapps.as_deref() != Some(next_mimeapps.as_slice());

    if desktop_changed {
        publish(&entry_path, Some(&next_desktop), prev_desktop.is_some())
            .map_err(|_| LAUNCH_UNAVAILABLE)?;
    }
    if mimeapps_changed {
        if publish(
            &mimeapps_path,
            Some(&next_mimeapps),
            prev_mimeapps.is_some(),
        )
        .is_err()
        {
            if desktop_changed {
                let _ = publish(&entry_path, prev_desktop.as_deref(), true);
            }
            return Err(LAUNCH_UNAVAILABLE);
        }
    }
    if desktop_changed || mimeapps_changed {
        refresh_desktop_db(&apps_dir);
    }

    Ok(ProtocolRegistration {
        id: id.to_owned(),
        scheme: scheme.to_owned(),
        registered: true,
        changed: desktop_changed || mimeapps_changed,
    })
}

pub(crate) fn unregister_in(
    id: &str,
    scheme: &str,
    data: &Path,
    config: &Path,
    runtime: &Path,
) -> Result<ProtocolRegistration> {
    let _guard = LOCK.lock().map_err(|_| LAUNCH_UNAVAILABLE)?;
    let apps_dir = data.join("applications");
    let filename = desktop_filename(scheme);
    let entry_path = apps_dir.join(&filename);
    let mimeapps_path = config.join("mimeapps.list");
    let key = mime_key(scheme);

    let prev_desktop = existing_regular(&entry_path)?;
    if let Some(bytes) = &prev_desktop {
        if !verify_owned_desktop(bytes, runtime, id, scheme) {
            return Err(PROTOCOL_CONFLICT);
        }
    }

    let prev_mimeapps = existing_regular(&mimeapps_path)?;
    let mut mimeapps_changed = false;
    if let Some(bytes) = &prev_mimeapps {
        if let Ok(text) = std::str::from_utf8(bytes) {
            let updated = update_mimeapps_text(text, &key, &filename, false);
            if updated != text {
                publish(&mimeapps_path, Some(updated.as_bytes()), true)
                    .map_err(|_| LAUNCH_UNAVAILABLE)?;
                mimeapps_changed = true;
            }
        }
    }

    let desktop_changed = prev_desktop.is_some();
    if desktop_changed {
        publish(&entry_path, None, true).map_err(|_| LAUNCH_UNAVAILABLE)?;
    }

    if desktop_changed || mimeapps_changed {
        refresh_desktop_db(&apps_dir);
    }

    Ok(ProtocolRegistration {
        id: id.to_owned(),
        scheme: scheme.to_owned(),
        registered: false,
        changed: desktop_changed || mimeapps_changed,
    })
}

fn owns_handler(id: &str, scheme: &str, data: &Path, runtime: &Path) -> Result<bool> {
    let path = data.join("applications").join(desktop_filename(scheme));
    Ok(existing_regular(&path)?
        .is_some_and(|bytes| verify_owned_desktop(&bytes, runtime, id, scheme)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn register_check_conflict_and_unregister_preserve_third_party_handlers() {
        let root = env::temp_dir().join(format!(
            "ak launch {}",
            akbuzat_core::crypto::token().unwrap()
        ));
        let data = root.join("data");
        let config = root.join("config");
        let runtime = root.join("my runtime");
        let other_runtime = root.join("other runtime");
        let exe = root.join("bin dir/akbuzat");
        fs::create_dir_all(&config).unwrap();

        // Seed mimeapps.list with a third-party handler for another scheme and a conflicting scheme.
        let mimeapps = config.join("mimeapps.list");
        fs::write(
            &mimeapps,
            "[Default Applications]\nx-scheme-handler/other=third-party.desktop\nx-scheme-handler/taken=foreign.desktop\n\n[Added Associations]\nx-scheme-handler/other=third-party.desktop;\n",
        )
        .unwrap();

        // Claiming a scheme already owned by another app fails with PROTOCOL_CONFLICT.
        assert_eq!(
            register_in("demo", "taken", &data, &config, &runtime, &exe),
            Err(PROTOCOL_CONFLICT)
        );
        assert!(!owns_handler("demo", "taken", &data, &runtime).unwrap());

        // Unregistering a scheme owned by another app does NOT touch mimeapps.list.
        let unreg = unregister_in("demo", "taken", &data, &config, &runtime).unwrap();
        assert!(!unreg.changed);
        assert!(fs::read_to_string(&mimeapps)
            .unwrap()
            .contains("x-scheme-handler/taken=foreign.desktop"));

        // Registering a fresh scheme succeeds and is idempotent.
        let reg = register_in("demo", "projector", &data, &config, &runtime, &exe).unwrap();
        assert!(reg.registered && reg.changed);
        assert!(owns_handler("demo", "projector", &data, &runtime).unwrap());
        assert!(!owns_handler("other", "projector", &data, &runtime).unwrap());
        assert!(!owns_handler("demo", "projector", &data, &other_runtime).unwrap());

        let reg2 = register_in("demo", "projector", &data, &config, &runtime, &exe).unwrap();
        assert!(reg2.registered && !reg2.changed);

        // Another app or runtime cannot hijack or unregister the registered scheme.
        assert_eq!(
            register_in("other", "projector", &data, &config, &runtime, &exe),
            Err(PROTOCOL_CONFLICT)
        );
        assert_eq!(
            unregister_in("other", "projector", &data, &config, &runtime),
            Err(PROTOCOL_CONFLICT)
        );
        assert_eq!(
            register_in("demo", "projector", &data, &config, &other_runtime, &exe),
            Err(PROTOCOL_CONFLICT)
        );

        let entry = data.join("applications/akbuzat-scheme-projector.desktop");
        let content = fs::read_to_string(&entry).unwrap();
        assert!(content.contains("NoDisplay=true\n"));
        assert!(content.contains("MimeType=x-scheme-handler/projector;\n"));
        assert!(content.contains("launch dispatch demo --url %u\n"));

        let with_fallback = fs::read_to_string(&mimeapps).unwrap().replace(
            "akbuzat-scheme-projector.desktop;",
            "akbuzat-scheme-projector.desktop;other.desktop;last.desktop;",
        );
        fs::write(&mimeapps, &with_fallback).unwrap();
        assert!(
            !register_in("demo", "projector", &data, &config, &runtime, &exe)
                .unwrap()
                .changed
        );
        assert_eq!(fs::read_to_string(&mimeapps).unwrap(), with_fallback);

        // Unregister removes our handler and preserves third-party associations.
        let removed = unregister_in("demo", "projector", &data, &config, &runtime).unwrap();
        assert!(!removed.registered && removed.changed);
        assert!(!entry.exists());
        assert!(!owns_handler("demo", "projector", &data, &runtime).unwrap());

        let after_mimeapps = fs::read_to_string(&mimeapps).unwrap();
        assert!(after_mimeapps.contains("x-scheme-handler/projector=other.desktop;last.desktop;"));
        assert!(after_mimeapps.contains("x-scheme-handler/other=third-party.desktop"));
        assert!(after_mimeapps.contains("x-scheme-handler/taken=foreign.desktop"));
        assert!(after_mimeapps.contains("[Added Associations]"));

        // Symlink at target desktop path is rejected.
        let decoy = root.join("decoy.txt");
        fs::write(&decoy, "keep").unwrap();
        symlink(&decoy, &entry).unwrap();
        assert_eq!(
            register_in("demo", "projector", &data, &config, &runtime, &exe),
            Err(PROTOCOL_CONFLICT)
        );
        assert_eq!(
            unregister_in("demo", "projector", &data, &config, &runtime),
            Err(PROTOCOL_CONFLICT)
        );

        fs::remove_dir_all(root).unwrap();
    }
}
