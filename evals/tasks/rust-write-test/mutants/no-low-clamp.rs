pub fn clamp_percent(value: i32) -> i32 {
    if value > 100 { 100 } else { value }
}
