//! Text reports.

use crate::compute_total;

/// One line with the total, e.g. `total: 12.50`.
pub fn total_line(prices: &[u32]) -> String {
    let cents = compute_total(prices);
    format!("total: {}.{:02}", cents / 100, cents % 100)
}
