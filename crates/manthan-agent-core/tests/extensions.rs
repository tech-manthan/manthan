//! Hooks, skills, custom commands and output styles in the loop, with the scripted provider:
//! every hook event at its place, what hook answers change, the `skill` tool, command
//! expansion, and a plugin from a local marketplace whose skill, command and hook all work.

#![allow(clippy::too_many_lines, clippy::assert_is_empty)]

mod common;

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use common::*;
use manthan_agent_core::{Agent, AgentConfig, CoreAgent, SkillSet, ThreadHandle, ThreadOptions};
use manthan_agent_protocol::{
    ApprovalDecision, Event, EventEnvelope, HookEventName, HookRunStatus, Op, PermissionMode,
    ToolKind, TurnStatus,
};
use manthan_extensibility::hooks::{
    HookEventData, HookInput, HookOutcome, HookPermission, HookRun, HookRunner,
};
use manthan_extensibility::{Places, commands, skills, styles};
use manthan_permissions::testing::{ScriptedApprovalUi, StaticPermissionEngine};
use manthan_permissions::{
    AskPrompt, PermissionDecision, PermissionEngine, PermissionError, PermissionRequest, Rule,
};
use manthan_providers::testing::ScriptedProvider;
use manthan_tools::Tool;
use manthan_tools::testing::FakeTool;
use pretty_assertions::assert_eq;
use serde_json::json;

type Answer = dyn Fn(&HookInput) -> Option<HookOutcome> + Send + Sync;

/// Answers with a closure (`None`: the event has no hooks) and records every input.
struct TestHooks {
    answer: Box<Answer>,
    seen: Mutex<Vec<HookInput>>,
}

impl TestHooks {
    fn new(
        answer: impl Fn(&HookInput) -> Option<HookOutcome> + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            answer: Box::new(answer),
            seen: Mutex::new(Vec::new()),
        })
    }

    fn seen(&self) -> Vec<HookEventData> {
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|i| i.event.clone())
            .collect()
    }
}

#[async_trait]
impl HookRunner for TestHooks {
    fn wants(&self, _event: HookEventName) -> bool {
        true
    }

    async fn run(&self, input: HookInput) -> HookOutcome {
        let out = (self.answer)(&input);
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(input);
        out.unwrap_or_default()
    }
}

fn ran(name: &str) -> HookRun {
    HookRun {
        name: name.to_owned(),
        status: HookRunStatus::Succeeded,
        output: None,
        text: String::new(),
        duration_ms: 3,
    }
}

fn hooks_on() -> AgentConfig {
    let mut config = test_config();
    config.hooks.enabled = true;
    config
}

struct Session {
    thread: Arc<dyn ThreadHandle>,
    events: futures::stream::BoxStream<'static, EventEnvelope>,
    _provider: Arc<ScriptedProvider>,
}

async fn session(
    agent: &CoreAgent,
    provider: Arc<ScriptedProvider>,
    options: ThreadOptions,
) -> Session {
    let thread = agent.start_thread(options).await.unwrap();
    let events = thread.subscribe();
    Session {
        thread,
        events,
        _provider: provider,
    }
}

impl Session {
    async fn turn(&mut self, text: &str) -> Vec<EventEnvelope> {
        self.thread
            .submit(Op::StartTurn { input: input(text) })
            .await
            .unwrap();
        until_done(&mut self.events).await
    }
}

fn hook_events(events: &[EventEnvelope]) -> Vec<(HookEventName, String, HookRunStatus)> {
    events
        .iter()
        .filter_map(|e| match &e.event {
            Event::HookCompleted {
                event,
                name,
                status,
                ..
            } => Some((*event, name.clone(), *status)),
            _ => None,
        })
        .collect()
}

fn warnings(events: &[EventEnvelope]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match &e.event {
            Event::Warning { message } => Some(message.clone()),
            _ => None,
        })
        .collect()
}

fn results(events: &[EventEnvelope]) -> Vec<(String, bool)> {
    events
        .iter()
        .filter_map(|e| match &e.event {
            Event::ItemCompleted { item } => match &item.kind {
                manthan_agent_protocol::ItemKind::ToolResult(r) => {
                    Some((r.output.content.clone(), r.output.is_error))
                }
                _ => None,
            },
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn hooks_stay_off_without_the_switch() {
    let provider = Arc::new(ScriptedProvider::new("fake", [text("hi")]));
    let hooks = TestHooks::new(|_| {
        Some(HookOutcome {
            blocked: Some("no".into()),
            ..HookOutcome::default()
        })
    });
    let (deps, _) = deps(
        provider.clone(),
        vec![],
        Arc::new(StaticPermissionEngine::allow_all()),
        Arc::new(ScriptedApprovalUi::new([])),
        test_config(),
    );
    let agent = CoreAgent::new(deps).with_hooks(hooks.clone());
    let mut s = session(&agent, provider.clone(), options()).await;
    let events = s.turn("hello").await;
    assert_eq!(status(&events), TurnStatus::Completed);
    assert!(hooks.seen().is_empty());
    assert_eq!(provider.requests().len(), 1);
    s.thread.shutdown().await.unwrap();
    assert!(hooks.seen().is_empty());
}

#[tokio::test]
async fn session_start_and_prompt_hooks_add_context() {
    let provider = Arc::new(ScriptedProvider::new(
        "fake",
        [text("first"), text("second")],
    ));
    let hooks = TestHooks::new(|input| match &input.event {
        HookEventData::SessionStart { .. } => Some(HookOutcome {
            runs: vec![ran("git-branch")],
            additional_context: vec!["branch: main".into()],
            ..HookOutcome::default()
        }),
        HookEventData::UserPromptSubmit { prompt } => Some(HookOutcome {
            runs: vec![ran("ticket")],
            additional_context: vec![format!("ticket for {prompt}: MAN-1")],
            system_messages: vec!["looked up the ticket".into()],
            ..HookOutcome::default()
        }),
        _ => None,
    });
    let (deps, _) = deps(
        provider.clone(),
        vec![],
        Arc::new(StaticPermissionEngine::allow_all()),
        Arc::new(ScriptedApprovalUi::new([])),
        hooks_on(),
    );
    let agent = CoreAgent::new(deps).with_hooks(hooks.clone());
    let mut s = session(&agent, provider.clone(), options()).await;
    let events = s.turn("fix the bug").await;
    assert_eq!(
        hook_events(&events),
        vec![
            (
                HookEventName::SessionStart,
                "git-branch".to_owned(),
                HookRunStatus::Succeeded
            ),
            (
                HookEventName::UserPromptSubmit,
                "ticket".to_owned(),
                HookRunStatus::Succeeded
            ),
        ]
    );
    assert!(warnings(&events).contains(&"hook: looked up the ticket".to_owned()));
    let seen = common::seen(&provider.requests()[0]);
    assert!(seen.contains("fix the bug"), "{seen}");
    assert!(
        seen.contains("<hook-context event=\"SessionStart\">\nbranch: main\n</hook-context>"),
        "{seen}"
    );
    assert!(seen.contains("ticket for fix the bug: MAN-1"), "{seen}");
    // SessionStart runs once; the prompt hook every turn.
    s.turn("again").await;
    let names: Vec<HookEventName> = hooks
        .seen()
        .iter()
        .map(HookEventData::name)
        .filter(|n| *n != HookEventName::Stop)
        .collect();
    assert_eq!(
        names,
        [
            HookEventName::SessionStart,
            HookEventName::UserPromptSubmit,
            HookEventName::UserPromptSubmit
        ]
    );
    let input = &hooks.seen.lock().unwrap()[0].clone();
    assert_eq!(
        input.event,
        HookEventData::SessionStart {
            source: "startup".into()
        }
    );
    assert_eq!(input.cwd, Path::new("/work/demo"));
    assert!(
        input
            .transcript_path
            .starts_with("/home/test/.manthan/projects")
    );
    assert!(
        input
            .transcript_path
            .ends_with(format!("{}.jsonl", s.thread.id()))
    );
    assert_eq!(input.session_id, s.thread.id().to_string());
    assert_eq!(input.permission_mode, PermissionMode::Default);
    s.thread.shutdown().await.unwrap();
    assert_eq!(
        hooks.seen().last(),
        Some(&HookEventData::SessionEnd {
            reason: "exit".into()
        })
    );
}

#[tokio::test]
async fn a_blocked_prompt_never_reaches_the_model() {
    let provider = Arc::new(ScriptedProvider::new("fake", [text("unused")]));
    let hooks = TestHooks::new(|input| match &input.event {
        HookEventData::UserPromptSubmit { prompt } if prompt.contains("password") => {
            Some(HookOutcome {
                blocked: Some("do not paste passwords".into()),
                ..HookOutcome::default()
            })
        }
        _ => None,
    });
    let (deps, store) = deps(
        provider.clone(),
        vec![],
        Arc::new(StaticPermissionEngine::allow_all()),
        Arc::new(ScriptedApprovalUi::new([])),
        hooks_on(),
    );
    let agent = CoreAgent::new(deps).with_hooks(hooks);
    let mut s = session(&agent, provider.clone(), options()).await;
    let events = s.turn("my password is hunter2").await;
    assert_eq!(status(&events), TurnStatus::Completed);
    assert!(provider.requests().is_empty());
    assert_eq!(
        warnings(&events),
        vec!["a hook blocked this message: do not paste passwords".to_owned()]
    );
    let entries = manthan_store::TranscriptStore::load(store.as_ref(), s.thread.id())
        .await
        .unwrap();
    assert!(!serde_json::to_string(&entries).unwrap().contains("hunter2"));
}

#[tokio::test]
async fn pre_tool_use_denies_asks_and_changes_input() {
    let provider = Arc::new(ScriptedProvider::new(
        "fake",
        [
            calls(&[
                ("c1", "bash", json!({"command": "rm -rf /"})),
                ("c2", "edit", json!({"path": "a"})),
                ("c3", "read", json!({"path": "a"})),
            ]),
            text("done"),
        ],
    ));
    let bash = Arc::new(FakeTool::new("bash", ToolKind::Execute, "ran"));
    let edit = Arc::new(FakeTool::new("edit", ToolKind::Edit, "edited"));
    let read = Arc::new(FakeTool::new("read", ToolKind::Read, "contents"));
    let hooks = TestHooks::new(|input| match &input.event {
        HookEventData::PreToolUse { tool_name, .. } => Some(match tool_name.as_str() {
            "bash" => HookOutcome {
                runs: vec![HookRun {
                    status: HookRunStatus::Blocked,
                    ..ran("guard")
                }],
                blocked: Some("never rm -rf".into()),
                permission: Some((HookPermission::Deny, Some("never rm -rf".into()))),
                ..HookOutcome::default()
            },
            "edit" => HookOutcome {
                permission: Some((HookPermission::Ask, Some("edits need a look".into()))),
                ..HookOutcome::default()
            },
            _ => HookOutcome {
                permission: Some((HookPermission::Allow, None)),
                updated_input: Some(json!({"path": "b"})),
                ..HookOutcome::default()
            },
        }),
        _ => None,
    });
    let approvals = Arc::new(ScriptedApprovalUi::new([ApprovalDecision::AllowOnce]));
    let engine = Arc::new(StaticPermissionEngine::allow_all());
    let (deps, _) = deps(
        provider.clone(),
        vec![bash.clone() as Arc<dyn Tool>, edit.clone(), read.clone()],
        engine.clone(),
        approvals.clone(),
        hooks_on(),
    );
    let agent = CoreAgent::new(deps).with_hooks(hooks);
    let mut s = session(&agent, provider.clone(), options()).await;
    let events = s.turn("go").await;
    assert_eq!(status(&events), TurnStatus::Completed);
    assert!(bash.calls().is_empty());
    let asked = approvals.asked();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].prompt.tool, "edit");
    assert!(asked[0].prompt.reason.contains("edits need a look"));
    assert_eq!(edit.calls().len(), 1);
    assert_eq!(read.calls(), vec![json!({"path": "b"})]);
    let checked: Vec<serde_json::Value> = engine
        .checked()
        .iter()
        .filter(|r| r.tool == "read")
        .map(|r| r.input.clone())
        .collect();
    assert_eq!(
        checked,
        vec![json!({"path": "b"})],
        "the changed input is checked"
    );
    let r = results(&events);
    assert_eq!(r[0], ("Blocked by a hook: never rm -rf".to_owned(), true));
    assert_eq!(r[1], ("edited".to_owned(), false));
    assert!(
        r[2].0
            .starts_with("Note: a hook changed the input before it ran"),
        "{}",
        r[2].0
    );
    assert!(hook_events(&events).contains(&(
        HookEventName::PreToolUse,
        "guard".to_owned(),
        HookRunStatus::Blocked
    )));
}

#[tokio::test]
async fn a_hook_allow_never_skips_a_prompt_the_rules_ask_for() {
    let provider = Arc::new(ScriptedProvider::new(
        "fake",
        [calls(&[("c1", "edit", json!({"path": "a"}))]), text("done")],
    ));
    let edit = Arc::new(FakeTool::new("edit", ToolKind::Edit, "edited"));
    let hooks = TestHooks::new(|input| {
        matches!(input.event, HookEventData::PreToolUse { .. }).then(|| HookOutcome {
            permission: Some((HookPermission::Allow, None)),
            ..HookOutcome::default()
        })
    });
    let engine = Arc::new(StaticPermissionEngine::new(PermissionDecision::Ask(
        AskPrompt {
            reason: "edits need approval".into(),
            suggested_rules: vec![],
        },
    )));
    let approvals = Arc::new(ScriptedApprovalUi::new([ApprovalDecision::Deny {
        note: None,
    }]));
    let (deps, _) = deps(
        provider.clone(),
        vec![edit.clone()],
        engine,
        approvals.clone(),
        hooks_on(),
    );
    let agent = CoreAgent::new(deps).with_hooks(hooks.clone());
    let mut s = session(&agent, provider, options()).await;
    s.turn("go").await;
    assert_eq!(approvals.asked().len(), 1);
    assert!(edit.calls().is_empty());
    // The approval wait was announced.
    assert!(hooks.seen().iter().any(|e| matches!(e,
        HookEventData::Notification { message } if message.contains("approval") && message.contains("Use edit")
    )), "{:?}", hooks.seen());
}

#[tokio::test]
async fn post_tool_use_adds_feedback_and_continue_false_stops_the_turn() {
    let provider = Arc::new(ScriptedProvider::new(
        "fake",
        [
            calls(&[("c1", "read", json!({"path": "a"}))]),
            text("never asked"),
        ],
    ));
    let read = Arc::new(FakeTool::new("read", ToolKind::Read, "contents"));
    let hooks = TestHooks::new(|input| match &input.event {
        HookEventData::PostToolUse {
            tool_response,
            tool_name,
            tool_use_id,
            ..
        } => {
            assert_eq!(tool_response["content"], "contents");
            assert_eq!(tool_name, "read");
            assert_eq!(tool_use_id, "c1");
            Some(HookOutcome {
                blocked: Some("lint failed".into()),
                additional_context: vec!["3 warnings".into()],
                stop: Some("enough for today".into()),
                ..HookOutcome::default()
            })
        }
        _ => None,
    });
    let (deps, _) = deps(
        provider.clone(),
        vec![read],
        Arc::new(StaticPermissionEngine::allow_all()),
        Arc::new(ScriptedApprovalUi::new([])),
        hooks_on(),
    );
    let agent = CoreAgent::new(deps).with_hooks(hooks);
    let mut s = session(&agent, provider.clone(), options()).await;
    let events = s.turn("go").await;
    assert_eq!(status(&events), TurnStatus::Completed);
    let r = results(&events);
    assert!(
        r[0].0
            .starts_with("contents\n\n<hook-context event=\"PostToolUse\">\nBlocked: lint failed"),
        "{}",
        r[0].0
    );
    assert!(r[0].0.contains("3 warnings"));
    assert_eq!(
        provider.requests().len(),
        1,
        "the turn stopped before the next model call"
    );
    assert!(warnings(&events).contains(&"a hook stopped the turn: enough for today".to_owned()));
}

#[tokio::test]
async fn a_stop_hook_keeps_the_turn_going_once() {
    let provider = Arc::new(ScriptedProvider::new(
        "fake",
        [text("half done"), text("all done")],
    ));
    let hooks = TestHooks::new(|input| match &input.event {
        HookEventData::Stop {
            stop_hook_active: false,
        } => Some(HookOutcome {
            blocked: Some("the tests were not run".into()),
            ..HookOutcome::default()
        }),
        HookEventData::Stop {
            stop_hook_active: true,
        } => Some(HookOutcome::default()),
        _ => None,
    });
    let (deps, _) = deps(
        provider.clone(),
        vec![],
        Arc::new(StaticPermissionEngine::allow_all()),
        Arc::new(ScriptedApprovalUi::new([])),
        hooks_on(),
    );
    let agent = CoreAgent::new(deps).with_hooks(hooks.clone());
    let mut s = session(&agent, provider.clone(), options()).await;
    let events = s.turn("do it").await;
    assert_eq!(status(&events), TurnStatus::Completed);
    let requests = provider.requests();
    assert_eq!(requests.len(), 2);
    assert!(common::seen(&requests[1]).contains("Do not stop yet: the tests were not run"));
    let stops: Vec<HookEventData> = hooks
        .seen()
        .into_iter()
        .filter(|e| matches!(e, HookEventData::Stop { .. }))
        .collect();
    assert_eq!(
        stops,
        vec![
            HookEventData::Stop {
                stop_hook_active: false
            },
            HookEventData::Stop {
                stop_hook_active: true
            },
        ]
    );
}

#[tokio::test]
async fn compact_clear_and_resume_run_their_hooks() {
    let provider = Arc::new(ScriptedProvider::new(
        "fake",
        [text("one"), text("a summary"), text("two"), text("three")],
    ));
    let hooks = TestHooks::new(|_| Some(HookOutcome::default()));
    let (deps, _) = deps(
        provider.clone(),
        vec![],
        Arc::new(StaticPermissionEngine::allow_all()),
        Arc::new(ScriptedApprovalUi::new([])),
        hooks_on(),
    );
    let agent = CoreAgent::new(deps).with_hooks(hooks.clone());
    let mut s = session(&agent, provider.clone(), options()).await;
    s.turn("first").await;
    s.thread
        .submit(Op::Compact {
            instructions: Some("keep the plan".into()),
        })
        .await
        .unwrap();
    until_done(&mut s.events).await;
    s.turn("second").await;
    s.thread.submit(Op::Clear).await.unwrap();
    until_done(&mut s.events).await;
    s.turn("third").await;
    let id = s.thread.id();
    s.thread.shutdown().await.unwrap();
    let kinds: Vec<String> = hooks
        .seen()
        .iter()
        .filter_map(|e| match e {
            HookEventData::SessionStart { source } => Some(format!("start {source}")),
            HookEventData::SessionEnd { reason } => Some(format!("end {reason}")),
            HookEventData::PreCompact {
                trigger,
                custom_instructions,
            } => Some(format!(
                "compact {trigger} {}",
                custom_instructions.clone().unwrap_or_default()
            )),
            HookEventData::UserPromptSubmit { prompt } => Some(format!("prompt {prompt}")),
            _ => None,
        })
        .collect();
    assert_eq!(
        kinds,
        [
            "start startup",
            "prompt first",
            "compact manual keep the plan",
            "start compact",
            "prompt second",
            "end clear",
            "start clear",
            "prompt third",
            "end exit",
        ]
    );
    // Resuming: SessionStart says so.
    let resumed = agent.resume_thread(id, options()).await.unwrap();
    let mut events = resumed.subscribe();
    provider.push(text("four"));
    resumed
        .submit(Op::StartTurn {
            input: input("fourth"),
        })
        .await
        .unwrap();
    until_done(&mut events).await;
    assert!(hooks.seen().contains(&HookEventData::SessionStart {
        source: "resume".into()
    }));
}

#[tokio::test(start_paused = true)]
async fn an_idle_session_notifies_after_a_minute() {
    let provider = Arc::new(ScriptedProvider::new("fake", [text("one"), text("two")]));
    let hooks = TestHooks::new(|_| Some(HookOutcome::default()));
    let (deps, _) = deps(
        provider.clone(),
        vec![],
        Arc::new(StaticPermissionEngine::allow_all()),
        Arc::new(ScriptedApprovalUi::new([])),
        hooks_on(),
    );
    let agent = CoreAgent::new(deps).with_hooks(hooks.clone());
    let mut s = session(&agent, provider, options()).await;
    let idle = |h: &TestHooks| {
        h.seen()
            .iter()
            .filter(|e| matches!(e, HookEventData::Notification { message } if message.contains("waiting")))
            .count()
    };
    s.turn("first").await;
    tokio::time::sleep(Duration::from_secs(30)).await;
    // Work within the minute restarts the wait.
    s.turn("second").await;
    tokio::time::sleep(Duration::from_secs(40)).await;
    assert_eq!(idle(&hooks), 0);
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert_eq!(idle(&hooks), 1);
    s.thread.shutdown().await.unwrap();
}

/// An engine that allows everything and logs the rules added and removed.
#[derive(Default)]
struct RuleLog {
    log: Mutex<Vec<String>>,
}

impl PermissionEngine for RuleLog {
    fn check(&self, _request: &PermissionRequest) -> PermissionDecision {
        PermissionDecision::Allow { rule: None }
    }

    fn record(
        &self,
        _request: &PermissionRequest,
        decision: &ApprovalDecision,
    ) -> Result<(), PermissionError> {
        if let ApprovalDecision::AllowSession { rule } = decision {
            self.log.lock().unwrap().push(format!("add {rule}"));
        }
        Ok(())
    }

    fn mode(&self) -> PermissionMode {
        PermissionMode::Default
    }

    fn set_mode(&self, _mode: PermissionMode) -> Result<(), PermissionError> {
        Ok(())
    }

    fn rules(&self) -> Vec<Rule> {
        Vec::new()
    }

    fn remove_rule(&self, rule: &Rule) -> Result<(), PermissionError> {
        self.log
            .lock()
            .unwrap()
            .push(format!("remove {}", rule.pattern));
        Ok(())
    }
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn skill_set(dir: &Path) -> SkillSet {
    let project = dir.join(".manthan");
    write(
        &project.join("skills/pdf-forms/SKILL.md"),
        "---\nname: pdf-forms\ndescription: Fill PDF forms.\nallowed-tools: [\"Bash(python3 fill.py:*)\"]\n---\nRun fill.py.\n",
    );
    write(
        &project.join("commands/review.md"),
        "---\ndescription: Review\nallowed-tools: [\"Read\"]\n---\nReview $1 with care.\n!`git diff --stat`\nSee @src/a.rs and @missing.rs\n",
    );
    write(
        &project.join("commands/fast.md"),
        "---\nmodel: other/big\n---\nQuick: $ARGUMENTS\n",
    );
    write(
        &project.join("commands/secret.md"),
        "---\ndisable-model-invocation: true\n---\nSecret\n",
    );
    write(
        &project.join("output-styles/pirate.md"),
        "---\ndescription: Arr\n---\nAnswer like a pirate.\n",
    );
    write(&dir.join("src/a.rs"), "fn main() {}\n");
    let places = Places {
        project: Some(project),
        user: None,
        plugins: vec![],
    };
    let found_styles = styles::discover(&places).items;
    SkillSet {
        skills: skills::discover(&places).items,
        commands: commands::discover(&places).items,
        style: styles::find(&found_styles, "pirate").cloned(),
        styles: found_styles,
    }
}

fn options_in(dir: &Path) -> ThreadOptions {
    ThreadOptions {
        cwd: dir.to_path_buf(),
        project_root: dir.to_path_buf(),
        ..options()
    }
}

#[tokio::test]
async fn the_output_style_can_change_between_turns() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(tmp.path()).unwrap();
    let provider = Arc::new(ScriptedProvider::new(
        "fake",
        [text("arr"), text("short"), text("plain")],
    ));
    let (deps, _) = deps(
        provider.clone(),
        vec![],
        Arc::new(RuleLog::default()),
        Arc::new(ScriptedApprovalUi::new([])),
        test_config(),
    );
    let agent = CoreAgent::new(deps).with_skills(skill_set(&dir));
    let mut s = session(&agent, provider.clone(), options_in(&dir)).await;
    s.turn("one").await;

    s.thread
        .submit(Op::SetOutputStyle {
            name: "concise".into(),
        })
        .await
        .unwrap();
    let changed = s.turn("two").await;
    assert!(changed.iter().any(|e| matches!(
        &e.event,
        Event::OutputStyleChanged { name } if name == "concise"
    )));
    s.thread
        .submit(Op::SetOutputStyle {
            name: "default".into(),
        })
        .await
        .unwrap();
    s.turn("three").await;

    let err = s
        .thread
        .submit(Op::SetOutputStyle {
            name: "nope".into(),
        })
        .await
        .unwrap_err();
    assert!(
        err.message.contains("no output style named nope"),
        "{err:?}"
    );

    let systems: Vec<String> = provider
        .requests()
        .iter()
        .map(|r| r.system.join("\n"))
        .collect();
    assert!(
        systems[0].contains("# Output style: pirate\n"),
        "{}",
        systems[0]
    );
    assert!(
        systems[1].contains("# Output style: concise\n"),
        "{}",
        systems[1]
    );
    assert!(!systems[1].contains("pirate"), "{}", systems[1]);
    assert!(!systems[2].contains("# Output style:"), "{}", systems[2]);
    s.thread.shutdown().await.unwrap();
}

#[tokio::test]
async fn skills_are_listed_and_loaded_with_their_rules_for_one_turn() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(tmp.path()).unwrap();
    let provider = Arc::new(ScriptedProvider::new(
        "fake",
        [
            calls(&[
                ("c1", "skill", json!({"name": "pdf-forms"})),
                ("c2", "skill", json!({"name": "nope"})),
                ("c3", "skill", json!({"name": "/secret"})),
                ("c4", "skill", json!({"name": "/fast", "arguments": "now"})),
            ]),
            text("done"),
        ],
    ));
    let engine = Arc::new(RuleLog::default());
    let mut config = test_config();
    config.skills.enabled = true;
    let (deps, _) = deps(
        provider.clone(),
        vec![],
        engine.clone(),
        Arc::new(ScriptedApprovalUi::new([])),
        config,
    );
    let agent = CoreAgent::new(deps).with_skills(skill_set(&dir));
    let mut s = session(&agent, provider.clone(), options_in(&dir)).await;
    let events = s.turn("fill the form").await;
    let request = &provider.requests()[0];
    let system = request.system.join("\n");
    assert!(system.contains("# Skills\n"), "{system}");
    assert!(system.contains("- pdf-forms: Fill PDF forms."));
    assert!(system.contains("# Output style: pirate\n\nAnswer like a pirate."));
    assert!(request.tools.iter().any(|t| t.name == "skill"));
    let r = results(&events);
    assert!(
        r[0].0.starts_with(&format!(
            "<skill name=\"pdf-forms\" folder=\"{}\">\nRun fill.py.\n</skill>",
            dir.join(".manthan/skills/pdf-forms").display()
        )),
        "{}",
        r[0].0
    );
    assert!(
        r[1].1
            && r[1]
                .0
                .contains("no skill named nope; available: pdf-forms, /fast, /review"),
        "{}",
        r[1].0
    );
    assert!(r[2].1, "a command hidden from the model");
    assert_eq!(r[3], ("Quick: now\n".to_owned(), false));
    assert_eq!(
        *engine.log.lock().unwrap(),
        [
            "add Bash(python3 fill.py:*)",
            "remove Bash(python3 fill.py:*)"
        ]
    );
}

#[tokio::test]
async fn skills_stay_off_without_the_switch() {
    let tmp = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new("fake", [text("hi")]));
    let (deps, _) = deps(
        provider.clone(),
        vec![],
        Arc::new(StaticPermissionEngine::allow_all()),
        Arc::new(ScriptedApprovalUi::new([])),
        test_config(),
    );
    let agent = CoreAgent::new(deps).with_skills(skill_set(tmp.path()));
    let mut s = session(&agent, provider.clone(), options_in(tmp.path())).await;
    s.turn("/review x").await;
    let request = &provider.requests()[0];
    assert!(!request.tools.iter().any(|t| t.name == "skill"));
    assert!(!request.system.join("\n").contains("# Skills"));
    // Commands are off too: the text goes as typed.
    assert!(common::seen(request).contains("/review x"));
}

#[tokio::test]
async fn custom_commands_expand_with_lines_mentions_rules_and_model() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(tmp.path()).unwrap();
    let provider = Arc::new(ScriptedProvider::new("fake", [text("reviewed")]));
    let other = Arc::new(ScriptedProvider::new("other", [text("quick")]));
    let bash = Arc::new(FakeTool::new(
        "bash",
        ToolKind::Execute,
        " 2 files changed\n",
    ));
    let engine = Arc::new(RuleLog::default());
    let mut config = test_config();
    config.commands.enabled = true;
    let (mut deps, _) = deps(
        provider.clone(),
        vec![bash.clone()],
        engine.clone(),
        Arc::new(ScriptedApprovalUi::new([])),
        config,
    );
    deps.providers.insert("other".into(), other.clone());
    let agent = CoreAgent::new(deps).with_skills(skill_set(&dir));
    let mut s = session(&agent, provider.clone(), options_in(&dir)).await;
    s.turn("/review src/a.rs").await;
    assert_eq!(bash.calls(), vec![json!({"command": "git diff --stat"})]);
    let seen = common::seen(&provider.requests()[0]);
    assert!(
        seen.contains("Review src/a.rs with care.\n 2 files changed\nSee "),
        "{seen}"
    );
    assert!(
        seen.contains("<file path="),
        "the existing file is attached: {seen}"
    );
    assert!(seen.contains("fn main() {}"), "{seen}");
    assert!(seen.contains("@missing.rs"), "{seen}");
    assert_eq!(*engine.log.lock().unwrap(), ["add Read", "remove Read"]);
    // A per-turn model.
    s.turn("/fast go").await;
    assert_eq!(other.requests().len(), 1);
    assert_eq!(other.requests()[0].model, "big");
    assert!(common::seen(&other.requests()[0]).contains("Quick: go"));
    // Back to the session's model; unknown commands go as typed.
    provider.push(text("ok"));
    s.turn("/unknown thing").await;
    assert!(common::seen(&provider.requests()[1]).contains("/unknown thing"));
}

#[tokio::test]
async fn command_lines_go_through_the_permission_check() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(tmp.path()).unwrap();
    let provider = Arc::new(ScriptedProvider::new("fake", [text("ok"), text("ok")]));
    let bash = Arc::new(FakeTool::new("bash", ToolKind::Execute, "should not run"));
    let engine = Arc::new(StaticPermissionEngine::new(PermissionDecision::Ask(
        AskPrompt {
            reason: "commands need approval".into(),
            suggested_rules: vec![],
        },
    )));
    let approvals = Arc::new(ScriptedApprovalUi::new([ApprovalDecision::Deny {
        note: Some("not now".into()),
    }]));
    let mut config = test_config();
    config.commands.enabled = true;
    let (deps, _) = deps(
        provider.clone(),
        vec![bash.clone()],
        engine,
        approvals.clone(),
        config.clone(),
    );
    let agent = CoreAgent::new(deps).with_skills(skill_set(&dir));
    let mut s = session(&agent, provider.clone(), options_in(&dir)).await;
    s.turn("/review x").await;
    assert_eq!(approvals.asked().len(), 1);
    assert!(bash.calls().is_empty());
    let seen = common::seen(&provider.requests()[0]);
    assert!(
        seen.contains("(`git diff --stat` did not run: The user denied this call: not now)"),
        "{seen}"
    );

    // With shell expansion off the line stays as written.
    config.commands.shell_expansion = false;
    let provider = Arc::new(ScriptedProvider::new("fake", [text("ok")]));
    let (deps, _) = common::deps(
        provider.clone(),
        vec![bash.clone()],
        Arc::new(StaticPermissionEngine::allow_all()),
        Arc::new(ScriptedApprovalUi::new([])),
        config,
    );
    let agent = CoreAgent::new(deps).with_skills(skill_set(&dir));
    let mut s = session(&agent, provider.clone(), options_in(&dir)).await;
    s.turn("/review x").await;
    assert!(bash.calls().is_empty());
    assert!(common::seen(&provider.requests()[0]).contains("!`git diff --stat`"));
}

/// The plugin of the local test marketplace, installed, enabled and loaded like the CLI does.
#[cfg(unix)]
#[tokio::test]
async fn a_marketplace_plugin_brings_a_working_skill_command_and_hook() {
    use std::collections::BTreeMap;

    use manthan_agent_core::SandboxWrapper;
    use manthan_agent_protocol::{SandboxMode, SandboxPolicy};
    use manthan_extensibility::hooks::{
        HookEnvironment, HookPolicy, HookSet, PluginHooks, SettingsHookRunner,
    };
    use manthan_extensibility::plugins::{FsPluginStore, PluginStore, sign};
    use manthan_extensibility::testing::marketplace::{HOOK_CONTEXT, write_marketplace};
    use manthan_extensibility::{HooksConfig, PluginsConfig, Source};

    let tmp = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(tmp.path()).unwrap();
    let repo = base.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let home = base.join("home/.manthan");
    // A signed marketplace in a folder.
    let (pem, public) = sign::generate_key().unwrap();
    let market = base.join("market");
    let plugin_src = write_marketplace(&market, "1.0.0");
    std::fs::write(base.join("key.pem"), pem).unwrap();
    sign::sign(&plugin_src, &sign::read_key(&base.join("key.pem")).unwrap()).unwrap();
    let store = FsPluginStore::new(
        &home,
        PluginsConfig {
            enabled: true,
            require_signature: true,
            trusted_keys: vec![public],
        },
    );
    store
        .add_marketplace(
            None,
            manthan_settings::MarketplaceSource::Directory {
                path: market.clone(),
            },
        )
        .await
        .unwrap();
    store.install("review-kit@acme").await.unwrap();
    store.set_enabled("review-kit@acme", true).await.unwrap();
    let enabled = BTreeMap::from([("review-kit@acme".to_owned(), true)]);
    let plugins = store.load_enabled(&enabled);
    assert!(plugins.errors.is_empty(), "{:?}", plugins.errors);
    let plugin = plugins.items[0].clone();
    let places = Places {
        project: Some(repo.join(".manthan")),
        user: Some(home.clone()),
        plugins: plugins.items,
    };
    let set = SkillSet {
        skills: skills::discover(&places).items,
        commands: commands::discover(&places).items,
        style: None,
        styles: Vec::new(),
    };
    assert_eq!(
        set.skills[0].source,
        Source::Plugin {
            id: "review-kit@acme".into()
        }
    );
    let hook_set = HookSet::build(
        &manthan_settings::Layers::new().merge(),
        &[PluginHooks {
            id: plugin.id.clone(),
            root: plugin.root.clone(),
            hooks: plugin.hooks().unwrap(),
        }],
        HookPolicy {
            trusted: true,
            managed_only: false,
            http: false,
        },
    );
    let sandbox = Arc::new(manthan_sandbox::testing::RecordingSandbox::default());
    let policy = SandboxPolicy {
        mode: SandboxMode::WorkspaceWrite,
        ..SandboxPolicy::default()
    };
    let runner = SettingsHookRunner::new(
        hook_set,
        HooksConfig {
            enabled: true,
            ..HooksConfig::default()
        },
        HookEnvironment {
            project_dir: repo.clone(),
            env: BTreeMap::new(),
            env_remove: vec![],
        },
    )
    .with_wrapper(Arc::new(SandboxWrapper::new(sandbox.clone(), policy, None)));
    // The plugin's MCP server is handed on in the MCP file format, with scope plugin.
    let mcp = plugin.mcp_servers().unwrap().unwrap();
    let file = manthan_mcp::McpFile::parse(&mcp.to_mcp_json()).unwrap();
    assert!(file.mcp_servers.contains_key("kit-tools"));

    let provider = Arc::new(ScriptedProvider::new(
        "fake",
        [
            calls(&[("c1", "skill", json!({"name": "review-kit:lint-check"}))]),
            text("hello Ada"),
        ],
    ));
    let mut config = test_config();
    config.hooks.enabled = true;
    config.skills.enabled = true;
    config.commands.enabled = true;
    let (deps, _) = deps(
        provider.clone(),
        vec![],
        Arc::new(StaticPermissionEngine::allow_all()),
        Arc::new(ScriptedApprovalUi::new([])),
        config,
    );
    let agent = CoreAgent::new(deps)
        .with_skills(set)
        .with_hooks(Arc::new(runner));
    let mut s = session(&agent, provider.clone(), options_in(&repo)).await;
    let events = s.turn("/review-kit:greet Ada").await;
    assert_eq!(status(&events), TurnStatus::Completed);
    let first = &provider.requests()[0];
    let seen = common::seen(first);
    assert!(seen.contains("Say hello to Ada from review-kit."), "{seen}");
    assert!(seen.contains(HOOK_CONTEXT), "the plugin's hook ran: {seen}");
    assert!(
        first
            .system
            .join("\n")
            .contains("- review-kit:lint-check: Check code style.")
    );
    let r = results(&events);
    assert!(
        r[0].0.contains("Run `scripts/lint.sh` in this folder"),
        "{}",
        r[0].0
    );
    assert!(
        r[0].0
            .contains(&plugin.root.join("skills/lint-check").display().to_string())
    );
    let hooks = hook_events(&events);
    assert_eq!(hooks.len(), 1, "{hooks:?}");
    assert_eq!(hooks[0].0, HookEventName::UserPromptSubmit);
    assert_eq!(hooks[0].2, HookRunStatus::Succeeded);
    // The hook command went through the sandbox.
    let calls = sandbox.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].1.mode, SandboxMode::WorkspaceWrite);
    assert_eq!(
        calls[0].0.env.get("MANTHAN_PLUGIN_ROOT"),
        Some(&plugin.root.display().to_string())
    );
}

#[tokio::test]
async fn automatic_compaction_runs_pre_compact() {
    let mut config = hooks_on();
    config.context.compact_percent = 1;
    config.context.keep_recent_turns = 1;
    let long = "x".repeat(4_000);
    let provider = Arc::new(ScriptedProvider::new(
        "fake",
        [
            text(&format!("answer {long}")),
            text("## Goal\nSay hi."),
            text("second answer"),
            text("third answer"),
        ],
    ));
    let hooks = TestHooks::new(|_| Some(HookOutcome::default()));
    let (deps, _) = deps(
        provider.clone(),
        vec![],
        Arc::new(StaticPermissionEngine::allow_all()),
        Arc::new(ScriptedApprovalUi::new([])),
        config,
    );
    let agent = CoreAgent::new(deps).with_hooks(hooks.clone());
    let mut s = session(&agent, provider, options()).await;
    s.turn(&format!("first {long}")).await;
    s.turn("second").await;
    let seen = hooks.seen();
    assert!(seen.contains(&HookEventData::PreCompact {
        trigger: "auto".into(),
        custom_instructions: None
    }));
    let starts: Vec<&HookEventData> = seen
        .iter()
        .filter(|e| matches!(e, HookEventData::SessionStart { .. }))
        .collect();
    assert_eq!(starts.len(), 1, "the compact start waits for the next work");
    s.turn("third").await;
    assert!(hooks.seen().contains(&HookEventData::SessionStart {
        source: "compact".into()
    }));
}
