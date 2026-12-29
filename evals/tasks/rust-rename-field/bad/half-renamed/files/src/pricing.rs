use crate::Item;

/// Cents for the whole line, with 10% off from 10 units.
pub fn line_total(item: &Item) -> u64 {
    let gross = u64::from(item.quantity) * item.unit_cents;
    if item.quantity >= 10 { gross * 9 / 10 } else { gross }
}

/// Units over all lines.
pub fn units(items: &[Item]) -> u32 {
    items.iter().map(|i| i.quantity).sum()
}
