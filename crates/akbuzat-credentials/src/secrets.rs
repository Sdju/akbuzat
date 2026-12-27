use super::fingerprint;
use akbuzat_core::{
    crypto::encode_hex_key,
    rpc::{Reply, SECRETS_UNAVAILABLE},
    Result,
};
use keyring::{Entry, Error};
use ring::digest;
use serde_json::Value;
use std::{io::Read, path::Path};

pub fn file_fingerprint(path: &Path) -> Result<String> {
    if !path.is_file() {
        return Err("expected a regular executable".into());
    }
    let mut file = std::fs::File::open(path)?;
    let mut hash = digest::Context::new(&digest::SHA256);
    let mut buf = [0; 32768];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(encode_hex_key(hash.finish().as_ref().try_into().unwrap()))
}

pub struct SecretEntry(Entry);

impl SecretEntry {
    pub fn open(scope: &str, name: &str) -> Option<Self> {
        if !cfg!(any(target_os = "linux", target_os = "macos", windows)) {
            return None;
        }
        let account = fingerprint(format!("{scope}\0{name}").as_bytes());
        Entry::new("akbuzat.app-secret.v1", &account).ok().map(Self)
    }

    pub fn get(&self) -> Reply {
        match self.0.get_password() {
            Ok(value) => Ok(Value::String(value)),
            Err(Error::NoEntry) => Ok(Value::Null),
            Err(_) => Err(SECRETS_UNAVAILABLE),
        }
    }

    pub fn set(&self, value: &str) -> Reply {
        self.0
            .set_password(value)
            .map_err(|_| SECRETS_UNAVAILABLE)?;
        Ok(Value::Bool(true))
    }

    pub fn delete(&self) -> Reply {
        match self.0.delete_credential() {
            Ok(()) => Ok(Value::Bool(true)),
            Err(Error::NoEntry) => Ok(Value::Bool(false)),
            Err(_) => Err(SECRETS_UNAVAILABLE),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keyring::mock::MockCredential;
    #[test]
    fn reads_are_fresh_and_fail_closed() {
        let entry = SecretEntry(Entry::new_with_credential(Box::<MockCredential>::default()));
        assert_eq!(entry.get(), Ok(Value::Null));
        entry.set("one").unwrap();
        assert_eq!(entry.get().unwrap(), "one");
        entry.set("two").unwrap();
        let mock = entry
            .0
            .get_credential()
            .downcast_ref::<MockCredential>()
            .unwrap();
        for error in [
            Error::NoStorageAccess("locked".into()),
            Error::PlatformFailure("denied".into()),
            Error::BadEncoding(vec![255]),
        ] {
            mock.set_error(error);
            assert_eq!(entry.get(), Err(SECRETS_UNAVAILABLE));
            assert_eq!(entry.get().unwrap(), "two");
        }
        assert_eq!(entry.delete().unwrap(), true);
        assert_eq!(entry.delete().unwrap(), false);
        assert_eq!(entry.get(), Ok(Value::Null));
    }
}
