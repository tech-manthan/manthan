use crate::util::clamp;

/// Volume from 0 to 1.
pub fn volume(v: f64) -> f64 {
    clamp(v, 0.0, 1.0)
}
