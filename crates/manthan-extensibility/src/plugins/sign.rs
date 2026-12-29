//! Plugin signatures: the tree digest of a plugin folder, signing it with an Ed25519 key, and
//! checking `plugin.sig` against the trusted keys.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use ed25519_dalek::pkcs8::{DecodePrivateKey as _, EncodePrivateKey as _};
use ed25519_dalek::{Signature, Signer as _, SigningKey, VerifyingKey};
use sha2::{Digest as _, Sha256};

use super::{PluginSignature, tree_digest};
use crate::ExtensionError;

/// `.manthan-plugin/plugin.sig`, relative to the plugin root.
pub const SIGNATURE_FILE: &str = ".manthan-plugin/plugin.sig";

/// Most files in a plugin.
pub const MAX_FILES: usize = 10_000;

/// Most bytes in all of a plugin's files.
pub const MAX_TOTAL_BYTES: u64 = 256 * 1024 * 1024;

fn invalid(path: &Path, message: impl Into<String>) -> ExtensionError {
    ExtensionError::Invalid {
        path: path.to_owned(),
        message: message.into(),
    }
}

/// SHA-256 of every regular file below `root`, by relative path with `/` separators, without
/// `.manthan-plugin/plugin.sig` and anything under `.git/`. A symlink anywhere is an error.
pub fn digest_files(root: &Path) -> Result<BTreeMap<String, [u8; 32]>, ExtensionError> {
    let mut out = BTreeMap::new();
    let mut total = 0_u64;
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = std::fs::read_dir(&dir).map_err(|e| crate::io_error(&dir, &e))?;
        for entry in entries {
            let entry = entry.map_err(|e| crate::io_error(&dir, &e))?;
            let path = entry.path();
            let meta = std::fs::symlink_metadata(&path).map_err(|e| crate::io_error(&path, &e))?;
            let rel = relative(root, &path)?;
            if meta.file_type().is_symlink() {
                return Err(invalid(&path, "plugins may not contain symbolic links"));
            }
            if meta.is_dir() {
                if rel != ".git" {
                    stack.push(path);
                }
                continue;
            }
            if !meta.is_file() {
                return Err(invalid(
                    &path,
                    "plugins may contain only regular files and folders",
                ));
            }
            if rel == SIGNATURE_FILE {
                continue;
            }
            total += meta.len();
            if out.len() >= MAX_FILES || total > MAX_TOTAL_BYTES {
                return Err(invalid(
                    root,
                    format!(
                        "the plugin is larger than {MAX_FILES} files or {MAX_TOTAL_BYTES} bytes"
                    ),
                ));
            }
            let bytes = std::fs::read(&path).map_err(|e| crate::io_error(&path, &e))?;
            out.insert(rel, Sha256::digest(&bytes).into());
        }
    }
    Ok(out)
}

fn relative(root: &Path, path: &Path) -> Result<String, ExtensionError> {
    let rel = path
        .strip_prefix(root)
        .map_err(|_| invalid(path, "outside the plugin folder"))?;
    let parts: Option<Vec<&str>> = rel.components().map(|c| c.as_os_str().to_str()).collect();
    parts
        .map(|p| p.join("/"))
        .ok_or_else(|| invalid(path, "file names must be UTF-8"))
}

/// The digest text of the plugin at `root` ([`tree_digest`]).
pub fn digest_text(root: &Path) -> Result<String, ExtensionError> {
    digest_files(root).map(|files| tree_digest(&files))
}

/// Lower-case hex SHA-256 of `text` (the marketplace's `sha256` field).
#[must_use]
pub fn sha256_hex(text: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(64);
    for b in Sha256::digest(text.as_bytes()) {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// A new signing key as PKCS#8 PEM, with its public key in base64.
pub fn generate_key() -> Result<(String, String), ExtensionError> {
    use rand::Rng as _;
    let mut seed = [0_u8; 32];
    rand::rng().fill_bytes(&mut seed);
    let key = SigningKey::from_bytes(&seed);
    let pem = key
        .to_pkcs8_pem(ed25519_dalek::pkcs8::spki::der::pem::LineEnding::LF)
        .map_err(|e| invalid(Path::new("key"), format!("cannot encode the key: {e}")))?;
    Ok((pem.to_string(), public_key(&key)))
}

/// The base64 public key of `key`.
#[must_use]
pub fn public_key(key: &SigningKey) -> String {
    B64.encode(key.verifying_key().as_bytes())
}

/// Reads a PKCS#8 PEM signing key.
pub fn read_key(path: &Path) -> Result<SigningKey, ExtensionError> {
    let pem = crate::read_text(path)?;
    SigningKey::from_pkcs8_pem(&pem)
        .map_err(|_| invalid(path, "not an Ed25519 private key in PKCS#8 PEM form"))
}

/// Signs the plugin at `root` and writes its `plugin.sig`.
pub fn sign(root: &Path, key: &SigningKey) -> Result<PluginSignature, ExtensionError> {
    let text = digest_text(root)?;
    let signature = PluginSignature {
        key: public_key(key),
        signature: B64.encode(key.sign(text.as_bytes()).to_bytes()),
    };
    let path = root.join(SIGNATURE_FILE);
    let json =
        serde_json::to_string_pretty(&signature).map_err(|e| invalid(&path, e.to_string()))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| crate::io_error(parent, &e))?;
    }
    std::fs::write(&path, format!("{json}\n")).map_err(|e| crate::io_error(&path, &e))?;
    Ok(signature)
}

/// What [`verify`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verified {
    /// The signing key (base64), one of the trusted keys.
    pub key: String,
    /// SHA-256 of the digest text.
    pub sha256: String,
}

fn decode_key(text: &str) -> Option<VerifyingKey> {
    let bytes: [u8; 32] = B64.decode(text.trim()).ok()?.try_into().ok()?;
    VerifyingKey::from_bytes(&bytes).ok()
}

/// Checks `plugin.sig` of the plugin at `root`: the key must be one of `trusted_keys` and the
/// signature must verify over the digest. `plugin` names it in errors.
pub fn verify(
    root: &Path,
    plugin: &str,
    trusted_keys: &[String],
) -> Result<Verified, ExtensionError> {
    let fail = |message: String| ExtensionError::Signature {
        plugin: plugin.to_owned(),
        message,
    };
    let path = root.join(SIGNATURE_FILE);
    if !path.is_file() {
        return Err(fail(format!(
            "it is not signed (no {SIGNATURE_FILE}); plugins.require_signature is on"
        )));
    }
    let sig: PluginSignature = serde_json::from_str(&crate::read_text(&path)?)
        .map_err(|e| fail(format!("{SIGNATURE_FILE} is not valid: {e}")))?;
    let key = decode_key(&sig.key)
        .ok_or_else(|| fail("the key in plugin.sig is not an Ed25519 public key".to_owned()))?;
    let trusted = trusted_keys
        .iter()
        .filter_map(|k| decode_key(k))
        .any(|k| k == key);
    if !trusted {
        return Err(fail(format!(
            "it is signed by key {}, which is not in plugins.trusted_keys",
            sig.key.trim()
        )));
    }
    let bytes: [u8; 64] = B64
        .decode(sig.signature.trim())
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| fail("the signature in plugin.sig is not 64 bytes of base64".to_owned()))?;
    let text = digest_text(root)?;
    key.verify_strict(text.as_bytes(), &Signature::from_bytes(&bytes))
        .map_err(|_| {
            fail("the signature does not match its files (changed after signing?)".to_owned())
        })?;
    Ok(Verified {
        key: sig.key.trim().to_owned(),
        sha256: sha256_hex(&text),
    })
}
