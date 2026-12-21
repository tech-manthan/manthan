//! Offline check of new passwords against common breached ones (R4-4).

use std::collections::HashSet;
use std::sync::LazyLock;

static COMMON: LazyLock<HashSet<&str>> = LazyLock::new(|| {
    include_str!("common-passwords.txt")
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect()
});

/// Digits and symbols around a common word that still count as that word (`Dragon2024!`).
const MAX_PADDING: usize = 6;

/// Whether an attacker's first few million guesses would contain this password.
pub fn is_common(password: &str) -> bool {
    let lower = password.to_lowercase();
    let known = |p: &str| COMMON.contains(p) || COMMON.contains(unleet(p).as_str());
    let core = lower.trim_matches(|c: char| !c.is_alphabetic());
    let padding = lower.chars().count() - core.chars().count();
    known(&lower) || is_pattern(&lower) || (padding <= MAX_PADDING && known(core))
}

/// Undoes the usual swaps: `p@ssw0rd` → `password`.
fn unleet(text: &str) -> String {
    let swap = |c| match c {
        '0' => 'o',
        '1' | '!' => 'i',
        '3' => 'e',
        '4' | '@' => 'a',
        '5' | '$' => 's',
        '7' => 't',
        other => other,
    };
    text.chars().map(swap).collect()
}

/// One or two distinct characters, a counting run, or a short unit repeated.
fn is_pattern(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    let distinct: HashSet<char> = chars.iter().copied().collect();
    let run = |step: i64| {
        let code = |c: char| i64::from(u32::from(c));
        chars.windows(2).all(|w| code(w[1]) - code(w[0]) == step)
    };
    let repeats = (1..=4)
        .any(|n| chars.len() >= 2 * n && chars.iter().skip(n).eq(chars[..chars.len() - n].iter()));
    distinct.len() <= 2 || run(1) || run(-1) || repeats
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_passwords_and_their_disguises_are_found() {
        for weak in [
            "password",
            "Password1",
            "P@ssw0rd1!",
            "Dragon2024!",
            "qwertyuiop",
            "1q2w3e4r",
            "12345678",
            "87654321",
            "aaaaaaaa",
            "abcdefgh",
            "12121212",
            "abcabcabc",
            "!!iloveyou",
        ] {
            assert!(is_common(weak), "{weak}");
        }
    }

    #[test]
    fn ordinary_strong_passwords_pass() {
        for strong in [
            "correct horse battery staple",
            "tram-violet-harbor",
            "xK9#mQ2$vL5p",
            "dragon-8391-teapot",
            "dragon83917465",
            "über-köstlich-42",
        ] {
            assert!(!is_common(strong), "{strong}");
        }
        assert!(COMMON.len() > 400);
    }
}
