//! Plugins and marketplaces.
//!
//! A plugin is a folder with `.manthan-plugin/plugin.json` ([`PluginManifest`]) and any of
//! `commands/`, `agents/`, `skills/`, `hooks/hooks.json`, `.mcp.json`, `output-styles/` at its
//! root (or at the paths the manifest names). A marketplace is a git repository, URL or folder
//! with `.manthan-plugin/marketplace.json` ([`MarketplaceIndex`]). Installed plugins live under
//! `~/.manthan/plugins/<marketplace>/<plugin>/<version>/`; which are on is the settings key
//! `enabledPlugins` (`"<plugin>@<marketplace>": true`).
//!
//! Signatures: `.manthan-plugin/plugin.sig` holds `{"key": "<base64 public key>", "signature":
//! "<base64 Ed25519 signature>"}` over the [`tree_digest`] text of the plugin folder. With
//! `plugins.require_signature` a plugin installs only if the key is in `plugins.trusted_keys`
//! and the signature verifies.

use std::collections::BTreeMap;
use std::path::PathBuf;

use async_trait::async_trait;
use manthan_settings::{HooksSettings, MarketplaceSource};
use serde::{Deserialize, Serialize};

use crate::ExtensionError;

/// `.manthan-plugin/plugin.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginManifest {
    /// Lower-case letters, digits and `-`; unique within its marketplace.
    pub name: String,
    /// Semantic version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// One line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Author.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<PluginAuthor>,
    /// Home page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    /// Source repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    /// SPDX licence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    /// Search words.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keywords: Vec<String>,
    /// Extra command files or folders (relative, `./...`), besides `commands/`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<PathBuf>,
    /// Extra agent files or folders, besides `agents/`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agents: Vec<PathBuf>,
    /// Extra skill folders, besides `skills/`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<PathBuf>,
    /// Hooks: a path to a hooks file, or the hooks inline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hooks: Option<PathOr<HooksFile>>,
    /// MCP servers: a path to an `mcp.json`, or the `mcpServers` object inline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_servers: Option<PathOr<serde_json::Value>>,
    /// Extra output-style folders, besides `output-styles/`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub output_styles: Vec<PathBuf>,
}

/// A plugin's hooks file: `{"hooks": {...}}`, the settings `hooks` shape. Commands may use
/// `${MANTHAN_PLUGIN_ROOT}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HooksFile {
    /// Hooks by event.
    #[serde(default)]
    pub hooks: HooksSettings,
}

/// A path to a file, or its content inline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PathOr<T> {
    /// Relative path inside the plugin.
    Path(PathBuf),
    /// Inline.
    Inline(T),
}

/// Plugin author.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginAuthor {
    /// Name.
    pub name: String,
    /// Email.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// Web page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// `.manthan-plugin/marketplace.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MarketplaceIndex {
    /// Marketplace name (the part after `@`).
    pub name: String,
    /// Who runs it.
    pub owner: PluginAuthor,
    /// Its plugins.
    pub plugins: Vec<MarketplaceEntry>,
}

/// One plugin in a marketplace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MarketplaceEntry {
    /// Plugin name.
    pub name: String,
    /// Where the plugin is: a path relative to the marketplace root, or another source.
    pub source: PluginSource,
    /// One line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Version offered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// SHA-256 of the plugin's [`tree_digest`] text, hex; checked after download when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

/// Where a marketplace entry's plugin is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PluginSource {
    /// `./plugins/x`, relative to the marketplace root.
    Relative(PathBuf),
    /// Elsewhere.
    Remote(MarketplaceSource),
}

/// `.manthan-plugin/plugin.sig`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginSignature {
    /// Ed25519 public key, base64 (32 bytes).
    pub key: String,
    /// Signature over the tree digest text, base64 (64 bytes).
    pub signature: String,
}

/// The text a plugin signature covers: one line `<sha256 hex>  <relative path>` per regular
/// file, sorted by path (`/` separators), excluding `.manthan-plugin/plugin.sig` and `.git/`.
/// Symlinks are refused.
#[must_use]
pub fn tree_digest(files: &BTreeMap<String, [u8; 32]>) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    for (path, hash) in files {
        for b in hash {
            let _ = write!(out, "{b:02x}");
        }
        let _ = writeln!(out, "  {path}");
    }
    out
}

/// An installed plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledPlugin {
    /// `<plugin>@<marketplace>`.
    pub id: String,
    /// Its manifest.
    pub manifest: PluginManifest,
    /// Install folder.
    pub root: PathBuf,
    /// On (from `enabledPlugins`).
    pub enabled: bool,
    /// Signed by a trusted key.
    pub verified: bool,
}

/// Installs and lists plugins (`/plugin`, `manthan plugin ...`).
#[async_trait]
pub trait PluginStore: Send + Sync + 'static {
    /// Adds a marketplace and reads its index.
    async fn add_marketplace(
        &self,
        name: Option<String>,
        source: MarketplaceSource,
    ) -> Result<MarketplaceIndex, ExtensionError>;

    /// Known marketplaces and their indexes.
    async fn marketplaces(&self) -> Result<Vec<MarketplaceIndex>, ExtensionError>;

    /// Downloads, checks and installs `<plugin>@<marketplace>` (not enabled yet).
    async fn install(&self, id: &str) -> Result<InstalledPlugin, ExtensionError>;

    /// Installs the newest version offered, keeping the enabled state.
    async fn update(&self, id: &str) -> Result<InstalledPlugin, ExtensionError>;

    /// Removes it.
    async fn uninstall(&self, id: &str) -> Result<(), ExtensionError>;

    /// Turns it on or off in the user settings file.
    async fn set_enabled(&self, id: &str, enabled: bool) -> Result<(), ExtensionError>;

    /// Installed plugins.
    async fn installed(&self) -> Result<Vec<InstalledPlugin>, ExtensionError>;
}

pub mod load;
pub mod sign;
pub mod store;

pub use load::{MANIFEST_FILE, MARKETPLACE_FILE, PluginMcp, valid_name};
pub use store::{FsPluginStore, InstallRecord, KnownMarketplace, MarketplacePolicy, split_id};
