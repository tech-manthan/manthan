//! The CLI's side of approvals: [`ApprovalUi`] for the TUI (a channel to the prompt) and for
//! `manthan exec` (never asks), and [`LocalAlways`], which sends "always allow in this
//! project" to the git-ignored `.manthan/settings.local.json`.
//!
//! Request 93 (open, the user's decision): the contract and `manthan-permissions` write
//! "always" rules to the shared `<project>/.manthan/settings.json`; the coordinator
//! recommends the local file so one person's approval is not committed for the team. The CLI
//! follows the recommendation (**provisional**): it writes the rule to the local file itself
//! and records it with the engine as a session approval, so it applies at once.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use manthan_agent_protocol::{ApprovalDecision, ApprovalRequest, PermissionMode};
use manthan_permissions::{
    ApprovalUi, PermissionDecision, PermissionEngine, PermissionError, PermissionRequest, Rule,
    SettingsLayer, read_settings, settings_path,
};
use tokio::sync::{mpsc, oneshot};

/// Where "always allow" rules go (request 93, provisional).
pub const ALWAYS_ALLOW_TARGET: SettingsLayer = SettingsLayer::Local;

/// A question waiting for the user.
#[derive(Debug)]
pub struct PendingAsk {
    /// What the agent wants to do.
    pub request: ApprovalRequest,
    /// Where the answer goes. Closed when the agent stopped waiting (interrupt).
    pub reply: oneshot::Sender<ApprovalDecision>,
}

/// [`ApprovalUi`] that hands each question to the TUI through a channel.
pub struct ChannelApprovalUi {
    tx: mpsc::UnboundedSender<PendingAsk>,
}

impl ChannelApprovalUi {
    /// The UI and the receiving end for the TUI loop.
    pub fn new() -> (Self, mpsc::UnboundedReceiver<PendingAsk>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (Self { tx }, rx)
    }
}

#[async_trait]
impl ApprovalUi for ChannelApprovalUi {
    async fn ask(&self, request: ApprovalRequest) -> ApprovalDecision {
        let (reply, answer) = oneshot::channel();
        if self.tx.send(PendingAsk { request, reply }).is_err() {
            return ApprovalDecision::Deny {
                note: Some("the terminal UI is gone".into()),
            };
        }
        answer.await.unwrap_or(ApprovalDecision::Deny {
            note: Some("the question was dismissed".into()),
        })
    }
}

/// [`ApprovalUi`] for `manthan exec`: approvals come from rules and flags only, so an `Ask` is
/// a deny with a note that says how to allow it.
pub struct ExecApprovalUi;

impl ExecApprovalUi {
    /// The note for a refused request.
    pub fn note(request: &ApprovalRequest) -> String {
        let hint = request
            .prompt
            .suggested_rules
            .first()
            .map_or_else(String::new, |rule| {
                format!(" Allow it with --allow '{rule}' or a settings rule.")
            });
        format!(
            "manthan exec cannot ask for approval ({}).{hint}",
            request.prompt.reason
        )
    }
}

#[async_trait]
impl ApprovalUi for ExecApprovalUi {
    async fn ask(&self, request: ApprovalRequest) -> ApprovalDecision {
        ApprovalDecision::Deny {
            note: Some(Self::note(&request)),
        }
    }
}

/// Wraps the engine so that `AllowAlways` writes to [`ALWAYS_ALLOW_TARGET`].
pub struct LocalAlways {
    inner: Arc<dyn PermissionEngine>,
    file: PathBuf,
}

impl LocalAlways {
    /// Wraps `inner` for the project at `project_root`.
    pub fn new(inner: Arc<dyn PermissionEngine>, manthan_home: &Path, project_root: &Path) -> Self {
        Self {
            inner,
            file: settings_path(ALWAYS_ALLOW_TARGET, manthan_home, project_root),
        }
    }

    fn write_rule(&self, rule: &str) -> Result<(), PermissionError> {
        let mut file = read_settings(&self.file)?;
        if file.permissions.allow.iter().any(|r| r == rule) {
            return Ok(());
        }
        file.permissions.allow.push(rule.to_owned());
        let mut text =
            serde_json::to_string_pretty(&file).map_err(|e| PermissionError::Settings {
                path: self.file.clone(),
                message: e.to_string(),
            })?;
        text.push('\n');
        crate::files::write_atomic(&self.file, text.as_bytes()).map_err(|e| PermissionError::Io {
            path: self.file.clone(),
            source: std::io::Error::other(e.to_string()),
        })
    }
}

impl PermissionEngine for LocalAlways {
    fn check(&self, request: &PermissionRequest) -> PermissionDecision {
        self.inner.check(request)
    }

    fn record(
        &self,
        request: &PermissionRequest,
        decision: &ApprovalDecision,
    ) -> Result<(), PermissionError> {
        if let ApprovalDecision::AllowAlways { rule } = decision {
            self.write_rule(rule)?;
            return self.inner.record(
                request,
                &ApprovalDecision::AllowSession { rule: rule.clone() },
            );
        }
        self.inner.record(request, decision)
    }

    fn mode(&self) -> PermissionMode {
        self.inner.mode()
    }

    fn set_mode(&self, mode: PermissionMode) -> Result<(), PermissionError> {
        self.inner.set_mode(mode)
    }

    fn rules(&self) -> Vec<Rule> {
        self.inner.rules()
    }

    fn remove_rule(&self, rule: &Rule) -> Result<(), PermissionError> {
        self.inner.remove_rule(rule)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use manthan_agent_protocol::{
        ApprovalDetail, ApprovalId, ApprovalPrompt, PermissionTarget, ThreadId, ToolCallId,
        ToolKind, TurnId,
    };
    use manthan_permissions::testing::StaticPermissionEngine;

    fn request(rules: &[&str]) -> ApprovalRequest {
        ApprovalRequest {
            approval_id: ApprovalId::new_v7(),
            thread_id: ThreadId::new_v7(),
            turn_id: TurnId::new_v7(),
            call_id: ToolCallId("c1".into()),
            prompt: ApprovalPrompt {
                tool: "bash".into(),
                kind: ToolKind::Execute,
                target: PermissionTarget::None,
                summary: "npm test".into(),
                reason: "commands need approval".into(),
                detail: ApprovalDetail::Command {
                    command: "npm test".into(),
                    cwd: "/w".into(),
                },
                suggested_rules: rules.iter().map(|r| (*r).to_owned()).collect(),
            },
        }
    }

    #[tokio::test]
    async fn exec_denies_with_a_hint() {
        let decision = ExecApprovalUi.ask(request(&["Bash(npm test:*)"])).await;
        let ApprovalDecision::Deny { note: Some(note) } = decision else {
            panic!("{decision:?}")
        };
        assert!(note.contains("--allow 'Bash(npm test:*)'"), "{note}");
        assert!(note.contains("commands need approval"), "{note}");
    }

    #[tokio::test]
    async fn channel_ui_forwards_and_denies_when_dropped() {
        let (ui, mut rx) = ChannelApprovalUi::new();
        let ui = Arc::new(ui);
        let asking = tokio::spawn({
            let ui = Arc::clone(&ui);
            async move { ui.ask(request(&[])).await }
        });
        let pending = rx.recv().await.unwrap();
        pending.reply.send(ApprovalDecision::AllowOnce).unwrap();
        assert_eq!(asking.await.unwrap(), ApprovalDecision::AllowOnce);

        let asking = tokio::spawn({
            let ui = Arc::clone(&ui);
            async move { ui.ask(request(&[])).await }
        });
        drop(rx.recv().await.unwrap());
        assert!(matches!(
            asking.await.unwrap(),
            ApprovalDecision::Deny { .. }
        ));
    }

    #[test]
    fn always_goes_to_the_local_file() {
        let base =
            std::env::temp_dir().join(format!("manthan-cli-always-{}", crate::files::now_ms()));
        let root = base.join("repo");
        std::fs::create_dir_all(&root).unwrap();
        let engine = LocalAlways::new(
            Arc::new(StaticPermissionEngine::allow_all()),
            &base.join("home"),
            &root,
        );
        let req = PermissionRequest {
            tool: "bash".into(),
            kind: ToolKind::Execute,
            target: PermissionTarget::None,
            input: serde_json::json!({}),
            project_root: root.clone(),
        };
        let always = ApprovalDecision::AllowAlways {
            rule: "Bash(npm test:*)".into(),
        };
        engine.record(&req, &always).unwrap();
        engine.record(&req, &always).unwrap();
        let local = read_settings(&root.join(".manthan/settings.local.json")).unwrap();
        assert_eq!(local.permissions.allow, vec!["Bash(npm test:*)".to_owned()]);
        assert!(!root.join(".manthan/settings.json").exists());
        let _ = std::fs::remove_dir_all(base);
    }
}
