pub fn clamp_percent(value: i32) -> i32 {
    if value <= 0 { 1 } else if value >= 100 { 99 } else { value }
}
