use akbuzat_core::Result;
use std::{
    fs,
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, PermissionsExt},
    },
    path::Path,
    time::Duration,
};
pub use tokio::net::{UnixListener as Listener, UnixStream as Stream};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

pub fn unix_address(path: &Path) -> Result<String> {
    let path = path.to_str().ok_or("non-UTF8 socket path")?;
    if path.len() > 103 || path.contains(['"', '\\', '{', '}', '\n', '\r', '`']) {
        return Err("unsupported Unix socket path".into());
    }
    Ok(format!("\"unix/{path}\""))
}

pub fn lock(dir: &Path) -> Result<fs::File> {
    let meta = dir.metadata()?;
    if meta.permissions().mode() & 0o077 != 0 || meta.uid() != unsafe { libc::geteuid() } {
        return Err("runtime directory must be private (0700) and owned by this user".into());
    }
    let file = fs::File::create(dir.join("daemon.lock"))?;
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err("runtime directory already in use".into());
    }
    Ok(file)
}

pub fn is_locked(dir: &Path) -> bool {
    let path = dir.join("daemon.lock");
    let Ok(file) = fs::OpenOptions::new().read(true).write(true).open(&path) else {
        return false;
    };
    unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) != 0 }
}

pub fn process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    let res = unsafe { libc::kill(pid as i32, 0) };
    if res == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

pub fn terminate_process(pid: u32, force: bool) -> Result<()> {
    if pid == 0 {
        return Ok(());
    }
    let sig = if force { libc::SIGKILL } else { libc::SIGTERM };
    if unsafe { libc::kill(pid as i32, sig) } != 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() != Some(libc::ESRCH) {
            return Err(err.into());
        }
    }
    Ok(())
}

pub fn spawn_detached(command: &mut std::process::Command) -> Result<std::process::Child> {
    use std::os::unix::process::CommandExt;
    Ok(command.process_group(0).spawn()?)
}

pub async fn listeners(dir: &Path) -> Result<(Listener, Listener, String, String)> {
    cleanup(dir);
    let auth = dir.join("auth.sock");
    Ok((
        Listener::bind(&auth)?,
        Listener::bind(dir.join("tabs.sock"))?,
        unix_address(&auth)?,
        String::new(),
    ))
}

pub fn cleanup(dir: &Path) {
    for name in ["auth.sock", "tabs.sock"] {
        let _ = fs::remove_file(dir.join(name));
    }
}

pub fn connect(dir: &Path) -> Result<std::os::unix::net::UnixStream> {
    Ok(std::os::unix::net::UnixStream::connect(
        dir.join("tabs.sock"),
    )?)
}

pub async fn shutdown() -> std::io::Result<()> {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        _ = term.recv() => Ok(()),
        r = tokio::signal::ctrl_c() => r,
    }
}

pub struct Group;

pub fn spawn(command: &mut Command) -> Result<(Child, Group)> {
    Ok((command.process_group(0).spawn()?, Group))
}

impl Group {
    pub async fn stop(self, child: &mut Child) {
        if let Some(pid) = child.id() {
            // Signal the group before reaping its leader.
            unsafe {
                libc::kill(-(pid as i32), libc::SIGTERM);
            }
            if timeout(Duration::from_secs(5), child.wait()).await.is_err() {
                unsafe {
                    libc::kill(-(pid as i32), libc::SIGKILL);
                }
                let _ = child.wait().await;
            }
        }
    }
}
