use crate::{App, Lifetime, Result};
use std::{path::PathBuf, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    process::{Child, Command},
    time::{sleep, timeout, Instant},
};

pub struct Instance {
    app: App,
    socket: PathBuf,
    child: Option<Child>,
    present: bool,
    pub deadline: Option<Instant>,
    retry: Instant,
}

impl Instance {
    pub fn new(app: App, socket: PathBuf) -> Self {
        Self {
            app,
            socket,
            child: None,
            present: false,
            deadline: None,
            retry: Instant::now(),
        }
    }

    pub fn observe(&mut self, present: bool) {
        if self.present && !present && self.app.lifetime == Lifetime::Tabs && self.child.is_some() {
            self.defer();
        }
        if present {
            self.deadline = None;
        }
        self.present = present;
    }

    fn defer(&mut self) {
        self.deadline = Some(Instant::now() + Duration::from_secs(self.app.grace_seconds.into()));
    }

    pub async fn ensure(&mut self, nav: bool) -> Result<bool> {
        if let Some(child) = &mut self.child {
            if child.try_wait()?.is_none() {
                if nav && self.deadline.is_some() {
                    self.defer();
                }
                return Ok(true);
            }
            self.child = None;
            self.deadline = None;
        }
        if !nav {
            return Ok(false);
        }
        if Instant::now() < self.retry {
            return Err("startup cooldown".into());
        }
        let _ = std::fs::remove_file(&self.socket);
        let child = Command::new(&self.app.argv[0])
            .args(
                self.app.argv[1..]
                    .iter()
                    .map(|a| a.replace("{socket}", self.socket.to_str().unwrap())),
            )
            .current_dir(&self.app.cwd)
            .process_group(0)
            .kill_on_drop(true)
            .spawn()?;
        eprintln!("starting {} pid={:?}", self.app.id, child.id());
        self.child = Some(child);
        match timeout(Duration::from_secs(20), self.ready()).await {
            Ok(Ok(())) => Ok(true),
            result => {
                self.stop().await;
                self.retry = Instant::now() + Duration::from_secs(2);
                result??;
                unreachable!()
            }
        }
    }

    async fn ready(&mut self) -> Result<()> {
        loop {
            if let Some(status) = self.child.as_mut().unwrap().try_wait()? {
                return Err(format!("exited: {status}").into());
            }
            if let Ok(mut conn) = UnixStream::connect(&self.socket).await {
                let req=format!("GET /healthz HTTP/1.1\r\nHost: {}.ak.localhost:8443\r\nConnection: close\r\n\r\n",self.app.id);
                conn.write_all(req.as_bytes()).await?;
                let mut status = [0; 12];
                conn.read_exact(&mut status).await?;
                if status.starts_with(b"HTTP/1.") && status[8..10] == *b" 2" {
                    return Ok(());
                }
            }
            sleep(Duration::from_millis(100)).await;
        }
    }

    pub async fn stop(&mut self) {
        self.deadline = None;
        if let Some(mut child) = self.child.take() {
            eprintln!("stopping {}", self.app.id);
            if let Some(pid) = child.id() {
                // Child owns its process group. Signal before reaping to avoid PID reuse.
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
            let _ = std::fs::remove_file(&self.socket);
        }
    }
}
