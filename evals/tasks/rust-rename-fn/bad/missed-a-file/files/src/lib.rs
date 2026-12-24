//! Prices in cents.

pub mod report;

/// Sum of all prices.
pub fn compute_total(prices: &[u32]) -> u32 {
    prices.iter().sum()
}
