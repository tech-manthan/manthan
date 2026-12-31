use crate::pricing::line_total;
use crate::Item;

/// `sku x quantity = cents` lines.
pub fn lines(items: &[Item]) -> Vec<String> {
    items
        .iter()
        .map(|i| format!("{} x{} = {}", i.sku, i.quantity, line_total(i)))
        .collect()
}
