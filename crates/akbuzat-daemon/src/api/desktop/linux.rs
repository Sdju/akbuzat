use crate::config::AppConfig;
use akbuzat_core::{
    rpc::{Reply, RpcError, CONFIG_INVALID, DESKTOP_CONFLICT, DESKTOP_UNAVAILABLE},
    tray::decode_png_rgba,
};
use akbuzat_credentials::fingerprint;
use serde_json::json;
use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};

static LOCK: Mutex<()> = Mutex::new(());
const LIMIT: u64 = 1024 * 1024;
type Result<T> = std::result::Result<T, RpcError>;

pub(super) fn manage(id: &str, runtime: &Path, base: &Path, app: Option<&AppConfig>) -> Reply {
    let data = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|p| p.join(".local/share"))
        })
        .ok_or(DESKTOP_UNAVAILABLE)?;
    let runtime = runtime.canonicalize().map_err(|_| DESKTOP_UNAVAILABLE)?;
    let exe = env::current_exe()
        .map_err(|_| DESKTOP_UNAVAILABLE)?
        .with_file_name("akbuzat");
    if app.is_some() && !exe.is_file() {
        return Err(DESKTOP_UNAVAILABLE);
    }
    update(id, &data, &runtime, &exe, base, app)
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
            arg.push('\\')
        }
        if c == '%' {
            arg.push('%')
        }
        arg.push(c);
    }
    arg.push('"');
    Ok(arg.replace('\\', "\\\\"))
}

fn render(
    app: &AppConfig,
    base: &Path,
    exe: &Path,
    runtime: &Path,
) -> Result<(String, Option<Vec<u8>>)> {
    let cfg = app.desktop.as_ref().ok_or(CONFIG_INVALID)?;
    let id = &app.id;
    let name = cfg.name.as_deref().unwrap_or(id).trim();
    if name.is_empty()
        || name.len() > 128
        || cfg.categories.len() > 64
        || name.chars().any(char::is_control)
        || cfg.categories.iter().any(|c| {
            c.is_empty()
                || c.len() > 128
                || !c.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return Err(CONFIG_INVALID);
    }
    let name = name.replace('\\', "\\\\");
    let exe = quote(exe)?;
    let runtime = quote(runtime)?;
    let mut body = format!("[Desktop Entry]\nType=Application\nName={name}\nExec={exe} --runtime {runtime} apps open {id}\nTerminal=false\n");
    if !cfg.categories.is_empty() {
        body.push_str(&format!("Categories={};\n", cfg.categories.join(";")));
    }
    let png = if let Some(path) = &cfg.icon {
        let source = base.join(&app.cwd).join(path);
        let meta = fs::metadata(&source).map_err(|_| CONFIG_INVALID)?;
        if !meta.is_file() || meta.len() > LIMIT {
            return Err(CONFIG_INVALID);
        }
        let bytes = fs::read(source).map_err(|_| CONFIG_INVALID)?;
        decode_png_rgba(&bytes).map_err(|_| CONFIG_INVALID)?;
        body.push_str(&format!("Icon=akbuzat-{id}\n"));
        Some(bytes)
    } else {
        body.push_str("Icon=web-browser\n");
        None
    };
    Ok((body, png))
}

fn existing(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() && m.len() <= LIMIT => {
            fs::read(path).map(Some).map_err(|_| DESKTOP_UNAVAILABLE)
        }
        Ok(_) => Err(DESKTOP_CONFLICT),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(DESKTOP_UNAVAILABLE),
    }
}

// Publish complete files, without following destination symlinks.
fn publish(path: &Path, bytes: Option<&[u8]>, replace: bool) -> io::Result<()> {
    let Some(bytes) = bytes else {
        return if replace {
            fs::remove_file(path)
        } else {
            Ok(())
        };
    };
    fs::create_dir_all(path.parent().unwrap())?;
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

// Bind the ownership marker to the runtime, complete entry and icon contents.
fn marker(runtime: &Path, body: &str, png: Option<&[u8]>) -> String {
    let owner = fingerprint(runtime.as_os_str().as_encoded_bytes());
    let entry = fingerprint(body.as_bytes());
    let icon = png.map(fingerprint).unwrap_or_else(|| "none".into());
    format!("X-Akbuzat-Owner={owner}-{entry}-{icon}\n")
}

fn update(
    id: &str,
    data: &Path,
    runtime: &Path,
    exe: &Path,
    base: &Path,
    app: Option<&AppConfig>,
) -> Reply {
    let _guard = LOCK.lock().map_err(|_| DESKTOP_UNAVAILABLE)?;
    let entry = data.join(format!("applications/akbuzat-{id}.desktop"));
    let icon = data.join(format!("icons/hicolor/512x512/apps/akbuzat-{id}.png"));
    let previous = existing(&entry)?;
    let old = existing(&icon)?;
    if let Some(bytes) = &previous {
        let text = std::str::from_utf8(bytes).map_err(|_| DESKTOP_CONFLICT)?;
        let (body, _) = text
            .rsplit_once("X-Akbuzat-Owner=")
            .ok_or(DESKTOP_CONFLICT)?;
        if !text.ends_with(&marker(runtime, body, old.as_deref())) {
            return Err(DESKTOP_CONFLICT);
        }
    } else if old.is_some() {
        return Err(DESKTOP_CONFLICT);
    }
    let (next, png) = match app {
        Some(app) => {
            let (mut body, png) = render(app, base, exe, runtime)?;
            body.push_str(&marker(runtime, &body, png.as_deref()));
            (Some(body.into_bytes()), png)
        }
        None => (None, None),
    };
    if png != old {
        publish(&icon, png.as_deref(), old.is_some()).map_err(|_| DESKTOP_UNAVAILABLE)?;
    }
    if next != previous && publish(&entry, next.as_deref(), previous.is_some()).is_err() {
        if png != old {
            let _ = publish(&icon, old.as_deref(), png.is_some());
        }
        return Err(DESKTOP_UNAVAILABLE);
    }
    Ok(json!({"id":id,"installed":app.is_some(),"changed":previous!=next}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn install_update_and_remove_only_our_files() {
        let data = env::temp_dir().join(format!(
            "ak menu {}",
            akbuzat_core::crypto::token().unwrap()
        ));
        let exe = data.join("bin dir/akbuzat");
        let runtime = data.join("my runtime");
        let mut app:AppConfig=serde_json::from_value(json!({"id":"demo","cwd":"project dir","desktop":{"enabled":true,"name":"Demo","categories":["Development"]}})).unwrap();
        let entry = data.join("applications/akbuzat-demo.desktop");
        let icon = data.join("icons/hicolor/512x512/apps/akbuzat-demo.png");
        let run = |app: Option<&AppConfig>| update("demo", &data, &runtime, &exe, &data, app);
        assert_eq!(run(Some(&app)).unwrap()["changed"], true);
        assert_eq!(run(Some(&app)).unwrap()["changed"], false);
        let original = fs::read_to_string(&entry).unwrap();
        assert!(original.contains(&format!(
            "Exec=\"{}\" --runtime \"{}\" apps open demo\n",
            exe.display(),
            runtime.display()
        )));
        assert!(!original.contains("project dir"));
        fs::create_dir_all(icon.parent().unwrap()).unwrap();
        fs::write(&icon, b"").unwrap();
        assert_eq!(run(None), Err(DESKTOP_CONFLICT));
        fs::remove_file(&icon).unwrap();
        assert_eq!(
            update("demo", &data, &data, &exe, &data, None),
            Err(DESKTOP_CONFLICT)
        );
        app.desktop.as_mut().unwrap().name = Some("Changed\nExec=bad".into());
        assert_eq!(run(Some(&app)), Err(CONFIG_INVALID));
        assert_eq!(fs::read_to_string(&entry).unwrap(), original);
        let cfg = app.desktop.as_mut().unwrap();
        cfg.name = Some("Changed".into());
        cfg.icon = Some("new icon.png".into());
        let source = data.join("project dir/new icon.png");
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        use base64::{engine::general_purpose::STANDARD, Engine};
        let bytes=STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=").unwrap();
        fs::write(&source, &bytes).unwrap();
        assert_eq!(run(Some(&app)).unwrap()["changed"], true);
        assert_eq!(fs::read(&icon).unwrap(), bytes);
        fs::write(&icon, b"other").unwrap();
        assert_eq!(run(None), Err(DESKTOP_CONFLICT));
        assert_eq!(run(Some(&app)), Err(DESKTOP_CONFLICT));
        fs::write(&icon, &bytes).unwrap();
        assert_eq!(run(None).unwrap()["changed"], true);
        assert_eq!(run(None).unwrap()["changed"], false);
        assert!(!entry.exists() && !icon.exists() && source.exists());
        symlink(&source, &entry).unwrap();
        assert_eq!(run(Some(&app)), Err(DESKTOP_CONFLICT));
        assert_eq!(run(None), Err(DESKTOP_CONFLICT));
        fs::remove_dir_all(data).unwrap();
    }
}
