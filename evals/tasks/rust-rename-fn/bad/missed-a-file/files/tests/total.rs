use shop::compute_total;
use shop::report::total_line;

#[test]
fn total_of_nothing_is_zero() {
    assert_eq!(compute_total(&[]), 0);
}

#[test]
fn total_adds_prices() {
    assert_eq!(compute_total(&[250, 1000]), 1250);
}

#[test]
fn report_line() {
    assert_eq!(total_line(&[250, 1000]), "total: 12.50");
}
