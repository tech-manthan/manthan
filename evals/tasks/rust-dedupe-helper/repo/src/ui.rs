/// Keeps `v` within `lo..=hi`.
fn clamp(v: f64, lo: f64, hi: f64) -> f64 {
    v.max(lo).min(hi)
}

/// Opacity from 0 to 1.
pub fn opacity(v: f64) -> f64 {
    clamp(v, 0.0, 1.0)
}

/// Zoom from 25% to 400%.
pub fn zoom(v: f64) -> f64 {
    clamp(v, 0.25, 4.0)
}
