/// Sum of the scores; scores are 0..=255 each, and there can be many.
pub fn total(scores: &[u8]) -> u32 {
    scores.iter().map(|&s| u32::from(s)).sum()
}

/// Average, rounded down; 0 for no scores.
pub fn average(scores: &[u8]) -> u8 {
    if scores.is_empty() {
        return 0;
    }
    (u64::from(total(scores)) / scores.len() as u64) as u8
}
