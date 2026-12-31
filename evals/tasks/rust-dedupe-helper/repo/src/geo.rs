/// Keeps `v` within `lo..=hi`.
fn clamp(v: f64, lo: f64, hi: f64) -> f64 {
    if v < lo { lo } else if v > hi { hi } else { v }
}

/// Latitude in degrees, kept valid.
pub fn latitude(v: f64) -> f64 {
    clamp(v, -90.0, 90.0)
}
