pub mod pricing;
pub mod report;

/// A line of an order.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub sku: String,
    pub quantity: u32,
    pub unit_cents: u64,
}

impl Item {
    pub fn new(sku: &str, quantity: u32, unit_cents: u64) -> Self {
        Self { sku: sku.to_owned(), quantity, unit_cents }
    }
}
