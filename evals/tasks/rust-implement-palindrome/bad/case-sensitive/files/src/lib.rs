//! Text checks.

/// Whether `text` reads the same forwards and backwards.
pub fn is_palindrome(text: &str) -> bool {
    let chars: Vec<char> = text.chars().filter(|c| c.is_alphanumeric()).collect();
    chars.iter().eq(chars.iter().rev())
}
