//! Fakes: an engine with fixed answers and an approval UI that replays answers.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Mutex, PoisonError};

use async_trait::async_trait;
use manthan_agent_protocol::{ApprovalDecision, ApprovalRequest, PermissionMode};

use crate::{
    ApprovalUi, PermissionDecision, PermissionEngine, PermissionError, PermissionRequest, Rule,
};

/// Answers per tool name, with a fallback; records every check and answer.
pub struct StaticPermissionEngine {
    by_tool: BTreeMap<String, PermissionDecision>,
    fallback: PermissionDecision,
    mode: Mutex<PermissionMode>,
    recorded: Mutex<Vec<(PermissionRequest, ApprovalDecision)>>,
    checked: Mutex<Vec<PermissionRequest>>,
}

impl StaticPermissionEngine {
    /// Every call gets `fallback`.
    pub fn new(fallback: PermissionDecision) -> Self {
        Self {
            by_tool: BTreeMap::new(),
            fallback,
            mode: Mutex::new(PermissionMode::Default),
            recorded: Mutex::default(),
            checked: Mutex::default(),
        }
    }

    /// Allows everything.
    pub fn allow_all() -> Self {
        Self::new(PermissionDecision::Allow { rule: None })
    }

    /// Calls to `tool` get `decision`.
    #[must_use]
    pub fn with(mut self, tool: &str, decision: PermissionDecision) -> Self {
        self.by_tool.insert(tool.to_owned(), decision);
        self
    }

    /// Every request checked, in order.
    pub fn checked(&self) -> Vec<PermissionRequest> {
        self.checked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Every answer recorded, in order.
    pub fn recorded(&self) -> Vec<(PermissionRequest, ApprovalDecision)> {
        self.recorded
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl PermissionEngine for StaticPermissionEngine {
    fn check(&self, request: &PermissionRequest) -> PermissionDecision {
        self.checked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(request.clone());
        self.by_tool
            .get(&request.tool)
            .unwrap_or(&self.fallback)
            .clone()
    }

    fn record(
        &self,
        request: &PermissionRequest,
        decision: &ApprovalDecision,
    ) -> Result<(), PermissionError> {
        self.recorded
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((request.clone(), decision.clone()));
        Ok(())
    }

    fn mode(&self) -> PermissionMode {
        *self.mode.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set_mode(&self, mode: PermissionMode) -> Result<(), PermissionError> {
        *self.mode.lock().unwrap_or_else(PoisonError::into_inner) = mode;
        Ok(())
    }

    fn rules(&self) -> Vec<Rule> {
        Vec::new()
    }

    fn remove_rule(&self, _rule: &Rule) -> Result<(), PermissionError> {
        Ok(())
    }
}

/// Replays answers in order; answers `Deny` when they run out. Records every request.
#[derive(Default)]
pub struct ScriptedApprovalUi {
    answers: Mutex<VecDeque<ApprovalDecision>>,
    asked: Mutex<Vec<ApprovalRequest>>,
}

impl ScriptedApprovalUi {
    /// An approval UI that gives these answers.
    pub fn new(answers: impl IntoIterator<Item = ApprovalDecision>) -> Self {
        Self {
            answers: Mutex::new(answers.into_iter().collect()),
            asked: Mutex::default(),
        }
    }

    /// Every request shown, in order.
    pub fn asked(&self) -> Vec<ApprovalRequest> {
        self.asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

#[async_trait]
impl ApprovalUi for ScriptedApprovalUi {
    async fn ask(&self, request: ApprovalRequest) -> ApprovalDecision {
        self.asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(request);
        self.answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front()
            .unwrap_or(ApprovalDecision::Deny { note: None })
    }
}
