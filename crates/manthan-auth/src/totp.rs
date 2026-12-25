//! Authenticator-app codes (RFC 6238 over RFC 4226: HMAC-SHA1, 6 digits, 30 s steps, one step of
//! clock drift either way) and recovery codes.

use aws_lc_rs::hmac;
use manthan_config::Secret;
use rand::{Rng as _, RngExt as _};

/// Seconds per code.
pub const PERIOD: u64 = 30;
/// Digits per code.
pub const DIGITS: u32 = 6;
/// Bytes of a new secret (160 bits, as RFC 4226 recommends).
const SECRET_BYTES: usize = 20;
const BASE32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// RFC 4648 base32 without padding, as authenticator apps expect.
#[must_use]
pub fn base32_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(5) * 8);
    let (mut buffer, mut bits) = (0_u32, 0_u32);
    for &byte in bytes {
        buffer = (buffer << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(char::from(BASE32[((buffer >> bits) & 31) as usize]));
        }
    }
    if bits > 0 {
        out.push(char::from(BASE32[((buffer << (5 - bits)) & 31) as usize]));
    }
    out
}

/// Reads base32 in any case, ignoring spaces, dashes and padding. `None` for other characters.
#[must_use]
pub fn base32_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 5 / 8);
    let (mut buffer, mut bits) = (0_u32, 0_u32);
    for c in text.chars().filter(|c| !matches!(c, ' ' | '-' | '=')) {
        let upper = c.to_ascii_uppercase();
        let value = BASE32.iter().position(|&b| char::from(b) == upper)?;
        buffer = (buffer << 5) | u32::try_from(value).ok()?;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push(u8::try_from((buffer >> bits) & 0xff).ok()?);
        }
    }
    Some(out)
}

/// A new random secret.
pub fn new_secret() -> Secret<Vec<u8>> {
    let mut bytes = vec![0_u8; SECRET_BYTES];
    rand::rng().fill_bytes(&mut bytes);
    Secret::new(bytes)
}

/// The 30-second step that `unix_secs` falls in.
#[must_use]
pub const fn step_at(unix_secs: u64) -> u64 {
    unix_secs / PERIOD
}

/// The code of one step (RFC 4226 § 5.3, dynamic truncation).
#[must_use]
pub fn code_at(secret: &[u8], step: u64) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, secret);
    let tag = hmac::sign(&key, &step.to_be_bytes());
    let digest = tag.as_ref();
    let offset = usize::from(digest[digest.len() - 1] & 0x0f);
    let word = u32::from_be_bytes([
        digest[offset] & 0x7f,
        digest[offset + 1],
        digest[offset + 2],
        digest[offset + 3],
    ]);
    format!("{:06}", word % 10_u32.pow(DIGITS))
}

/// The step whose code `typed` is, within one step of `unix_secs`. Spaces are ignored. The
/// caller still has to refuse steps it has accepted before.
#[must_use]
pub fn verify(secret: &[u8], typed: &str, unix_secs: u64) -> Option<u64> {
    let typed: String = typed.chars().filter(|c| !c.is_whitespace()).collect();
    if typed.len() != DIGITS as usize || !typed.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let now = step_at(unix_secs);
    // Every candidate is computed, so the time taken does not tell which one matched.
    let mut found = None;
    for step in [now.saturating_sub(1), now, now + 1] {
        if crate::ct_eq(&code_at(secret, step), &typed) && found.is_none() {
            found = Some(step);
        }
    }
    found
}

/// `otpauth://totp/<issuer>:<account>?secret=...&issuer=...&algorithm=SHA1&digits=6&period=30`.
#[must_use]
pub fn otpauth_uri(issuer: &str, account: &str, secret_base32: &str) -> String {
    let label = format!("{issuer}:{account}");
    let mut url = url::Url::parse("otpauth://totp/").unwrap_or_else(|_| unreachable!());
    url.path_segments_mut()
        .map(|mut p| {
            p.clear().push(&label);
        })
        .unwrap_or_default();
    url.query_pairs_mut()
        .append_pair("secret", secret_base32)
        .append_pair("issuer", issuer)
        .append_pair("algorithm", "SHA1")
        .append_pair("digits", &DIGITS.to_string())
        .append_pair("period", &PERIOD.to_string());
    url.to_string()
}

/// A recovery code: three groups of four base32 characters, lowercase (`abcd-efgh-ijkl`, 60 bits).
pub fn new_recovery_code() -> Secret<String> {
    let mut rng = rand::rng();
    let mut out = String::with_capacity(14);
    for group in 0..3 {
        if group > 0 {
            out.push('-');
        }
        for _ in 0..4 {
            let i = rng.random_range(0..BASE32.len());
            out.push(char::from(BASE32[i].to_ascii_lowercase()));
        }
    }
    Secret::new(out)
}

/// What a typed recovery code is stored as: lowercase, no dashes or spaces.
#[must_use]
pub fn normalize_recovery_code(typed: &str) -> String {
    typed
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Lowercase hex SHA-256 of a normalised recovery code.
#[must_use]
pub fn recovery_code_hash(typed: &str) -> String {
    crate::secrets::sha256_hex(&normalize_recovery_code(typed))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 6238 appendix B, SHA-1, truncated to 6 digits.
    #[test]
    fn matches_the_rfc_test_vectors() {
        let secret = b"12345678901234567890";
        for (time, code) in [
            (59, "287082"),
            (1_111_111_109, "081804"),
            (1_111_111_111, "050471"),
            (1_234_567_890, "005924"),
            (2_000_000_000, "279037"),
            (20_000_000_000, "353130"),
        ] {
            assert_eq!(code_at(secret, step_at(time)), code, "{time}");
        }
    }

    #[test]
    fn verify_allows_one_step_of_drift() {
        let secret = b"12345678901234567890";
        let now = 1_234_567_890;
        let step = step_at(now);
        assert_eq!(verify(secret, &code_at(secret, step), now), Some(step));
        assert_eq!(
            verify(secret, &code_at(secret, step - 1), now),
            Some(step - 1)
        );
        assert_eq!(
            verify(secret, &code_at(secret, step + 1), now),
            Some(step + 1)
        );
        assert_eq!(verify(secret, &code_at(secret, step + 2), now), None);
        let spaced = code_at(secret, step);
        let spaced = format!("{} {}", &spaced[..3], &spaced[3..]);
        assert_eq!(verify(secret, &spaced, now), Some(step));
        for junk in ["", "12345", "1234567", "abcdef"] {
            assert_eq!(verify(secret, junk, now), None);
        }
    }

    #[test]
    fn base32_round_trips() {
        for bytes in [&b""[..], b"f", b"fo", b"foo", b"foob", b"fooba", b"foobar"] {
            let text = base32_encode(bytes);
            assert_eq!(base32_decode(&text).unwrap(), bytes);
            assert_eq!(base32_decode(&text.to_lowercase()).unwrap(), bytes);
        }
        assert_eq!(base32_encode(b"foobar"), "MZXW6YTBOI");
        assert_eq!(base32_decode("MZXW 6YTB OI======").unwrap(), b"foobar");
        assert!(base32_decode("not base32!").is_none());
        assert_eq!(new_secret().expose().len(), 20);
    }

    #[test]
    fn otpauth_uri_names_the_issuer_and_account() {
        let uri = otpauth_uri("Manthan", "ada@example.test", "MZXW6YTBOI");
        assert!(
            uri.starts_with("otpauth://totp/Manthan:ada@example.test?secret=MZXW6YTBOI"),
            "{uri}"
        );
        assert!(uri.contains("issuer=Manthan") && uri.contains("period=30"));
        let spaced = otpauth_uri("My Server", "a b", "X");
        assert!(!spaced.contains(' '), "{spaced}");
    }

    #[test]
    fn recovery_codes_have_three_groups_and_normalise() {
        let code = new_recovery_code();
        let code = code.expose();
        assert_eq!(code.len(), 14);
        assert_eq!(code.split('-').count(), 3);
        assert_eq!(
            recovery_code_hash(code),
            recovery_code_hash(&code.to_uppercase().replace('-', " "))
        );
    }
}
