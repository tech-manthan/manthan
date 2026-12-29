//! `/rewind` and `/rename` in the real `manthan` binary in a pseudo-terminal against a
//! scripted OpenAI-compatible server on 127.0.0.1, plus a snapshot of the checkpoint list.

mod support;

use std::path::PathBuf;

use manthan_agent_protocol::{Checkpoint, CheckpointId, ItemId, TurnId, UnixMillis};
use manthan_cli::tui::app::App;
use manthan_cli::tui::{render, rewind};
use manthan_store::CheckpointRecord;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::text::Span;
use serde_json::json;
use support::TempDir;
use support::chat::{ChatMock, Step};
use support::pty::{Term, keys};

fn bin() -> PathBuf {
    std::env::var_os("MANTHAN_E2E_BIN")
        .filter(|v| !v.is_empty())
        .map_or_else(
            || PathBuf::from(env!("CARGO_BIN_EXE_manthan")),
            PathBuf::from,
        )
}

struct Rig {
    home: TempDir,
    project: TempDir,
    _mock: ChatMock,
}

impl Rig {
    fn new(script: Vec<Step>, checkpoints: bool) -> Self {
        let home = TempDir::new("rewind-home");
        let project = TempDir::new("rewind-project");
        std::fs::create_dir_all(project.0.join(".git")).unwrap();
        let mock = ChatMock::start(script);
        let manthan = home.0.join(".manthan");
        std::fs::create_dir_all(&manthan).unwrap();
        std::fs::write(
            manthan.join("config.toml"),
            format!(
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

[checkpoints]
enabled = {checkpoints}
"#,
                mock.url()
            ),
        )
        .unwrap();
        Self {
            home,
            project,
            _mock: mock,
        }
    }

    fn tui(&self) -> Term {
        let env = vec![
            ("HOME", self.home.0.display().to_string()),
            (
                "MANTHAN_CLI_HOME",
                self.home.0.join(".manthan").display().to_string(),
            ),
            ("LANG", "en_US.UTF-8".to_owned()),
            (
                "MANTHAN_CLI_MANAGED_SETTINGS",
                self.home
                    .0
                    .join("managed-settings.json")
                    .display()
                    .to_string(),
            ),
        ];
        let term = Term::spawn(
            &bin(),
            &["--mode", "accept-edits"],
            &self.project.0,
            &env,
            110,
            32,
        );
        term.wait_idle();
        term
    }

    fn file(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(self.project.0.join(name)).ok()
    }
}

fn command(term: &Term, text: &str) {
    term.type_text(text);
    term.wait_for(text);
    term.send(keys::ENTER);
}

#[test]
fn rewind_lists_checkpoints_and_puts_files_back() {
    let rig = Rig::new(
        vec![
            Step::tool(
                "call_1",
                "write",
                &json!({"path": "notes.txt", "content": "one\n"}),
            ),
            Step::text("Wrote one."),
            Step::tool(
                "call_2",
                "write",
                &json!({"path": "notes.txt", "content": "two\n"}),
            ),
            Step::text("Wrote two."),
        ],
        true,
    );
    let term = rig.tui();
    term.type_text("write one");
    term.send(keys::ENTER);
    term.wait_for("Wrote one.");
    term.wait_idle();
    term.type_text("write two");
    term.send(keys::ENTER);
    term.wait_for("Wrote two.");
    term.wait_idle();
    assert_eq!(rig.file("notes.txt").as_deref(), Some("two\n"));

    command(&term, "/rewind");
    let screen = term.wait_for("checkpoints (newest first):");
    let text = screen.text();
    assert!(
        text.contains("1. ") && text.contains("1 file: notes.txt"),
        "{text}"
    );
    assert!(text.contains("2. "), "{text}");

    // Back to the state after the first turn: the file says "one" again.
    command(&term, "/rewind 2 files");
    term.wait_for("rewound the files");
    assert_eq!(rig.file("notes.txt").as_deref(), Some("one\n"));

    // The second checkpoint is gone; a bad number is an error.
    command(&term, "/rewind 5");
    term.wait_for("no checkpoint 5");
    command(&term, "/rewind 1 sideways");
    term.wait_for("unknown scope");

    command(&term, "/rename notes work");
    term.wait_for("session named \"notes work\"");
}

#[test]
fn rewind_without_checkpoints_says_how_to_turn_them_on() {
    let rig = Rig::new(vec![Step::text("Hello.")], false);
    let term = rig.tui();
    term.type_text("hi");
    term.send(keys::ENTER);
    term.wait_for("Hello.");
    term.wait_idle();
    command(&term, "/rewind");
    term.wait_for("no checkpoints yet");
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

#[test]
fn the_checkpoint_list_renders() {
    let now = UnixMillis(100_000_000);
    let record = |ago_ms: i64, files: &[&str]| CheckpointRecord {
        checkpoint: Checkpoint {
            id: CheckpointId::new_v7(),
            turn_id: TurnId::new_v7(),
            created_at: UnixMillis(now.0 - ago_ms),
            through_item: ItemId::new_v7(),
            files: files.iter().map(PathBuf::from).collect(),
        },
        commit: None,
    };
    let list = [
        record(90_000_000, &[]),
        record(600_000, &["src/lib.rs", "src/main.rs"]),
        record(4_000, &["README.md"]),
    ];
    let mut app = App::new("repo".into(), false, false);
    for line in rewind::lines(&list, now) {
        app.notice(line);
    }
    app.notice(rewind::done(
        manthan_agent_protocol::RewindScope::Files,
        false,
    ));
    snapshot("rewind_list", &draw(&app, 90, 16));
}
