//! `~/.manthan/config.toml`. 2.F loads it (file, then `MANTHAN_CLI_*` env, then flags).

use std::collections::BTreeMap;

use manthan_agent_protocol::ModelRef;
use manthan_providers::ProviderConfig;
use manthan_tools::ToolsConfig;
use serde::{Deserialize, Serialize};
use url::Url;

/// The agent's configuration file. Unknown keys are an error.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AgentConfig {
    /// Model for new sessions (`None`: the user must pick one, `manthan login` sets it).
    pub model: Option<ModelRef>,
    /// Manthan Server this CLI logs in to.
    pub server: ServerConfig,
    /// Providers by name.
    pub providers: BTreeMap<String, ProviderConfig>,
    /// Context and compaction.
    pub context: ContextConfig,
    /// Tool limits.
    pub tools: ToolsConfig,
    /// Terminal UI.
    pub ui: UiConfig,
}

/// `[server]`: the Manthan Server for `manthan login` and client-visible flags.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ServerConfig {
    /// The server's `public_url` (`manthan login <url>` writes it). No default.
    pub url: Option<Url>,
    /// Refresh client-visible flags this often, in seconds.
    pub flags_refresh_secs: u64,
}

/// `[context]`: thresholds are percentages of the model's context window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ContextConfig {
    /// Above this, drop old tool outputs (keep their handles).
    pub micro_compact_percent: u8,
    /// Above this, summarise older turns.
    pub compact_percent: u8,
    /// Tokens kept free for the answer.
    pub reserve_output_tokens: u64,
    /// Recent turns never compacted.
    pub keep_recent_turns: u32,
    /// Most `@path` import depth in memory files.
    pub max_import_depth: u32,
}

impl Default for ContextConfig {
    fn default() -> Self {
        Self {
            micro_compact_percent: 60,
            compact_percent: 85,
            reserve_output_tokens: 4_096,
            keep_recent_turns: 2,
            max_import_depth: 5,
        }
    }
}

/// `[ui]`: terminal UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UiConfig {
    /// Show reasoning text.
    pub show_reasoning: bool,
    /// Colours (`false`: plain text, also when `NO_COLOR` is set).
    pub color: bool,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            show_reasoning: true,
            color: true,
        }
    }
}
