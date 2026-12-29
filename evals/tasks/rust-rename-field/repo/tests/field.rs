use orders::{pricing, report, Item};

#[test]
fn quantity_field() {
    let mut item = Item::new("A", 2, 150);
    item.quantity += 8;
    assert_eq!(item.quantity, 10);
    assert_eq!(pricing::line_total(&item), 1350);
    assert_eq!(pricing::units(&[item.clone(), Item::new("B", 1, 5)]), 11);
    assert_eq!(report::lines(&[item]), vec!["A x10 = 1350".to_owned()]);
}
