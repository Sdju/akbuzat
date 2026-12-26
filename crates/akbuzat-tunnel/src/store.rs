//! Filesystem persistence for paired client grants and remote client credentials.

use akbuzat_core::{
    crypto::{decode_hex_key, generate_keypair, token, Key},
    id::valid_id,
    peer::{Grant, Peer},
    Result,
};
use serde::Serialize;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

pub fn runtime_directory() -> Result<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("AKBUZAT_RUNTIME").ok_or("set AKBUZAT_RUNTIME")?);
    validate_runtime_directory(&dir)
}

pub fn validate_runtime_directory(path: &Path) -> Result<PathBuf> {
    let dir = path.canonicalize()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = dir.metadata()?;
        if meta.mode() & 0o077 != 0 || meta.uid() != unsafe { libc::geteuid() } {
            return Err("expected own private directory (0700)".into());
        }
    }
    Ok(dir)
}

fn create_new_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let mut file = fs::File::create_new(path)?;
    file.write_all(&serde_json::to_vec(value)?)?;
    Ok(())
}

#[derive(Clone, Debug)]
pub struct GrantStore {
    dir: PathBuf,
}

impl GrantStore {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn path_for(&self, id: &str) -> PathBuf {
        self.dir.join(id)
    }

    pub fn pair(&self, id: &str, hub: &str, key: &str, permissions: Vec<String>) -> Result<Grant> {
        if !valid_id(id) {
            return Err("invalid client id".into());
        }
        let (private, _) = generate_keypair()?;
        let peer = Peer {
            hub: hub.trim_end_matches('/').into(),
            route: token()?,
            public: decode_hex_key(key)?,
        };
        peer.ws_url("listen")?;
        let grant = Grant {
            peer,
            private,
            permissions,
        };
        fs::create_dir_all(&self.dir)?;
        create_new_json(&self.path_for(id), &grant)?;
        Ok(grant)
    }

    pub fn revoke(&self, id: &str) -> Result<()> {
        if !valid_id(id) {
            return Err("invalid client id".into());
        }
        fs::remove_file(self.path_for(id))?;
        Ok(())
    }

    pub fn list(&self) -> Result<Vec<(String, Grant)>> {
        if !self.dir.exists() {
            return Ok(vec![]);
        }
        let mut out = Vec::new();
        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !valid_id(&name) {
                continue;
            }
            if let Some(grant) = Self::read_path(&entry.path()) {
                out.push((name, grant));
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(out)
    }

    pub fn read_path(path: &Path) -> Option<Grant> {
        serde_json::from_slice(&fs::read(path).ok()?).ok()
    }
}

pub fn init_remote_identity(dir: &Path) -> Result<Key> {
    let (private, public) = generate_keypair()?;
    create_new_json(&dir.join("remote.key"), &private)?;
    Ok(public)
}

pub fn trust_remote_peer(dir: &Path, peer: &Peer) -> Result<()> {
    peer.ws_url("join")?;
    create_new_json(&dir.join("peer.json"), peer)
}

pub fn load_remote_credentials(dir: &Path) -> Result<(Peer, Key)> {
    let peer: Peer = serde_json::from_slice(&fs::read(dir.join("peer.json"))?)?;
    let key: Key = serde_json::from_slice(&fs::read(dir.join("remote.key"))?)?;
    Ok((peer, key))
}
