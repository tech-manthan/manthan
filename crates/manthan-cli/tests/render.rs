//! Render snapshots: the whole screen drawn on ratatui's `TestBackend` for a few typical
//! states (a conversation with markdown, thinking and tools; an approval question; the
//! commands menu), each at 60×20, 100×30 and 200×60, compared with the text files in
//! `tests/snapshots/`. `UPDATE_SNAPSHOTS=1 cargo test -p manthan-cli --test render` writes
//! them anew; review the diff before committing.

mod support;

use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use manthan_agent_protocol::{
    ApprovalDetail, ApprovalId, ApprovalPrompt, ApprovalRequest, ContextUsage, ItemId, ModelRef,
    PermissionTarget, ThreadId, ToolCallId, ToolKind, TurnId, Usage,
};
use manthan_cli::approval::PendingAsk;
use manthan_cli::tui::app::{App, Block, ToolBlock};
use manthan_cli::tui::render;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::text::Span;

const SIZES: [(u16, u16); 3] = [(60, 20), (100, 30), (200, 60)];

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
            // A wide character covers the next cell too.
            x += u16::try_from(Span::raw(symbol.to_owned()).width().max(1)).unwrap_or(1);
        }
        out.push_str(row.trim_end());
        out.push('\n');
    }
    out
}

/// Compares `screen` with `tests/snapshots/<name>.txt` (or writes it).
fn snapshot(name: &str, screen: &str) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/snapshots")
        .join(format!("{name}.txt"));
    if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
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

/// No row is wider than the screen (a wide character or tab drawn wrong would push it out).
fn fits(screen: &str, width: u16) {
    for (y, row) in screen.lines().enumerate() {
        assert!(
            Span::raw(row.to_owned()).width() <= usize::from(width),
            "row {y} is wider than {width}: {row:?}"
        );
    }
}

fn base_app() -> App {
    let mut app = App::new("/work/project".into(), false, true);
    app.starting = false;
    app.model = Some(ModelRef {
        provider: "local".into(),
        model: "tiny".into(),
    });
    app.context = Some(ContextUsage {
        used_tokens: 2100,
        limit_tokens: 8192,
        exact: false,
    });
    app.turn_usage = Usage {
        input_tokens: 2500,
        output_tokens: 49,
        ..Usage::default()
    };
    app
}

fn conversation() -> App {
    let mut app = base_app();
    app.blocks
        .push(Block::User("Read the readme and summarise it".into()));
    app.blocks.push(Block::Reasoning {
        id: ItemId::new_v7(),
        text: "The user wants a summary. I will read README.md first.".into(),
        started: None,
        took: Some(std::time::Duration::from_secs(3)),
        done: true,
    });
    app.blocks.push(Block::Tool(ToolBlock {
        call_id: "c1".into(),
        tool: "read".into(),
        summary: "read README.md".into(),
        diff: None,
        output: "     1\thello world\n     2\tsecond\tline".into(),
        is_error: false,
        done: true,
    }));
    app.blocks.push(Block::Assistant {
        id: ItemId::new_v7(),
        text: "## Summary\n\nThe readme says **hello**. See [the docs](https://example.invalid/docs).\n\n- a list item long enough that it has to wrap on the narrowest of the three screens\n- `code` item\n\n| File | Lines |\n|------|------:|\n| README.md | 2 |\n\n```sh\ncargo test\n```".into(),
    });
    app.blocks.push(Block::Assistant {
        id: ItemId::new_v7(),
        text: "<think>\nleftover thinking in the text\n</think>\n\nAn answer from an older session: 你好 🎉.".into(),
    });
    app.blocks.push(Block::Notice("allowed once".into()));
    app.blocks.push(Block::Error(
        "provider unavailable: could not connect to http://127.0.0.1:9 (Connection refused)".into(),
    ));
    app
}

#[test]
fn a_conversation_at_three_sizes() {
    let app = conversation();
    for (w, h) in SIZES {
        let screen = draw(&app, w, h);
        fits(&screen, w);
        assert!(!screen.contains("<think>"), "{screen}");
        assert!(!screen.contains("1hello"), "{screen}");
        snapshot(&format!("conversation-{w}x{h}"), &screen);
    }
}

#[test]
fn an_approval_question_at_three_sizes() {
    let mut app = base_app();
    app.blocks.push(Block::User("write the file".into()));
    let diff = "--- a/new.txt\n+++ b/new.txt\n@@ -0,0 +1,2 @@\n+line one\n+\tindented line\n";
    // The call waiting for the answer, with its change: the diff is drawn once, in the
    // question (it was drawn in the tool block too).
    app.blocks.push(Block::Tool(ToolBlock {
        call_id: "c1".into(),
        tool: "write".into(),
        summary: "write new.txt".into(),
        diff: Some(diff.into()),
        output: String::new(),
        is_error: false,
        done: false,
    }));
    app.running = true;
    let (reply, _answer) = tokio::sync::oneshot::channel();
    app.ask(PendingAsk {
        request: ApprovalRequest {
            approval_id: ApprovalId::new_v7(),
            thread_id: ThreadId::new_v7(),
            turn_id: TurnId::new_v7(),
            call_id: ToolCallId("c1".into()),
            prompt: ApprovalPrompt {
                tool: "write".into(),
                kind: ToolKind::Edit,
                target: PermissionTarget::None,
                summary: "Write /work/project/new.txt".into(),
                reason: "write changes /work/project/new.txt".into(),
                detail: ApprovalDetail::FileChange {
                    path: "/work/project/new.txt".into(),
                    diff: diff.into(),
                },
                suggested_rules: vec!["Edit(./new.txt)".into()],
            },
        },
        reply,
    });
    for (w, h) in SIZES {
        let screen = draw(&app, w, h);
        fits(&screen, w);
        assert!(
            screen.contains("waiting for your answer") || w < 100,
            "{screen}"
        );
        assert_eq!(screen.matches("+line one").count(), 1, "{screen}");
        snapshot(&format!("approval-{w}x{h}"), &screen);
    }
    // Answered: the tool block shows the change again.
    app.approval = None;
    let screen = draw(&app, 100, 30);
    assert_eq!(screen.matches("+line one").count(), 1, "{screen}");
    assert!(!screen.contains("shown in the question"), "{screen}");
}

#[test]
fn the_commands_menu_at_three_sizes() {
    let mut app = base_app();
    for c in "/mo".chars() {
        app.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    for (w, h) in SIZES {
        let screen = draw(&app, w, h);
        fits(&screen, w);
        snapshot(&format!("menu-{w}x{h}"), &screen);
    }
}
