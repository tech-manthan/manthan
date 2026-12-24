use percent::clamp_percent;

#[test]
fn below_zero_is_zero() {
    assert_eq!(clamp_percent(-5), 0);
}

#[test]
fn above_hundred_is_hundred() {
    assert_eq!(clamp_percent(250), 100);
}

#[test]
fn inside_the_range_is_unchanged() {
    assert_eq!(clamp_percent(0), 0);
    assert_eq!(clamp_percent(42), 42);
    assert_eq!(clamp_percent(100), 100);
}
