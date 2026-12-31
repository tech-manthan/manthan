/// Where an order is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Open,
    Paid,
    Shipped,
    Cancelled,
}

impl Status {
    /// Lower-case name.
    pub fn label(self) -> &'static str {
        match self {
            Status::Open => "open",
            Status::Paid => "paid",
            Status::Shipped => "shipped",
            Status::Cancelled => "cancelled",
        }
    }

    /// Parses a label.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "open" => Some(Status::Open),
            "paid" => Some(Status::Paid),
            "shipped" => Some(Status::Shipped),
            "cancelled" => Some(Status::Cancelled),
            _ => None,
        }
    }
}

pub mod rules;
