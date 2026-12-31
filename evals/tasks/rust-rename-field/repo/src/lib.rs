pub mod pricing;
pub mod report;

/// A line of an order.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub sku: String,
    pub qty: u32,
    pub unit_cents: u64,
}

impl Item {
    pub fn new(sku: &str, qty: u32, unit_cents: u64) -> Self {
        Self { sku: sku.to_owned(), qty, unit_cents }
    }
}
