//! End to end against the real permission engine (`manthan_permissions::RuleEngine`) with
//! real rules and modes, the real built-in tools and the real stores, in a temporary home and
//! a temporary sample repository: a deny rule blocks a bash call, an ask in default mode goes
//! through `ApprovalUi`, plan mode refuses an edit, and `@path` mentions of secrets (named
//! directly or through a symlink) are not attached.

#![allow(clippy::too_many_lines, clippy::assert_is_empty)]

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use common::*;
use manthan_agent_core::{
    Agent, AgentConfig, AgentDeps, CoreAgent, ThreadHandle, ThreadOptions, builtin_tools,
    open_stores,
};
use manthan_agent_protocol::{
    ApprovalDecision, Item, ItemKind, Op, PermissionMode, ThreadId, ToolResult, TurnStatus,
    UnixMillis, UserContent, UserInput,
};
use manthan_permissions::testing::ScriptedApprovalUi;
use manthan_permissions::{CliRules, LoadOptions, OrgPolicy, PermissionEngine, RuleEngine};
use manthan_protocol::time::FakeClock;
use manthan_providers::testing::ScriptedProvider;
use manthan_store::{ManthanHome, TranscriptEntry, TranscriptStore};
use serde_json::json;

/// A fresh directory under the system temp dir, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("manthan-perm-{name}-{}", ThreadId::new_v7()));
        std::fs::create_dir_all(&path).unwrap();
        Self(std::fs::canonicalize(path).unwrap())
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Fixture {
    _base: TempDir,
    repo: PathBuf,
    home: ManthanHome,
    user_home: PathBuf,
}

fn fixture() -> Fixture {
    let base = TempDir::new("e2e");
    let repo = base.0.join("repo");
    let user_home = base.0.join("home");
    std::fs::create_dir_all(repo.join("src")).unwrap();
    std::fs::create_dir_all(user_home.join(".manthan")).unwrap();
    std::fs::write(repo.join("src/greeting.txt"), "hello world\n").unwrap();
    std::fs::write(repo.join(".env"), "SECRET_TOKEN=abc123\n").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(repo.join(".env"), repo.join("notes.txt")).unwrap();
    Fixture {
        home: ManthanHome::new(user_home.join(".manthan")),
        _base: base,
        repo,
        user_home,
    }
}

fn engine(f: &Fixture, cli: CliRules) -> Arc<dyn PermissionEngine> {
    let opts = LoadOptions {
        manthan_home: f.home.root().to_path_buf(),
        project_root: f.repo.clone(),
        user_home: Some(f.user_home.clone()),
        allow_bypass: false,
        inspect_fs: true,
        trust_project_settings: true,
    };
    Arc::new(RuleEngine::load(opts, cli, OrgPolicy::default()).unwrap())
}

struct Run {
    thread: Arc<dyn ThreadHandle>,
    provider: Arc<ScriptedProvider>,
    approvals: Arc<ScriptedApprovalUi>,
    transcripts: Arc<dyn TranscriptStore>,
    sessions: Arc<manthan_store::SqliteSessionStore>,
}

async fn start(
    f: &Fixture,
    permissions: Arc<dyn PermissionEngine>,
    mode: PermissionMode,
    script: Vec<manthan_providers::testing::ScriptedResponse>,
    answers: Vec<ApprovalDecision>,
) -> Run {
    let mut config: AgentConfig = test_config();
    config.store.sync_transcripts = false;
    let stores = open_stores(&f.home, &config).await.unwrap();
    let tools = builtin_tools(&config);
    let provider = Arc::new(ScriptedProvider::new("fake", script));
    let approvals = Arc::new(ScriptedApprovalUi::new(answers));
    let deps = AgentDeps {
        providers: BTreeMap::from([("fake".to_owned(), provider.clone() as _)]),
        tools: tools.tools,
        permissions,
        approvals: approvals.clone(),
        sessions: stores.sessions.clone(),
        transcripts: stores.transcripts.clone(),
        memory: stores.memory.clone(),
        clock: Arc::new(FakeClock::new(UnixMillis(1_000))),
        home: f.home.clone(),
        config: Arc::new(config),
    };
    let agent = CoreAgent::new(deps).with_thread_resources(tools.resources);
    let thread = agent
        .start_thread(ThreadOptions {
            cwd: f.repo.clone(),
            project_root: f.repo.clone(),
            model: model(),
            mode,
        })
        .await
        .unwrap();
    Run {
        thread,
        provider,
        approvals,
        transcripts: stores.transcripts.clone(),
        sessions: stores.sessions.clone(),
    }
}

async fn turn(run: &Run, input: UserInput) -> TurnStatus {
    let mut events = run.thread.subscribe();
    run.thread.submit(Op::StartTurn { input }).await.unwrap();
    let events = until_done(&mut events).await;
    status(&events)
}

async fn items(run: &Run) -> Vec<Item> {
    run.transcripts
        .load(run.thread.id())
        .await
        .unwrap()
        .into_iter()
        .filter_map(|e| match e {
            TranscriptEntry::Item { item } => Some(item),
            _ => None,
        })
        .collect()
}

fn result_of<'a>(items: &'a [Item], call: &str) -> &'a ToolResult {
    items
        .iter()
        .find_map(|i| match &i.kind {
            ItemKind::ToolResult(r) if r.call_id.0 == call => Some(r),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no result for {call}: {items:#?}"))
}

async fn finish(run: Run) {
    run.thread.shutdown().await.unwrap();
    run.sessions.close().await;
}

fn greeting(repo: &Path) -> String {
    std::fs::read_to_string(repo.join("src/greeting.txt")).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deny_rule_blocks_a_bash_call() {
    let f = fixture();
    let permissions = engine(
        &f,
        CliRules {
            deny: vec!["Bash(rm:*)".to_owned()],
            ..CliRules::default()
        },
    );
    let run = start(
        &f,
        permissions,
        PermissionMode::Default,
        vec![
            // Even chained behind a harmless command, the `rm` is denied.
            calls(&[(
                "c1",
                "bash",
                json!({"command": "echo hi && rm -f src/greeting.txt"}),
            )]),
            text("Could not delete it."),
        ],
        vec![],
    )
    .await;
    assert_eq!(
        turn(&run, input("delete the greeting")).await,
        TurnStatus::Completed
    );
    let items = items(&run).await;
    let r = result_of(&items, "c1");
    assert!(r.output.is_error, "{r:#?}");
    assert!(r.output.content.contains("Permission denied"), "{r:#?}");
    assert!(run.approvals.asked().is_empty(), "a deny must not ask");
    assert_eq!(greeting(&f.repo), "hello world\n");
    finish(run).await;
}

#[cfg_attr(
    windows,
    ignore = "runs a real command through the bash tool, which needs a POSIX shell (tools.shell) that the Windows runner does not configure"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ask_in_default_mode_goes_through_the_approval_ui() {
    let f = fixture();
    let permissions = engine(&f, CliRules::default());
    let run = start(
        &f,
        permissions,
        PermissionMode::Default,
        vec![
            // Reading is allowed without asking in default mode; edit needs the read first.
            calls(&[("c0", "read", json!({"path": "src/greeting.txt"}))]),
            calls(&[(
                "c1",
                "edit",
                json!({"path": "src/greeting.txt", "old_string": "world", "new_string": "manthan"}),
            )]),
            calls(&[("c2", "bash", json!({"command": "touch made.txt"}))]),
            calls(&[("c3", "bash", json!({"command": "touch other.txt"}))]),
            text("Done."),
        ],
        vec![
            ApprovalDecision::AllowOnce,
            ApprovalDecision::AllowOnce,
            ApprovalDecision::Deny { note: None },
        ],
    )
    .await;
    assert_eq!(
        turn(&run, input("greet manthan")).await,
        TurnStatus::Completed
    );
    let asked = run.approvals.asked();
    assert_eq!(asked.len(), 3, "{asked:#?}");
    assert_eq!(asked[0].prompt.tool, "edit");
    assert_eq!(asked[1].prompt.tool, "bash");
    let items = items(&run).await;
    assert!(!result_of(&items, "c0").output.is_error);
    assert!(!result_of(&items, "c1").output.is_error);
    assert!(!result_of(&items, "c2").output.is_error);
    assert!(result_of(&items, "c3").output.content.contains("denied"));
    assert_eq!(greeting(&f.repo), "hello manthan\n");
    assert!(f.repo.join("made.txt").exists());
    assert!(!f.repo.join("other.txt").exists());
    finish(run).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn plan_mode_refuses_an_edit() {
    let f = fixture();
    let permissions = engine(&f, CliRules::default());
    let run = start(
        &f,
        permissions,
        PermissionMode::Plan,
        vec![
            calls(&[("c0", "read", json!({"path": "src/greeting.txt"}))]),
            calls(&[(
                "c1",
                "edit",
                json!({"path": "src/greeting.txt", "old_string": "world", "new_string": "manthan"}),
            )]),
            calls(&[("c2", "bash", json!({"command": "touch made.txt"}))]),
            text("Here is the plan."),
        ],
        vec![],
    )
    .await;
    assert_eq!(
        turn(&run, input("plan the change")).await,
        TurnStatus::Completed
    );
    let items = items(&run).await;
    assert!(!result_of(&items, "c0").output.is_error);
    for call in ["c1", "c2"] {
        let r = result_of(&items, call);
        assert!(
            r.output.is_error && r.output.content.contains("Permission denied"),
            "{r:#?}"
        );
    }
    assert!(run.approvals.asked().is_empty());
    assert_eq!(greeting(&f.repo), "hello world\n");
    assert!(!f.repo.join("made.txt").exists());
    finish(run).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mentions_of_secrets_are_not_attached() {
    let f = fixture();
    let permissions = engine(&f, CliRules::default());
    let run = start(
        &f,
        permissions,
        PermissionMode::Default,
        vec![text("ok")],
        vec![],
    )
    .await;
    let input = UserInput {
        content: vec![
            UserContent::Text {
                text: "look at".to_owned(),
            },
            UserContent::Mention {
                path: ".env".into(),
            },
            UserContent::Mention {
                path: "notes.txt".into(),
            },
            UserContent::Mention {
                path: "src/greeting.txt".into(),
            },
        ],
    };
    assert_eq!(turn(&run, input).await, TurnStatus::Completed);
    let seen = seen(&run.provider.requests()[0]);
    assert!(!seen.contains("abc123"), "a secret was attached: {seen}");
    assert!(seen.contains("hello world"), "{seen}");
    finish(run).await;
}

/// An engine from merged settings layers, as the CLI builds it.
fn engine_from(
    f: &Fixture,
    files: &[(manthan_settings::SettingsSource, &str)],
    policy: manthan_permissions::EnginePolicy,
) -> Arc<dyn PermissionEngine> {
    let opts = LoadOptions {
        manthan_home: f.home.root().to_path_buf(),
        project_root: f.repo.clone(),
        user_home: Some(f.user_home.clone()),
        allow_bypass: false,
        inspect_fs: true,
        trust_project_settings: true,
    };
    let merged = manthan_settings::testing::layers(files).merge();
    Arc::new(RuleEngine::from_settings(opts, &merged, policy).unwrap())
}

/// Auto mode: local commands and edits run without asking; an outward-facing command asks;
/// a deny rule still denies.
#[cfg_attr(
    windows,
    ignore = "runs a real command through the bash tool, which needs a POSIX shell (tools.shell) that the Windows runner does not configure"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn auto_mode_runs_local_work_and_asks_for_outward_commands() {
    let f = fixture();
    let permissions = engine_from(
        &f,
        &[(
            manthan_settings::SettingsSource::User,
            r#"{"permissions": {"deny": ["Bash(rm:*)"]}}"#,
        )],
        manthan_permissions::EnginePolicy {
            start_mode: Some(PermissionMode::Auto),
            auto_mode_enabled: true,
            sandbox_available: true,
        },
    );
    let run = start(
        &f,
        permissions,
        PermissionMode::Auto,
        vec![
            calls(&[("c1", "bash", json!({"command": "touch made.txt"}))]),
            calls(&[("c2", "read", json!({"path": "src/greeting.txt"}))]),
            calls(&[(
                "c3",
                "edit",
                json!({"path": "src/greeting.txt", "old_string": "world", "new_string": "auto"}),
            )]),
            calls(&[("c4", "bash", json!({"command": "git push origin main"}))]),
            calls(&[("c5", "bash", json!({"command": "rm -f made.txt"}))]),
            text("Done."),
        ],
        vec![ApprovalDecision::Deny { note: None }],
    )
    .await;
    assert_eq!(turn(&run, input("work")).await, TurnStatus::Completed);
    let asked = run.approvals.asked();
    assert_eq!(asked.len(), 1, "{asked:#?}");
    assert!(
        asked[0].prompt.reason.contains("outward-facing"),
        "{asked:#?}"
    );
    let items = items(&run).await;
    assert!(!result_of(&items, "c1").output.is_error);
    assert!(!result_of(&items, "c3").output.is_error);
    assert!(result_of(&items, "c4").output.content.contains("denied"));
    assert!(
        result_of(&items, "c5")
            .output
            .content
            .contains("Permission denied")
    );
    assert!(f.repo.join("made.txt").exists());
    assert_eq!(greeting(&f.repo), "hello auto\n");
    finish(run).await;
}

/// The audit log gets every decision and answer of a turn, without file contents.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_is_written_to_the_audit_log() {
    use manthan_permissions::audit::{AuditEvent, read_audit};
    let f = fixture();
    let path = f.home.root().join("projects/repo/audit.jsonl");
    let log = Arc::new(manthan_permissions::AuditLog::new(&path));
    let permissions: Arc<dyn PermissionEngine> = Arc::new(manthan_permissions::Audited::new(
        engine(
            &f,
            CliRules {
                deny: vec!["Bash(curl:*)".to_owned()],
                ..CliRules::default()
            },
        ),
        Arc::clone(&log),
    ));
    let run = start(
        &f,
        permissions,
        PermissionMode::Default,
        vec![
            calls(&[("c1", "bash", json!({"command": "curl https://x.example"}))]),
            calls(&[(
                "c2",
                "write",
                json!({"path": "new.txt", "content": "TOP SECRET CONTENT"}),
            )]),
            text("Done."),
        ],
        vec![ApprovalDecision::AllowOnce],
    )
    .await;
    assert_eq!(turn(&run, input("go")).await, TurnStatus::Completed);
    finish(run).await;
    assert!(log.last_error().is_none(), "{:?}", log.last_error());
    let entries = read_audit(&path).unwrap();
    let seen: Vec<(AuditEvent, &str, &str)> = entries
        .iter()
        .map(|e| (e.event, e.tool.as_str(), e.decision.as_str()))
        .collect();
    assert!(
        seen.contains(&(AuditEvent::Decision, "bash", "deny")),
        "{seen:?}"
    );
    assert!(
        seen.contains(&(AuditEvent::Decision, "write", "ask")),
        "{seen:?}"
    );
    assert!(
        seen.contains(&(AuditEvent::Answer, "write", "allow_once")),
        "{seen:?}"
    );
    let deny = entries.iter().find(|e| e.decision == "deny").unwrap();
    assert_eq!(deny.rule.as_deref(), Some("Bash(curl:*)"));
    assert_eq!(deny.approver.as_deref(), Some("rule"));
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("TOP SECRET CONTENT"), "{text}");
}
