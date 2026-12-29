/// `1234` cents in `EUR` as `12.34 EUR`.
pub fn format_price(cents: u64, currency: &str) -> String {
    format!("{}.{:02} {currency}", cents / 100, cents % 100)
}

pub mod invoice {
    use super::format_price;

    /// A line of an invoice.
    pub fn line(name: &str, cents: u64, currency: &str) -> String {
        format!("{name}: {}", format_price(cents, currency))
    }

    /// The total line.
    pub fn total(lines: &[u64], currency: &str) -> String {
        format!("Total: {}", format_price(lines.iter().sum(), currency))
    }
}
