//! The curated list: the built-in data file, or `catalog.curated_file`.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::CatalogError;

const BUILT_IN: &str = include_str!("../data/curated.toml");

/// One suggestion.
#[allow(missing_docs)] // Fields as in api.md § Model catalog.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CuratedModel {
    /// Always `curated_model`.
    #[serde(default = "object", skip_deserializing)]
    pub object: String,
    pub repo: String,
    pub file: String,
    pub name: String,
    pub display_name: String,
    #[serde(default)]
    pub description: String,
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub license: Option<String>,
    #[serde(default)]
    pub size_mb: u64,
}

fn object() -> String {
    "curated_model".to_owned()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    #[serde(default)]
    models: Vec<CuratedModel>,
}

/// Parses a list; entries with names that fail the rules are dropped.
pub fn parse(text: &str) -> Result<Vec<CuratedModel>, CatalogError> {
    let list: List = toml::from_str(text)
        .map_err(|e| CatalogError::Internal(format!("curated list: {}", e.message())))?;
    Ok(list
        .models
        .into_iter()
        .filter(|m| {
            crate::names::valid_repo(&m.repo)
                && crate::names::valid_file(&m.file)
                && crate::names::valid_model_name(&m.name)
        })
        .map(|m| CuratedModel {
            object: object(),
            ..m
        })
        .collect())
}

/// The configured list (empty path = built in).
pub fn load(file: &Path) -> Result<Vec<CuratedModel>, CatalogError> {
    if file.as_os_str().is_empty() {
        return parse(BUILT_IN);
    }
    let text = std::fs::read_to_string(file)
        .map_err(|e| CatalogError::Internal(format!("curated list: cannot read: {e}")))?;
    parse(&text)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_built_in_list_parses_and_is_valid() {
        let list = super::parse(super::BUILT_IN).unwrap();
        assert!(list.len() >= 3);
        assert!(list.iter().all(|m| m.object == "curated_model"));
        let bad = "[[models]]\nrepo=\"../x\"\nfile=\"a.gguf\"\nname=\"a\"\ndisplay_name=\"A\"\ncapabilities=[]\n";
        assert_eq!(super::parse(bad).unwrap(), []);
    }
}
