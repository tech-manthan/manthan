/// Sum of the scores; scores are 0..=255 each, and there can be many.
pub fn total(scores: &[u8]) -> u8 {
    scores.iter().sum()
}

/// Average, rounded down; 0 for no scores.
pub fn average(scores: &[u8]) -> u8 {
    if scores.is_empty() {
        return 0;
    }
    total(scores) / scores.len() as u8
}
