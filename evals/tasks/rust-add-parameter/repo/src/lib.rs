/// `1234` cents as `12.34`.
pub fn format_price(cents: u64) -> String {
    format!("{}.{:02}", cents / 100, cents % 100)
}

pub mod invoice {
    use super::format_price;

    /// A line of an invoice.
    pub fn line(name: &str, cents: u64) -> String {
        format!("{name}: {}", format_price(cents))
    }

    /// The total line.
    pub fn total(lines: &[u64]) -> String {
        format!("Total: {}", format_price(lines.iter().sum()))
    }
}
