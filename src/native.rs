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

pub async fn read(mut stream: crate::platform::Stream, secret: &str) -> Result<Snapshot> {
    if !secret.is_empty() {
        let mut prefix = vec![0; secret.len()];
        stream.read_exact(&mut prefix).await?;
        if prefix != secret.as_bytes() {
            return Err("invalid bridge token".into());
        }
    }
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
        crate::platform::connect(path)?.write_all(&buf)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform;
    #[tokio::test]
    async fn bridge_roundtrip() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("ak-{}-ipc", std::process::id()));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        #[cfg(windows)]
        builder.recursive(false);
        builder.create(&dir)?;
        let lock = platform::lock(&dir)?;
        assert!(platform::lock(&dir).is_err());
        let (auth, tabs, _, secret) = platform::listeners(&dir).await?;
        platform::connect(&dir)?.write_all(br#"{"profile":"demo","apps":["myide"]}"#)?;
        let snapshot = read(tabs.accept().await?.0, &secret).await?;
        assert_eq!(snapshot.profile, "demo");
        assert!(snapshot.apps.contains("myide"));
        drop((auth, tabs, lock));
        platform::cleanup(&dir);
        std::fs::remove_file(dir.join("daemon.lock"))?;
        std::fs::remove_dir(dir)?;
        Ok(())
    }
}
