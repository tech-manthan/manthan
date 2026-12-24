use sums::sum_to;

#[test]
fn sums_small_numbers() {
    assert_eq!(sum_to(0), 0);
    assert_eq!(sum_to(1), 1);
    assert_eq!(sum_to(4), 10);
}

#[test]
fn sums_a_hundred() {
    assert_eq!(sum_to(100), 5050);
}
