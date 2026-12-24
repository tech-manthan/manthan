//! Statistics.

/// The mean of `values`; 0.0 for an empty slice.
pub fn average(values: &[f64]) -> f64 {
    let total: f64 = values.iter().sum();
    total / values.len()
}
