//! Subagents and background tasks in the terminal: a pty run where the model hands work to
//! an agent from `.manthan/agents/` and schedules a prompt, `/agents`, `/tasks` and
//! `/tasks kill`; snapshots of the panels and of the subagent lines in the conversation.

#![allow(clippy::too_many_lines)]

mod support;

use std::path::{Path, PathBuf};

use manthan_agent_core::AgentConfig;
use manthan_agent_protocol::{
    BackgroundTask, Event, EventEnvelope, ModelRef, SubagentRun, TaskKind, TaskStatus, ThreadId,
    ToolCallId, TurnStatus, UnixMillis,
};
use manthan_cli::tui::app::App;
use manthan_cli::tui::render;
use manthan_cli::tui::tasks;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::text::Span;
use serde_json::json;
use support::TempDir;
use support::chat::{ChatMock, Step};
use support::pty::{Term, keys};

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_manthan"))
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

const REVIEWER: &str = "---\nname: reviewer\ndescription: Reviews code for bugs.\ntools: read, grep\n---\nReview carefully and list problems.\n";

fn rig(script: Vec<Step>) -> (TempDir, TempDir, ChatMock) {
    let home = TempDir::new("sub-home");
    let project = TempDir::new("sub-project");
    std::fs::create_dir_all(project.0.join(".git")).unwrap();
    write(&project.0.join(".manthan/agents/reviewer.md"), REVIEWER);
    let mock = ChatMock::start(script);
    write(
        &home.0.join(".manthan/config.toml"),
        &format!(
            r#"model = {{ provider = "local", model = "tiny" }}

[providers.local]
kind = "openai-compatible"
base_url = "{}/v1"
max_retries = 0
first_byte_timeout = 10

[providers.local.models.tiny]
context_window = 8192
max_output_tokens = 1024
tool_calling = true

[agent]
retry_backoff_ms = 0

[store]
sync_transcripts = false

[subagents]
enabled = true
background_tasks = true
scheduled_tasks = true
"#,
            mock.url()
        ),
    );
    (home, project, mock)
}

fn env(home: &Path) -> Vec<(&'static str, String)> {
    vec![
        ("HOME", home.display().to_string()),
        (
            "MANTHAN_CLI_HOME",
            home.join(".manthan").display().to_string(),
        ),
        (
            "MANTHAN_CLI_MANAGED_SETTINGS",
            home.join("managed-settings.json").display().to_string(),
        ),
        ("LANG", "en_US.UTF-8".to_owned()),
    ]
}

fn task_id_in(text: &str) -> String {
    let start = text.find("task_").expect("a task id on screen");
    text[start..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect()
}

#[test]
fn a_subagent_run_and_a_scheduled_task_in_the_terminal() {
    let (home, project, mock) = rig(vec![
        Step::tool(
            "c1",
            "task",
            &json!({"agent": "reviewer", "prompt": "Review src/lib.rs", "description": "review lib"}),
        ),
        Step::text("Looks good: no problems found."),
        Step::tool(
            "c2",
            "schedule",
            &json!({"prompt": "check the build", "after_seconds": 3600}),
        ),
        Step::text("Reviewed, and a check is scheduled."),
    ]);
    let term = Term::spawn(&bin(), &[], &project.0, &env(&home.0), 120, 40);
    term.wait_idle();
    term.type_text("review it");
    term.send(keys::ENTER);
    term.wait_for("Reviewed, and a check is scheduled.");
    let screen = term.wait_idle();
    let text = screen.text();
    assert!(text.contains("subagent reviewer started"), "{text}");
    assert!(
        text.contains("subagent reviewer done: Looks good"),
        "{text}"
    );
    assert!(text.contains("schedule task task_"), "{text}");
    // The child got the agent's prompt and its own tools only.
    let requests = mock.requests();
    let child = requests[1].to_string();
    assert!(
        child.contains("Review carefully and list problems."),
        "{child}"
    );
    assert!(child.contains("Review src/lib.rs"), "{child}");
    assert!(
        !child.contains("\"name\":\"task\""),
        "no nesting at depth 1: {child}"
    );
    let id = task_id_in(&text);

    term.type_text("/agents");
    term.send(keys::ENTER);
    let screen = term.wait_for("Reviews code for bugs.");
    let text = screen.text();
    assert!(
        text.contains("explorer") && text.contains("general"),
        "{text}"
    );
    assert!(text.contains("tools: read, grep"), "{text}");
    term.send(keys::ESC);

    term.type_text("/tasks");
    term.send(keys::ENTER);
    let screen = term.wait_for("Tasks (1 running of 1):");
    assert!(
        screen.text().contains("check the build"),
        "{}",
        screen.text()
    );
    term.send(keys::ESC);

    term.type_text(&format!("/tasks kill {id}"));
    term.send(keys::ENTER);
    term.wait_for("stopped");
    term.type_text("/tasks kill nonsense");
    term.send(keys::ENTER);
    term.wait_for("nonsense is not a task id");
}

fn draw(app: &App, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|f| render::draw(f, app)).unwrap();
    let buffer = terminal.backend().buffer();
    let mut out = String::new();
    for y in 0..buffer.area.height {
        let mut row = String::new();
        let mut x = 0;
        while x < buffer.area.width {
            let symbol = buffer[(x, y)].symbol();
            row.push_str(symbol);
            x += u16::try_from(Span::raw(symbol.to_owned()).width().max(1)).unwrap_or(1);
        }
        out.push_str(row.trim_end());
        out.push('\n');
    }
    out
}

fn snapshot(name: &str, screen: &str) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/snapshots")
        .join(format!("{name}.txt"));
    if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
        std::fs::write(&path, screen).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "{}: {e}; run with UPDATE_SNAPSHOTS=1 to write it",
            path.display()
        )
    });
    pretty_assertions::assert_eq!(expected, screen, "snapshot {name}");
}

fn envelope(seq: u64, event: Event) -> EventEnvelope {
    EventEnvelope {
        thread_id: "thr_01kd7jw400e008000000000001".parse().unwrap(),
        seq,
        at: UnixMillis(1_000),
        event,
    }
}

fn task(
    n: u8,
    kind: TaskKind,
    title: &str,
    status: TaskStatus,
    code: Option<i32>,
) -> BackgroundTask {
    BackgroundTask {
        id: format!("task_01kd7jw412e00800000000000{n}")
            .parse()
            .unwrap(),
        kind,
        title: title.to_owned(),
        status,
        started_at: UnixMillis(1_000),
        ended_at: None,
        exit_code: code,
    }
}

fn config() -> AgentConfig {
    let mut config = AgentConfig::default();
    config.subagents.enabled = true;
    config.subagents.background_tasks = true;
    config
}

#[test]
fn subagent_lines_and_panels_snapshots() {
    let child: ThreadId = "thr_01kd7jw401e008000000000002".parse().unwrap();
    let mut app = App::new("/work/project".into(), false, true);
    app.starting = false;
    let model = ModelRef {
        provider: "local".to_owned(),
        model: "tiny".to_owned(),
    };
    let events = [
        Event::SubagentStarted {
            subagent: SubagentRun {
                thread_id: child,
                parent_call_id: ToolCallId("c1".to_owned()),
                agent: "explorer".to_owned(),
                model,
                background: false,
                task_id: None,
            },
        },
        Event::SubagentCompleted {
            thread_id: child,
            status: TurnStatus::Completed,
            summary: "The parser is in src/parse.rs.\nMore detail.".to_owned(),
        },
        Event::TaskUpdated {
            task: task(1, TaskKind::Shell, "npm run dev", TaskStatus::Running, None),
        },
        Event::TaskUpdated {
            task: task(2, TaskKind::Shell, "cargo build", TaskStatus::Running, None),
        },
        Event::TaskUpdated {
            task: task(
                2,
                TaskKind::Shell,
                "cargo build",
                TaskStatus::Failed,
                Some(101),
            ),
        },
    ];
    for (n, event) in events.into_iter().enumerate() {
        app.on_event(&envelope(n as u64, event));
    }
    // A repeated state is not shown twice.
    app.on_event(&envelope(
        9,
        Event::TaskUpdated {
            task: task(
                2,
                TaskKind::Shell,
                "cargo build",
                TaskStatus::Failed,
                Some(101),
            ),
        },
    ));
    assert_eq!(app.tasks.tasks.len(), 2);
    assert_eq!(app.tasks.running(), 1);
    snapshot("subagent-lines-100x30", &draw(&app, 100, 30));

    let lines = tasks::tasks_panel(&app.tasks, &config());
    app.panel("Background tasks", lines);
    snapshot("tasks-panel-100x30", &draw(&app, 100, 30));

    let project = TempDir::new("sub-snap-project");
    write(&project.0.join(".manthan/agents/reviewer.md"), REVIEWER);
    let home = TempDir::new("sub-snap-home");
    let ext = manthan_cli::extensions::load(
        &manthan_store::ManthanHome::new(home.0.join(".manthan")),
        &manthan_cli::project::Project {
            cwd: project.0.clone(),
            root: project.0.clone(),
        },
        true,
        &config(),
        &manthan_cli::flags::FlagsCache::default(),
    );
    assert_eq!(ext.agents.len(), 1);
    let mut app = App::new("/work/project".into(), false, true);
    app.starting = false;
    app.panel("Agents", tasks::agents_panel(&ext, &config()));
    snapshot("agents-panel-100x30", &draw(&app, 100, 30));
}
