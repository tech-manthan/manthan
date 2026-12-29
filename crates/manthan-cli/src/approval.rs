//! The CLI's side of approvals: [`ApprovalUi`] for the TUI (a channel to the prompt) and for
//! `manthan exec` (never asks), and [`LocalAlways`], which sends "always allow in this
//! project" to the git-ignored `.manthan/settings.local.json`.
//!
//! Open decision: the contract and `manthan-permissions` write "always" rules to the
//! shared `<project>/.manthan/settings.json`; the recommendation is the local file so one person's approval is not committed for the team. The CLI
//! follows the recommendation (**provisional**): it writes the rule to the local file itself
//! and records it with the engine as a session approval, so it applies at once.
//!
//! The local file is project settings too, so it is loaded next time only if the folder is
//! trusted. Hence:
//! - in a folder whose settings are **not trusted**, "always" is recorded as a session
//!   approval and nothing is written (the prompt says so), because a written rule would
//!   never be loaded again, and writing it would make the next start ask "trust this folder?";
//! - in a trusted folder that had no settings files yet, writing the first rule also stores
//!   "trusted" for the folder, so the user's own rule does not make the next start ask.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use manthan_agent_protocol::{ApprovalDecision, ApprovalRequest, PermissionMode};
use manthan_permissions::{
    ApprovalUi, CheckContext, PermissionDecision, PermissionEngine, PermissionError,
    PermissionRequest, Rule, SettingsLayer, read_settings, settings_path,
};
use tokio::sync::{mpsc, oneshot};

/// Where "always allow" rules go (provisional).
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
    home: PathBuf,
    root: PathBuf,
    trusted: bool,
}

impl LocalAlways {
    /// Wraps `inner` for the project at `project_root`; `project_trusted` is whether the
    /// project's settings are loaded (`LoadOptions::trust_project_settings`).
    pub fn new(
        inner: Arc<dyn PermissionEngine>,
        manthan_home: &Path,
        project_root: &Path,
        project_trusted: bool,
    ) -> Self {
        Self {
            inner,
            file: settings_path(ALWAYS_ALLOW_TARGET, manthan_home, project_root),
            home: manthan_home.to_path_buf(),
            root: project_root.to_path_buf(),
            trusted: project_trusted,
        }
    }

    /// The rule is in the file: if the folder had no stored trust answer (it had no settings
    /// files, or `--trust-project` was given), store "trusted" so the next start loads the
    /// rule without asking about a file the user made.
    fn keep_trusted(&self) -> Result<(), PermissionError> {
        let settings_error = |e: crate::CliError| PermissionError::Settings {
            path: self.home.join("trusted-projects.json"),
            message: e.to_string(),
        };
        if crate::trust::state(&self.home, &self.root).map_err(settings_error)?
            == crate::trust::TrustState::Unknown
        {
            crate::trust::decide(&self.home, &self.root, true).map_err(settings_error)?;
        }
        Ok(())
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

    fn check_with(&self, request: &PermissionRequest, ctx: &CheckContext) -> PermissionDecision {
        self.inner.check_with(request, ctx)
    }

    fn record(
        &self,
        request: &PermissionRequest,
        decision: &ApprovalDecision,
    ) -> Result<(), PermissionError> {
        self.record_with(request, decision, &CheckContext::default())
    }

    fn record_with(
        &self,
        request: &PermissionRequest,
        decision: &ApprovalDecision,
        ctx: &CheckContext,
    ) -> Result<(), PermissionError> {
        if let ApprovalDecision::AllowAlways { rule } = decision {
            // With rules locked by managed settings the engine keeps no approval, so nothing
            // is written either: the rule would never be loaded.
            if self.trusted && !self.inner.rules_locked() {
                self.write_rule(rule)?;
                self.keep_trusted()?;
            }
            return self.inner.record_with(
                request,
                &ApprovalDecision::AllowSession { rule: rule.clone() },
                ctx,
            );
        }
        self.inner.record_with(request, decision, ctx)
    }

    fn mode(&self) -> PermissionMode {
        self.inner.mode()
    }

    fn set_mode(&self, mode: PermissionMode) -> Result<(), PermissionError> {
        self.inner.set_mode(mode)
    }

    fn available_modes(&self) -> Vec<PermissionMode> {
        self.inner.available_modes()
    }

    fn mode_refusal(&self, mode: PermissionMode) -> Option<String> {
        self.inner.mode_refusal(mode)
    }

    fn rules_locked(&self) -> bool {
        self.inner.rules_locked()
    }

    fn set_sandbox_available(&self, available: bool) {
        self.inner.set_sandbox_available(available);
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

    fn bash_request(root: &Path) -> PermissionRequest {
        PermissionRequest {
            tool: "bash".into(),
            kind: ToolKind::Execute,
            target: PermissionTarget::None,
            input: serde_json::json!({}),
            project_root: root.to_path_buf(),
        }
    }

    /// In a folder whose settings are not trusted the local file would be ignored next
    /// time, so "always" is a session approval and nothing is written.
    #[test]
    fn always_in_an_untrusted_folder_is_session_only_and_writes_nothing() {
        let base = std::env::temp_dir().join(format!(
            "manthan-cli-always-untrusted-{}",
            crate::files::now_ms()
        ));
        let root = base.join("repo");
        let home = base.join("home");
        std::fs::create_dir_all(&root).unwrap();
        let inner = Arc::new(StaticPermissionEngine::allow_all());
        let engine = LocalAlways::new(
            Arc::clone(&inner) as Arc<dyn PermissionEngine>,
            &home,
            &root,
            false,
        );
        let always = ApprovalDecision::AllowAlways {
            rule: "Bash(npm test:*)".into(),
        };
        engine.record(&bash_request(&root), &always).unwrap();
        assert!(!root.join(".manthan").exists(), "nothing is written");
        assert!(!home.join("trusted-projects.json").exists());
        let recorded: Vec<_> = inner.recorded().into_iter().map(|(_, d)| d).collect();
        assert_eq!(
            recorded,
            vec![ApprovalDecision::AllowSession {
                rule: "Bash(npm test:*)".into()
            }]
        );
        let _ = std::fs::remove_dir_all(base);
    }

    /// Writing the first settings file of a folder that had none must not make the next
    /// start ask "trust this folder?" about the user's own rule: the answer is stored as yes.
    #[test]
    fn the_first_always_rule_does_not_cause_a_trust_prompt_next_time() {
        let base = std::env::temp_dir().join(format!(
            "manthan-cli-always-first-{}",
            crate::files::now_ms()
        ));
        let root = base.join("repo");
        let home = base.join("home");
        std::fs::create_dir_all(&root).unwrap();
        assert_eq!(
            crate::trust::state(&home, &root).unwrap(),
            crate::trust::TrustState::NothingToTrust
        );
        let engine = LocalAlways::new(
            Arc::new(StaticPermissionEngine::allow_all()),
            &home,
            &root,
            true,
        );
        let always = ApprovalDecision::AllowAlways {
            rule: "Bash(npm test:*)".into(),
        };
        engine.record(&bash_request(&root), &always).unwrap();
        assert_eq!(
            crate::trust::state(&home, &root).unwrap(),
            crate::trust::TrustState::Decided(true)
        );
        let _ = std::fs::remove_dir_all(base);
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
            true,
        );
        let req = bash_request(&root);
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
