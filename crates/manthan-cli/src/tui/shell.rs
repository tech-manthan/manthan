//! `!command` in the input: the user's own shell command, run with the agent's `bash` tool
//! after the same permission check the agent's calls get (rules, the mode, the approval
//! prompt), so typing `!` never gets around a deny rule or plan mode. The output is shown, and
//! sent to the model with the next message.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use manthan_agent_protocol::{
    ApprovalDecision, ApprovalDetail, ApprovalId, ApprovalPrompt, ApprovalRequest, ThreadId,
    ToolCallId, TurnId,
};
use manthan_permissions::{ApprovalUi, PermissionDecision, PermissionEngine, PermissionRequest};
use manthan_tools::bash::BashTool;
use manthan_tools::config::ToolsConfig;
use manthan_tools::{Tool, ToolContext};
use tokio_util::sync::CancellationToken;

/// Marks the text part of a message that carries shell output for the model; the TUI does
/// not show such parts again under the user's message.
pub const CONTEXT_MARK: &str = "[shell command run by the user]";

/// Everything a shell command needs; one per session, so `!cd dir` carries over to the next
/// `!` command.
#[derive(Clone)]
pub struct Shell {
    /// The `bash` tool (its own shell, not the agent's).
    pub tool: Arc<BashTool>,
    /// The shell's identity for the tool.
    pub id: ThreadId,
    /// The permission engine the agent uses.
    pub permissions: Arc<dyn PermissionEngine>,
    /// The approval prompt.
    pub approvals: Arc<dyn ApprovalUi>,
    /// Tool settings (with provider keys removed from the environment).
    pub config: Arc<ToolsConfig>,
    /// Project root.
    pub project_root: PathBuf,
    /// Working directory.
    pub cwd: PathBuf,
    /// Where long output is saved.
    pub spill_dir: PathBuf,
}

/// What a command came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellOutcome {
    /// The output (or why it did not run).
    pub output: String,
    /// It failed or was refused.
    pub is_error: bool,
    /// It ran (so the model should hear about it).
    pub ran: bool,
}

impl ShellOutcome {
    fn refused(why: String) -> Self {
        Self {
            output: why,
            is_error: true,
            ran: false,
        }
    }
}

impl Shell {
    fn context(&self, call: &str) -> ToolContext {
        ToolContext {
            thread_id: self.id,
            call_id: ToolCallId(call.to_owned()),
            project_root: self.project_root.clone(),
            cwd: self.cwd.clone(),
            spill_dir: self.spill_dir.clone(),
            cancel: CancellationToken::new(),
            progress: None,
            todos: Arc::new(Mutex::new(Vec::new())),
            config: Arc::clone(&self.config),
            sandbox: None,
            media: None,
            questions: None,
        }
    }

    fn request(
        &self,
        input: &serde_json::Value,
        ctx: &ToolContext,
    ) -> Result<PermissionRequest, String> {
        let target = self
            .tool
            .permission_target(input, ctx)
            .map_err(|e| e.to_string())?;
        Ok(PermissionRequest {
            tool: self.tool.name().to_owned(),
            kind: self.tool.kind(),
            target,
            input: input.clone(),
            project_root: self.project_root.clone(),
        })
    }

    /// Checks `command` like an agent `bash` call (asking when the rules say ask) and runs it
    /// if allowed.
    pub async fn run(&self, call: &str, command: &str) -> ShellOutcome {
        let mut input = serde_json::json!({ "command": command });
        let ctx = self.context(call);
        let request = match self.request(&input, &ctx) {
            Ok(r) => r,
            Err(e) => return ShellOutcome::refused(e),
        };
        match self.permissions.check(&request) {
            PermissionDecision::Allow { .. } => {}
            PermissionDecision::Deny(reason) => {
                return ShellOutcome::refused(format!("Permission denied: {}", reason.message));
            }
            PermissionDecision::Ask(ask) => {
                let detail = match self.tool.preview(&input, &ctx).await {
                    Ok(Some(d)) => d,
                    _ => ApprovalDetail::Input {
                        input: input.clone(),
                    },
                };
                let decision = self
                    .approvals
                    .ask(ApprovalRequest {
                        approval_id: ApprovalId::new_v7(),
                        thread_id: self.id,
                        turn_id: TurnId::new_v7(),
                        call_id: ctx.call_id.clone(),
                        prompt: ApprovalPrompt {
                            tool: request.tool.clone(),
                            kind: request.kind,
                            target: request.target.clone(),
                            summary: format!("Run `{command}`"),
                            reason: ask.reason,
                            detail,
                            suggested_rules: ask.suggested_rules,
                        },
                    })
                    .await;
                if let Err(e) = self.permissions.record(&request, &decision) {
                    tracing::warn!("could not save the approval: {e}");
                }
                match decision {
                    ApprovalDecision::Deny { note } => {
                        return ShellOutcome::refused(match note {
                            Some(n) => format!("denied: {n}"),
                            None => "denied".to_owned(),
                        });
                    }
                    ApprovalDecision::EditThenAllow { input: edited } => {
                        // The edited command is checked again: a deny rule still applies.
                        let again = match self.request(&edited, &ctx) {
                            Ok(r) => r,
                            Err(e) => return ShellOutcome::refused(e),
                        };
                        if let PermissionDecision::Deny(reason) = self.permissions.check(&again) {
                            return ShellOutcome::refused(format!(
                                "Permission denied for the edited command: {}",
                                reason.message
                            ));
                        }
                        input = edited;
                    }
                    _ => {}
                }
            }
        }
        match self.tool.run(input, ctx).await {
            Ok(out) => ShellOutcome {
                output: out.content,
                is_error: out.is_error,
                ran: true,
            },
            Err(e) => ShellOutcome {
                output: format!("bash failed: {e}"),
                is_error: true,
                ran: true,
            },
        }
    }

    /// Stops the shell.
    pub async fn close(&self) {
        self.tool.close(&self.id).await;
    }
}

/// The text the model gets for a command the user ran.
pub fn context_text(command: &str, outcome: &ShellOutcome) -> String {
    format!(
        "{CONTEXT_MARK}\n$ {command}\n{}{}",
        outcome.output.trim_end(),
        if outcome.is_error {
            "\n(the command failed)"
        } else {
            ""
        }
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::assert_is_empty)]

    use manthan_permissions::testing::{ScriptedApprovalUi, StaticPermissionEngine};

    use manthan_permissions::{AskPrompt, DenyReason};

    use super::*;

    fn shell(
        dir: &std::path::Path,
        permissions: Arc<dyn PermissionEngine>,
        approvals: Arc<dyn ApprovalUi>,
    ) -> Shell {
        Shell {
            tool: Arc::new(BashTool::new()),
            id: ThreadId::new_v7(),
            permissions,
            approvals,
            config: Arc::new(ToolsConfig::default()),
            project_root: dir.to_owned(),
            cwd: dir.to_owned(),
            spill_dir: dir.join(".spill"),
        }
    }

    fn temp() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "manthan-cli-shell-{}-{}",
            std::process::id(),
            crate::files::now_ms()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A denied command does not run; an asked one runs only after the prompt allows it, and
    /// the engine sees a `bash` request for the command.
    #[cfg_attr(
        windows,
        ignore = "runs a real command through the bash tool, which needs a POSIX shell (tools.shell) that the Windows runner does not configure"
    )]
    #[tokio::test]
    async fn shell_commands_go_through_the_permission_check() {
        let dir = temp();
        let marker = dir.join("ran");
        let command = format!("touch {}", marker.display());

        let deny = Arc::new(StaticPermissionEngine::new(PermissionDecision::Deny(
            DenyReason {
                message: "plan mode refuses commands".into(),
                rule: None,
            },
        )));
        let ui = Arc::new(ScriptedApprovalUi::new([]));
        let s = shell(&dir, deny.clone(), ui.clone());
        let out = s.run("shell-1", &command).await;
        assert!(!out.ran && out.is_error, "{out:?}");
        assert!(out.output.contains("plan mode refuses"), "{out:?}");
        assert!(!marker.exists());
        let checked = deny.checked();
        assert_eq!(checked.len(), 1);
        assert_eq!(checked[0].tool, "bash");
        assert_eq!(checked[0].input["command"], command.as_str());
        assert!(ui.asked().is_empty());

        let ask = Arc::new(StaticPermissionEngine::new(PermissionDecision::Ask(
            AskPrompt {
                reason: "commands need approval".into(),
                suggested_rules: vec!["Bash(touch:*)".into()],
            },
        )));
        let no = Arc::new(ScriptedApprovalUi::new([ApprovalDecision::Deny {
            note: None,
        }]));
        let out = shell(&dir, ask.clone(), no.clone())
            .run("shell-2", &command)
            .await;
        assert!(!out.ran, "{out:?}");
        assert_eq!(no.asked().len(), 1);
        assert!(!marker.exists());

        let yes = Arc::new(ScriptedApprovalUi::new([ApprovalDecision::AllowOnce]));
        let s = shell(&dir, ask.clone(), yes.clone());
        let out = s.run("shell-3", &command).await;
        assert!(out.ran && !out.is_error, "{out:?}");
        assert!(marker.exists());
        assert_eq!(yes.asked()[0].prompt.summary, format!("Run `{command}`"));
        assert_eq!(ask.recorded().len(), 2);
        s.close().await;

        let text = context_text("ls", &out);
        assert!(text.starts_with(CONTEXT_MARK));
        let _ = std::fs::remove_dir_all(dir);
    }
}
