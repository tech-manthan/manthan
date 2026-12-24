//! Word helpers.

/// The last space-separated word of `text`.
pub fn last_word(text: &str) -> &str {
    let words: Vec<&str> = text.split(' ').collect();
    words[words.len() - 1]
}

/// The first space-separated word of `text`.
pub fn first_word(text: &str) -> &str {
    text.split(' ').next().unwrap_or("")
}
