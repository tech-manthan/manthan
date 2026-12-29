//! Checkpoints and rewind, session titles, org and auto memory, semantic recall and a long
//! session with repeated compaction, through the core with the real built-in tools and the
//! real stores in a temporary home and project.

#![allow(clippy::too_many_lines, clippy::assert_is_empty)]

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use common::*;
use manthan_agent_core::{
    Agent, AgentConfig, AgentDeps, CoreAgent, ThreadHandle, ThreadOptions, builtin_tools,
    open_stores,
};
use manthan_agent_protocol::{
    AgentErrorCode, Checkpoint, Event, EventEnvelope, ItemKind, Op, PermissionMode, RewindScope,
    ThreadId, TurnStatus, UnixMillis,
};
use manthan_permissions::testing::{ScriptedApprovalUi, StaticPermissionEngine};
use manthan_protocol::time::FakeClock;
use manthan_providers::testing::{ScriptedProvider, ScriptedResponse};
use manthan_providers::{
    ChatRequest, ModelCapabilities, ModelInfo, ModelProvider, ProviderError, ProviderStream,
    TokenCount,
};
use manthan_store::{ManthanHome, ProjectKey, SessionStore, TranscriptEntry, TranscriptStore};
use serde_json::json;

/// A fresh directory under the system temp dir, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("manthan-ctx-{}", ThreadId::new_v7()));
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
}

fn fixture() -> Fixture {
    let base = TempDir::new();
    let repo = base.0.join("repo");
    std::fs::create_dir_all(repo.join("src")).unwrap();
    std::fs::create_dir_all(base.0.join("home/.manthan")).unwrap();
    Fixture {
        home: ManthanHome::new(base.0.join("home/.manthan")),
        _base: base,
        repo,
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The project's own git repository, as a snapshot to compare.
fn project_git_state(repo: &Path) -> (String, String, Vec<String>) {
    let mut refs: Vec<String> = git(repo, &["for-each-ref", "--format=%(refname)"])
        .lines()
        .map(str::to_owned)
        .collect();
    refs.sort();
    (
        git(repo, &["rev-parse", "HEAD"]),
        git(repo, &["status", "--porcelain", "--untracked-files=all"]),
        refs,
    )
}

/// An embeddings provider that counts topic words (`tabs`, `database`, `deploy`).
#[derive(Default)]
struct TopicEmbedder {
    calls: Mutex<Vec<Vec<String>>>,
    fail: bool,
}

#[async_trait]
impl ModelProvider for TopicEmbedder {
    fn name(&self) -> &'static str {
        "emb"
    }
    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        Ok(Vec::new())
    }
    async fn capabilities(&self, _model: &str) -> Result<ModelCapabilities, ProviderError> {
        Ok(ScriptedProvider::default_capabilities())
    }
    async fn stream_chat(&self, _request: ChatRequest) -> Result<ProviderStream, ProviderError> {
        Err(ProviderError::Unsupported("embeddings only".to_owned()))
    }
    async fn count_tokens(&self, _request: &ChatRequest) -> Result<TokenCount, ProviderError> {
        Err(ProviderError::Unsupported("embeddings only".to_owned()))
    }
    async fn embed(&self, _model: &str, inputs: &[String]) -> Result<Vec<Vec<f32>>, ProviderError> {
        self.calls.lock().unwrap().push(inputs.to_vec());
        if self.fail {
            return Err(ProviderError::Unavailable("embeddings are down".to_owned()));
        }
        Ok(inputs
            .iter()
            .map(|t| {
                let t = t.to_lowercase();
                ["tabs", "database", "deploy"]
                    .iter()
                    .map(|w| {
                        #[allow(clippy::cast_precision_loss)]
                        let n = t.matches(w).count() as f32;
                        n
                    })
                    .chain([0.01])
                    .collect()
            })
            .collect())
    }
}

struct Run {
    agent: CoreAgent,
    thread: Arc<dyn ThreadHandle>,
    provider: Arc<ScriptedProvider>,
    transcripts: Arc<dyn TranscriptStore>,
    sessions: Arc<manthan_store::SqliteSessionStore>,
    repo: PathBuf,
}

fn options(repo: &Path) -> ThreadOptions {
    ThreadOptions {
        cwd: repo.to_owned(),
        project_root: repo.to_owned(),
        model: model(),
        mode: PermissionMode::Default,
    }
}

async fn start_with(
    f: &Fixture,
    config: AgentConfig,
    script: Vec<ScriptedResponse>,
    caps: Option<ModelCapabilities>,
    extra: Vec<(&str, Arc<dyn ModelProvider>)>,
    org: Option<&str>,
) -> Run {
    let mut config = config;
    config.store.sync_transcripts = false;
    let stores = open_stores(&f.home, &config).await.unwrap();
    let tools = builtin_tools(&config);
    let mut provider = ScriptedProvider::new("fake", script);
    if let Some(caps) = caps {
        provider = provider.with_capabilities(caps);
    }
    let provider = Arc::new(provider);
    let mut providers: BTreeMap<String, Arc<dyn ModelProvider>> =
        BTreeMap::from([("fake".to_owned(), provider.clone() as _)]);
    for (name, p) in extra {
        providers.insert(name.to_owned(), p);
    }
    let deps = AgentDeps {
        providers,
        tools: tools.tools,
        permissions: Arc::new(StaticPermissionEngine::allow_all()),
        approvals: Arc::new(ScriptedApprovalUi::new([])),
        sessions: stores.sessions.clone(),
        transcripts: stores.transcripts.clone(),
        memory: stores.memory.clone(),
        clock: Arc::new(FakeClock::new(UnixMillis(1_000))),
        home: f.home.clone(),
        config: Arc::new(config),
    };
    let mut agent = CoreAgent::new(deps).with_thread_resources(tools.resources);
    if let Some(org) = org {
        agent = agent.with_org_memory(org);
    }
    let thread = agent.start_thread(options(&f.repo)).await.unwrap();
    Run {
        agent,
        thread,
        provider,
        transcripts: stores.transcripts.clone(),
        sessions: stores.sessions.clone(),
        repo: f.repo.clone(),
    }
}

async fn start(f: &Fixture, config: AgentConfig, script: Vec<ScriptedResponse>) -> Run {
    start_with(f, config, script, None, Vec::new(), None).await
}

async fn turn(run: &Run, text: &str) -> Vec<EventEnvelope> {
    let mut events = run.thread.subscribe();
    run.thread
        .submit(Op::StartTurn { input: input(text) })
        .await
        .unwrap();
    until_done(&mut events).await
}

fn checkpoints_of(events: &[EventEnvelope]) -> Vec<Checkpoint> {
    events
        .iter()
        .filter_map(|e| match &e.event {
            Event::CheckpointCreated { checkpoint } => Some(checkpoint.clone()),
            _ => None,
        })
        .collect()
}

fn warnings_of(events: &[EventEnvelope]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match &e.event {
            Event::Warning { message } => Some(message.clone()),
            _ => None,
        })
        .collect()
}

/// Submits a rewind; the events it emitted and its result.
async fn rewind(
    run: &Run,
    id: manthan_agent_protocol::CheckpointId,
    scope: RewindScope,
) -> (
    Vec<EventEnvelope>,
    Result<(), manthan_agent_protocol::AgentError>,
) {
    let mut events = run.thread.subscribe();
    let result = run
        .thread
        .submit(Op::Rewind {
            checkpoint_id: id,
            scope,
        })
        .await;
    let mut seen = Vec::new();
    if result.is_ok() {
        seen = until(&mut events, |e| matches!(e, Event::Rewound { .. })).await;
    }
    (seen, result)
}

fn checkpoint_config() -> AgentConfig {
    let mut config = test_config();
    config.checkpoints.enabled = true;
    config.checkpoints.max_file_bytes = 1_024;
    config
}

fn read(repo: &Path, rel: &str) -> Option<Vec<u8>> {
    std::fs::read(repo.join(rel)).ok()
}

async fn finish(run: Run) {
    run.thread.shutdown().await.unwrap();
    run.sessions.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn checkpoints_are_off_by_default() {
    let f = fixture();
    let run = start(
        &f,
        test_config(),
        vec![
            calls(&[(
                "c1",
                "write",
                json!({"path": "src/new.txt", "content": "x"}),
            )]),
            text("Done."),
        ],
    )
    .await;
    let events = turn(&run, "write it").await;
    assert_eq!(status(&events), TurnStatus::Completed);
    assert!(checkpoints_of(&events).is_empty());
    let dir = f.home.checkpoints_dir(&ProjectKey::for_root(&f.repo));
    assert!(!dir.exists(), "{}", dir.display());
    let (_, result) = rewind(
        &run,
        manthan_agent_protocol::CheckpointId::new_v7(),
        RewindScope::Both,
    )
    .await;
    assert_eq!(result.unwrap_err().code, AgentErrorCode::Config);
    finish(run).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rewinding_files_restores_text_binary_new_and_deleted_files_and_leaves_git_alone() {
    let f = fixture();
    // A real project repository with a commit, a tracked file, an ignored file, an untracked
    // binary file, a large file and an executable script.
    git(&f.repo, &["init", "-q"]);
    std::fs::write(f.repo.join(".gitignore"), "ignored.log\n").unwrap();
    std::fs::write(f.repo.join("src/a.txt"), "tracked v1\n").unwrap();
    git(&f.repo, &["add", "."]);
    git(&f.repo, &["commit", "-qm", "init"]);
    std::fs::write(f.repo.join("ignored.log"), "outside git v1\n").unwrap();
    let binary: Vec<u8> = (0..=255u8).chain([0, 0, 255, 10, 13]).collect();
    std::fs::write(f.repo.join("blob.bin"), &binary).unwrap();
    std::fs::write(f.repo.join("big.txt"), "b".repeat(4_096)).unwrap();
    std::fs::write(f.repo.join("run.sh"), "#!/bin/sh\necho v1\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(
            f.repo.join("run.sh"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
    }
    let git_before = project_git_state(&f.repo);

    let run = start(
        &f,
        checkpoint_config(),
        vec![
            text("Looked around."),
            calls(&[
                (
                    "c1",
                    "write",
                    json!({"path": "src/a.txt", "content": "tracked v2\n"}),
                ),
                (
                    "c2",
                    "write",
                    json!({"path": "ignored.log", "content": "outside git v2\n"}),
                ),
                (
                    "c3",
                    "write",
                    json!({"path": "blob.bin", "content": "now text"}),
                ),
                (
                    "c4",
                    "write",
                    json!({"path": "big.txt", "content": "small now"}),
                ),
                (
                    "c5",
                    "write",
                    json!({"path": "src/created.txt", "content": "new"}),
                ),
                (
                    "c6",
                    "write",
                    json!({"path": "run.sh", "content": "#!/bin/sh\necho v2\n"}),
                ),
            ]),
            text("Changed six files."),
            calls(&[(
                "c7",
                "write",
                json!({"path": "src/a.txt", "content": "tracked v3\n"}),
            )]),
            text("Changed it again."),
        ],
    )
    .await;
    let first = turn(&run, "look").await;
    let first = checkpoints_of(&first);
    assert_eq!(first.len(), 1);
    assert!(first[0].files.is_empty());
    let second = turn(&run, "change things").await;
    assert_eq!(status(&second), TurnStatus::Completed);
    let second = checkpoints_of(&second);
    assert_eq!(second.len(), 1);
    let mut files: Vec<String> = second[0]
        .files
        .iter()
        .map(|p| p.display().to_string())
        .collect();
    files.sort();
    assert_eq!(
        files,
        [
            "big.txt",
            "blob.bin",
            "ignored.log",
            "run.sh",
            "src/a.txt",
            "src/created.txt"
        ]
    );
    let third = checkpoints_of(&turn(&run, "again").await);
    assert_eq!(third.len(), 1);

    // The index and the transcript know all three, oldest first.
    let indexed = run.sessions.checkpoints(run.thread.id()).await.unwrap();
    assert_eq!(
        indexed.iter().map(|r| r.checkpoint.id).collect::<Vec<_>>(),
        [first[0].id, second[0].id, third[0].id]
    );
    assert!(indexed[0].commit.is_none() && indexed[1].commit.is_some());

    let (events, result) = rewind(&run, first[0].id, RewindScope::Files).await;
    result.unwrap();
    assert!(events.iter().any(|e| matches!(&e.event, Event::Rewound { checkpoint_id, scope: RewindScope::Files, .. } if *checkpoint_id == first[0].id)));
    let warnings = warnings_of(&events);
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("big.txt") && w.contains("max_file_bytes")),
        "{warnings:?}"
    );
    assert_eq!(read(&run.repo, "src/a.txt").unwrap(), b"tracked v1\n");
    assert_eq!(read(&run.repo, "ignored.log").unwrap(), b"outside git v1\n");
    assert_eq!(read(&run.repo, "blob.bin").unwrap(), binary);
    assert_eq!(read(&run.repo, "run.sh").unwrap(), b"#!/bin/sh\necho v1\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(run.repo.join("run.sh"))
            .unwrap()
            .permissions()
            .mode();
        assert_ne!(mode & 0o111, 0, "{mode:o}");
    }
    assert_eq!(
        read(&run.repo, "src/created.txt"),
        None,
        "a created file is deleted"
    );
    assert_eq!(
        read(&run.repo, "big.txt").unwrap(),
        b"small now",
        "too large to keep"
    );
    // The project's own repository is as it was before the session; the shadow lives under
    // the home.
    assert_eq!(project_git_state(&run.repo), git_before);
    let shadow = f.home.checkpoints_dir(&ProjectKey::for_root(&f.repo));
    assert!(shadow.join("HEAD").is_file(), "{}", shadow.display());
    assert!(!shadow.starts_with(&f.repo));

    // Later checkpoints are gone; the one rewound to stays.
    let indexed = run.sessions.checkpoints(run.thread.id()).await.unwrap();
    assert_eq!(indexed.len(), 1);
    let (_, result) = rewind(&run, third[0].id, RewindScope::Files).await;
    assert_eq!(result.unwrap_err().code, AgentErrorCode::Config);
    // The model hears which files changed under it with the next message.
    run.provider.push(text("Noted."));
    turn(&run, "what now").await;
    let last = run.provider.requests().pop().unwrap();
    let seen = seen(&last);
    assert!(
        seen.contains("<rewind-note>") && seen.contains("- src/a.txt"),
        "{seen}"
    );
    finish(run).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rewinding_the_conversation_drops_later_turns_and_survives_resume() {
    let f = fixture();
    std::fs::write(f.repo.join("notes.md"), "v1\n").unwrap();
    let run = start(
        &f,
        checkpoint_config(),
        vec![
            text("First answer."),
            calls(&[(
                "c1",
                "write",
                json!({"path": "notes.md", "content": "v2\n"}),
            )]),
            text("Second answer, wrote notes."),
            text("Third answer."),
        ],
    )
    .await;
    let a = checkpoints_of(&turn(&run, "first question").await);
    turn(&run, "second question").await;
    let (_, result) = rewind(&run, a[0].id, RewindScope::Conversation).await;
    result.unwrap();
    // Files stay as they are with the conversation scope.
    assert_eq!(read(&run.repo, "notes.md").unwrap(), b"v2\n");
    turn(&run, "third question").await;
    let last = run.provider.requests().pop().unwrap();
    let text_seen = seen(&last);
    assert!(text_seen.contains("first question") && text_seen.contains("First answer."));
    assert!(!text_seen.contains("second question"), "{text_seen}");
    assert!(text_seen.contains("kept the files") && text_seen.contains("- notes.md"));

    // The transcript keeps everything and records the rewind; a resumed thread sees what the
    // model saw.
    let entries = run.transcripts.load(run.thread.id()).await.unwrap();
    assert!(entries.iter().any(|e| matches!(
        e,
        TranscriptEntry::Rewound {
            scope: RewindScope::Conversation,
            ..
        }
    )));
    let visible = manthan_store::visible_items(&entries);
    assert!(!visible.iter().any(|i| matches!(&i.kind, ItemKind::UserMessage { content } if format!("{content:?}").contains("second question"))));
    let id = run.thread.id();
    run.thread.shutdown().await.unwrap();
    run.provider.push(text("Resumed."));
    let resumed = run.agent.resume_thread(id, options(&f.repo)).await.unwrap();
    let mut events = resumed.subscribe();
    resumed
        .submit(Op::StartTurn {
            input: input("fourth"),
        })
        .await
        .unwrap();
    let events = until_done(&mut events).await;
    assert_eq!(status(&events), TurnStatus::Completed);
    let seen_after = seen(&run.provider.requests().pop().unwrap());
    assert!(seen_after.contains("third question") && !seen_after.contains("second question"));
    // The checkpoints kept across the resume: the first, the third turn's, the fourth's.
    let (_, result) = rewind_on(&resumed, a[0].id, RewindScope::Both).await;
    result.unwrap();
    resumed.shutdown().await.unwrap();
    run.sessions.close().await;
}

async fn rewind_on(
    thread: &Arc<dyn ThreadHandle>,
    id: manthan_agent_protocol::CheckpointId,
    scope: RewindScope,
) -> (
    Vec<EventEnvelope>,
    Result<(), manthan_agent_protocol::AgentError>,
) {
    let mut events = thread.subscribe();
    let result = thread
        .submit(Op::Rewind {
            checkpoint_id: id,
            scope,
        })
        .await;
    let mut seen = Vec::new();
    if result.is_ok() {
        seen = until(&mut events, |e| matches!(e, Event::Rewound { .. })).await;
    }
    (seen, result)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn keep_drops_the_oldest_checkpoints() {
    let f = fixture();
    let mut config = checkpoint_config();
    config.checkpoints.keep = 2;
    let mut script = Vec::new();
    for n in 0..3 {
        script.push(calls(&[(
            &*format!("c{n}"),
            "write",
            json!({"path": format!("f{n}.txt"), "content": "x"}),
        )]));
        script.push(text("ok"));
    }
    let run = start(&f, config, script).await;
    let mut all = Vec::new();
    for n in 0..3 {
        all.extend(checkpoints_of(&turn(&run, &format!("turn {n}")).await));
    }
    assert_eq!(all.len(), 3);
    let indexed = run.sessions.checkpoints(run.thread.id()).await.unwrap();
    assert_eq!(
        indexed.iter().map(|r| r.checkpoint.id).collect::<Vec<_>>(),
        [all[1].id, all[2].id]
    );
    let (_, result) = rewind(&run, all[0].id, RewindScope::Files).await;
    assert_eq!(result.unwrap_err().code, AgentErrorCode::Config);
    // Rewinding to the second undoes the third turn only.
    let (_, result) = rewind(&run, all[1].id, RewindScope::Files).await;
    result.unwrap();
    assert!(run.repo.join("f0.txt").exists() && run.repo.join("f1.txt").exists());
    assert!(!run.repo.join("f2.txt").exists());
    finish(run).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn titles_come_from_the_first_message_or_set_title() {
    let f = fixture();
    let run = start(&f, test_config(), vec![text("Hi."), text("Again.")]).await;
    let events = turn(&run, "  Fix the login bug\nwith details").await;
    assert!(events.iter().any(
        |e| matches!(&e.event, Event::TitleChanged { title } if title == "Fix the login bug")
    ));
    let mut events = run.thread.subscribe();
    run.thread
        .submit(Op::SetTitle {
            title: " Login\nwork ".to_owned(),
        })
        .await
        .unwrap();
    let seen = until(&mut events, |e| matches!(e, Event::TitleChanged { .. })).await;
    assert!(
        seen.iter()
            .any(|e| matches!(&e.event, Event::TitleChanged { title } if title == "Login work"))
    );
    let meta = run.sessions.get(run.thread.id()).await.unwrap().unwrap();
    assert_eq!(meta.title.as_deref(), Some("Login work"));
    let entries = run.transcripts.load(run.thread.id()).await.unwrap();
    assert!(entries.iter().any(
        |e| matches!(e, TranscriptEntry::TitleChanged { title, .. } if title == "Login work")
    ));
    // A named session is not renamed by later messages; an empty title is refused.
    let later = turn(&run, "another thing").await;
    assert!(
        !later
            .iter()
            .any(|e| matches!(e.event, Event::TitleChanged { .. }))
    );
    let err = run
        .thread
        .submit(Op::SetTitle {
            title: " \n ".to_owned(),
        })
        .await
        .unwrap_err();
    assert_eq!(err.code, AgentErrorCode::Config);
    let long = "t".repeat(500);
    run.thread
        .submit(Op::SetTitle { title: long })
        .await
        .unwrap();
    let meta = run.sessions.get(run.thread.id()).await.unwrap().unwrap();
    assert_eq!(meta.title.map(|t| t.chars().count()), Some(120));
    finish(run).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn org_memory_comes_first_only_when_switched_on() {
    let f = fixture();
    std::fs::write(f.repo.join("AGENTS.md"), "Project rule.\n").unwrap();
    let mut config = test_config();
    config.memory.org_memory = true;
    let run = start_with(
        &f,
        config,
        vec![text("ok")],
        None,
        Vec::new(),
        Some("Org rule: be kind."),
    )
    .await;
    turn(&run, "hi").await;
    let req = run.provider.requests().pop().unwrap();
    let org = req
        .system
        .iter()
        .position(|s| s.contains("Org rule: be kind."))
        .expect("org memory");
    let project = req
        .system
        .iter()
        .position(|s| s.contains("Project rule."))
        .expect("project memory");
    assert!(org < project && org >= 1, "{:?}", req.system);
    finish(run).await;

    let f = fixture();
    let run = start_with(
        &f,
        test_config(),
        vec![text("ok")],
        None,
        Vec::new(),
        Some("Org rule: be kind."),
    )
    .await;
    turn(&run, "hi").await;
    let req = run.provider.requests().pop().unwrap();
    assert!(!req.system.iter().any(|s| s.contains("Org rule")));
    finish(run).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn auto_memory_saves_entries_and_later_sessions_see_the_index() {
    let f = fixture();
    // Off: no memory tool.
    let run = start(&f, test_config(), vec![text("ok")]).await;
    turn(&run, "hi").await;
    assert!(
        !run.provider.requests()[0]
            .tools
            .iter()
            .any(|t| t.name == "memory")
    );
    finish(run).await;

    let mut config = test_config();
    config.memory.auto_memory = true;
    let run = start(
        &f,
        config.clone(),
        vec![
            calls(&[(
                "m1",
                "memory",
                json!({"action": "save", "name": "Indentation", "description": "the user wants tabs", "content": "Use tabs, never spaces."}),
            )]),
            text("Saved."),
        ],
    )
    .await;
    let events = turn(&run, "remember that I like tabs").await;
    assert_eq!(status(&events), TurnStatus::Completed);
    assert!(
        run.provider.requests()[0]
            .tools
            .iter()
            .any(|t| t.name == "memory")
    );
    let dir = f.home.auto_memory_dir(&ProjectKey::for_root(&f.repo));
    let index = std::fs::read_to_string(dir.join("MEMORY.md")).unwrap();
    assert!(
        index.contains("[Indentation](indentation.md): the user wants tabs"),
        "{index}"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "{mode:o}");
    }
    finish(run).await;

    // A new session has the index in its prefix, cut at index_max_bytes.
    config.memory.index_max_bytes = 120;
    let run = start(&f, config, vec![text("ok")]).await;
    turn(&run, "hi").await;
    let req = run.provider.requests().pop().unwrap();
    let block = req
        .system
        .iter()
        .find(|s| s.contains("memory index"))
        .expect("index block");
    assert!(block.contains("index cut at 120 bytes"), "{block}");
    finish(run).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn semantic_recall_attaches_the_closest_notes_once() {
    let f = fixture();
    std::fs::create_dir_all(f.repo.join("docs/deep")).unwrap();
    std::fs::write(
        f.repo.join("docs/db.md"),
        "The database runs on SQLite with WAL.\n",
    )
    .unwrap();
    std::fs::write(
        f.repo.join("docs/deep/deploy.md"),
        "To deploy, run the release script.\n",
    )
    .unwrap();
    std::fs::write(f.repo.join("docs/skip.txt"), "database database\n").unwrap();
    let mut config = test_config();
    config.memory.semantic_recall = true;
    config.memory.embedding_model = Some("emb/embed-small".to_owned());
    config.memory.recall_dirs = vec![PathBuf::from("docs")];
    config.memory.recall_top_k = 1;
    let embedder = Arc::new(TopicEmbedder::default());
    let run = start_with(
        &f,
        config.clone(),
        vec![text("ok"), text("ok again")],
        None,
        vec![("emb", embedder.clone() as _)],
        None,
    )
    .await;
    turn(&run, "how is the database set up?").await;
    let first = seen(&run.provider.requests()[0]);
    assert!(
        first.contains("<recalled-memory") && first.contains("SQLite with WAL"),
        "{first}"
    );
    assert!(!first.contains("release script"));
    turn(&run, "tell me more about the database").await;
    let second = seen(&run.provider.requests()[1]);
    assert_eq!(
        second.matches("<recalled-memory").count(),
        1,
        "attached once: {second}"
    );
    // The corpus was embedded once (cached in the session index), then one call per message;
    // the .txt file was not read.
    let calls = embedder.calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 3, "{calls:?}");
    assert!(!calls[0].iter().any(|c| c.contains("database database")));
    finish(run).await;

    // A failing embedder: one warning, the turn goes on, recall stays off.
    let f = fixture();
    let failing = Arc::new(TopicEmbedder {
        fail: true,
        ..TopicEmbedder::default()
    });
    let run = start_with(
        &f,
        config,
        vec![text("ok"), text("ok")],
        None,
        vec![("emb", failing.clone() as _)],
        None,
    )
    .await;
    let events = turn(&run, "database?").await;
    assert_eq!(status(&events), TurnStatus::Completed);
    assert!(
        warnings_of(&events)
            .iter()
            .any(|w| w.contains("semantic recall is off"))
    );
    turn(&run, "database again?").await;
    assert_eq!(failing.calls.lock().unwrap().len(), 1);
    finish(run).await;
}

/// A long scripted session: twelve turns of edits and plan updates with a compaction after
/// every third, the summariser forgetting everything it can. The first request, every edited
/// file and the plan must survive word for word, once each.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_long_session_keeps_pinned_facts_and_todos_through_repeated_compaction() {
    let f = fixture();
    let mut config = test_config();
    config.agent.auto_compact = false;
    let mut script = Vec::new();
    let turns = 12;
    for n in 0..turns {
        script.push(calls(&[
            ("w", "write", json!({"path": format!("src/file{n}.rs"), "content": format!("// {n}\n")})),
            (
                "t",
                "todo",
                json!({"todos": [
                    {"content": "Port the parser", "status": if n >= 6 { "completed" } else { "in_progress" }},
                    {"content": format!("Write test {n}"), "status": "pending"}
                ]}),
            ),
        ]));
        script.push(text(&format!("Step {n} done.")));
        if n % 3 == 2 {
            // The summariser keeps nothing useful.
            script.push(text("## Goal\nUnclear.\n\n## Plan (pinned)\n- [ ] made up"));
        }
    }
    script.push(text("Final."));
    let run = start(&f, config, script).await;
    let goal = "Port the legacy parser to the new API; keep the CLI flags unchanged.";
    let mut compactions = 0;
    for n in 0..turns {
        let message = if n == 0 {
            goal.to_owned()
        } else {
            format!("continue with step {n}")
        };
        let events = turn(&run, &message).await;
        assert_eq!(status(&events), TurnStatus::Completed, "turn {n}");
        if n % 3 == 2 {
            let mut events = run.thread.subscribe();
            run.thread
                .submit(Op::Compact { instructions: None })
                .await
                .unwrap();
            let events = until_done(&mut events).await;
            assert!(
                events
                    .iter()
                    .any(|e| matches!(e.event, Event::Compacted { .. })),
                "compaction {n}"
            );
            compactions += 1;
        }
    }
    assert_eq!(compactions, 4);
    turn(&run, "what is left?").await;
    let last = seen(&run.provider.requests().pop().unwrap());
    assert!(
        last.contains(&format!("## Original request (pinned)\n{goal}")),
        "{last}"
    );
    assert_eq!(last.matches("## Original request (pinned)").count(), 1);
    assert_eq!(last.matches("## Plan (pinned)").count(), 1);
    assert!(!last.contains("made up"));
    // Files from the first compaction's turns are still listed after three more.
    for n in 0..turns {
        assert!(
            last.contains(&format!("- src/file{n}.rs")),
            "file{n}: {last}"
        );
    }
    assert!(last.contains("Port the parser") && last.contains("Write test 11"));
    // The model's own summary text is kept too, once.
    assert_eq!(last.matches("## Goal\nUnclear.").count(), 1);
    finish(run).await;
}

/// Submits `Op::RewindBefore`; the events it emitted and its result.
async fn rewind_before(
    thread: &Arc<dyn ThreadHandle>,
    id: manthan_agent_protocol::CheckpointId,
    scope: RewindScope,
) -> (
    Vec<EventEnvelope>,
    Result<(), manthan_agent_protocol::AgentError>,
) {
    let mut events = thread.subscribe();
    let result = thread
        .submit(Op::RewindBefore {
            checkpoint_id: id,
            scope,
        })
        .await;
    let mut seen = Vec::new();
    if result.is_ok() {
        seen = until(&mut events, |e| matches!(e, Event::Rewound { .. })).await;
    }
    (seen, result)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rewinding_before_the_first_turn_restores_the_start_and_survives_resume() {
    let f = fixture();
    std::fs::write(f.repo.join("notes.md"), "v1\n").unwrap();
    let run = start(
        &f,
        checkpoint_config(),
        vec![
            calls(&[
                (
                    "c1",
                    "write",
                    json!({"path": "notes.md", "content": "v2\n"}),
                ),
                (
                    "c2",
                    "write",
                    json!({"path": "src/new.txt", "content": "new\n"}),
                ),
            ]),
            text("First answer."),
            calls(&[(
                "c3",
                "write",
                json!({"path": "notes.md", "content": "v3\n"}),
            )]),
            text("Second answer."),
            text("After the rewind."),
        ],
    )
    .await;
    let a = checkpoints_of(&turn(&run, "first question").await);
    let b = checkpoints_of(&turn(&run, "second question").await);
    assert_eq!((a.len(), b.len()), (1, 1));
    assert_eq!(read(&run.repo, "notes.md").unwrap(), b"v3\n");

    let (events, result) = rewind_before(&run.thread, a[0].id, RewindScope::Both).await;
    result.unwrap();
    assert!(events.iter().any(|e| matches!(
        &e.event,
        Event::Rewound { checkpoint_id, scope: RewindScope::Both, before: true } if *checkpoint_id == a[0].id
    )));
    // The files as they were before the first turn.
    assert_eq!(read(&run.repo, "notes.md").unwrap(), b"v1\n");
    assert!(!run.repo.join("src/new.txt").exists());
    // Every checkpoint is gone, the first one too.
    assert!(
        run.sessions
            .checkpoints(run.thread.id())
            .await
            .unwrap()
            .is_empty()
    );
    for id in [a[0].id, b[0].id] {
        let (_, again) = rewind_before(&run.thread, id, RewindScope::Files).await;
        assert_eq!(again.unwrap_err().code, AgentErrorCode::Config);
        let (_, to) = rewind(&run, id, RewindScope::Files).await;
        assert_eq!(to.unwrap_err().code, AgentErrorCode::Config);
    }

    // The conversation starts over: the model sees neither earlier question.
    let events = turn(&run, "third question").await;
    assert_eq!(status(&events), TurnStatus::Completed);
    let after = checkpoints_of(&events);
    let text_seen = seen(&run.provider.requests().pop().unwrap());
    assert!(text_seen.contains("third question"), "{text_seen}");
    assert!(
        !text_seen.contains("first question") && !text_seen.contains("second question"),
        "{text_seen}"
    );

    // The transcript keeps everything; what the agent remembers matches after a resume.
    let entries = run.transcripts.load(run.thread.id()).await.unwrap();
    assert!(entries.iter().any(|e| matches!(
        e,
        TranscriptEntry::Rewound { checkpoint_id, scope: RewindScope::Both, .. } if *checkpoint_id == a[0].id
    )));
    let id = run.thread.id();
    run.thread.shutdown().await.unwrap();
    run.provider.push(text("Resumed."));
    let resumed = run.agent.resume_thread(id, options(&f.repo)).await.unwrap();
    let mut events = resumed.subscribe();
    resumed
        .submit(Op::StartTurn {
            input: input("fourth"),
        })
        .await
        .unwrap();
    let events = until_done(&mut events).await;
    assert_eq!(status(&events), TurnStatus::Completed);
    let seen_after = seen(&run.provider.requests().pop().unwrap());
    assert!(seen_after.contains("third question") && seen_after.contains("fourth"));
    assert!(!seen_after.contains("first question") && !seen_after.contains("second question"));
    // On resume only the checkpoints after the rewind are left: the first ones stay gone.
    let (_, gone) = rewind_on(&resumed, a[0].id, RewindScope::Files).await;
    assert_eq!(gone.unwrap_err().code, AgentErrorCode::Config);
    let (_, ok) = rewind_on(&resumed, after[0].id, RewindScope::Files).await;
    ok.unwrap();
    resumed.shutdown().await.unwrap();
    run.sessions.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rewinding_before_a_later_checkpoint_keeps_the_earlier_turns() {
    let f = fixture();
    let run = start(
        &f,
        checkpoint_config(),
        vec![
            calls(&[("c1", "write", json!({"path": "a.txt", "content": "a1\n"}))]),
            text("First answer."),
            calls(&[("c2", "write", json!({"path": "a.txt", "content": "a2\n"}))]),
            text("Second answer."),
            text("Third answer."),
        ],
    )
    .await;
    let a = checkpoints_of(&turn(&run, "first question").await);
    let b = checkpoints_of(&turn(&run, "second question").await);
    // Files only: the second turn is undone, the conversation goes on.
    let (events, result) = rewind_before(&run.thread, b[0].id, RewindScope::Files).await;
    result.unwrap();
    assert!(events.iter().any(|e| matches!(
        &e.event,
        Event::Rewound {
            scope: RewindScope::Files,
            before: true,
            ..
        }
    )));
    assert_eq!(read(&run.repo, "a.txt").unwrap(), b"a1\n");
    let indexed = run.sessions.checkpoints(run.thread.id()).await.unwrap();
    assert_eq!(
        indexed.iter().map(|r| r.checkpoint.id).collect::<Vec<_>>(),
        [a[0].id]
    );
    turn(&run, "third question").await;
    let text_seen = seen(&run.provider.requests().pop().unwrap());
    assert!(text_seen.contains("first question") && text_seen.contains("second question"));
    assert!(text_seen.contains("rewound these files") && text_seen.contains("- a.txt"));

    // The conversation scope before the first checkpoint, with the files left alone.
    let (_, result) = rewind_before(&run.thread, a[0].id, RewindScope::Conversation).await;
    result.unwrap();
    assert_eq!(read(&run.repo, "a.txt").unwrap(), b"a1\n");
    finish(run).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rewind_before_is_refused_for_unknown_checkpoints_and_when_off() {
    let f = fixture();
    let run = start(&f, test_config(), vec![text("ok")]).await;
    turn(&run, "hello").await;
    let (_, result) = rewind_before(
        &run.thread,
        manthan_agent_protocol::CheckpointId::new_v7(),
        RewindScope::Both,
    )
    .await;
    let err = result.unwrap_err();
    assert_eq!(err.code, AgentErrorCode::Config);
    assert!(err.message.contains("no checkpoint"), "{}", err.message);
    finish(run).await;
}
