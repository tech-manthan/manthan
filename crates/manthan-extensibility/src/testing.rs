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
