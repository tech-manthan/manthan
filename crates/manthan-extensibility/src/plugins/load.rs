//! Reading a plugin folder: its manifest, hooks and MCP servers.

use std::path::{Path, PathBuf};

use manthan_settings::HooksSettings;
use serde::Serialize;

use super::{HooksFile, PathOr, PluginManifest};
use crate::{ExtensionError, PluginDir};

/// `.manthan-plugin/plugin.json`, relative to the plugin root.
pub const MANIFEST_FILE: &str = ".manthan-plugin/plugin.json";

/// `.manthan-plugin/marketplace.json`, relative to a marketplace root.
pub const MARKETPLACE_FILE: &str = ".manthan-plugin/marketplace.json";

/// Lower-case letters, digits and `-`, at most 64.
#[must_use]
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

impl PluginManifest {
    /// Reads and checks the manifest of the plugin at `root`.
    pub fn load(root: &Path) -> Result<Self, ExtensionError> {
        let path = root.join(MANIFEST_FILE);
        let text = crate::read_text(&path)?;
        let manifest: Self = serde_json::from_str(&text).map_err(|e| ExtensionError::Invalid {
            path: path.clone(),
            message: e.to_string(),
        })?;
        if !valid_name(&manifest.name) {
            return Err(ExtensionError::Invalid {
                path,
                message: format!(
                    "name {:?}: lower-case letters, digits and '-', at most 64",
                    manifest.name
                ),
            });
        }
        Ok(manifest)
    }
}

/// MCP servers an enabled plugin brings, handed to the MCP client as servers of scope
/// `plugin`: the `mcpServers` object, with `${MANTHAN_PLUGIN_ROOT}` replaced by the plugin's
/// folder in every string.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PluginMcp {
    /// `<plugin>@<marketplace>`.
    pub plugin: String,
    /// The plugin's folder.
    pub root: PathBuf,
    /// `{"<server>": {...}}`, the `mcpServers` shape of `.mcp.json`.
    pub servers: serde_json::Map<String, serde_json::Value>,
}

impl PluginMcp {
    /// As the text of an `mcp.json` file (`{"mcpServers": {...}}`), for the MCP config parser.
    #[must_use]
    pub fn to_mcp_json(&self) -> String {
        serde_json::json!({"mcpServers": self.servers}).to_string()
    }
}

fn read_json(path: &Path) -> Result<serde_json::Value, ExtensionError> {
    let text = crate::read_text(path)?;
    serde_json::from_str(&text).map_err(|e| ExtensionError::Invalid {
        path: path.to_owned(),
        message: e.to_string(),
    })
}

fn inside_or_err(root: &Path, rel: &Path) -> Result<PathBuf, ExtensionError> {
    crate::inside(root, rel).ok_or_else(|| ExtensionError::Invalid {
        path: root.join(MANIFEST_FILE),
        message: format!(
            "{} must be a relative path inside the plugin",
            rel.display()
        ),
    })
}

/// Replaces `${MANTHAN_PLUGIN_ROOT}` in every string of `value`.
fn with_root(value: &mut serde_json::Value, root: &str) {
    match value {
        serde_json::Value::String(s) => {
            if s.contains("${MANTHAN_PLUGIN_ROOT}") {
                *s = s.replace("${MANTHAN_PLUGIN_ROOT}", root);
            }
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(|v| with_root(v, root)),
        serde_json::Value::Object(map) => map.values_mut().for_each(|v| with_root(v, root)),
        _ => {}
    }
}

impl PluginDir {
    /// Reads the plugin at `root` installed as `id`.
    pub fn open(id: &str, root: &Path) -> Result<Self, ExtensionError> {
        Ok(Self {
            id: id.to_owned(),
            root: root.to_path_buf(),
            manifest: PluginManifest::load(root)?,
        })
    }

    /// Its hooks: the manifest's `hooks` (a path or inline), else `hooks/hooks.json`.
    pub fn hooks(&self) -> Result<HooksSettings, ExtensionError> {
        let file: HooksFile = match &self.manifest.hooks {
            Some(PathOr::Inline(file)) => file.clone(),
            Some(PathOr::Path(rel)) => parse_hooks(&inside_or_err(&self.root, rel)?)?,
            None => {
                let path = self.root.join("hooks/hooks.json");
                if !path.is_file() {
                    return Ok(HooksSettings::new());
                }
                parse_hooks(&path)?
            }
        };
        Ok(file.hooks)
    }

    /// Its MCP servers: the manifest's `mcpServers` (a path or inline), else `.mcp.json`.
    pub fn mcp_servers(&self) -> Result<Option<PluginMcp>, ExtensionError> {
        let (value, path) = match &self.manifest.mcp_servers {
            Some(PathOr::Inline(value)) => (value.clone(), self.root.join(MANIFEST_FILE)),
            Some(PathOr::Path(rel)) => {
                let path = inside_or_err(&self.root, rel)?;
                (read_json(&path)?, path)
            }
            None => {
                let path = self.root.join(".mcp.json");
                if !path.is_file() {
                    return Ok(None);
                }
                (read_json(&path)?, path)
            }
        };
        // A file holds `{"mcpServers": {...}}`; the inline form may be either shape.
        let mut servers = match value {
            serde_json::Value::Object(mut map) => match map.remove("mcpServers") {
                Some(serde_json::Value::Object(inner)) => inner,
                Some(_) => {
                    return Err(ExtensionError::Invalid {
                        path,
                        message: "mcpServers must be an object".to_owned(),
                    });
                }
                None => map,
            },
            _ => {
                return Err(ExtensionError::Invalid {
                    path,
                    message: "MCP servers must be a JSON object".to_owned(),
                });
            }
        };
        if servers.is_empty() {
            return Ok(None);
        }
        let root = self.root.display().to_string();
        servers.values_mut().for_each(|v| with_root(v, &root));
        Ok(Some(PluginMcp {
            plugin: self.id.clone(),
            root: self.root.clone(),
            servers,
        }))
    }
}

fn parse_hooks(path: &Path) -> Result<HooksFile, ExtensionError> {
    let text = crate::read_text(path)?;
    serde_json::from_str(&text).map_err(|e| ExtensionError::Invalid {
        path: path.to_owned(),
        message: e.to_string(),
    })
}
