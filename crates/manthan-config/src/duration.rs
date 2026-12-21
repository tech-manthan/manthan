//! Durations in flag syntax: `<n><unit>` with units `ms`, `s`, `m`, `h`, `d`, combinable
//! (`"1h30m"`). Used by config, flags and API bodies (`docs/specs/flags.md` § Types).

use std::fmt::Write as _;
use std::time::Duration;

use serde::{Deserialize, Deserializer, Serializer};

/// Why a duration string was rejected.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid duration {0:?}: expected <n><unit> with units ms, s, m, h, d, e.g. \"1h30m\"")]
pub struct DurationError(pub String);

/// Parses flag-syntax text. `"0s"` is valid; an empty string or a bare number is not.
pub fn parse_duration(text: &str) -> Result<Duration, DurationError> {
    let err = || DurationError(text.to_owned());
    let mut rest = text.trim();
    if rest.is_empty() {
        return Err(err());
    }
    let mut total: u64 = 0;
    while !rest.is_empty() {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        let value: u64 = rest[..digits].parse().map_err(|_| err())?;
        rest = &rest[digits..];
        let letters = rest.bytes().take_while(u8::is_ascii_alphabetic).count();
        let unit_ms: u64 = match &rest[..letters] {
            "ms" => 1,
            "s" => 1_000,
            "m" => 60_000,
            "h" => 3_600_000,
            "d" => 86_400_000,
            _ => return Err(err()),
        };
        rest = &rest[letters..];
        total = value
            .checked_mul(unit_ms)
            .and_then(|ms| total.checked_add(ms))
            .ok_or_else(err)?;
    }
    Ok(Duration::from_millis(total))
}

/// Canonical flag-syntax text (`90 s` → `"1m30s"`, zero → `"0s"`). Sub-millisecond parts are cut.
pub fn format_duration(d: Duration) -> String {
    let mut ms = d.as_millis();
    if ms == 0 {
        return "0s".to_owned();
    }
    let mut out = String::new();
    for (unit, size) in [
        ("d", 86_400_000),
        ("h", 3_600_000),
        ("m", 60_000),
        ("s", 1_000),
        ("ms", 1),
    ] {
        if ms >= size {
            let _ = write!(out, "{}{unit}", ms / size);
            ms %= size;
        }
    }
    out
}

/// `#[serde(with = "...")]` support: serialize as flag-syntax text.
pub fn serialize<S: Serializer>(d: &Duration, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&format_duration(*d))
}

/// `#[serde(with = "...")]` support: deserialize from flag-syntax text. The message does not repeat
/// the text: in the config it could be a misplaced secret.
pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Duration, D::Error> {
    let text = String::deserialize(deserializer)?;
    parse_duration(&text).map_err(|_| {
        serde::de::Error::custom("must be <n><unit> with units ms, s, m, h, d, e.g. `1h30m`")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_formats() {
        for (text, secs, canonical) in [
            ("15m", 900, "15m"),
            ("1h30m", 5400, "1h30m"),
            ("0s", 0, "0s"),
            ("24h", 86_400, "1d"),
        ] {
            let d = parse_duration(text).unwrap();
            assert_eq!(d, Duration::from_secs(secs));
            assert_eq!(format_duration(d), canonical);
        }
        assert_eq!(parse_duration("250ms").unwrap(), Duration::from_millis(250));
        for bad in [
            "",
            "5",
            "m",
            "-5s",
            "5 m",
            "5x",
            "1.5h",
            "5é",
            "99999999999999999999d",
            "18446744073709551615d",
        ] {
            assert!(parse_duration(bad).is_err(), "{bad}");
        }
    }
}
