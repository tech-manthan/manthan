//! Statistics.

/// The mean of `values`.
pub fn average(values: &[f64]) -> f64 {
    let total: f64 = values.iter().sum();
    total / values.len() as f64
}
