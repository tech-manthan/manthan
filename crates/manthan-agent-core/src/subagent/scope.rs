//! A subagent's permission mode: the parent's or narrower, never wider.

use std::sync::Arc;

use manthan_agent_protocol::{ApprovalDecision, PermissionMode, ToolKind};
use manthan_permissions::{
    AskPrompt, CheckContext, DenyReason, PermissionDecision, PermissionEngine, PermissionError,
    PermissionRequest,
};

/// How much a mode lets run without asking, lowest first.
pub(crate) fn width(mode: PermissionMode) -> u8 {
    match mode {
        PermissionMode::Plan => 0,
        PermissionMode::Default => 1,
        PermissionMode::AcceptEdits => 2,
        PermissionMode::Auto => 3,
        PermissionMode::Bypass => 4,
    }
}

/// Parses a mode name as the `task` tool takes it.
pub(crate) fn parse_mode(name: &str) -> Option<PermissionMode> {
    Some(match name {
        "plan" => PermissionMode::Plan,
        "default" => PermissionMode::Default,
        "accept_edits" | "acceptEdits" => PermissionMode::AcceptEdits,
        "auto" => PermissionMode::Auto,
        "bypass" | "bypassPermissions" => PermissionMode::Bypass,
        _ => return None,
    })
}

/// The parent's engine, seen through a narrower mode. `plan` refuses every tool that changes
/// something; `default` (under a wider parent mode) asks where the parent's mode alone would
/// have allowed a change. Rules that allow, ask or deny still apply as they are.
pub(crate) struct ScopedEngine {
    pub inner: Arc<dyn PermissionEngine>,
    pub mode: PermissionMode,
}

impl ScopedEngine {
    fn narrow(
        &self,
        request: &PermissionRequest,
        decision: PermissionDecision,
    ) -> PermissionDecision {
        if request.kind == ToolKind::Read || request.kind == ToolKind::Internal {
            return decision;
        }
        match (self.mode, decision) {
            (_, d @ PermissionDecision::Deny(_)) => d,
            (PermissionMode::Plan, _) => PermissionDecision::Deny(DenyReason {
                message: format!(
                    "this subagent runs in plan mode: {} is not allowed",
                    request.tool
                ),
                rule: None,
            }),
            (PermissionMode::Default, PermissionDecision::Allow { rule: None }) => {
                PermissionDecision::Ask(AskPrompt {
                    reason: "the subagent runs in default mode".to_owned(),
                    suggested_rules: Vec::new(),
                })
            }
            (_, d) => d,
        }
    }
}

impl PermissionEngine for ScopedEngine {
    fn check(&self, request: &PermissionRequest) -> PermissionDecision {
        self.narrow(request, self.inner.check(request))
    }

    fn check_with(&self, request: &PermissionRequest, ctx: &CheckContext) -> PermissionDecision {
        self.narrow(request, self.inner.check_with(request, ctx))
    }

    fn record(
        &self,
        request: &PermissionRequest,
        decision: &ApprovalDecision,
    ) -> Result<(), PermissionError> {
        self.inner.record(request, decision)
    }

    fn record_with(
        &self,
        request: &PermissionRequest,
        decision: &ApprovalDecision,
        ctx: &CheckContext,
    ) -> Result<(), PermissionError> {
        self.inner.record_with(request, decision, ctx)
    }

    fn mode(&self) -> PermissionMode {
        self.mode
    }

    fn set_mode(&self, mode: PermissionMode) -> Result<(), PermissionError> {
        if mode == self.mode {
            Ok(())
        } else {
            Err(PermissionError::ModeNotAllowed(mode))
        }
    }

    fn available_modes(&self) -> Vec<PermissionMode> {
        vec![self.mode]
    }

    fn rules_locked(&self) -> bool {
        self.inner.rules_locked()
    }

    fn set_sandbox_available(&self, available: bool) {
        self.inner.set_sandbox_available(available);
    }

    fn rules(&self) -> Vec<manthan_permissions::Rule> {
        self.inner.rules()
    }

    fn remove_rule(&self, rule: &manthan_permissions::Rule) -> Result<(), PermissionError> {
        self.inner.remove_rule(rule)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use manthan_agent_protocol::PermissionTarget;
    use manthan_permissions::testing::StaticPermissionEngine;

    fn request(kind: ToolKind) -> PermissionRequest {
        PermissionRequest {
            tool: "write".to_owned(),
            kind,
            target: PermissionTarget::None,
            input: serde_json::json!({}),
            project_root: "/p".into(),
        }
    }

    #[test]
    fn modes_are_ordered_and_parsed() {
        assert!(width(PermissionMode::Plan) < width(PermissionMode::Default));
        assert!(width(PermissionMode::AcceptEdits) < width(PermissionMode::Bypass));
        assert_eq!(parse_mode("plan"), Some(PermissionMode::Plan));
        assert_eq!(parse_mode("acceptEdits"), Some(PermissionMode::AcceptEdits));
        assert_eq!(parse_mode("wide"), None);
    }

    #[test]
    fn plan_refuses_changes_and_default_asks() {
        let inner: Arc<dyn PermissionEngine> = Arc::new(StaticPermissionEngine::allow_all());
        let plan = ScopedEngine {
            inner: Arc::clone(&inner),
            mode: PermissionMode::Plan,
        };
        assert!(matches!(
            plan.check(&request(ToolKind::Edit)),
            PermissionDecision::Deny(_)
        ));
        assert!(matches!(
            plan.check(&request(ToolKind::Read)),
            PermissionDecision::Allow { .. }
        ));
        let default = ScopedEngine {
            inner,
            mode: PermissionMode::Default,
        };
        assert!(matches!(
            default.check(&request(ToolKind::Execute)),
            PermissionDecision::Ask(_)
        ));
        assert_eq!(default.mode(), PermissionMode::Default);
        assert!(default.set_mode(PermissionMode::Bypass).is_err());
        assert!(default.set_mode(PermissionMode::Default).is_ok());
    }
}
