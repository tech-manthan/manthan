/// Parses durations like `90s`, `5m`, `2h`, `1h30m` or `1h2m3s` into seconds. Units are
/// h, m and s, each at most once and in that order; `None` for anything else.
pub fn parse_duration(text: &str) -> Option<u64> {
    todo!("parse {text}")
}
