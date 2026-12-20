//! Checks on text that people type: email addresses and free-text fields.

use manthan_protocol::error::ErrorCode;
use manthan_protocol::time::UnixMillis;

use crate::AuthError;

/// A syntactically valid address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Email {
    /// As typed, trimmed.
    pub shown: String,
    /// Lowercase: the identity.
    pub normalized: String,
}

impl Email {
    /// Only ASCII addresses are accepted (internationalised domains in their `xn--` form), so
    /// lowercase text is already NFC and look-alike letters cannot imitate another account.
    pub fn parse(text: &str) -> Result<Self, AuthError> {
        let shown = text.trim();
        let valid = shown.len() <= 254
            && shown
                .rsplit_once('@')
                .is_some_and(|(local, domain)| valid_local(local) && valid_domain(domain));
        if !valid {
            return Err(AuthError::new(ErrorCode::InvalidEmail).param("email"));
        }
        Ok(Self {
            shown: shown.to_owned(),
            normalized: shown.to_ascii_lowercase(),
        })
    }

    pub fn domain(&self) -> &str {
        self.normalized.rsplit_once('@').map_or("", |(_, d)| d)
    }
}

fn valid_local(local: &str) -> bool {
    let atom = |part: &str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-/=?^_`{|}~".contains(&b))
    };
    local.len() <= 64 && local.split('.').all(atom)
}

fn valid_domain(domain: &str) -> bool {
    let label = |l: &str| {
        (1..=63).contains(&l.len())
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    };
    domain.contains('.') && domain.split('.').all(label)
}

/// Trims a free-text field; refuses control and bidi characters and over-long text (GAP-22).
pub fn free_text(text: &str, max_chars: usize, param: &'static str) -> Result<String, AuthError> {
    let text = text.trim();
    let bidi = |c| matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
    if text.chars().any(|c| c.is_control() || bidi(c)) || text.chars().count() > max_chars {
        return Err(AuthError::new(ErrorCode::InvalidBody).param(param));
    }
    Ok(text.to_owned())
}

/// At most `max` bytes, cut at a character boundary. For header values that are stored.
pub fn clip(text: &str, max: usize) -> String {
    text[..text.floor_char_boundary(max)].to_owned()
}

/// `2026-12-19 08:00 UTC`, for mails.
pub fn utc(t: UnixMillis) -> String {
    let secs = t.as_secs();
    let (days, rest) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil date from a day count; the year starts in March, so leap days come last.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let (hour, minute) = (rest / 3600, rest % 3600 / 60);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02} UTC")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emails_are_checked_and_normalized() {
        let email = Email::parse("  Asha.K+x@Example.TEST ").unwrap();
        assert_eq!(email.shown, "Asha.K+x@Example.TEST");
        assert_eq!(email.normalized, "asha.k+x@example.test");
        assert_eq!(email.domain(), "example.test");
        for bad in [
            "",
            "a",
            "@x.test",
            "a@",
            "a@x",
            "a@@x.test",
            "a b@x.test",
            "a@x..test",
            "a@-x.test",
            ".a@x.test",
            "a@x.test\r\nBcc: b@x.test",
            "a\u{430}@x.test",
            "a@x.test,b@x.test",
        ] {
            assert!(Email::parse(bad).is_err(), "{bad:?}");
        }
        assert!(Email::parse(&format!("{}@x.test", "a".repeat(65))).is_err());
    }

    #[test]
    fn free_text_is_trimmed_and_bounded() {
        assert_eq!(free_text(" Asha ", 100, "x").unwrap(), "Asha");
        assert!(free_text("a\u{202E}b", 100, "x").is_err());
        assert!(free_text("a\u{85}b", 100, "x").is_err());
        assert!(free_text("éé", 2, "x").is_ok());
        assert!(free_text("ééé", 2, "x").is_err());
        assert_eq!(clip("éé", 3), "é");
    }

    #[test]
    fn dates_are_readable() {
        assert_eq!(utc(UnixMillis(0)), "1970-01-01 00:00 UTC");
        assert_eq!(utc(UnixMillis(951_827_696_000)), "2000-02-29 12:34 UTC");
        assert_eq!(utc(UnixMillis(1_797_638_400_000)), "2026-12-19 00:00 UTC");
    }
}
