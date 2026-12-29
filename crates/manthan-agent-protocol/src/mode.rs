//! Permission modes (ARCHITECTURE-PLAN §11.3).

use serde::{Deserialize, Serialize};

/// How much the agent may do without asking. The user switches with Shift+Tab or `/mode`.
///
/// `auto` needs the OS sandbox and is not available yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum PermissionMode {
    /// Read-only: the agent researches and proposes a plan; nothing changes until approved.
    Plan,
    /// Ask as in §11.1 (reads inside the project run, edits/commands/network ask).
    #[default]
    Default,
    /// File edits inside the project run without asking; commands and network still ask.
    AcceptEdits,
    /// Never ask. Refused unless `MANTHAN_CLI_ALLOW_BYPASS=1` and the server flag
    /// `agent.bypass_mode_allowed` permit it.
    Bypass,
}
