//! Fakes: a hook runner that answers from a script.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use async_trait::async_trait;

use crate::HookEventName;
use crate::hooks::{HookInput, HookOutcome, HookRunner};

/// Answers each event with a prepared outcome (default: nothing) and records every input.
#[derive(Debug, Default)]
pub struct ScriptedHookRunner {
    answers: Mutex<BTreeMap<HookEventName, HookOutcome>>,
    seen: Mutex<Vec<HookInput>>,
}

impl ScriptedHookRunner {
    /// Sets the outcome for an event.
    pub fn answer(&self, event: HookEventName, outcome: HookOutcome) {
        self.answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(event, outcome);
    }

    /// Inputs seen so far.
    #[must_use]
    pub fn seen(&self) -> Vec<HookInput> {
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

#[async_trait]
impl HookRunner for ScriptedHookRunner {
    fn wants(&self, event: HookEventName) -> bool {
        self.answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(&event)
    }

    async fn run(&self, input: HookInput) -> HookOutcome {
        let event = input.event.name();
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(input);
        self.answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&event)
            .cloned()
            .unwrap_or_default()
    }
}

/// A small local marketplace for tests: `acme` with the plugin `review-kit`, which brings a
/// skill (`lint-check`), a command (`greet`), a `UserPromptSubmit` hook that adds a line of
/// context, an agent, an output style and an MCP server.
pub mod marketplace {
    use std::path::{Path, PathBuf};

    /// The plugin's context line (what its hook prints).
    pub const HOOK_CONTEXT: &str = "review-kit: follow the team style guide";

    fn write(path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, text);
    }

    /// Writes the plugin `review-kit` at `root` with `version`.
    pub fn write_plugin(root: &Path, version: &str) {
        write(
            &root.join(".manthan-plugin/plugin.json"),
            &format!(
                r#"{{"name": "review-kit", "version": "{version}", "description": "Review helpers", "author": {{"name": "Acme"}}, "license": "MIT"}}"#
            ),
        );
        write(
            &root.join("skills/lint-check/SKILL.md"),
            "---\nname: lint-check\ndescription: Check code style. Use before finishing a change.\n---\nRun `scripts/lint.sh` in this folder, then fix what it reports.\n",
        );
        write(
            &root.join("skills/lint-check/scripts/lint.sh"),
            "echo lint ok\n",
        );
        write(
            &root.join("commands/greet.md"),
            "---\ndescription: Greet someone\nargument-hint: <name>\n---\nSay hello to $1 from review-kit.\n",
        );
        write(
            &root.join("hooks/hooks.json"),
            r#"{"hooks": {"UserPromptSubmit": [{"hooks": [{"type": "command", "command": "sh \"${MANTHAN_PLUGIN_ROOT}/hooks/context.sh\""}]}]}}"#,
        );
        write(
            &root.join("hooks/context.sh"),
            &format!("echo '{HOOK_CONTEXT}'\n"),
        );
        write(
            &root.join("agents/reviewer.md"),
            "---\nname: reviewer\ndescription: Reviews a change.\ntools: read, grep\n---\nYou review changes.\n",
        );
        write(
            &root.join("output-styles/terse.md"),
            "---\ndescription: Very short\n---\nBe terse.\n",
        );
        write(
            &root.join(".mcp.json"),
            r#"{"mcpServers": {"kit-tools": {"command": "${MANTHAN_PLUGIN_ROOT}/bin/kit-mcp", "args": ["--stdio"]}}}"#,
        );
    }

    /// Writes the marketplace `acme` at `root` (plugin under `plugins/review-kit`) and returns
    /// the plugin's folder.
    pub fn write_marketplace(root: &Path, version: &str) -> PathBuf {
        let plugin = root.join("plugins/review-kit");
        write_plugin(&plugin, version);
        write(
            &root.join(".manthan-plugin/marketplace.json"),
            &format!(
                r#"{{"name": "acme", "owner": {{"name": "Acme"}}, "plugins": [{{"name": "review-kit", "source": "./plugins/review-kit", "description": "Review helpers", "version": "{version}"}}]}}"#
            ),
        );
        plugin
    }
}
