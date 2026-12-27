//! Local credentials are scoped to the canonical runtime directory, never to a
//! key name or an endpoint supplied by a writable discovery file.
use akbuzat_core::{
    crypto::{decode_hex_key, encode_hex_key, token},
    Result,
};
use keyring::Entry;
use ring::{digest, hmac};
use serde::{Deserialize, Serialize};
use std::{fs, io::Write, path::Path};

mod secrets;
pub use secrets::{file_fingerprint, SecretEntry};

fn entry(dir: &Path, purpose: &str) -> Result<Entry> {
    if !cfg!(any(target_os = "linux", target_os = "macos", windows)) {
        return Err("no supported OS credential store on this platform".into());
    }
    let path = dir.canonicalize()?;
    let account = fingerprint(path.as_os_str().as_encoded_bytes());
    Ok(Entry::new(&format!("akbuzat.{purpose}.v1"), &account)?)
}

pub fn fingerprint(bytes: &[u8]) -> String {
    encode_hex_key(
        digest::digest(&digest::SHA256, bytes)
            .as_ref()
            .try_into()
            .unwrap(),
    )
}

#[derive(Serialize, Deserialize)]
pub struct Operator {
    pub url: String,
    pub token: String,
}

pub struct PublishedOperator(Entry);
impl Drop for PublishedOperator {
    fn drop(&mut self) {
        if let Err(err) = self.0.delete_credential() {
            eprintln!("operator credential cleanup: {err}");
        }
    }
}

impl Operator {
    pub fn publish(&self, dir: &Path) -> Result<PublishedOperator> {
        let secret = entry(dir, "operator")?;
        secret
            .set_password(&serde_json::to_string(self)?)
            .map_err(|e| format!("cannot save operator credentials in OS keyring: {e}"))?;
        let guard = PublishedOperator(secret);
        let tmp = dir.join(format!("client-{}.tmp", token()?));
        fs::File::create_new(&tmp)?.write_all(&serde_json::to_vec(
            &serde_json::json!({"url":self.url,"keyring":true}),
        )?)?;
        fs::rename(tmp, dir.join("client.json"))?;
        Ok(guard)
    }

    pub fn load(dir: &Path) -> Result<Self> {
        let raw = entry(dir, "operator")?
            .get_password()
            .map_err(|e| format!("cannot read operator credentials from OS keyring: {e}"))?;
        let credentials: Self = serde_json::from_str(&raw)?;
        let discovery: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join("client.json"))?)?;
        if discovery["url"] != credentials.url || discovery["keyring"] != true {
            return Err("operator endpoint mismatch".into());
        }
        Ok(credentials)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Signed<T> {
    grants: T,
    mac: String,
}

fn sign<T: Serialize>(grants: &T, key: &str) -> Result<Vec<u8>> {
    let key = hmac::Key::new(hmac::HMAC_SHA256, key.as_bytes());
    let tag = hmac::sign(&key, &serde_json::to_vec(grants)?);
    let mac = encode_hex_key(tag.as_ref().try_into().unwrap());
    Ok(serde_json::to_vec_pretty(&Signed { grants, mac })?)
}

fn verify<T: serde::de::DeserializeOwned + Serialize>(bytes: &[u8], key: &str) -> Result<T> {
    let signed: Signed<T> = serde_json::from_slice(bytes)?;
    let key = hmac::Key::new(hmac::HMAC_SHA256, key.as_bytes());
    hmac::verify(
        &key,
        &serde_json::to_vec(&signed.grants)?,
        &decode_hex_key(&signed.mac)?,
    )
    .map_err(|_| "invalid grants signature")?;
    Ok(signed.grants)
}

pub fn load_grants<T: serde::de::DeserializeOwned + Serialize + Default>(dir: &Path) -> Result<T> {
    let bytes = match fs::read(dir.join("grants.json")) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(T::default()),
        Err(e) => return Err(e.into()),
    };
    verify(&bytes, &entry(dir, "grants")?.get_password()?)
}

pub fn clear_grants(dir: &Path) -> Result<()> {
    entry(dir, "grants")?.delete_credential()?;
    fs::remove_file(dir.join("grants.json"))?;
    Ok(())
}

pub fn save_grants<T: Serialize>(dir: &Path, grants: &T) -> Result<()> {
    // Rotate on every edit so restoring an old file cannot undo revocation.
    let key = token()?;
    let bytes = sign(grants, &key)?;
    let tmp = dir.join(format!("grants-{}.tmp", token()?));
    fs::File::create_new(&tmp)?.write_all(&bytes)?;
    let result = (|| -> Result<()> {
        entry(dir, "grants")?.set_password(&key)?;
        fs::rename(&tmp, dir.join("grants.json"))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_tampering_and_replay() {
        let encoded = sign(&vec!["apps.list"], "first").unwrap();
        assert_eq!(
            verify::<Vec<String>>(&encoded, "first").unwrap(),
            ["apps.list"]
        );
        assert!(verify::<Vec<String>>(&encoded, "second").is_err());
        let changed = String::from_utf8(encoded)
            .unwrap()
            .replace("apps.list", "admin");
        assert!(verify::<Vec<String>>(changed.as_bytes(), "first").is_err());
    }
}
