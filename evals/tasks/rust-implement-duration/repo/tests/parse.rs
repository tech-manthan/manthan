use duration::parse_duration as p;

#[test]
fn accepts() {
    assert_eq!(p("90s"), Some(90));
    assert_eq!(p("5m"), Some(300));
    assert_eq!(p("2h"), Some(7200));
    assert_eq!(p("1h30m"), Some(5400));
    assert_eq!(p("1h2m3s"), Some(3723));
    assert_eq!(p("0s"), Some(0));
}

#[test]
fn rejects() {
    for bad in ["", "5", "m", "5x", "1m1h", "1h1h", "-5s", "1.5h", " 5s"] {
        assert_eq!(p(bad), None, "{bad:?}");
    }
}
