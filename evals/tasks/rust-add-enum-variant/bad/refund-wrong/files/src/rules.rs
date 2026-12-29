use crate::Status;

/// Can the order still be changed?
pub fn editable(status: Status) -> bool {
    match status {
        Status::Open => true,
        Status::Paid | Status::Shipped | Status::Cancelled => false,
    }
}

/// Is money owed back if the order ends now?
pub fn refund_due(status: Status) -> bool {
    match status {
        Status::Open => false,
        Status::Paid => true,
        Status::Shipped => false,
        Status::Cancelled => true,
    }
}
