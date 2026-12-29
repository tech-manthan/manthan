//! The permission audit log: every decision and every answer, one JSON object per line, in
//! `<home>/projects/<key>/audit.jsonl` (owner-only). Switch: `[permissions] audit`.
//!
//! An entry holds the time, thread and call, the tool, a short summary of the target (the
//! command, the paths, the URL without its query), the decision, the deciding rule with its
//! source, the hooks that answered and who decided (`rule`, `policy`, `mode`, `hook`, `user`).
//! Tool inputs and file contents are never written.
//!
//! [`Audited`] wraps any engine and logs through [`AuditLog`]. Writing never changes a
//! decision: a failed write is remembered ([`AuditLog::last_error`]) and the call goes on.

use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use manthan_agent_protocol::{
    ApprovalDecision, PathAccess, PermissionMode, PermissionTarget, ThreadId,
};
use serde::{Deserialize, Serialize};

use crate::{
    CheckContext, HookPermission, PermissionDecision, PermissionEngine, PermissionError,
    PermissionRequest, Rule, RuleSource,
};

/// Longest target summary written, in characters.
const MAX_TARGET_CHARS: usize = 500;

/// One line of `audit.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditEntry {
    /// UTC time, RFC 3339 with milliseconds.
    pub time: String,
    /// `decision` (the engine's verdict) or `answer` (the user's reply to a question).
    pub event: AuditEvent,
    /// The thread, when core said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<ThreadId>,
    /// The tool call, when core said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_id: Option<String>,
    /// Tool name.
    pub tool: String,
    /// What it touches, shortened.
    pub target: String,
    /// The mode at the time.
    pub mode: PermissionMode,
    /// `allow`, `ask`, `deny` for decisions; `allow_once`, `allow_session`, `allow_always`,
    /// `edit_then_allow`, `deny` for answers.
    pub decision: String,
    /// The deciding rule's pattern.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
    /// Where that rule came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<RuleSource>,
    /// The `PreToolUse` hooks that answered.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hooks: Vec<String>,
    /// Who decided: `rule`, `policy` (managed or org rules), `mode`, `hook`, `user`; absent
    /// while a question waits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approver: Option<String>,
    /// The deny message or the question's reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// The kind of entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditEvent {
    /// The engine's verdict for a call.
    Decision,
    /// The user's answer to a question.
    Answer,
}

type Clock = Box<dyn Fn() -> SystemTime + Send + Sync>;

/// An append-only `audit.jsonl`.
pub struct AuditLog {
    path: PathBuf,
    file: Mutex<Option<File>>,
    last_error: Mutex<Option<String>>,
    clock: Clock,
}

impl AuditLog {
    /// A log at `path`; the file and its directory are made at the first entry, owner-only.
    #[must_use]
    pub fn new(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
            file: Mutex::new(None),
            last_error: Mutex::new(None),
            clock: Box::new(SystemTime::now),
        }
    }

    /// The same with a fixed clock (tests).
    #[must_use]
    pub fn with_clock(mut self, clock: impl Fn() -> SystemTime + Send + Sync + 'static) -> Self {
        self.clock = Box::new(clock);
        self
    }

    /// The file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The last write error, if any.
    #[must_use]
    pub fn last_error(&self) -> Option<String> {
        self.last_error
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The current time as written in entries.
    #[must_use]
    pub fn now(&self) -> String {
        rfc3339((self.clock)())
    }

    /// Appends one entry. Errors are kept in [`AuditLog::last_error`], never returned.
    pub fn append(&self, entry: &AuditEntry) {
        if let Err(e) = self.try_append(entry) {
            *self
                .last_error
                .lock()
                .unwrap_or_else(PoisonError::into_inner) =
                Some(format!("{}: {e}", self.path.display()));
        }
    }

    fn try_append(&self, entry: &AuditEntry) -> std::io::Result<()> {
        let mut line = serde_json::to_string(entry).map_err(std::io::Error::other)?;
        line.push('\n');
        let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        if file.is_none() {
            if let Some(dir) = self.path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let mut open = OpenOptions::new();
            open.create(true).append(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
            let f = open.open(&self.path)?;
            // A file made earlier by someone else keeps no wider rights than the owner's.
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            }
            *file = Some(f);
        }
        match file.as_mut() {
            Some(f) => f.write_all(line.as_bytes()),
            None => Ok(()),
        }
    }
}

/// Reads every entry of an audit file (for `/permissions` and tests). Lines that do not parse
/// are skipped.
pub fn read_audit(path: &Path) -> std::io::Result<Vec<AuditEntry>> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    Ok(text
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect())
}

/// A short summary of what a call touches. Commands and paths as given (capped), URLs without
/// their query and fragment (they may carry tokens).
#[must_use]
pub fn target_summary(tool: &str, target: &PermissionTarget) -> String {
    let list = |paths: &[PathBuf]| {
        paths
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let text = match target {
        PermissionTarget::Command { command, .. } => format!("run {command}"),
        PermissionTarget::Paths {
            paths,
            access: PathAccess::Write,
        } => format!("write {}", list(paths)),
        PermissionTarget::Paths { paths, .. } => format!("read {}", list(paths)),
        PermissionTarget::Url { url } => match url::Url::parse(url) {
            Ok(mut u) => {
                u.set_query(None);
                u.set_fragment(None);
                let _ = u.set_password(None);
                let _ = u.set_username("");
                format!("fetch {u}")
            }
            Err(_) => "fetch (not a URL)".to_owned(),
        },
        PermissionTarget::None => format!("use {tool}"),
    };
    if text.chars().count() > MAX_TARGET_CHARS {
        let mut cut: String = text.chars().take(MAX_TARGET_CHARS).collect();
        cut.push('…');
        cut
    } else {
        text
    }
}

/// An engine whose decisions and answers go to an [`AuditLog`].
pub struct Audited {
    inner: Arc<dyn PermissionEngine>,
    log: Arc<AuditLog>,
}

impl Audited {
    /// Wraps `inner`.
    #[must_use]
    pub fn new(inner: Arc<dyn PermissionEngine>, log: Arc<AuditLog>) -> Self {
        Self { inner, log }
    }

    /// The log.
    #[must_use]
    pub fn log(&self) -> &Arc<AuditLog> {
        &self.log
    }

    fn entry(
        &self,
        request: &PermissionRequest,
        ctx: &CheckContext,
        event: AuditEvent,
    ) -> AuditEntry {
        AuditEntry {
            time: self.log.now(),
            event,
            thread: ctx.thread_id,
            call_id: ctx.call_id.clone(),
            tool: request.tool.clone(),
            target: target_summary(&request.tool, &request.target),
            mode: self.inner.mode(),
            decision: String::new(),
            rule: None,
            source: None,
            hooks: ctx
                .hook
                .as_ref()
                .map(|h| h.hooks.clone())
                .unwrap_or_default(),
            approver: None,
            reason: None,
        }
    }

    fn log_decision(
        &self,
        request: &PermissionRequest,
        ctx: &CheckContext,
        d: &PermissionDecision,
    ) {
        let mut e = self.entry(request, ctx, AuditEvent::Decision);
        let hook = ctx.hook.as_ref().map(|h| h.permission);
        let by_rule = |r: &Rule| {
            if matches!(r.source, RuleSource::Managed | RuleSource::Org) {
                "policy"
            } else {
                "rule"
            }
        };
        match d {
            PermissionDecision::Allow { rule } => {
                e.decision = "allow".into();
                e.approver = Some(
                    match (rule, hook) {
                        (Some(r), _) => by_rule(r),
                        (None, Some(HookPermission::Allow)) => "hook",
                        (None, _) => "mode",
                    }
                    .into(),
                );
                e.rule = rule.as_ref().map(|r| r.pattern.clone());
                e.source = rule.as_ref().map(|r| r.source);
            }
            PermissionDecision::Deny(reason) => {
                e.decision = "deny".into();
                e.approver = Some(
                    match (&reason.rule, hook) {
                        (Some(r), _) => by_rule(r),
                        (None, Some(HookPermission::Deny)) => "hook",
                        (None, _) => "mode",
                    }
                    .into(),
                );
                e.rule = reason.rule.as_ref().map(|r| r.pattern.clone());
                e.source = reason.rule.as_ref().map(|r| r.source);
                e.reason = Some(reason.message.clone());
            }
            PermissionDecision::Ask(ask) => {
                e.decision = "ask".into();
                e.reason = Some(ask.reason.clone());
            }
        }
        self.log.append(&e);
    }
}

impl PermissionEngine for Audited {
    fn check(&self, request: &PermissionRequest) -> PermissionDecision {
        self.check_with(request, &CheckContext::default())
    }

    fn check_with(&self, request: &PermissionRequest, ctx: &CheckContext) -> PermissionDecision {
        let d = self.inner.check_with(request, ctx);
        self.log_decision(request, ctx, &d);
        d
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
        let mut e = self.entry(request, ctx, AuditEvent::Answer);
        e.approver = Some("user".into());
        e.decision = match decision {
            ApprovalDecision::AllowOnce => "allow_once",
            ApprovalDecision::AllowSession { .. } => "allow_session",
            ApprovalDecision::AllowAlways { .. } => "allow_always",
            ApprovalDecision::EditThenAllow { .. } => "edit_then_allow",
            ApprovalDecision::Deny { .. } => "deny",
        }
        .into();
        if let ApprovalDecision::AllowSession { rule } | ApprovalDecision::AllowAlways { rule } =
            decision
        {
            e.rule = Some(rule.clone());
        }
        self.log.append(&e);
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

/// `2026-12-29T10:04:05.123Z`.
fn rfc3339(t: SystemTime) -> String {
    let d = t.duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = d.as_secs();
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    let rem = secs % 86_400;
    let (y, m, day) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60,
        d.subsec_millis()
    )
}

/// Days since 1970-01-01 → (year, month, day), proleptic Gregorian (Howard Hinnant's method).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (
        y,
        u32::try_from(m).unwrap_or(1),
        u32::try_from(d).unwrap_or(1),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn formats_utc_times() {
        assert_eq!(rfc3339(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
        let t = UNIX_EPOCH + Duration::from_millis(1_798_538_645_123);
        assert_eq!(rfc3339(t), "2026-12-29T10:04:05.123Z");
        let leap = UNIX_EPOCH + Duration::from_hours(264_384); // 2000-02-29
        assert_eq!(rfc3339(leap), "2000-02-29T00:00:00.000Z");
    }

    #[test]
    fn summaries_drop_queries_and_cap_length() {
        let url = PermissionTarget::Url {
            url: "https://user:pw@example.org/a?token=secret#x".into(),
        };
        assert_eq!(
            target_summary("web_fetch", &url),
            "fetch https://example.org/a"
        );
        let long = PermissionTarget::Command {
            command: "x".repeat(2000),
            cwd: PathBuf::from("/p"),
        };
        let s = target_summary("bash", &long);
        assert_eq!(s.chars().count(), MAX_TARGET_CHARS + 1);
        assert!(s.ends_with('…'));
        assert_eq!(target_summary("todo", &PermissionTarget::None), "use todo");
        let bad = PermissionTarget::Url { url: "::".into() };
        assert_eq!(target_summary("web_fetch", &bad), "fetch (not a URL)");
    }
}
