//! TCP loopback, Unix domain socket, or no-network endpoint allocation for managed apps.

use crate::config::{AppConfig, AppRuntime, Transport};
use akbuzat_core::Result;
use std::{
    net::{Ipv4Addr, TcpListener},
    path::Path,
};
use tokio::io::AsyncRead;

pub enum Endpoint {
    Tcp {
        port: u16,
        reservation: Option<TcpListener>,
    },
    #[cfg(unix)]
    Unix(std::path::PathBuf),
    None,
}

impl Endpoint {
    pub fn new(transport: Transport, args: &[String], dir: &Path, index: usize) -> Result<Self> {
        Self::new_with_placeholder_check(transport, args, true, dir, index)
    }

    pub fn new_for_app(app: &AppConfig, dir: &Path, index: usize) -> Result<Self> {
        let transport = app.resolved_transport();
        let require_placeholder = app.runtime == AppRuntime::Process;
        Self::new_with_placeholder_check(transport, &app.argv, require_placeholder, dir, index)
    }

    fn new_with_placeholder_check(
        transport: Transport,
        args: &[String],
        require_placeholder: bool,
        dir: &Path,
        index: usize,
    ) -> Result<Self> {
        let has = |key: &str| args.iter().skip(1).any(|s| s.contains(key));
        match transport {
            Transport::Tcp => {
                if require_placeholder && (!has("{port}") || has("{socket}")) {
                    return Err("tcp requires {port} and no {socket}".into());
                }
                let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
                Ok(Self::Tcp {
                    port: listener.local_addr()?.port(),
                    reservation: Some(listener),
                })
            }
            Transport::Unix => {
                if require_placeholder && (!has("{socket}") || has("{port}")) {
                    return Err("unix requires {socket} and no {port}".into());
                }
                let path = dir.join(format!("app{index}.sock"));
                #[cfg(unix)]
                {
                    crate::platform::unix_address(&path)?;
                    Ok(Self::Unix(path))
                }
                #[cfg(windows)]
                {
                    Err(format!("Unix sockets unavailable for {}, use tcp", path.display()).into())
                }
            }
            Transport::None | Transport::Static => Ok(Self::None),
        }
    }

    pub fn tcp_port(&self) -> Option<u16> {
        match self {
            Self::Tcp { port, .. } => Some(*port),
            _ => None,
        }
    }

    #[cfg(unix)]
    pub fn unix_path(&self) -> Option<&std::path::Path> {
        match self {
            Self::Unix(path) => Some(path.as_path()),
            _ => None,
        }
    }

    pub fn upstream(&self) -> Result<Option<String>> {
        match self {
            Self::Tcp { port, .. } => Ok(Some(format!("127.0.0.1:{port}"))),
            #[cfg(unix)]
            Self::Unix(path) => Ok(Some(crate::platform::unix_address(path)?)),
            Self::None => Ok(None),
        }
    }

    pub fn http_base_url(&self) -> Option<String> {
        match self {
            Self::Tcp { port, .. } => Some(format!("http://127.0.0.1:{port}")),
            #[cfg(unix)]
            Self::Unix(_) => None,
            Self::None => None,
        }
    }

    pub fn expand(&self, arg: &str) -> String {
        match self {
            Self::Tcp { port, .. } => arg.replace("{port}", &port.to_string()),
            #[cfg(unix)]
            Self::Unix(path) => arg.replace("{socket}", path.to_str().unwrap()),
            Self::None => arg.to_owned(),
        }
    }

    pub fn prepare(&mut self) -> Result<()> {
        match self {
            Self::Tcp { port, reservation } => {
                // Check that a different listener hasn't occupied the port between starts.
                if reservation.is_none() {
                    TcpListener::bind((Ipv4Addr::LOCALHOST, *port))?;
                }
                *reservation = None;
            }
            #[cfg(unix)]
            Self::Unix(path) => {
                let _ = std::fs::remove_file(path);
            }
            Self::None => {}
        }
        Ok(())
    }

    pub fn cleanup(&self) {
        #[cfg(unix)]
        if let Self::Unix(path) = self {
            let _ = std::fs::remove_file(path);
        }
    }

    pub async fn connect(&self) -> std::io::Result<Box<dyn Duplex>> {
        match self {
            Self::Tcp { port, .. } => Ok(Box::new(
                tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, *port)).await?,
            )),
            #[cfg(unix)]
            Self::Unix(path) => Ok(Box::new(tokio::net::UnixStream::connect(path).await?)),
            Self::None => Err(std::io::Error::new(
                std::io::ErrorKind::NotConnected,
                "endpoint has no network transport",
            )),
        }
    }
}

pub trait Duplex: AsyncRead + tokio::io::AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + tokio::io::AsyncWrite + Unpin + Send> Duplex for T {}
