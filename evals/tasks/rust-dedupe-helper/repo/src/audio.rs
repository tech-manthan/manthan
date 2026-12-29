/// Keeps `v` within `lo..=hi`.
fn clamp(v: f64, lo: f64, hi: f64) -> f64 {
    if v < lo {
        lo
    } else if v > hi {
        hi
    } else {
        v
    }
}

/// Volume from 0 to 1.
pub fn volume(v: f64) -> f64 {
    clamp(v, 0.0, 1.0)
}
