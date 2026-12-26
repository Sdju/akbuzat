use crate::Result;
use serde::Deserialize;
use std::{
    collections::HashSet,
    io::{Read, Write},
    path::Path,
};
use tokio::io::AsyncReadExt;

#[derive(Deserialize)]
pub struct Snapshot {
    pub profile: String,
    pub apps: HashSet<String>,
}

pub async fn read(stream: tokio::net::UnixStream) -> Result<Snapshot> {
    let mut buf = Vec::new();
    stream.take(65537).read_to_end(&mut buf).await?;
    if buf.len() > 65536 {
        return Err("oversized snapshot".into());
    }
    Ok(serde_json::from_slice(&buf)?)
}

pub fn forward(path: &Path) -> Result<()> {
    let mut input = std::io::stdin().lock();
    loop {
        let mut header = [0; 4];
        if input.read_exact(&mut header).is_err() {
            return Ok(());
        }
        let len = u32::from_ne_bytes(header) as usize;
        if len > 65536 {
            return Err("oversized native message".into());
        }
        let mut buf = vec![0; len];
        input.read_exact(&mut buf)?;
        std::os::unix::net::UnixStream::connect(path)?.write_all(&buf)?;
    }
}
