//! Permission modes (ARCHITECTURE-PLAN §11.3).

use serde::{Deserialize, Serialize};

/// How much the agent may do without asking. The user switches with Shift+Tab or `/mode`.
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
    /// Reads, edits inside the writable roots and `bash` run without asking **inside the OS
    /// sandbox**; deny and ask rules, the built-in "always ask" list (outward-facing or
    /// destructive commands), anything outside the project and MCP tools without an allow rule
    /// still ask. Only selectable while the sandbox is available, `[permissions] auto_mode` is on
    /// and the server flag `agent.auto_mode_allowed` is not false.
    Auto,
}

impl PermissionMode {
    /// Every mode, in the order Shift+Tab cycles through them.
    pub const ALL: [Self; 5] = [
        Self::Default,
        Self::AcceptEdits,
        Self::Plan,
        Self::Auto,
        Self::Bypass,
    ];

    /// The name used in settings files, flags and the command line (`accept-edits`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Plan => "plan",
            Self::Default => "default",
            Self::AcceptEdits => "accept-edits",
            Self::Bypass => "bypass",
            Self::Auto => "auto",
        }
    }
}

impl std::fmt::Display for PermissionMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::PermissionMode;

    #[test]
    fn names_match_the_wire_form() {
        for mode in PermissionMode::ALL {
            let json = serde_json::to_value(mode).unwrap();
            assert_eq!(json, serde_json::json!(mode.as_str()));
            assert_eq!(mode.to_string(), mode.as_str());
            let back: PermissionMode = serde_json::from_value(json).unwrap();
            assert_eq!(back, mode);
        }
        assert!(serde_json::from_str::<PermissionMode>("\"acceptEdits\"").is_err());
    }
}
