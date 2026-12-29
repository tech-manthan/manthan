use orderstate::{rules, Status};

#[test]
fn cancelled_orders() {
    assert_eq!(Status::Cancelled.label(), "cancelled");
    assert_eq!(Status::parse("cancelled"), Some(Status::Cancelled));
    assert!(!rules::editable(Status::Cancelled));
    assert!(!rules::refund_due(Status::Cancelled));
}

#[test]
fn others_unchanged() {
    assert_eq!(Status::parse("paid"), Some(Status::Paid));
    assert!(rules::editable(Status::Open));
    assert!(rules::refund_due(Status::Paid));
    assert_eq!(Status::parse("nope"), None);
}
