//! Cryptographic helpers: random tokens, constant-time comparison, X25519 keys, and Noise KK builder.

use crate::Result;
use std::fmt::Write as _;

pub type Key = [u8; 32];

pub const NOISE_PATTERN: &str = "Noise_KK_25519_ChaChaPoly_BLAKE2s";
pub const NOISE_PROLOGUE: &[u8] = b"akbuzat/rpc/v1";

pub fn token() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes)?;
    Ok(encode_hex_key(&bytes))
}

pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn noise_builder<'a>() -> snow::Builder<'a> {
    snow::Builder::new(NOISE_PATTERN.parse().expect("valid noise pattern")).prologue(NOISE_PROLOGUE)
}

pub fn generate_keypair() -> Result<(Key, Key)> {
    let keys = noise_builder().generate_keypair()?;
    Ok((
        keys.private
            .try_into()
            .map_err(|_| "invalid generated private key length")?,
        keys.public
            .try_into()
            .map_err(|_| "invalid generated public key length")?,
    ))
}

pub fn derive_public_key(private: Key) -> Key {
    curve25519_dalek::montgomery::MontgomeryPoint::mul_base_clamped(private).to_bytes()
}

pub fn decode_hex_key(s: &str) -> Result<Key> {
    if s.len() != 64 || !s.is_ascii() {
        return Err("expected 64 hex digits".into());
    }
    let mut key = [0u8; 32];
    for (i, b) in key.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16)?;
    }
    Ok(key)
}

pub fn encode_hex_key(key: &Key) -> String {
    let mut out = String::with_capacity(64);
    for b in key {
        let _ = write!(out, "{b:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_time_compare() {
        assert!(ct_eq(b"secret", b"secret"));
        assert!(!ct_eq(b"secret", b"secrex"));
        assert!(!ct_eq(b"secret", b"short"));
    }

    #[test]
    fn hex_key_roundtrip() {
        let (private, public) = generate_keypair().unwrap();
        assert_eq!(derive_public_key(private), public);
        let hex = encode_hex_key(&public);
        assert_eq!(decode_hex_key(&hex).unwrap(), public);
    }
}
