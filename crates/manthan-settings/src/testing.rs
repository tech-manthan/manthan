//! Helpers for tests: settings files from JSON text.

use crate::{Layers, SettingsFile, SettingsSource};

/// Parses a settings file from JSON (tests only).
///
/// # Panics
///
/// When the JSON is not a valid settings file.
#[must_use]
pub fn file(json: &str) -> SettingsFile {
    serde_json::from_str(json).unwrap_or_else(|e| panic!("settings JSON: {e}"))
}

/// Layers from `(source, json)` pairs.
///
/// # Panics
///
/// When a JSON text is not a valid settings file.
#[must_use]
pub fn layers(files: &[(SettingsSource, &str)]) -> Layers {
    let mut layers = Layers::new();
    for (source, json) in files {
        layers.push(*source, file(json));
    }
    layers
}
