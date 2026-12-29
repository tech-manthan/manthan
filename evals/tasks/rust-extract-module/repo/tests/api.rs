use kvconf::{lookup, parse_all, parse_line, unquote, Entry};

#[test]
fn parses_lines() {
    assert_eq!(parse_line("  # c"), None);
    assert_eq!(
        parse_line("name = \"x y\""),
        Some(Entry { key: "name".into(), value: "x y".into() })
    );
    assert_eq!(unquote("\"a\""), "a");
}

#[test]
fn last_value_wins() {
    let e = parse_all("a = 1\nb = 2\na = 3\n");
    assert_eq!(lookup(&e, "a"), Some("3"));
    assert_eq!(lookup(&e, "c"), None);
}
