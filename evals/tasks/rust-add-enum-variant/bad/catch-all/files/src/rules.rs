use crate::Status;

/// Can the order still be changed?
pub fn editable(status: Status) -> bool {
    match status {
        Status::Open => true,
        _ => false,
    }
}

/// Is money owed back if the order ends now?
pub fn refund_due(status: Status) -> bool {
    match status {
        Status::Open => false,
        Status::Paid => true,
        _ => false,
    }
}
