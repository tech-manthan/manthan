//! End to end: the real built-in tools and the real stores in a temporary home, driven by the
//! scripted provider through read → edit → bash in a temporary sample repository.

#![allow(clippy::too_many_lines, clippy::assert_is_empty)]

mod common;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use common::*;
use manthan_agent_core::{Agent, AgentDeps, CoreAgent, ThreadOptions, builtin_tools, open_stores};
use manthan_agent_protocol::{
    ApprovalDecision, Event, ItemKind, Op, PermissionMode, ThreadId, TurnStatus, UnixMillis,
};
use manthan_permissions::testing::{ScriptedApprovalUi, StaticPermissionEngine};
use manthan_permissions::{AskPrompt, PermissionDecision};
use manthan_protocol::time::FakeClock;
use manthan_providers::testing::ScriptedProvider;
use manthan_store::{ManthanHome, SessionFilter, SessionStore, TranscriptEntry, TranscriptStore};
use serde_json::json;

/// A fresh directory under the system temp dir, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("manthan-core-{name}-{}", ThreadId::new_v7()));
        std::fs::create_dir_all(&path).unwrap();
        Self(std::fs::canonicalize(path).unwrap())
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn ask(reason: &str) -> PermissionDecision {
    PermissionDecision::Ask(AskPrompt {
        reason: reason.to_owned(),
        suggested_rules: Vec::new(),
    })
}

#[cfg_attr(
    windows,
    ignore = "runs a real command through the bash tool, which needs a POSIX shell (tools.shell) that the Windows runner does not configure"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn read_edit_bash_with_real_tools_and_store() {
    let home_dir = TempDir::new("home");
    let repo = TempDir::new("repo");
    std::fs::create_dir_all(repo.0.join("src")).unwrap();
    std::fs::write(repo.0.join("src/greeting.txt"), "hello world\n").unwrap();
    std::fs::write(repo.0.join("AGENTS.md"), "Run checks with cat.\n").unwrap();

    let mut config = test_config();
    config.store.sync_transcripts = false;
    let home = ManthanHome::new(&home_dir.0);
    let stores = open_stores(&home, &config).await.unwrap();
    let tools = builtin_tools(&config);
    let provider = Arc::new(ScriptedProvider::new(
        "fake",
        [
            calls(&[("c1", "read", json!({"path": "src/greeting.txt"}))]),
            calls(&[(
                "c2",
                "edit",
                json!({"path": "src/greeting.txt", "old_string": "world", "new_string": "manthan"}),
            )]),
            calls(&[("c3", "bash", json!({"command": "cat src/greeting.txt"}))]),
            text("Changed the greeting and checked it."),
        ],
    ));
    let permissions = Arc::new(
        StaticPermissionEngine::allow_all()
            .with("edit", ask("edits need approval"))
            .with("bash", ask("commands need approval")),
    );
    let approvals = Arc::new(ScriptedApprovalUi::new([
        ApprovalDecision::AllowOnce,
        ApprovalDecision::AllowOnce,
    ]));
    let deps = AgentDeps {
        providers: BTreeMap::from([("fake".to_owned(), provider.clone() as _)]),
        tools: tools.tools,
        permissions,
        approvals: approvals.clone(),
        sessions: stores.sessions.clone(),
        transcripts: stores.transcripts.clone(),
        memory: stores.memory.clone(),
        clock: Arc::new(FakeClock::new(UnixMillis(1_000))),
        home: home.clone(),
        config: Arc::new(config),
    };
    let agent = CoreAgent::new(deps.clone()).with_thread_resources(tools.resources);
    let options = ThreadOptions {
        cwd: repo.0.clone(),
        project_root: repo.0.clone(),
        model: model(),
        mode: PermissionMode::Default,
    };
    let thread = agent.start_thread(options.clone()).await.unwrap();
    let mut events = thread.subscribe();
    thread
        .submit(Op::StartTurn {
            input: input("Greet manthan instead of the world."),
        })
        .await
        .unwrap();
    let events = until_done(&mut events).await;
    assert_eq!(status(&events), TurnStatus::Completed, "{events:#?}");

    assert_eq!(
        std::fs::read_to_string(repo.0.join("src/greeting.txt")).unwrap(),
        "hello manthan\n"
    );
    assert_eq!(approvals.asked().len(), 2);
    let requests = provider.requests();
    assert!(
        requests[0]
            .system
            .iter()
            .any(|s| s.contains("Run checks with cat."))
    );
    let read = seen(&requests[1]);
    assert!(read.contains("hello world"), "{read}");
    let bash = seen(&requests[3]);
    assert!(bash.contains("hello manthan"), "{bash}");
    let previews: Vec<_> = approvals
        .asked()
        .into_iter()
        .map(|a| a.prompt.detail)
        .collect();
    assert!(
        matches!(&previews[0], manthan_agent_protocol::ApprovalDetail::FileChange { diff, .. } if diff.contains("+hello manthan"))
    );
    assert!(
        matches!(&previews[1], manthan_agent_protocol::ApprovalDetail::Command { command, .. } if command == "cat src/greeting.txt")
    );
    assert!(events.iter().any(|e| matches!(
        &e.event,
        Event::ItemDelta {
            delta: manthan_agent_protocol::ItemDelta::ToolOutput { .. },
            ..
        }
    )));
    thread.shutdown().await.unwrap();

    // The transcript on disk holds the whole turn; the index lists and finds the session.
    let entries = stores.transcripts.load(thread.id()).await.unwrap();
    let results = entries
        .iter()
        .filter(|e| matches!(e, TranscriptEntry::Item { item } if matches!(item.kind, ItemKind::ToolResult(_))))
        .count();
    assert_eq!(results, 3);
    assert!(matches!(
        entries.last(),
        Some(TranscriptEntry::TurnCompleted {
            status: TurnStatus::Completed,
            ..
        })
    ));
    let listed = stores
        .sessions
        .list(SessionFilter::default())
        .await
        .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].turn_count, 1);
    let hits = stores
        .sessions
        .search("greeting", SessionFilter::default())
        .await
        .unwrap();
    assert!(!hits.is_empty());

    // A new agent over the same home resumes it.
    provider.push(text("It says hello manthan."));
    let again = CoreAgent::new(deps);
    let resumed = again.resume_thread(thread.id(), options).await.unwrap();
    let mut events = resumed.subscribe();
    resumed
        .submit(Op::StartTurn {
            input: input("What does it say now?"),
        })
        .await
        .unwrap();
    assert_eq!(
        status(&until_done(&mut events).await),
        TurnStatus::Completed
    );
    let last = provider.requests().last().unwrap().clone();
    assert!(seen(&last).contains("hello manthan"));
    resumed.shutdown().await.unwrap();
    stores.sessions.close().await;
}
