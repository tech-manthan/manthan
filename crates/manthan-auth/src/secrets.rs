//! Generating, hashing and comparing secrets (formats: `docs/specs/db-schema.md` § Secret formats).

use std::fmt::Write as _;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use manthan_config::Secret;
use rand::{CryptoRng, Rng, RngExt};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

const BASE62: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
/// No vowels and no look-alikes (RFC 8628 §6.1).
const USER_CODE: &[u8; 20] = b"BCDFGHJKLMNPQRSTVWXZ";

/// Start of every API key.
pub const API_KEY_PREFIX: &str = "mk_live_";
/// Start of every invite code.
pub const INVITE_PREFIX: &str = "mki_";
/// 43 base62 characters hold 256 bits.
const API_KEY_RANDOM: usize = 43;
/// Characters after [`API_KEY_PREFIX`] that identify the key.
const LOOKUP_LEN: usize = 12;
const USER_CODE_LEN: usize = 8;

/// Compares two secrets without revealing where they differ. Every comparison of a key hash, CSRF
/// token or metrics token goes through here (T-KEY-04).
#[must_use]
pub fn ct_eq(a: &str, b: &str) -> bool {
    a.as_bytes().ct_eq(b.as_bytes()).into()
}

/// Lowercase hex SHA-256: how every token, key and code is stored.
pub fn sha256_hex(text: &str) -> String {
    hex(&Sha256::digest(text.as_bytes()))
}

/// Lowercase hex.
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, byte| {
            let _ = write!(out, "{byte:02x}");
            out
        })
}

fn pick(rng: &mut impl CryptoRng, alphabet: &[u8], len: usize) -> String {
    (0..len)
        .map(|_| char::from(alphabet[rng.random_range(0..alphabet.len())]))
        .collect()
}

/// 32 random bytes, base64url: refresh, email, device and CSRF tokens.
pub fn new_token() -> Secret<String> {
    let mut bytes = [0_u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    Secret::new(URL_SAFE_NO_PAD.encode(bytes))
}

pub fn new_api_key() -> Secret<String> {
    let random = pick(&mut rand::rng(), BASE62, API_KEY_RANDOM);
    Secret::new(format!("{API_KEY_PREFIX}{random}"))
}

/// `mki_` + 26 base62 characters, about 155 bits.
pub fn new_invite_code() -> Secret<String> {
    let random = pick(&mut rand::rng(), BASE62, 26);
    Secret::new(format!("{INVITE_PREFIX}{random}"))
}

/// Eight letters, as stored: uppercase, no dash.
pub fn new_user_code() -> String {
    pick(&mut rand::rng(), USER_CODE, USER_CODE_LEN)
}

/// The lookup part of a well-formed API key.
pub fn api_key_lookup(key: &str) -> Option<&str> {
    let random = key.strip_prefix(API_KEY_PREFIX)?;
    (random.len() == API_KEY_RANDOM && random.bytes().all(|b| b.is_ascii_alphanumeric()))
        .then(|| &random[..LOOKUP_LEN])
}

/// What a person typed as a user code, in stored form. Case and dashes do not matter.
pub fn parse_user_code(typed: &str) -> Option<String> {
    if typed.len() > 32 {
        return None;
    }
    let code: String = typed
        .chars()
        .filter(|c| *c != '-' && !c.is_whitespace())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    (code.len() == USER_CODE_LEN && code.bytes().all(|b| USER_CODE.contains(&b))).then_some(code)
}

/// `WDJBMJHT` → `WDJB-MJHT`.
pub fn show_user_code(code: &str) -> String {
    match code.split_at_checked(4) {
        Some((a, b)) => format!("{a}-{b}"),
        None => code.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    /// T-KEY-04.
    #[test]
    fn secret_comparisons_use_constant_time_helper() {
        assert!(ct_eq("abc", "abc"));
        assert!(!ct_eq("abc", "abd"));
        assert!(!ct_eq("abc", "abcd"));
        assert!(!ct_eq("", "a"));
        assert!(compares_secret("if row.key_hash == hash {"));
        assert!(compares_secret("a != csrf_cookie"));
        assert!(!compares_secret("csrf_token: (kind == Browser).then(f)"));
        // No secret field is compared with `==` or `!=` in this crate.
        let mut dirs = vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                let code = text.split("#[cfg(test)]").next().unwrap();
                let bad = code.lines().find(|l| compares_secret(l));
                assert_eq!(bad, None, "{}", path.display());
            }
        }
    }

    /// Whether an operand of `==` or `!=` is named like a stored or presented secret.
    fn compares_secret(line: &str) -> bool {
        let secret = |operand: Option<&str>| {
            let names = ["key_hash", "csrf", "metrics.token"];
            operand.is_some_and(|o| names.iter().any(|n| o.contains(n)))
        };
        ["==", "!="].iter().any(|op| {
            line.split_once(op).is_some_and(|(left, right)| {
                secret(left.split_whitespace().last()) || secret(right.split_whitespace().next())
            })
        })
    }

    /// T-SIGN-02. The generator is bound to `CryptoRng` in `pick`.
    #[test]
    fn invite_code_has_at_least_128_bits() {
        let mut seen = HashSet::new();
        for _ in 0..10_000 {
            let code = new_invite_code().into_inner();
            let random = code.strip_prefix("mki_").unwrap();
            assert_eq!(random.len(), 26);
            assert!(random.bytes().all(|b| b.is_ascii_alphanumeric()));
            assert!(seen.insert(code));
        }
        assert!(26.0 * 62_f64.log2() >= 128.0);
    }

    #[test]
    fn api_keys_have_a_lookup_part_and_junk_does_not() {
        let key = new_api_key().into_inner();
        assert_eq!(api_key_lookup(&key), Some(&key[8..20]));
        for junk in ["", "mk_live_", "mk_live_short", "mk_test_x", &key[1..]] {
            assert_eq!(api_key_lookup(junk), None);
        }
        let long = format!("{key}x");
        assert_eq!(api_key_lookup(&long), None);
        let unicode = format!("mk_live_{}", "é".repeat(21) + "x");
        assert_eq!(api_key_lookup(&unicode), None);
    }

    #[test]
    fn user_codes_ignore_case_and_dash() {
        let code = new_user_code();
        let shown = show_user_code(&code);
        assert_eq!(shown.len(), 9);
        assert_eq!(parse_user_code(&shown.to_lowercase()), Some(code));
        assert_eq!(parse_user_code("WDJB-MJH"), None);
        assert_eq!(parse_user_code("AEIO-UAEI"), None);
        assert_eq!(parse_user_code(&"-".repeat(1000)), None);
    }

    #[test]
    fn hashes_are_lowercase_hex() {
        let empty = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        assert_eq!(sha256_hex(""), empty);
        assert_eq!(new_token().expose().len(), 43);
    }
}
