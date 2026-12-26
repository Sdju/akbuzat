//! TCP loopback and Unix domain socket endpoint allocation for managed apps.

use crate::config::Transport;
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
}

impl Endpoint {
    pub fn new(transport: Transport, args: &[String], dir: &Path, index: usize) -> Result<Self> {
        let has = |key: &str| args.iter().skip(1).any(|s| s.contains(key));
        match transport {
            Transport::Tcp => {
                if !has("{port}") || has("{socket}") {
                    return Err("tcp requires {port} and no {socket}".into());
                }
                let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
                Ok(Self::Tcp {
                    port: listener.local_addr()?.port(),
                    reservation: Some(listener),
                })
            }
            Transport::Unix => {
                if !has("{socket}") || has("{port}") {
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
        }
    }

    pub fn upstream(&self) -> Result<String> {
        match self {
            Self::Tcp { port, .. } => Ok(format!("127.0.0.1:{port}")),
            #[cfg(unix)]
            Self::Unix(path) => crate::platform::unix_address(path),
        }
    }

    pub fn http_base_url(&self) -> Option<String> {
        match self {
            Self::Tcp { port, .. } => Some(format!("http://127.0.0.1:{port}")),
            #[cfg(unix)]
            Self::Unix(_) => None,
        }
    }

    pub fn expand(&self, arg: &str) -> String {
        match self {
            Self::Tcp { port, .. } => arg.replace("{port}", &port.to_string()),
            #[cfg(unix)]
            Self::Unix(path) => arg.replace("{socket}", path.to_str().unwrap()),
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
        }
    }
}

pub trait Duplex: AsyncRead + tokio::io::AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + tokio::io::AsyncWrite + Unpin + Send> Duplex for T {}
