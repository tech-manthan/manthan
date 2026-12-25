//! Regression tests from the agent engine review: transcript consistency when an approval inside a
//! batch of parallel reads is interrupted, `Op::Approve` racing the approval item, provider
//! tool call ids that repeat, and `shutdown` racing a turn that was just submitted.

#![allow(clippy::too_many_lines)]

mod common;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use common::*;
use manthan_agent_core::{Agent, CoreAgent};
use manthan_agent_protocol::{
    ApprovalDecision, Event, ItemKind, Op, ThreadId, ToolKind, TurnStatus,
};
use manthan_permissions::testing::{ScriptedApprovalUi, StaticPermissionEngine};
use manthan_permissions::{ApprovalUi, AskPrompt, PermissionDecision};
use manthan_providers::ContentBlock;
use manthan_providers::testing::ScriptedProvider;
use manthan_store::testing::MemoryStore;
use manthan_store::{StoreError, TranscriptEntry, TranscriptStore};
use manthan_tools::testing::FakeTool;
use serde_json::json;

fn ask() -> PermissionDecision {
    PermissionDecision::Ask(AskPrompt {
        reason: "needs approval".to_owned(),
        suggested_rules: Vec::new(),
    })
}

/// Never answers.
struct SilentUi;

#[async_trait]
impl ApprovalUi for SilentUi {
    async fn ask(&self, _: manthan_agent_protocol::ApprovalRequest) -> ApprovalDecision {
        futures::future::pending().await
    }
}

/// Every tool call in the transcript has exactly one result.
fn assert_every_call_answered(entries: &[TranscriptEntry]) {
    let mut calls = Vec::new();
    let mut results = Vec::new();
    for e in entries {
        if let TranscriptEntry::Item { item } = e {
            match &item.kind {
                ItemKind::ToolCall(c) => calls.push(c.call_id.clone()),
                ItemKind::ToolResult(r) => results.push(r.call_id.clone()),
                _ => {}
            }
        }
    }
    for call in &calls {
        let n = results.iter().filter(|r| *r == call).count();
        assert_eq!(n, 1, "call {call:?} has {n} results: {entries:#?}");
    }
}

#[tokio::test]
async fn interrupting_an_approval_in_a_read_batch_answers_every_call() {
    let r1 = Arc::new(FakeTool::new("r1", ToolKind::Read, "one"));
    let r2 = Arc::new(FakeTool::new("r2", ToolKind::Read, "two"));
    let permissions = Arc::new(StaticPermissionEngine::allow_all().with("r2", ask()));
    let provider = Arc::new(ScriptedProvider::new(
        "fake",
        [calls(&[("c1", "r1", json!({})), ("c2", "r2", json!({}))])],
    ));
    let (deps, store) = deps(
        provider,
        vec![r1.clone(), r2.clone()],
        permissions,
        Arc::new(SilentUi),
        test_config(),
    );
    let thread = CoreAgent::new(deps).start_thread(options()).await.unwrap();
    let mut events = thread.subscribe();
    thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    until(&mut events, |e| {
        matches!(e, Event::ApprovalRequested { .. })
    })
    .await;
    thread.submit(Op::Interrupt).await.unwrap();
    assert_eq!(
        status(&until_done(&mut events).await),
        TurnStatus::Interrupted
    );
    assert!(r1.calls().is_empty() && r2.calls().is_empty());
    let entries = store.load(thread.id()).await.unwrap();
    assert_every_call_answered(&entries);
}

/// A transcript store whose appends take a while, so an event can be seen before the append
/// that follows it returns.
struct SlowTranscripts(Arc<MemoryStore>);

#[async_trait]
impl TranscriptStore for SlowTranscripts {
    async fn append(
        &self,
        thread: ThreadId,
        entries: &[TranscriptEntry],
    ) -> Result<(), StoreError> {
        tokio::time::sleep(Duration::from_millis(50)).await;
        self.0.append(thread, entries).await
    }

    async fn load(&self, thread: ThreadId) -> Result<Vec<TranscriptEntry>, StoreError> {
        self.0.load(thread).await
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn op_approve_right_after_the_approval_item_is_accepted() {
    let tool = Arc::new(FakeTool::new("edit", ToolKind::Edit, "edited"));
    let permissions = Arc::new(StaticPermissionEngine::allow_all().with("edit", ask()));
    let provider = Arc::new(ScriptedProvider::new(
        "fake",
        [calls(&[("c1", "edit", json!({}))]), text("ok")],
    ));
    let (mut deps, store) = deps(
        provider,
        vec![tool.clone()],
        permissions,
        Arc::new(SilentUi),
        test_config(),
    );
    deps.transcripts = Arc::new(SlowTranscripts(store));
    let thread = CoreAgent::new(deps).start_thread(options()).await.unwrap();
    let mut events = thread.subscribe();
    thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    // A client that reacts to the approval item (it carries the approval id).
    let seen = until(&mut events, |e| {
        matches!(e, Event::ItemCompleted { item } if matches!(item.kind, ItemKind::ApprovalRequest { .. }))
    })
    .await;
    let Event::ItemCompleted { item } = &seen.last().unwrap().event else {
        unreachable!()
    };
    let ItemKind::ApprovalRequest { approval_id, .. } = &item.kind else {
        unreachable!()
    };
    thread
        .submit(Op::Approve {
            approval_id: *approval_id,
            decision: ApprovalDecision::AllowOnce,
        })
        .await
        .expect("the approval is already waiting");
    assert_eq!(
        status(&until_done(&mut events).await),
        TurnStatus::Completed
    );
    assert_eq!(tool.calls().len(), 1);
}

#[tokio::test]
async fn repeated_or_empty_call_ids_from_the_provider_are_made_unique() {
    let r1 = Arc::new(FakeTool::new("r1", ToolKind::Read, "one"));
    let provider = Arc::new(ScriptedProvider::new(
        "fake",
        [
            calls(&[
                ("dup", "r1", json!({"n": 1})),
                ("dup", "r1", json!({"n": 2})),
                ("", "r1", json!({"n": 3})),
            ]),
            calls(&[("dup", "r1", json!({"n": 4}))]),
            text("ok"),
        ],
    ));
    let (deps, store) = deps(
        provider.clone(),
        vec![r1.clone()],
        Arc::new(StaticPermissionEngine::allow_all()),
        Arc::new(ScriptedApprovalUi::new([])),
        test_config(),
    );
    let thread = CoreAgent::new(deps).start_thread(options()).await.unwrap();
    let mut events = thread.subscribe();
    thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    assert_eq!(
        status(&until_done(&mut events).await),
        TurnStatus::Completed
    );
    assert_eq!(r1.calls().len(), 4);
    let last = provider.requests().last().unwrap().clone();
    let mut uses = Vec::new();
    let mut results = Vec::new();
    for m in &last.messages {
        for b in &m.content {
            match b {
                ContentBlock::ToolUse { id, .. } => uses.push(id.clone()),
                ContentBlock::ToolResult { id, is_error, .. } => {
                    assert!(!is_error, "{last:#?}");
                    results.push(id.clone());
                }
                _ => {}
            }
        }
    }
    assert_eq!(uses.len(), 4);
    let unique: HashSet<_> = uses.iter().collect();
    assert_eq!(unique.len(), 4, "tool_use ids repeat: {uses:?}");
    assert!(uses.iter().all(|id| !id.0.is_empty()));
    assert_eq!(uses, results);
    assert_every_call_answered(&store.load(thread.id()).await.unwrap());
}

#[tokio::test]
async fn shutdown_waits_for_a_turn_submitted_just_before() {
    let provider = Arc::new(ScriptedProvider::new("fake", [text("hi")]));
    let (deps, store) = deps(
        provider,
        vec![],
        Arc::new(StaticPermissionEngine::allow_all()),
        Arc::new(ScriptedApprovalUi::new([])),
        test_config(),
    );
    let thread = CoreAgent::new(deps).start_thread(options()).await.unwrap();
    thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    thread.shutdown().await.unwrap();
    let at_shutdown = store.load(thread.id()).await.unwrap().len();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let later = store.load(thread.id()).await.unwrap();
    assert_eq!(
        later.len(),
        at_shutdown,
        "the transcript changed after shutdown returned: {later:#?}"
    );
    assert!(
        matches!(later.last(), Some(TranscriptEntry::TurnCompleted { .. })) || later.len() == 1
    );
}
