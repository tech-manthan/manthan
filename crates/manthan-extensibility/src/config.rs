//! `[hooks]`, `[skills]`, `[commands]` and `[plugins]` in `config.toml`: machine-level
//! switches. What runs comes from settings files and the extension folders.

use serde::{Deserialize, Serialize};

/// `[hooks]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HooksConfig {
    /// Run hooks from settings files at all. Off by default.
    pub enabled: bool,
    /// Timeout of a hook that sets none, in seconds.
    pub default_timeout_secs: u64,
    /// Most bytes of a hook's stdout or HTTP answer read.
    pub max_output_bytes: u64,
    /// Allow HTTP hooks (command hooks only when false).
    pub http: bool,
}

impl Default for HooksConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            default_timeout_secs: 60,
            max_output_bytes: 1024 * 1024,
            http: true,
        }
    }
}

/// `[skills]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SkillsConfig {
    /// Load skills and offer them to the model. Off by default.
    pub enabled: bool,
    /// Most skills listed in the prompt (the rest are found with the skill tool's search).
    pub max_listed: u32,
    /// Longest description kept in the listing, in characters.
    pub max_description_chars: u32,
}

impl Default for SkillsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            max_listed: 50,
            max_description_chars: 1024,
        }
    }
}

/// `[commands]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CommandsConfig {
    /// Offer custom slash commands from `.manthan/commands/`. Off by default.
    pub enabled: bool,
    /// Run `` !`command` `` lines in a command file (each after a permission check).
    pub shell_expansion: bool,
}

impl Default for CommandsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            shell_expansion: true,
        }
    }
}

/// `[plugins]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PluginsConfig {
    /// Load enabled plugins and allow `/plugin`. Off by default.
    pub enabled: bool,
    /// Refuse plugins without a valid signature from a key in `trusted_keys`.
    pub require_signature: bool,
    /// Ed25519 public keys (base64, 32 bytes) whose signatures are trusted.
    pub trusted_keys: Vec<String>,
}

impl Default for PluginsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            require_signature: true,
            trusted_keys: Vec::new(),
        }
    }
}
