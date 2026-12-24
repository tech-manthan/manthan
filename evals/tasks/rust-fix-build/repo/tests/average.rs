use stats::average;

#[test]
fn mean_of_three() {
    assert_eq!(average(&[1.0, 2.0, 3.0]), 2.0);
}

#[test]
fn empty_is_zero() {
    assert_eq!(average(&[]), 0.0);
}
