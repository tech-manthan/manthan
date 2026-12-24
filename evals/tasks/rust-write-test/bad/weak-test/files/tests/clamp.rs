use percent::clamp_percent;

#[test]
fn in_range() {
    assert_eq!(clamp_percent(42), 42);
}
