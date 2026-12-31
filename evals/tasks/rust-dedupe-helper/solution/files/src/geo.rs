use crate::util::clamp;

/// Latitude in degrees, kept valid.
pub fn latitude(v: f64) -> f64 {
    clamp(v, -90.0, 90.0)
}
