//! The TUI on ratatui's `TestBackend`: rendering of the approval prompt (command, diff, URL),
//! the trust prompt and the status line, and the whole loop driven by scripted keys against a
//! scripted provider with the real tools, permission engine and stores.

#![allow(clippy::too_many_lines, clippy::unnecessary_wraps)]

mod support;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::{Event as TermEvent, KeyCode, KeyEvent, KeyModifiers};
use manthan_agent_core::AgentConfig;
use manthan_agent_protocol::{
    ApprovalDetail, ApprovalId, ApprovalPrompt, ApprovalRequest, ContextUsage, ModelRef,
    PermissionMode, PermissionTarget, ThreadId, ToolCallId, ToolKind, TurnId, Usage,
};
use manthan_cli::approval::PendingAsk;
use manthan_cli::project::Project;
use manthan_cli::tui::app::{App, Block};
use manthan_cli::tui::{Resume, TuiOptions, render, run_loop};
use manthan_permissions::CliRules;
use manthan_providers::testing::{ScriptedProvider, ScriptedResponse};
use manthan_providers::{ModelProvider, ProviderEvent, StopReason};
use manthan_store::ManthanHome;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use serde_json::json;
use support::TempDir;
use tokio::sync::mpsc;

/// Longest wait for an approval answer, or for a turn and the loop to end: a regression fails
/// the test with a message instead of hanging it.
const WAIT: Duration = Duration::from_secs(20);

/// `future`, or a panic naming `what` after [`WAIT`].
async fn within<T>(what: &str, future: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(WAIT, future)
        .await
        .unwrap_or_else(|_| panic!("timed out after {}s waiting for {what}", WAIT.as_secs()))
}

/// A wait that never ends fails the test (tests here used to hang forever on a regression).
#[tokio::test(start_paused = true)]
#[should_panic(expected = "timed out after 20s waiting for an answer that never comes")]
async fn a_wait_that_never_ends_fails_the_test() {
    within("an answer that never comes", std::future::pending::<()>()).await;
}

fn screen(terminal: &Terminal<TestBackend>) -> String {
    let buffer = terminal.backend().buffer();
    let mut out = String::new();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            out.push_str(buffer[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

fn draw(app: &App, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|f| render::draw(f, app)).unwrap();
    screen(&terminal)
}

fn ask(
    app: &mut App,
    detail: ApprovalDetail,
    rules: &[&str],
) -> tokio::sync::oneshot::Receiver<manthan_agent_protocol::ApprovalDecision> {
    let (reply, answer) = tokio::sync::oneshot::channel();
    app.ask(PendingAsk {
        request: ApprovalRequest {
            approval_id: ApprovalId::new_v7(),
            thread_id: ThreadId::new_v7(),
            turn_id: TurnId::new_v7(),
            call_id: ToolCallId("c1".into()),
            prompt: ApprovalPrompt {
                tool: "bash".into(),
                kind: ToolKind::Execute,
                target: PermissionTarget::None,
                summary: "Run a command".into(),
                reason: "commands need approval in default mode".into(),
                detail,
                suggested_rules: rules.iter().map(|r| (*r).to_owned()).collect(),
            },
        },
        reply,
    });
    // Open a while already: its answer keys count (the typing guard has its own tests).
    if let Some(a) = &mut app.approval {
        a.quiet_since = Instant::now()
            .checked_sub(Duration::from_secs(5))
            .unwrap_or_else(Instant::now);
    }
    answer
}

#[test]
fn approval_prompt_shows_command_diff_and_url() {
    let mut app = App::new("/work/demo".into(), true, false);
    app.starting = false;
    let _answer = ask(
        &mut app,
        ApprovalDetail::Command {
            command: "npm test -- --watch=false".into(),
            cwd: "/work/demo".into(),
        },
        &["Bash(npm test:*)"],
    );
    let text = draw(&app, 100, 30);
    assert!(text.contains("Allow bash?"), "{text}");
    assert!(text.contains("$ npm test -- --watch=false"), "{text}");
    assert!(text.contains("in /work/demo"), "{text}");
    assert!(text.contains("[y] once"), "{text}");
    assert!(text.contains("[s] session (Bash(npm test:*))"), "{text}");
    assert!(text.contains("[a] always in project"), "{text}");

    let _answer = ask(
        &mut app,
        ApprovalDetail::FileChange {
            path: "src/greeting.txt".into(),
            diff: "--- a\n+++ b\n@@ -1 +1 @@\n-hello world\n+hello manthan\n".into(),
        },
        &[],
    );
    let text = draw(&app, 100, 30);
    assert!(text.contains("src/greeting.txt"), "{text}");
    assert!(
        text.contains("-hello world") && text.contains("+hello manthan"),
        "{text}"
    );
    assert!(
        !text.contains("[s] session"),
        "no rule, no session answer: {text}"
    );

    let _answer = ask(
        &mut app,
        ApprovalDetail::Fetch {
            url: "https://docs.example.org/page".into(),
        },
        &["WebFetch(domain:docs.example.org)"],
    );
    let text = draw(&app, 100, 30);
    assert!(
        text.contains("URL: https://docs.example.org/page"),
        "{text}"
    );
}

/// Every line of a long command, diff or input can be read in the prompt: what does not fit is
/// scrolled to (Up/Down), a line says so, and the answer keys stay visible.
#[test]
fn long_approval_content_is_scrollable_not_clipped() {
    let press = |app: &mut App, code: KeyCode, times: usize| {
        for _ in 0..times {
            app.on_key(KeyEvent::new(code, KeyModifiers::NONE));
        }
    };
    let command: Vec<String> = (1..=60).map(|i| format!("echo LINE-{i:02}")).collect();
    let diff: String = std::iter::once("--- a\n+++ b\n@@ -1,50 +1,50 @@\n".to_owned())
        .chain((1..=50).map(|i| format!("+added {i:02}\n")))
        .collect();
    let input: serde_json::Map<String, serde_json::Value> =
        (1..=40).map(|i| (format!("key{i:02}"), json!(i))).collect();
    let cases = [
        (
            ApprovalDetail::Command {
                command: command.join("\n"),
                cwd: "/work/demo".into(),
            },
            "LINE-60",
        ),
        (
            ApprovalDetail::FileChange {
                path: "big.txt".into(),
                diff,
            },
            "+added 50",
        ),
        (
            ApprovalDetail::Input {
                input: serde_json::Value::Object(input),
            },
            "\"key40\"",
        ),
    ];
    for (detail, last) in cases {
        let mut app = App::new("/work/demo".into(), true, false);
        app.starting = false;
        let _answer = ask(&mut app, detail, &["Bash(echo:*)"]);
        let text = draw(&app, 100, 24);
        assert!(!text.contains(last), "fits only after scrolling: {text}");
        assert!(
            text.contains("more lines"),
            "says that more follows: {text}"
        );
        assert!(text.contains("[y] once"), "keys stay visible: {text}");
        press(&mut app, KeyCode::Down, 200);
        let text = draw(&app, 100, 24);
        assert!(text.contains(last), "the end can be reached: {text}");
        assert!(text.contains("[y] once"), "{text}");
        press(&mut app, KeyCode::PageUp, 50);
        let text = draw(&app, 100, 24);
        assert!(!text.contains(last), "and scrolled back: {text}");
        assert!(app.approval.is_some(), "scrolling does not answer");
    }
}

#[tokio::test]
async fn approval_keys_answer_and_edit() {
    let key = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
    let command = || ApprovalDetail::Command {
        command: "npm test".into(),
        cwd: "/w".into(),
    };
    let mut app = App::new("p".into(), true, false);

    let answer = ask(&mut app, command(), &["Bash(npm test:*)"]);
    app.on_key(key('s'));
    assert_eq!(
        within("the approval answer", answer).await.unwrap(),
        manthan_agent_protocol::ApprovalDecision::AllowSession {
            rule: "Bash(npm test:*)".into()
        }
    );
    assert!(app.approval.is_none());

    let answer = ask(&mut app, command(), &[]);
    app.on_key(key('d'));
    for c in "use cargo".chars() {
        app.on_key(key(c));
    }
    app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(
        within("the approval answer", answer).await.unwrap(),
        manthan_agent_protocol::ApprovalDecision::Deny {
            note: Some("use cargo".into())
        }
    );

    let answer = ask(&mut app, command(), &[]);
    app.on_key(key('e'));
    for _ in 0.."test".len() {
        app.on_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
    }
    for c in "run lint".chars() {
        app.on_key(key(c));
    }
    let text = draw(&app, 80, 24);
    assert!(text.contains("command: npm run lint"), "{text}");
    app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(
        within("the approval answer", answer).await.unwrap(),
        manthan_agent_protocol::ApprovalDecision::EditThenAllow {
            input: json!({"command": "npm run lint"})
        }
    );

    // Several sub-commands: the first rule goes with the answer, the rest are recorded too.
    let answer = ask(
        &mut app,
        command(),
        &["Bash(npm test:*)", "Bash(npm run lint:*)"],
    );
    let actions = app.on_key(key('a'));
    assert!(matches!(
        within("the approval answer", answer).await.unwrap(),
        manthan_agent_protocol::ApprovalDecision::AllowAlways { .. }
    ));
    assert!(matches!(
        actions.as_slice(),
        [manthan_cli::tui::app::Action::RecordRules { rules, always: true, .. }] if rules == &["Bash(npm run lint:*)".to_owned()]
    ));
}

#[test]
fn status_line_shows_mode_model_and_meter() {
    let mut app = App::new("p".into(), true, false);
    app.starting = false;
    app.mode = PermissionMode::AcceptEdits;
    app.model = Some(ModelRef {
        provider: "manthan".into(),
        model: "tiny".into(),
    });
    app.context = Some(ContextUsage {
        used_tokens: 3_000,
        limit_tokens: 8_000,
        exact: true,
    });
    app.turn_usage = Usage {
        input_tokens: 2_500,
        output_tokens: 300,
        ..Usage::default()
    };
    let text = draw(&app, 100, 10);
    let last = text.lines().last().unwrap();
    assert!(last.contains("accept-edits"), "{last}");
    assert!(last.contains("manthan/tiny"), "{last}");
    assert!(last.contains("ctx 37% 3.0k/8.0k"), "{last}");
    assert!(last.contains("turn ↑2.5k ↓300"), "{last}");
}

#[test]
fn trust_prompt_renders() {
    let mut app = App::new("p".into(), true, false);
    app.trust_prompt = Some(PathBuf::from("/work/cloned"));
    let text = draw(&app, 100, 24);
    assert!(text.contains("Trust this folder?"), "{text}");
    assert!(
        text.contains("/work/cloned has its own Manthan settings"),
        "{text}"
    );
    assert!(
        text.contains("[y] trust") && text.contains("[n] don't trust"),
        "{text}"
    );
}

#[test]
fn streaming_markdown_and_tool_diff_render() {
    let mut app = App::new("p".into(), true, false);
    app.starting = false;
    app.blocks.push(Block::User("make it greet manthan".into()));
    app.blocks
        .push(Block::Tool(manthan_cli::tui::app::ToolBlock {
            call_id: "c1".into(),
            tool: "edit".into(),
            summary: "edit src/greeting.txt".into(),
            diff: manthan_cli::tui::format::call_diff(
                "edit",
                &json!({"old_string": "hello world", "new_string": "hello manthan"}),
            ),
            output: String::new(),
            is_error: false,
            done: true,
            lang: None,
        }));
    app.blocks.push(Block::Assistant {
        id: manthan_agent_protocol::ItemId::new_v7(),
        text: "Done. **Changed** the `greeting`:\n\n- one\n- two\n\n```sh\ncat src/g".into(),
    });
    let text = draw(&app, 80, 30);
    for want in [
        "› make it greet manthan",
        "● edit src/greeting.txt",
        "-hello world",
        "+hello manthan",
        "Done. Changed the greeting:",
        "• one",
        "  cat src/g",
    ] {
        assert!(text.contains(want), "{want}\n{text}");
    }
}

#[test]
fn first_frame_is_fast() {
    let started = Instant::now();
    let app = App::new("/work/demo".into(), true, true);
    let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
    terminal.draw(|f| render::draw(f, &app)).unwrap();
    let elapsed = started.elapsed();
    assert!(screen(&terminal).contains("starting…"));
    assert!(elapsed < Duration::from_millis(100), "{elapsed:?}");
}

// ---- the whole loop ---------------------------------------------------------------------

fn usage() -> Usage {
    Usage {
        input_tokens: 100,
        output_tokens: 10,
        ..Usage::default()
    }
}

fn text(t: &str) -> ScriptedResponse {
    Ok(vec![
        Ok(ProviderEvent::TextDelta { text: t.to_owned() }),
        Ok(ProviderEvent::Usage { usage: usage() }),
        Ok(ProviderEvent::Stop {
            reason: StopReason::EndTurn,
        }),
    ])
}

fn call(id: &str, tool: &str, input: &serde_json::Value) -> ScriptedResponse {
    Ok(vec![
        Ok(ProviderEvent::ToolCallStart {
            index: 0,
            id: ToolCallId(id.to_owned()),
            name: tool.to_owned(),
        }),
        Ok(ProviderEvent::ToolCallDelta {
            index: 0,
            json: input.to_string(),
        }),
        Ok(ProviderEvent::ToolCallEnd { index: 0 }),
        Ok(ProviderEvent::Usage { usage: usage() }),
        Ok(ProviderEvent::Stop {
            reason: StopReason::ToolUse,
        }),
    ])
}

struct Rig {
    home: TempDir,
    repo: TempDir,
}

impl Rig {
    fn new() -> Self {
        let rig = Self {
            home: TempDir::new("tui-home"),
            repo: TempDir::new("tui-repo"),
        };
        std::fs::create_dir_all(rig.repo.0.join(".git")).unwrap();
        std::fs::write(rig.repo.0.join("greeting.txt"), "hello world\n").unwrap();
        rig
    }

    fn options(&self, script: Vec<ScriptedResponse>, cli_rules: CliRules) -> TuiOptions {
        let mut config = AgentConfig::default();
        config.store.sync_transcripts = false;
        config.agent.retry_backoff_ms = 0;
        config.agent.cancel_grace_ms = 300;
        // Scripted keys answer at once (the typing guard has its own tests).
        config.ui.approval_key_delay_ms = 0;
        config.model = Some(ModelRef {
            provider: "fake".into(),
            model: "fake-model".into(),
        });
        let provider: Arc<dyn ModelProvider> = Arc::new(ScriptedProvider::new("fake", script));
        TuiOptions {
            home: ManthanHome::new(self.home.0.join(".manthan")),
            config,
            project: Project::detect(&self.repo.0).unwrap(),
            cli_rules,
            settings: None,
            model: None,
            allow_bypass: false,
            trust_project: false,
            resume: Resume::New,
            providers: Some(BTreeMap::from([("fake".to_owned(), provider)])),
            color: false,
            config_path: self.home.0.join(".manthan/config.toml"),
            env: Vec::new(),
            sets: Vec::new(),
        }
    }

    /// Waits until a transcript under the home contains `needle`.
    async fn wait_for(&self, needle: &str) {
        assert!(
            self.seen_within(needle, Duration::from_secs(10)).await,
            "timed out waiting for {needle}"
        );
    }

    /// Whether a transcript under the home contains `needle` within `budget`.
    async fn seen_within(&self, needle: &str, budget: Duration) -> bool {
        let deadline = Instant::now() + budget;
        loop {
            if transcripts(&self.home.0.join(".manthan/projects")).contains(needle) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Answers an approval with `answer`. The request reaches the transcript before the TUI
    /// opens its prompt, so a key sent at once can land in the input instead: retry until the
    /// turn completes, then clear whatever reached the input.
    async fn answer_approval(&self, tx: &mpsc::UnboundedSender<TermEvent>, answer: char) {
        self.wait_for("approval_request").await;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            tx.send(key(KeyCode::Char(answer))).unwrap();
            if self
                .seen_within("turn_completed", Duration::from_millis(500))
                .await
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for turn_completed"
            );
        }
        for _ in 0..20 {
            tx.send(key(KeyCode::Backspace)).unwrap();
        }
    }
}

fn transcripts(dir: &Path) -> String {
    let mut out = String::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.push_str(&transcripts(&path));
        } else if path.extension().is_some_and(|e| e == "jsonl") {
            out.push_str(&std::fs::read_to_string(&path).unwrap_or_default());
        }
    }
    out
}

fn key(code: KeyCode) -> TermEvent {
    TermEvent::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn send_text(tx: &mpsc::UnboundedSender<TermEvent>, text: &str) {
    for c in text.chars() {
        tx.send(key(KeyCode::Char(c))).unwrap();
    }
    tx.send(key(KeyCode::Enter)).unwrap();
}

fn quit(tx: &mpsc::UnboundedSender<TermEvent>) {
    tx.send(TermEvent::Key(KeyEvent::new(
        KeyCode::Char('d'),
        KeyModifiers::CONTROL,
    )))
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn edit_is_approved_in_the_prompt_and_shown_as_a_diff() {
    let rig = Rig::new();
    let options = rig.options(
        vec![
            call(
                "c1",
                "edit",
                &json!({"path": "greeting.txt", "old_string": "world", "new_string": "manthan"}),
            ),
            text("Changed the **greeting**."),
        ],
        CliRules::default(),
    );
    let mut terminal = Terminal::new(TestBackend::new(100, 40)).unwrap();
    let mut app = App::new("repo".into(), true, false);
    let (tx, rx) = mpsc::unbounded_channel();
    let driver = async {
        rig.wait_for("\"thread\"").await;
        // Shift+Tab: default → accept-edits, then back with /mode default.
        tx.send(key(KeyCode::BackTab)).unwrap();
        rig.wait_for("\"accept-edits\"").await;
        send_text(&tx, "/mode default");
        rig.wait_for("\"mode\":\"default\"").await;
        send_text(&tx, "Greet manthan instead");
        rig.answer_approval(&tx, 'y').await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        quit(&tx);
    };
    let (exit, ()) = within(
        "the turn and the loop to end",
        Box::pin(async { tokio::join!(run_loop(&mut terminal, &mut app, options, rx), driver) }),
    )
    .await;
    let exit = exit.unwrap();
    assert!(exit.thread.is_some());
    assert_eq!(
        std::fs::read_to_string(rig.repo.0.join("greeting.txt")).unwrap(),
        "hello manthan\n"
    );
    let tool = app
        .blocks
        .iter()
        .find_map(|b| match b {
            Block::Tool(t) => Some(t.clone()),
            _ => None,
        })
        .expect("a tool block");
    assert!(tool.done && !tool.is_error, "{tool:?}");
    assert!(
        tool.diff
            .as_deref()
            .unwrap_or_default()
            .contains("+hello manthan"),
        "{tool:?}"
    );
    assert!(
        app.blocks.contains(&Block::Notice("allowed once".into())),
        "{:#?}",
        app.blocks
    );
    assert!(app.blocks.iter().any(
        |b| matches!(b, Block::Assistant { text, .. } if text == "Changed the **greeting**.")
    ));
    assert_eq!(app.mode, PermissionMode::Default);
    assert!(app.context.is_some());
    let text = screen(&terminal);
    assert!(text.contains("Changed the greeting."), "{text}");
    assert!(text.contains("+hello manthan"), "{text}");
    assert!(text.contains("ctx "), "{text}");
}

#[cfg_attr(
    windows,
    ignore = "runs a real command through the bash tool, which needs a POSIX shell (tools.shell) that the Windows runner does not configure"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn esc_interrupts_a_running_command() {
    let rig = Rig::new();
    let options = rig.options(
        vec![
            call("c1", "bash", &json!({"command": "sleep 20"})),
            text("unused"),
        ],
        CliRules {
            allow: vec!["Bash(sleep:*)".into()],
            ..CliRules::default()
        },
    );
    let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
    let mut app = App::new("repo".into(), true, false);
    let (tx, rx) = mpsc::unbounded_channel();
    let started = Instant::now();
    let driver = async {
        rig.wait_for("\"thread\"").await;
        send_text(&tx, "wait a while");
        rig.wait_for("\"tool_call\"").await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        tx.send(key(KeyCode::Esc)).unwrap();
        rig.wait_for("\"interrupted\"").await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        quit(&tx);
    };
    let (exit, ()) = within(
        "the turn and the loop to end",
        Box::pin(async { tokio::join!(run_loop(&mut terminal, &mut app, options, rx), driver) }),
    )
    .await;
    exit.unwrap();
    assert!(started.elapsed() < Duration::from_secs(15));
    assert!(
        app.blocks.contains(&Block::Notice("interrupted".into())),
        "{:#?}",
        app.blocks
    );
    assert!(!app.running);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn untrusted_project_settings_only_tighten() {
    let rig = Rig::new();
    std::fs::create_dir_all(rig.repo.0.join(".manthan")).unwrap();
    std::fs::write(
        rig.repo.0.join(".manthan/settings.json"),
        r#"{"permissions": {"allow": ["Bash"], "defaultMode": "accept-edits"}}"#,
    )
    .unwrap();
    let options = rig.options(vec![text("ok")], CliRules::default());
    let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
    let mut app = App::new("repo".into(), true, false);
    let (tx, rx) = mpsc::unbounded_channel();
    let home = rig.home.0.join(".manthan");
    let driver = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        tx.send(key(KeyCode::Char('n'))).unwrap();
        rig.wait_for("\"thread\"").await;
        send_text(&tx, "/permissions");
        tokio::time::sleep(Duration::from_millis(200)).await;
        quit(&tx);
    };
    let (exit, ()) = within(
        "the turn and the loop to end",
        Box::pin(async { tokio::join!(run_loop(&mut terminal, &mut app, options, rx), driver) }),
    )
    .await;
    exit.unwrap();
    let answers = std::fs::read_to_string(home.join("trusted-projects.json")).unwrap();
    assert!(answers.contains("\"trusted\": false"), "{answers}");
    // The project's allow rule and accept-edits mode were not honoured.
    assert_eq!(app.mode, PermissionMode::Default);
    let panel = app
        .blocks
        .iter()
        .find_map(|b| match b {
            Block::Panel { title, lines } if title == "Permissions" => Some(lines.join("\n")),
            _ => None,
        })
        .expect("permissions panel");
    assert!(!panel.contains("allow  Bash "), "{panel}");
    assert!(
        app.blocks
            .iter()
            .any(|b| matches!(b, Block::Notice(n) if n.contains("not trusted")))
    );
}

/// The approval prompt: Enter shows which key answers, and in a folder that is not
/// trusted the prompt says that "always" lasts for this session only.
#[test]
fn approval_prompt_shows_the_enter_hint_and_the_untrusted_warning() {
    let mut app = App::new("/work/demo".into(), true, false);
    app.starting = false;
    let _answer = ask(
        &mut app,
        ApprovalDetail::Command {
            command: "npm test".into(),
            cwd: "/work/demo".into(),
        },
        &["Bash(npm test:*)"],
    );
    let text = draw(&app, 120, 30);
    assert!(!text.contains("session only"), "{text}");
    app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.approval.is_some(), "Enter must not answer");
    let text = draw(&app, 120, 30);
    assert!(text.contains("press y to allow, n to deny"), "{text}");

    app.always_session_only = true;
    let text = draw(&app, 120, 30);
    assert!(
        text.contains(
            "This folder isn't trusted, so 'always in this project' will last for this session only"
        ),
        "{text}"
    );
}

/// Ctrl+C at "trust this folder?" is "don't trust", never yes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ctrl_c_at_the_trust_prompt_does_not_trust() {
    let rig = Rig::new();
    std::fs::create_dir_all(rig.repo.0.join(".manthan")).unwrap();
    std::fs::write(
        rig.repo.0.join(".manthan/settings.json"),
        r#"{"permissions": {"defaultMode": "accept-edits"}}"#,
    )
    .unwrap();
    let options = rig.options(vec![text("ok")], CliRules::default());
    let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
    let mut app = App::new("repo".into(), true, false);
    let (tx, rx) = mpsc::unbounded_channel();
    let home = rig.home.0.join(".manthan");
    let driver = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        tx.send(key(KeyCode::Enter)).unwrap();
        tx.send(TermEvent::Key(KeyEvent::new(
            KeyCode::Char('c'),
            KeyModifiers::CONTROL,
        )))
        .unwrap();
        rig.wait_for("\"thread\"").await;
        quit(&tx);
    };
    let (exit, ()) = within(
        "the turn and the loop to end",
        Box::pin(async { tokio::join!(run_loop(&mut terminal, &mut app, options, rx), driver) }),
    )
    .await;
    exit.unwrap();
    let answers = std::fs::read_to_string(home.join("trusted-projects.json")).unwrap();
    assert!(answers.contains("\"trusted\": false"), "{answers}");
    assert_eq!(app.mode, PermissionMode::Default);
}

/// [a] in a folder the user did not trust allows the command for this session, says so,
/// and writes nothing to `.manthan/settings.local.json`.
#[cfg_attr(
    windows,
    ignore = "runs a real command through the bash tool, which needs a POSIX shell (tools.shell) that the Windows runner does not configure"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn always_in_an_untrusted_project_lasts_for_this_session_only() {
    let rig = Rig::new();
    std::fs::create_dir_all(rig.repo.0.join(".manthan")).unwrap();
    std::fs::write(rig.repo.0.join(".manthan/settings.json"), "{}").unwrap();
    let options = rig.options(
        vec![
            call("c1", "bash", &json!({"command": "mkdir made"})),
            text("done"),
        ],
        CliRules::default(),
    );
    let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
    let mut app = App::new("repo".into(), true, false);
    let (tx, rx) = mpsc::unbounded_channel();
    let driver = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        tx.send(key(KeyCode::Char('n'))).unwrap();
        rig.wait_for("\"thread\"").await;
        send_text(&tx, "say hi");
        rig.answer_approval(&tx, 'a').await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        quit(&tx);
    };
    let (exit, ()) = within(
        "the turn and the loop to end",
        Box::pin(async { tokio::join!(run_loop(&mut terminal, &mut app, options, rx), driver) }),
    )
    .await;
    exit.unwrap();
    assert!(app.always_session_only);
    assert!(rig.repo.0.join("made").is_dir(), "the command ran");
    assert!(
        !rig.repo.0.join(".manthan/settings.local.json").exists(),
        "no rule is written in an untrusted folder"
    );
    assert!(
        app.blocks
            .iter()
            .any(|b| matches!(b, Block::Notice(n) if n.starts_with("allowed for this session"))),
        "{:#?}",
        app.blocks
    );
}

/// The new input features in the real loop: a `!` command runs through the permission rules
/// and its output reaches the model with the next message, `@` completes a file that is then
/// attached, `/context` shows a panel, input is saved per project, and `/` draws the menu.
#[cfg_attr(
    windows,
    ignore = "runs a real command through the bash tool, which needs a POSIX shell (tools.shell) that the Windows runner does not configure"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn menu_shell_mentions_and_context_in_the_loop() {
    let rig = Rig::new();
    let options = rig.options(
        vec![text("It printed shell-hi."), text("The file says hello.")],
        CliRules {
            allow: vec!["Bash(echo:*)".into()],
            ..CliRules::default()
        },
    );
    let mut terminal = Terminal::new(TestBackend::new(100, 40)).unwrap();
    let mut app = App::new("repo".into(), true, false);
    let (tx, rx) = mpsc::unbounded_channel();
    let driver = async move {
        rig.wait_for("\"thread\"").await;
        send_text(&tx, "!echo shell-hi");
        tokio::time::sleep(Duration::from_millis(1500)).await;
        send_text(&tx, "what did it print?");
        rig.wait_for("shell command run by the user").await;
        rig.wait_for("It printed shell-hi.").await;
        for c in "look at @greet".chars() {
            tx.send(key(KeyCode::Char(c))).unwrap();
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        tx.send(key(KeyCode::Tab)).unwrap();
        tx.send(key(KeyCode::Enter)).unwrap();
        rig.wait_for("The file says hello.").await;
        send_text(&tx, "/context");
        for c in "/co".chars() {
            tx.send(key(KeyCode::Char(c))).unwrap();
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        drop(tx);
        rig
    };
    let (exit, rig) = within(
        "the turn and the loop to end",
        Box::pin(async { tokio::join!(run_loop(&mut terminal, &mut app, options, rx), driver) }),
    )
    .await;
    exit.unwrap();
    let all = transcripts(&rig.home.0.join(".manthan/projects"));
    assert!(all.contains("$ echo shell-hi"), "{all}");
    assert!(all.contains("look at @greeting.txt"), "{all}");
    assert!(all.contains("\"mention\""), "{all}");
    let shell = app
        .blocks
        .iter()
        .find_map(|b| match b {
            Block::Tool(t) if t.call_id.starts_with("shell-") => Some(t.clone()),
            _ => None,
        })
        .expect("a shell block");
    assert!(
        shell.done && !shell.is_error && shell.output.contains("shell-hi"),
        "{shell:?}"
    );
    // The shell output went to the model but is not repeated under the user's message.
    assert!(
        app.blocks
            .contains(&Block::User("what did it print?".into()))
    );
    assert!(
        app.blocks
            .iter()
            .any(|b| matches!(b, Block::Panel { title, .. } if title == "Context"))
    );
    let history = std::fs::read_to_string(manthan_cli::tui::history::path(
        &ManthanHome::new(rig.home.0.join(".manthan")),
        &std::fs::canonicalize(&rig.repo.0).unwrap(),
    ))
    .unwrap();
    assert!(history.contains("look at @greeting.txt"), "{history}");
    let text = screen(&terminal);
    assert!(text.contains("/compact"), "{text}");
    assert!(text.contains("summarise older turns now"), "{text}");
    assert!(text.contains("tab complete"), "{text}");
}

/// The session and project commands in the real loop: `/review` sends a review task,
/// `/rename` names the session after its first message, `/copy` takes the last answer,
/// `/export` writes the conversation (and will not overwrite it), `/diff` shows the git
/// changes and untracked files, `/memory` creates `AGENTS.md`, and `/status`, `/version`,
/// `/bug` and `/terminal-setup` show their panels.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_and_project_commands_in_the_loop() {
    let rig = Rig::new();
    std::fs::remove_dir_all(rig.repo.0.join(".git")).unwrap();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&rig.repo.0)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    git(&["init", "-q"]);
    git(&[
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@example.org",
        "add",
        ".",
    ]);
    git(&[
        "-c",
        "commit.gpgsign=false",
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@example.org",
        "commit",
        "-qm",
        "start",
    ]);
    std::fs::write(rig.repo.0.join("greeting.txt"), "hello manthan\n").unwrap();
    std::fs::write(rig.repo.0.join("new.txt"), "new\n").unwrap();
    let options = rig.options(
        vec![text("No problems found."), text("Second answer.")],
        CliRules::default(),
    );
    let mut terminal = Terminal::new(TestBackend::new(110, 50)).unwrap();
    let mut app = App::new("repo".into(), true, false);
    let (tx, rx) = mpsc::unbounded_channel();
    let driver = async move {
        rig.wait_for("\"thread\"").await;
        send_text(&tx, "/rename too early");
        send_text(&tx, "/review");
        rig.wait_for("No problems found.").await;
        send_text(&tx, "/rename parser work");
        send_text(&tx, "hello again");
        rig.wait_for("Second answer.").await;
        for command in [
            "/copy",
            "/export",
            "/export",
            "/diff",
            "/memory",
            "/status",
            "/version",
            "/bug",
            "/terminal-setup",
            "/usage",
        ] {
            send_text(&tx, command);
        }
        // The Usage panel comes from a background task (it asks the server); a slow machine
        // needs more than a moment for it.
        tokio::time::sleep(Duration::from_millis(3000)).await;
        drop(tx);
        rig
    };
    let (exit, rig) = within(
        "the turn and the loop to end",
        Box::pin(async { tokio::join!(run_loop(&mut terminal, &mut app, options, rx), driver) }),
    )
    .await;
    exit.unwrap();
    let all = transcripts(&rig.home.0.join(".manthan/projects"));
    assert!(all.contains("Review the uncommitted changes"), "{all}");
    let errors: Vec<&String> = app
        .blocks
        .iter()
        .filter_map(|b| match b {
            Block::Error(e) => Some(e),
            _ => None,
        })
        .collect();
    assert!(errors[0].contains("send a message first"), "{errors:?}");
    assert!(
        errors[1].contains("exists"),
        "the second export refuses: {errors:?}"
    );
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert_eq!(app.copied.as_deref(), Some("Second answer."));
    assert!(
        app.blocks
            .iter()
            .any(|b| matches!(b, Block::Notice(n) if n.contains("session named \"parser work\"")))
    );
    let id = app.thread.unwrap();
    let export =
        std::fs::read_to_string(rig.repo.0.join(format!("manthan-session-{id}.md"))).unwrap();
    assert!(export.contains("## You\n\nhello again"), "{export}");
    assert!(
        export.contains("## Assistant\n\nSecond answer."),
        "{export}"
    );
    let diff = app
        .blocks
        .iter()
        .find_map(|b| match b {
            Block::Diff { diff, footer, .. } => Some((diff.clone(), footer.clone())),
            _ => None,
        })
        .expect("a diff block");
    assert!(diff.0.contains("+hello manthan"), "{diff:?}");
    assert!(diff.1.iter().any(|l| l.contains("new.txt")), "{diff:?}");
    assert!(rig.repo.0.join("AGENTS.md").exists());
    let titles: Vec<&str> = app
        .blocks
        .iter()
        .filter_map(|b| match b {
            Block::Panel { title, .. } => Some(title.as_str()),
            _ => None,
        })
        .collect();
    for want in [
        "Project instructions",
        "Status",
        "Report a problem",
        "Terminal setup",
        "Usage",
    ] {
        assert!(titles.contains(&want), "{want}: {titles:?}");
    }
    let store =
        manthan_store::SqliteSessionStore::open(&ManthanHome::new(rig.home.0.join(".manthan")))
            .await
            .unwrap();
    let meta = manthan_store::SessionStore::get(&store, id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(meta.title.as_deref(), Some("parser work"));
    store.close().await;
}

/// The `/` menu shows a bounded window of the commands and scrolls through all of them.
#[test]
fn the_command_menu_scrolls_through_every_command() {
    use manthan_cli::tui::app::COMMANDS;
    let mut app = App::new("/work/demo".into(), true, false);
    app.starting = false;
    app.on_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
    let text = draw(&app, 100, 30);
    assert!(text.contains("/clear"), "{text}");
    assert!(
        text.contains(&format!("1-8 of {}", COMMANDS.len())),
        "{text}"
    );
    assert!(!text.contains("/bug"), "{text}");
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..COMMANDS.len() {
        let text = draw(&app, 100, 30);
        for c in COMMANDS {
            if text.contains(&format!(" {} ", c.name)) || text.contains(&format!("› {}", c.name))
            {
                seen.insert(c.name);
            }
        }
        app.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    }
    assert_eq!(seen.len(), COMMANDS.len(), "{seen:?}");
    let text = {
        let mut app = app;
        for _ in 0..COMMANDS.len() - 1 {
            app.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        }
        draw(&app, 100, 30)
    };
    assert!(text.contains("/bug"), "{text}");
}

/// A [`TestBackend`] that counts the frames drawn on it (`Terminal::draw` flushes once per
/// frame).
struct CountingBackend {
    inner: TestBackend,
    frames: Arc<std::sync::atomic::AtomicU64>,
}

impl ratatui::backend::Backend for CountingBackend {
    type Error = <TestBackend as ratatui::backend::Backend>::Error;

    fn draw<'a, I>(&mut self, content: I) -> Result<(), Self::Error>
    where
        I: Iterator<Item = (u16, u16, &'a ratatui::buffer::Cell)>,
    {
        self.inner.draw(content)
    }
    fn hide_cursor(&mut self) -> Result<(), Self::Error> {
        self.inner.hide_cursor()
    }
    fn show_cursor(&mut self) -> Result<(), Self::Error> {
        self.inner.show_cursor()
    }
    fn get_cursor_position(&mut self) -> Result<ratatui::layout::Position, Self::Error> {
        self.inner.get_cursor_position()
    }
    fn set_cursor_position<P: Into<ratatui::layout::Position>>(
        &mut self,
        position: P,
    ) -> Result<(), Self::Error> {
        self.inner.set_cursor_position(position)
    }
    fn clear(&mut self) -> Result<(), Self::Error> {
        self.inner.clear()
    }
    fn clear_region(&mut self, clear_type: ratatui::backend::ClearType) -> Result<(), Self::Error> {
        self.inner.clear_region(clear_type)
    }
    fn size(&self) -> Result<ratatui::layout::Size, Self::Error> {
        self.inner.size()
    }
    fn window_size(&mut self) -> Result<ratatui::backend::WindowSize, Self::Error> {
        self.inner.window_size()
    }
    fn flush(&mut self) -> Result<(), Self::Error> {
        self.frames
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.inner.flush()
    }
}

/// An idle screen is not drawn again: the loop drew every 200 ms tick (five frames a second
/// of a whole-conversation render) even when nothing changed. A key still draws at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_idle_screen_is_not_redrawn_on_every_tick() {
    let rig = Rig::new();
    let mut options = rig.options(vec![text("Hello there.")], CliRules::default());
    // No background suggestions arriving while it idles.
    options.config.ui.suggestions = false;
    options.config.ui.file_suggestions = false;
    let frames = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let backend = CountingBackend {
        inner: TestBackend::new(100, 30),
        frames: Arc::clone(&frames),
    };
    let mut terminal = Terminal::new(backend).unwrap();
    let mut app = App::new("repo".into(), true, false);
    let (tx, rx) = mpsc::unbounded_channel();
    let count = || frames.load(std::sync::atomic::Ordering::SeqCst);
    let driver = async {
        send_text(&tx, "hi");
        rig.wait_for("turn_completed").await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        let before = count();
        // Two seconds idle: ten ticks.
        tokio::time::sleep(Duration::from_secs(2)).await;
        let idle = count() - before;
        tx.send(key(KeyCode::Char('x'))).unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        let after_key = count() - before - idle;
        tx.send(key(KeyCode::Backspace)).unwrap();
        quit(&tx);
        (idle, after_key)
    };
    let (exit, (idle, after_key)) = within(
        "the turn and the loop to end",
        Box::pin(async { tokio::join!(run_loop(&mut terminal, &mut app, options, rx), driver) }),
    )
    .await;
    exit.unwrap();
    assert_eq!(idle, 0, "frames drawn in 2 s of idle");
    assert_eq!(after_key, 1, "a key draws one frame");
}
