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
        lang: None,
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
        lang: None,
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

/// `/permissions`: each rule with its source, the fixed ones marked, what was not applied.
#[test]
fn the_permissions_panel_at_three_sizes() {
    use manthan_permissions::{EnginePolicy, LoadOptions, PermissionEngine, RuleEngine};
    use manthan_settings::{Layers, MergeOptions, SettingsSource, parse_settings};

    let mut layers = Layers::new();
    for (source, json) in [
        (
            SettingsSource::Managed,
            r#"{"permissions": {"deny": ["WebFetch(domain:paste.example)"]}}"#,
        ),
        (
            SettingsSource::Org,
            r#"{"permissions": {"ask": ["Bash(git push:*)"]}}"#,
        ),
        (
            SettingsSource::CliFlag,
            r#"{"permissions": {"allow": ["Bash(cargo test:*)"]}}"#,
        ),
        (
            SettingsSource::Project,
            r#"{"permissions": {"allow": ["Bash"]}}"#,
        ),
        (
            SettingsSource::User,
            r#"{"permissions": {"allow": ["mcp__tracker__list_issues"]}}"#,
        ),
    ] {
        layers.push(
            source,
            parse_settings(json, std::path::Path::new("t")).unwrap(),
        );
    }
    let merged = layers.merge_with(MergeOptions {
        project_trusted: false,
    });
    let engine = RuleEngine::from_settings(
        LoadOptions {
            manthan_home: PathBuf::from("/home/me/.manthan"),
            project_root: PathBuf::from("/work/project"),
            user_home: None,
            allow_bypass: false,
            inspect_fs: false,
            trust_project_settings: false,
        },
        &merged,
        EnginePolicy::default(),
    )
    .unwrap();
    // The user's own rules, without the built-in sensitive-path denies.
    let lines: Vec<String> = manthan_cli::tui::permissions::lines(
        &engine,
        &merged,
        Some(std::path::Path::new(
            "/home/me/.manthan/projects/project-0a1b2c3d/audit.jsonl",
        )),
    )
    .into_iter()
    .filter(|l| !l.contains("built-in"))
    .collect();
    assert_eq!(engine.mode().as_str(), "default");
    let mut app = base_app();
    app.blocks.push(Block::Panel {
        title: "Permissions".into(),
        lines,
    });
    for (w, h) in SIZES {
        let screen = draw(&app, w, h);
        fits(&screen, w);
        snapshot(&format!("permissions-{w}x{h}"), &screen);
    }
    let screen = draw(&app, 200, 60);
    for want in [
        "deny   WebFetch(domain:paste.example)",
        "managed settings  (fixed)",
        "server policy  (fixed)",
        "a command-line flag",
        "~/.manthan/settings.json",
        "permissions.allow in .manthan/settings.json: this folder is not trusted",
        "audit log:",
    ] {
        assert!(screen.contains(want), "{want}: {screen}");
    }
}

/// A long session: `messages` messages, each a user line and a markdown answer, every fifth
/// with a tool call and its output.
fn long_conversation(messages: usize) -> App {
    let mut app = base_app();
    for n in 0..messages {
        if n % 2 == 0 {
            app.blocks.push(Block::User(format!(
                "question {n}: what does module {n} do?"
            )));
        } else {
            app.blocks.push(Block::Assistant {
                id: ItemId::new_v7(),
                text: format!(
                    "## Module {n}\n\nIt reads **the config**, checks `flags` and writes a \
                     report. A sentence long enough to wrap on a narrow screen, with a \
                     [link](https://example.invalid/{n}).\n\n- first point\n- second point\n\n\
                     ```rust\nfn main() {{ println!(\"{n}\"); }}\n```"
                ),
            });
        }
        if n % 5 == 0 {
            app.blocks.push(Block::Tool(ToolBlock {
                call_id: format!("c{n}"),
                tool: "bash".into(),
                summary: format!("bash cargo test -p crate{n}"),
                diff: None,
                output: "test t ... ok\n".repeat(12),
                is_error: false,
                done: true,
                lang: None,
            }));
        }
    }
    app
}

fn rendered(app: &App) -> u64 {
    app.render_cache.borrow().rendered()
}

fn grow_last_answer(app: &mut App, more: &str) {
    if let Some(Block::Assistant { text, .. }) = app
        .blocks
        .iter_mut()
        .rev()
        .find(|b| matches!(b, Block::Assistant { .. }))
    {
        text.push_str(more);
    }
}

/// A frame renders only the blocks that changed (it rendered the whole conversation every
/// frame), and what it draws is the same as drawing from scratch.
#[test]
fn a_frame_renders_only_the_blocks_that_changed() {
    let mut app = long_conversation(2000);
    let blocks = app.blocks.len() as u64;
    let first = draw(&app, 100, 30);
    assert_eq!(rendered(&app), blocks);
    assert_eq!(draw(&app, 100, 30), first);
    assert_eq!(rendered(&app), blocks, "nothing changed, nothing rendered");

    // A streaming answer: only the growing block is rendered again.
    grow_last_answer(&mut app, " and one more sentence that streams in.");
    let screen = draw(&app, 100, 30);
    assert_eq!(rendered(&app), blocks + 1);
    let mut fresh = long_conversation(2000);
    grow_last_answer(&mut fresh, " and one more sentence that streams in.");
    assert_eq!(screen, draw(&fresh, 100, 30));

    // Scrolling reuses every block; the rows are those of a fresh render.
    app.scroll = 500;
    fresh.scroll = 500;
    assert_eq!(draw(&app, 100, 30), draw(&fresh, 100, 30));
    assert_eq!(rendered(&app), blocks + 1);

    // A new block renders that block; a new width renders them all again.
    app.blocks.push(Block::Notice("allowed once".into()));
    draw(&app, 100, 30);
    assert_eq!(rendered(&app), blocks + 2);
    draw(&app, 60, 20);
    assert_eq!(rendered(&app), 2 * blocks + 3);

    // Ctrl+O (thinking shown open) and an answered question change how blocks look.
    let mut app = conversation();
    let closed = draw(&app, 200, 60);
    app.show_reasoning = true;
    let open = draw(&app, 200, 60);
    assert_ne!(open, closed);
    assert!(open.contains("▾ Thought for 3s"), "{open}");
}

/// Time per frame of a 2,000-message conversation, the first frame and the frames after it.
/// `cargo test -p manthan-cli --test render -- --ignored --nocapture frame_time` prints it.
#[test]
#[ignore = "a measurement; run it by hand"]
fn frame_time_of_a_long_conversation() {
    let mut app = long_conversation(2000);
    let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
    let started = std::time::Instant::now();
    terminal.draw(|f| render::draw(f, &app)).unwrap();
    let first = started.elapsed();
    let frames = 50u32;
    let started = std::time::Instant::now();
    for _ in 0..frames {
        terminal.draw(|f| render::draw(f, &app)).unwrap();
    }
    let steady = started.elapsed() / frames;
    // A streaming answer: the last block grows between frames.
    let started = std::time::Instant::now();
    for n in 0..frames {
        grow_last_answer(&mut app, &format!(" word{n}"));
        terminal.draw(|f| render::draw(f, &app)).unwrap();
    }
    let streaming = started.elapsed() / frames;
    println!(
        "2000 messages, {} blocks, 100x30: first frame {:.2} ms, then {:.3} ms per frame, \
         {:.3} ms per frame while the last answer streams",
        app.blocks.len(),
        first.as_secs_f64() * 1e3,
        steady.as_secs_f64() * 1e3,
        streaming.as_secs_f64() * 1e3,
    );
}
