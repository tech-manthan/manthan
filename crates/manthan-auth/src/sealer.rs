//! The [`SecretSealer`] of the server: XChaCha20-Poly1305 with keys from `secrets.sealing_key`.
//!
//! Sealed text is `v1:<key id>:<base64url(nonce ‖ ciphertext ‖ tag)>`. The key id is the first 8
//! hex digits of the SHA-256 of the key, so the right key of a rotation list is found without
//! trying each. The context string is the AEAD's associated data: a value copied to another row
//! (another context) does not open.

use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE, URL_SAFE_NO_PAD};
use chacha20poly1305::aead::{Aead as _, KeyInit as _, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use manthan_config::{Secret, SecretsConfig};
use rand::Rng as _;

use crate::identity::{SealError, SecretSealer};

const VERSION: &str = "v1";
const NONCE_LEN: usize = 24;
const KEY_LEN: usize = 32;

/// Why `secrets.sealing_key` cannot be used. Never repeats the key.
#[derive(thiserror::Error, Debug, Clone, PartialEq, Eq)]
#[error("secrets.sealing_key: {0}")]
pub struct SealingKeyError(pub &'static str);

struct Key {
    id: String,
    cipher: XChaCha20Poly1305,
}

/// Seals with the first key, opens with any of them.
pub struct ChaChaSealer {
    keys: Vec<Key>,
}

impl std::fmt::Debug for ChaChaSealer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let ids: Vec<&str> = self.keys.iter().map(|k| k.id.as_str()).collect();
        f.debug_struct("ChaChaSealer").field("keys", &ids).finish()
    }
}

fn decode_key(text: &str) -> Result<[u8; KEY_LEN], SealingKeyError> {
    let bytes = [STANDARD, URL_SAFE]
        .iter()
        .find_map(|engine| engine.decode(text).ok())
        .or_else(|| URL_SAFE_NO_PAD.decode(text.trim_end_matches('=')).ok())
        .ok_or(SealingKeyError("each key must be base64"))?;
    bytes
        .try_into()
        .map_err(|_| SealingKeyError("each key must be 32 bytes"))
}

impl ChaChaSealer {
    /// From the raw keys; the first one seals.
    pub fn new(keys: &[[u8; KEY_LEN]]) -> Result<Self, SealingKeyError> {
        if keys.is_empty() {
            return Err(SealingKeyError("no key"));
        }
        let keys = keys
            .iter()
            .map(|key| {
                let hex = sha256_hex_bytes(key);
                let cipher = XChaCha20Poly1305::new_from_slice(key)
                    .map_err(|_| SealingKeyError("each key must be 32 bytes"))?;
                Ok(Key {
                    id: hex[..8].to_owned(),
                    cipher,
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self { keys })
    }

    /// From the text of `secrets.sealing_key`: base64 keys separated by commas or white space.
    pub fn parse(text: &Secret<String>) -> Result<Self, SealingKeyError> {
        let keys = text
            .expose()
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|part| !part.is_empty())
            .map(decode_key)
            .collect::<Result<Vec<_>, _>>()?;
        Self::new(&keys)
    }

    /// The key id that seals, for `doctor`.
    pub fn sealing_key_id(&self) -> &str {
        &self.keys[0].id
    }
}

fn sha256_hex_bytes(bytes: &[u8]) -> String {
    use sha2::{Digest as _, Sha256};
    use std::fmt::Write as _;
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}

impl SecretSealer for ChaChaSealer {
    fn seal(&self, plain: &[u8], context: &str) -> Result<String, SealError> {
        let key = &self.keys[0];
        let mut nonce = [0_u8; NONCE_LEN];
        rand::rng().fill_bytes(&mut nonce);
        let payload = Payload {
            msg: plain,
            aad: context.as_bytes(),
        };
        let sealed = key
            .cipher
            .encrypt(&XNonce::from(nonce), payload)
            .map_err(|_| SealError::Invalid)?;
        let mut out = nonce.to_vec();
        out.extend_from_slice(&sealed);
        Ok(format!(
            "{VERSION}:{}:{}",
            key.id,
            URL_SAFE_NO_PAD.encode(out)
        ))
    }

    fn open(&self, sealed: &str, context: &str) -> Result<Secret<Vec<u8>>, SealError> {
        let mut parts = sealed.splitn(3, ':');
        let (Some(VERSION), Some(id), Some(body)) = (parts.next(), parts.next(), parts.next())
        else {
            return Err(SealError::Invalid);
        };
        let key = self
            .keys
            .iter()
            .find(|k| k.id == id)
            .ok_or(SealError::Invalid)?;
        let bytes = URL_SAFE_NO_PAD
            .decode(body)
            .map_err(|_| SealError::Invalid)?;
        if bytes.len() < NONCE_LEN {
            return Err(SealError::Invalid);
        }
        let (nonce, ciphertext) = bytes.split_at(NONCE_LEN);
        let nonce: [u8; NONCE_LEN] = nonce.try_into().map_err(|_| SealError::Invalid)?;
        let payload = Payload {
            msg: ciphertext,
            aad: context.as_bytes(),
        };
        key.cipher
            .decrypt(&XNonce::from(nonce), payload)
            .map(Secret::new)
            .map_err(|_| SealError::Invalid)
    }
}

/// Without a key every seal and open fails with [`SealError::NoKey`]; the features that need one
/// stay off.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoSealer;

impl SecretSealer for NoSealer {
    fn seal(&self, _plain: &[u8], _context: &str) -> Result<String, SealError> {
        Err(SealError::NoKey)
    }

    fn open(&self, _sealed: &str, _context: &str) -> Result<Secret<Vec<u8>>, SealError> {
        Err(SealError::NoKey)
    }
}

/// The sealer that `[secrets]` describes: [`ChaChaSealer`] with a key, [`NoSealer`] without.
pub fn sealer_from_config(
    config: &SecretsConfig,
) -> Result<Arc<dyn SecretSealer>, SealingKeyError> {
    match &config.sealing_key {
        Some(key) => Ok(Arc::new(ChaChaSealer::parse(key)?)),
        None => Ok(Arc::new(NoSealer)),
    }
}

/// A new random key in the form `secrets.sealing_key` takes (for `doctor` and the docs).
pub fn new_sealing_key() -> Secret<String> {
    let mut key = [0_u8; KEY_LEN];
    rand::rng().fill_bytes(&mut key);
    Secret::new(STANDARD.encode(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sealer(keys: &[[u8; 32]]) -> ChaChaSealer {
        ChaChaSealer::new(keys).unwrap()
    }

    #[test]
    fn sealed_values_open_only_in_their_context() {
        let s = sealer(&[[7; 32]]);
        let sealed = s.seal(b"client-secret", "idp:abc").unwrap();
        assert!(sealed.starts_with(&format!("v1:{}:", s.sealing_key_id())));
        assert!(!sealed.contains("client-secret"));
        assert_eq!(
            s.open(&sealed, "idp:abc").unwrap().expose(),
            b"client-secret"
        );
        assert_eq!(s.open(&sealed, "idp:other"), Err(SealError::Invalid));
        // Two seals of one value differ (random nonce).
        assert_ne!(sealed, s.seal(b"client-secret", "idp:abc").unwrap());
        // Tampering is caught.
        let mut bad = sealed.clone().into_bytes();
        let last = bad.len() - 2;
        bad[last] = if bad[last] == b'A' { b'B' } else { b'A' };
        let bad = String::from_utf8(bad).unwrap();
        assert_eq!(s.open(&bad, "idp:abc"), Err(SealError::Invalid));
        for junk in ["", "v1", "v2:x:y", "v1:00000000:", "v1:nope:abc"] {
            assert_eq!(s.open(junk, "idp:abc"), Err(SealError::Invalid), "{junk}");
        }
    }

    #[test]
    fn rotation_seals_with_the_first_and_opens_with_any() {
        let old = sealer(&[[1; 32]]);
        let sealed = old.seal(b"x", "c").unwrap();
        let rotated = sealer(&[[2; 32], [1; 32]]);
        assert_eq!(rotated.open(&sealed, "c").unwrap().expose(), b"x");
        let new = rotated.seal(b"y", "c").unwrap();
        assert_eq!(old.open(&new, "c"), Err(SealError::Invalid));
    }

    #[test]
    fn keys_are_read_from_config_text() {
        let a = new_sealing_key();
        let b = URL_SAFE_NO_PAD.encode([9_u8; 32]);
        let text = Secret::new(format!("{}, {b}", a.expose()));
        let s = ChaChaSealer::parse(&text).unwrap();
        assert_eq!(s.keys.len(), 2);
        for bad in ["", "not base64!", "AAAA"] {
            assert!(ChaChaSealer::parse(&Secret::new(bad.to_owned())).is_err());
        }
        let none = sealer_from_config(&SecretsConfig::default()).unwrap();
        assert_eq!(none.seal(b"x", "c"), Err(SealError::NoKey));
        let err = ChaChaSealer::parse(&Secret::new("AAAA".to_owned())).unwrap_err();
        assert!(!err.to_string().contains("AAAA"));
    }
}
