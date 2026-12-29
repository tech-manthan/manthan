use crate::util::clamp;

/// Opacity from 0 to 1.
pub fn opacity(v: f64) -> f64 {
    clamp(v, 0.0, 1.0)
}

/// Zoom from 25% to 400%.
pub fn zoom(v: f64) -> f64 {
    clamp(v, 0.25, 4.0)
}
