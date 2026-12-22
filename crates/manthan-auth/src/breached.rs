//! Offline check of new passwords against common breached ones (R4-4).
//!
//! Two bundled lists, both lowercase: the handwritten stems in `common-passwords.txt`, and the
//! 100,000 most common passwords of the xato.net ten-million-password set as published in SecLists
//! (`passwords/`, provenance and licence in `passwords/NOTICE.md`). The second is stored sorted, one
//! per line, and searched in place: the index built on first use holds one `u32` offset per entry
//! (about 380 KB), and nothing is copied out of the binary.

use std::collections::HashSet;
use std::sync::LazyLock;

static COMMON: LazyLock<HashSet<&str>> = LazyLock::new(|| {
    include_str!("common-passwords.txt")
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect()
});

/// The xato.net list: lowercase, sorted by byte, no duplicates, one per line, ending in `\n`.
const BREACHED: &str = include_str!("passwords/xato-net-100k.txt");

/// Where each entry of [`BREACHED`] starts.
static BREACHED_STARTS: LazyLock<Vec<u32>> = LazyLock::new(|| {
    let ends = BREACHED.match_indices('\n').map(|(i, _)| i + 1);
    std::iter::once(0)
        .chain(ends)
        .filter(|&i| i < BREACHED.len())
        .map(|i| u32::try_from(i).expect("the list is smaller than 4 GiB"))
        .collect()
});

/// The entry of [`BREACHED`] that starts at byte `start`.
fn breached_entry(start: u32) -> &'static str {
    let rest = &BREACHED[start as usize..];
    rest.split_once('\n').map_or(rest, |(line, _)| line)
}

/// Whether `word` (already lowercase) is in one of the bundled lists.
fn listed(word: &str) -> bool {
    COMMON.contains(word)
        || BREACHED_STARTS
            .binary_search_by(|&start| breached_entry(start).cmp(word))
            .is_ok()
}

/// Digits and symbols around a common word that still count as that word (`Dragon2024!`).
const MAX_PADDING: usize = 6;

/// Whether an attacker's first few million guesses would contain this password.
pub fn is_common(password: &str) -> bool {
    let lower = password.to_lowercase();
    let known = |p: &str| listed(p) || listed(&unleet(p));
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

    #[test]
    fn passwords_only_the_large_list_knows_are_found() {
        for weak in [
            "ybrbnbyf",
            "nikitina",
            "gottlieb",
            "cruisers",
            "amadeusptfcor",
            "Seaside1",
        ] {
            let old = |p: &str| COMMON.contains(p) || COMMON.contains(unleet(p).as_str());
            assert!(
                !old(&weak.to_lowercase()),
                "{weak} was already in the handwritten list"
            );
            assert!(is_common(weak), "{weak}");
        }
        // Disguises apply to the large list too.
        assert!(is_common("Gottlieb2024!"));
        assert!(is_common("CRUI5ER5"));
    }

    #[test]
    fn the_large_list_is_sorted_lowercase_and_complete() {
        assert!(BREACHED.ends_with('\n'));
        let entries: Vec<&str> = BREACHED_STARTS.iter().map(|&s| breached_entry(s)).collect();
        assert_eq!(entries.len(), 96_516);
        assert!(entries.windows(2).all(|w| w[0] < w[1]), "sorted and unique");
        for entry in &entries {
            assert!(!entry.is_empty() && entry.trim() == *entry);
            assert_eq!(entry.to_lowercase(), *entry);
        }
        assert_eq!(entries.first(), Some(&"!qaz1qaz"));
        assert!(listed(entries[0]) && listed(entries[entries.len() - 1]));
        assert!(!listed("") && !listed("zzzzzzzzzzzzzzzzzzzz~"));
    }

    /// `cargo test --release -p manthan-auth --lib breached::tests::measure -- --ignored --nocapture`
    #[test]
    #[ignore = "measurement"]
    fn measure() {
        let t = std::time::Instant::now();
        let _ = BREACHED_STARTS.len();
        eprintln!("index: {:?}", t.elapsed());
        let words = [
            "correct horse battery staple",
            "Dragon2024!",
            "xK9#mQ2$vL5p",
            "tram-violet-harbor",
        ];
        let n: u32 = 100_000;
        let t = std::time::Instant::now();
        for word in words.iter().cycle().take(n as usize) {
            std::hint::black_box(is_common(std::hint::black_box(word)));
        }
        eprintln!("is_common: {:?} each", t.elapsed() / n);
    }
}
