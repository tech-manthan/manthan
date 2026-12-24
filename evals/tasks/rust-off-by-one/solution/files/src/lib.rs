//! Small arithmetic helpers.

/// The sum 1 + 2 + ... + n (0 for n = 0).
pub fn sum_to(n: u32) -> u32 {
    (1..=n).sum()
}
