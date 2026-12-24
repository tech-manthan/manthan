use sums::sum_to;

#[test]
fn sums_small_numbers() {
    assert_eq!(sum_to(0), 0);
    assert_eq!(sum_to(4), 6);
}
