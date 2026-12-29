use scores::{average, total};

#[test]
fn big_totals() {
    assert_eq!(total(&[200, 200, 200]), 600);
    assert_eq!(total(&vec![255; 1000]), 255_000);
}

#[test]
fn averages() {
    assert_eq!(average(&[]), 0);
    assert_eq!(average(&[200, 201]), 200);
    assert_eq!(average(&vec![100; 300]), 100);
}
