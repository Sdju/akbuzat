//! Background daemon lifecycle management (`start`, `stop`, `restart`, `status`, `logs`).

use crate::platform;
use akbuzat_core::Result;
use serde::Serialize;
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

pub const PID_FILE: &str = "daemon.pid";
pub const LOG_FILE: &str = "daemon.log";

#[derive(Debug, Clone, Serialize)]
pub struct DaemonStatus {
    pub running: bool,
    pub pid: Option<u32>,
    pub runtime: PathBuf,
    pub log: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_url: Option<String>,
}

fn read_pid(dir: &Path) -> Option<u32> {
    fs::read_to_string(dir.join(PID_FILE))
        .ok()?
        .trim()
        .parse()
        .ok()
}

fn read_api_url(dir: &Path) -> Option<String> {
    let bytes = fs::read(dir.join("client.json")).ok()?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    value.get("url")?.as_str().map(str::to_string)
}

fn ensure_runtime_dir(dir: &Path) -> Result<PathBuf> {
    if !dir.exists() {
        fs::create_dir_all(dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(dir.canonicalize()?)
}

fn open_log_append(path: &Path) -> Result<File> {
    let file = OpenOptions::new().create(true).append(true).open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    Ok(file)
}

fn tail_lines(content: &str, count: usize) -> String {
    if count == 0 {
        return String::new();
    }
    let lines: Vec<&str> = content.lines().collect();
    let start = lines.len().saturating_sub(count);
    let mut out = lines[start..].join("\n");
    if !out.is_empty() && content.ends_with('\n') {
        out.push('\n');
    }
    out
}

pub fn status(dir: &Path) -> Result<DaemonStatus> {
    if !dir.exists() {
        return Ok(DaemonStatus {
            running: false,
            pid: None,
            runtime: dir.to_path_buf(),
            log: dir.join(LOG_FILE),
            api_url: None,
        });
    }
    let dir = dir.canonicalize()?;
    let locked = platform::is_locked(&dir);
    let pid = if locked { read_pid(&dir) } else { None };
    let api_url = if locked { read_api_url(&dir) } else { None };
    Ok(DaemonStatus {
        running: locked,
        pid,
        log: dir.join(LOG_FILE),
        runtime: dir,
        api_url,
    })
}

pub async fn start(dir: &Path) -> Result<DaemonStatus> {
    start_with_options(dir, false).await
}

pub async fn start_with_options(dir: &Path, no_autostart: bool) -> Result<DaemonStatus> {
    let dir = ensure_runtime_dir(dir)?;
    let current = status(&dir)?;
    if current.running {
        let pid_str = current
            .pid
            .map(|p| format!(" (pid {p})"))
            .unwrap_or_default();
        return Err(format!("daemon is already running{pid_str}").into());
    }

    let log_path = dir.join(LOG_FILE);
    let stdout_file = open_log_append(&log_path)?;
    let stderr_file = stdout_file.try_clone()?;

    let exe = std::env::current_exe()?;
    let mut cmd = Command::new(exe);
    cmd.arg("serve");
    if no_autostart {
        cmd.arg("--no-autostart");
    }
    cmd.arg(&dir)
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout_file))
        .stderr(Stdio::from(stderr_file));

    let mut child = platform::spawn_detached(&mut cmd)?;

    for _ in 0..100 {
        if let Some(exit) = child.try_wait()? {
            let log_tail = fs::read_to_string(&log_path)
                .map(|c| tail_lines(&c, 20))
                .unwrap_or_default();
            if log_tail.is_empty() {
                return Err(format!("daemon exited early with {exit}").into());
            }
            return Err(format!("daemon exited early with {exit}:\n{log_tail}").into());
        }
        if platform::is_locked(&dir) && dir.join("client.json").is_file() {
            return status(&dir);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    Err(format!(
        "timed out waiting for daemon to become ready; inspect {}",
        log_path.display()
    )
    .into())
}

pub async fn stop(dir: &Path) -> Result<DaemonStatus> {
    if !dir.exists() {
        return status(dir);
    }
    let dir = dir.canonicalize()?;
    if !platform::is_locked(&dir) {
        let _ = fs::remove_file(dir.join(PID_FILE));
        return status(&dir);
    }

    let pid =
        read_pid(&dir).ok_or("daemon lock is held, but daemon.pid is missing or unreadable")?;

    platform::terminate_process(pid, false)?;
    for _ in 0..100 {
        if !platform::is_locked(&dir) && !platform::process_alive(pid) {
            let _ = fs::remove_file(dir.join(PID_FILE));
            return status(&dir);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    platform::terminate_process(pid, true)?;
    for _ in 0..20 {
        if !platform::is_locked(&dir) && !platform::process_alive(pid) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let _ = fs::remove_file(dir.join(PID_FILE));
    status(&dir)
}

pub async fn restart(dir: &Path) -> Result<DaemonStatus> {
    restart_with_options(dir, false).await
}

pub async fn restart_with_options(dir: &Path, no_autostart: bool) -> Result<DaemonStatus> {
    let _ = stop(dir).await?;
    start_with_options(dir, no_autostart).await
}

pub async fn logs(dir: &Path, lines: usize, follow: bool) -> Result<()> {
    let dir = dir.canonicalize()?;
    let log_path = dir.join(LOG_FILE);
    if !log_path.is_file() {
        return Err(format!("log file not found at {}", log_path.display()).into());
    }

    let content = fs::read_to_string(&log_path)?;
    let tail = tail_lines(&content, lines);
    let mut stdout = std::io::stdout();
    stdout.write_all(tail.as_bytes())?;
    stdout.flush()?;

    if !follow {
        return Ok(());
    }

    let mut pos = content.len() as u64;
    let shutdown = platform::shutdown();
    tokio::pin!(shutdown);

    loop {
        tokio::select! {
            _ = &mut shutdown => break,
            _ = tokio::time::sleep(Duration::from_millis(200)) => {
                let Ok(mut file) = File::open(&log_path) else {
                    continue;
                };
                let Ok(len) = file.metadata().map(|m| m.len()) else {
                    continue;
                };
                if len < pos {
                    pos = 0;
                }
                if len > pos && file.seek(SeekFrom::Start(pos)).is_ok() {
                    let mut buf = Vec::new();
                    if file.read_to_end(&mut buf).is_ok() && !buf.is_empty() {
                        pos += buf.len() as u64;
                        stdout.write_all(&buf)?;
                        stdout.flush()?;
                    }
                }
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tail_lines_returns_last_n_lines() {
        assert_eq!(tail_lines("a\nb\nc\nd\n", 2), "c\nd\n");
        assert_eq!(tail_lines("a\nb\n", 10), "a\nb\n");
        assert_eq!(tail_lines("a\nb\n", 0), "");
        assert_eq!(tail_lines("single", 5), "single");
    }

    #[test]
    fn status_reports_stopped_for_missing_or_unlocked_dir() {
        let missing = std::env::temp_dir().join(format!("ak-missing-{}", std::process::id()));
        let st = status(&missing).unwrap();
        assert!(!st.running);
        assert_eq!(st.pid, None);

        let dir = std::env::temp_dir().join(format!("ak-status-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(PID_FILE), "999999\n").unwrap();
        let st = status(&dir).unwrap();
        assert!(!st.running);
        assert_eq!(st.pid, None);
        let _ = fs::remove_dir_all(&dir);
    }
}
