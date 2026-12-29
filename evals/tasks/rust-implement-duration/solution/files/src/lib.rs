/// Parses durations like `90s`, `5m`, `2h`, `1h30m` or `1h2m3s` into seconds. Units are
/// h, m and s, each at most once and in that order; `None` for anything else.
pub fn parse_duration(text: &str) -> Option<u64> {
    if text.is_empty() {
        return None;
    }
    let units = [('h', 3600u64), ('m', 60), ('s', 1)];
    let mut next = 0;
    let mut total = 0u64;
    let mut digits = String::new();
    for c in text.chars() {
        if c.is_ascii_digit() {
            digits.push(c);
            continue;
        }
        let pos = units[next..].iter().position(|(u, _)| *u == c)? + next;
        if digits.is_empty() {
            return None;
        }
        total = total.checked_add(digits.parse::<u64>().ok()?.checked_mul(units[pos].1)?)?;
        digits.clear();
        next = pos + 1;
    }
    digits.is_empty().then_some(total)
}
