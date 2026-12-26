//! Browser extension tab snapshot bridge (Chrome Native Messaging <-> daemon IPC).

use crate::{config::ResolvedDomains, platform, runtime::process::Registry};
use akbuzat_core::{crypto::ct_eq, domain::split_host_and_port, Result};
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    io::{Read, Write},
    path::Path,
    time::Duration,
};
use tokio::io::AsyncReadExt;

#[derive(Deserialize)]
pub struct Snapshot {
    pub profile: String,
    #[serde(default)]
    pub apps: HashSet<String>,
    #[serde(default)]
    pub hosts: HashSet<String>,
}

/// Resolves a browser tab snapshot into the set of active application IDs.
///
/// Matches both legacy `apps` IDs and `hosts` (`host:port` or `host`) against the
/// configured domain rules, with exact domain matches taking precedence over wildcards.
pub fn resolve_snapshot_apps(snapshot: &Snapshot, domains: &ResolvedDomains) -> HashSet<String> {
    let mut active = snapshot.apps.clone();
    for raw in &snapshot.hosts {
        let Some((host, port)) = split_host_and_port(raw) else {
            continue;
        };
        if port != domains.port {
            continue;
        }
        let exact = domains
            .apps
            .iter()
            .find(|(_, app_domains)| app_domains.matches_exact(&host))
            .map(|(id, _)| id);
        if let Some(id) = exact {
            active.insert(id.clone());
            continue;
        }
        let wildcard = domains
            .apps
            .iter()
            .find(|(_, app_domains)| app_domains.matches_wildcard(&host))
            .map(|(id, _)| id);
        if let Some(id) = wildcard {
            active.insert(id.clone());
        }
    }
    active
}

pub async fn read(mut stream: platform::Stream, secret: &str) -> Result<Snapshot> {
    if !secret.is_empty() {
        let mut prefix = vec![0; secret.len()];
        stream.read_exact(&mut prefix).await?;
        if !ct_eq(&prefix, secret.as_bytes()) {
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

pub async fn serve_snapshots(
    reg: Registry,
    domains: std::sync::Arc<std::sync::RwLock<ResolvedDomains>>,
    listener: platform::Listener,
    secret: String,
) -> Result<()> {
    let mut profiles: HashMap<String, HashSet<String>> = HashMap::new();
    loop {
        let (stream, _) = listener.accept().await?;
        if let Ok(Ok(snapshot)) =
            tokio::time::timeout(Duration::from_secs(2), read(stream, &secret)).await
        {
            let active = {
                let domains_guard = domains.read().unwrap();
                resolve_snapshot_apps(&snapshot, &domains_guard)
            };
            profiles.insert(snapshot.profile, active);
            let entries: Vec<_> = {
                let map = reg.read().unwrap();
                map.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
            };
            for (id, entry) in entries {
                let present = profiles.values().any(|apps| apps.contains(&id));
                entry.lock().await.observe(present);
            }
        }
    }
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
        platform::connect(path)?.write_all(&buf)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn resolves_custom_alias_and_wildcard_hosts_with_exact_precedence() {
        let cfg: crate::config::Config = toml::from_str(
            r#"
            [domains]
            port = 8443

            [[apps]]
            id = "myide"
            argv = ["node", "a.mjs"]
            cwd = "."
            lifetime = "tabs"
            grace_seconds = 5
            domain = "ide.local"
            wildcard = true
            aliases = ["code.ak.localhost"]

            [[apps]]
            id = "admin"
            argv = ["node", "b.mjs"]
            cwd = "."
            lifetime = "tabs"
            grace_seconds = 5
            domain = "admin.ide.local"
            "#,
        )
        .unwrap();
        let domains = cfg.resolve_domains().unwrap();

        let snap = Snapshot {
            profile: "p1".into(),
            apps: HashSet::new(),
            hosts: ["admin.ide.local:8443".into(), "other.ide.local:9999".into()]
                .into_iter()
                .collect(),
        };
        let resolved = resolve_snapshot_apps(&snap, &domains);
        assert!(resolved.contains("admin"));
        assert!(!resolved.contains("myide"));

        let snap_wild = Snapshot {
            profile: "p1".into(),
            apps: HashSet::new(),
            hosts: ["preview.ide.local:8443".into()].into_iter().collect(),
        };
        let resolved_wild = resolve_snapshot_apps(&snap_wild, &domains);
        assert!(resolved_wild.contains("myide"));
        assert!(!resolved_wild.contains("admin"));

        let snap_alias = Snapshot {
            profile: "p1".into(),
            apps: HashSet::new(),
            hosts: ["code.ak.localhost:8443".into()].into_iter().collect(),
        };
        assert!(resolve_snapshot_apps(&snap_alias, &domains).contains("myide"));
    }
}
