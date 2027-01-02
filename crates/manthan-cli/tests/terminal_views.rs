//! What the terminal features draw, on ratatui's `TestBackend`, compared with the text files in
//! `tests/snapshots/` (`UPDATE_SNAPSHOTS=1` writes them anew), and how the [`App`] turns their
//! keys into actions: the question box, the rewind and resume lists, the plan panel, folded
//! tool output, syntax colours, the status line's extra parts, themes, vim mode, `#` lines,
//! dragged-in files, the notification, and the `/mcp` and `/sandbox` panels.

mod support;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use manthan_agent_core::config::UiTheme;
use manthan_agent_protocol::{
    Checkpoint, CheckpointId, ContextUsage, Event, EventEnvelope, ImageSource, InputRequest,
    InputRequestId, InputResponse, InputSource, ItemId, McpServerState, McpServerStatus, ModelRef,
    RewindScope, ThreadId, TodoItem, TodoStatus, ToolCallId, TurnId, TurnStatus, UnixMillis, Usage,
    UserContent,
};
use manthan_cli::tui::app::{Action, App, Block, ToolBlock};
use manthan_cli::tui::picker::Picker;
use manthan_cli::tui::{highlight, mcp, picker, render};
use manthan_store::{CheckpointRecord, SessionMeta};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::style::Color;
use ratatui::text::Span;
use serde_json::json;
use support::TempDir;

fn terminal(app: &App, width: u16, height: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|f| render::draw(f, app)).unwrap();
    terminal.backend().buffer().clone()
}

fn text(buffer: &Buffer) -> String {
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

fn draw(app: &App, width: u16, height: u16) -> String {
    text(&terminal(app, width, height))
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

fn app() -> App {
    let mut app = App::new("/work/project".into(), false, false);
    app.starting = false;
    app.settings.approval_key_delay_ms = 0;
    app.model = Some(ModelRef {
        provider: "local".into(),
        model: "tiny".into(),
    });
    app
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

fn typed(app: &mut App, text: &str) -> Vec<Action> {
    let mut actions = Vec::new();
    for c in text.chars() {
        actions.extend(app.on_key(key(KeyCode::Char(c))));
    }
    actions
}

fn event(event: Event) -> EventEnvelope {
    EventEnvelope {
        thread_id: ThreadId::new_v7(),
        seq: 0,
        at: UnixMillis(0),
        event,
    }
}

fn question(
    options: &[&str],
    schema: Option<serde_json::Value>,
    source: InputSource,
) -> InputRequest {
    InputRequest {
        id: InputRequestId::new_v7(),
        turn_id: TurnId::new_v7(),
        source,
        message: "Which database should the service use?".into(),
        options: options.iter().map(|s| (*s).to_owned()).collect(),
        schema,
    }
}

fn ask_user() -> InputSource {
    InputSource::AskUser {
        call_id: ToolCallId("call_1".into()),
    }
}

#[test]
fn the_question_box_lists_the_choices() {
    let mut app = app();
    app.running = true;
    let request = question(&["sqlite", "postgres"], None, ask_user());
    let id = request.id;
    app.on_event(&event(Event::InputRequested { request }));
    snapshot("question_choices", &draw(&app, 80, 16));
    app.on_key(key(KeyCode::Down));
    app.on_key(key(KeyCode::Down));
    // The last row types an answer.
    app.on_key(key(KeyCode::Enter));
    typed(&mut app, "mysql");
    snapshot("question_typing", &draw(&app, 80, 16));
    let actions = app.on_key(key(KeyCode::Enter));
    assert_eq!(
        actions,
        [Action::Answer {
            request_id: id,
            response: InputResponse::Accept {
                content: json!("mysql")
            }
        }]
    );
    assert!(app.questions.is_empty());
}

#[test]
fn an_mcp_form_asks_field_by_field() {
    let mut app = app();
    app.running = true;
    let schema = json!({
        "type": "object",
        "properties": {
            "branch": {"type": "string", "description": "Branch to deploy"},
            "dry_run": {"type": "boolean"}
        },
        "required": ["branch"]
    });
    app.on_event(&event(Event::InputRequested {
        request: question(
            &[],
            Some(schema),
            InputSource::McpElicitation {
                server: "deploy".into(),
            },
        ),
    }));
    snapshot("question_mcp_form", &draw(&app, 80, 14));
    // A second question waits behind the first, and the title says so.
    app.on_event(&event(Event::InputRequested {
        request: question(&["a"], None, ask_user()),
    }));
    assert!(draw(&app, 80, 14).contains("(1 of 2)"));
    // Ctrl+C cancels the question and stops the turn.
    let actions = app.on_key(ctrl('c'));
    assert!(matches!(
        actions.as_slice(),
        [
            Action::Answer {
                response: InputResponse::Cancel,
                ..
            },
            Action::Interrupt
        ]
    ));
    // The core withdrew the other one.
    let id = app.questions[0].request.id;
    app.on_event(&event(Event::InputResolved { request_id: id }));
    assert!(app.questions.is_empty());
}

#[test]
fn esc_declines_and_pastes_go_into_the_answer() {
    let mut app = app();
    let request = question(&[], None, ask_user());
    let id = request.id;
    app.on_event(&event(Event::InputRequested { request }));
    app.paste("line one\r\nline two");
    assert!(draw(&app, 80, 14).contains("answer: line one"));
    assert_eq!(
        app.on_key(key(KeyCode::Esc)),
        [Action::Answer {
            request_id: id,
            response: InputResponse::Decline
        }]
    );
}

fn record(ago_ms: i64, turn: TurnId, files: usize) -> CheckpointRecord {
    CheckpointRecord {
        checkpoint: Checkpoint {
            id: CheckpointId::new_v7(),
            turn_id: turn,
            created_at: UnixMillis(100_000_000 - ago_ms),
            through_item: ItemId::new_v7(),
            files: (0..files)
                .map(|i| PathBuf::from(format!("src/f{i}.rs")))
                .collect(),
        },
        commit: None,
    }
}

#[test]
fn esc_esc_opens_the_rewind_list() {
    let mut app = app();
    app.settings.double_esc_rewind = true;
    // Off: Esc on an empty input does nothing.
    let mut off = self::app();
    assert_eq!(off.on_key(key(KeyCode::Esc)), Vec::<Action>::new());
    assert_eq!(off.on_key(key(KeyCode::Esc)), Vec::<Action>::new());
    assert!(off.status_notice.is_none());

    assert_eq!(app.on_key(key(KeyCode::Esc)), Vec::<Action>::new());
    assert!(draw(&app, 100, 10).contains("press Esc again"));
    assert_eq!(app.on_key(key(KeyCode::Esc)), [Action::OpenRewind]);
    // Two Escs read as one Alt+Esc open it too.
    assert_eq!(
        app.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::ALT)),
        [Action::OpenRewind]
    );
    // A slow second Esc starts over.
    app.last_esc = Instant::now().checked_sub(Duration::from_secs(5));
    assert_eq!(app.on_key(key(KeyCode::Esc)), Vec::<Action>::new());

    let (t1, t2) = (TurnId::new_v7(), TurnId::new_v7());
    let list = [record(600_000, t1, 0), record(4_000, t2, 2)];
    app.turn_prompts.insert(t2, "make the parser faster".into());
    app.turn_prompts.insert(t1, "add a parser".into());
    let prompts = app.turn_prompts.clone();
    let p = Picker::rewind(
        &list,
        &|t| prompts.get(&t).cloned(),
        UnixMillis(100_000_000),
    );
    app.open_picker(p, "none");
    snapshot("rewind_picker", &draw(&app, 90, 16));
    app.on_key(key(KeyCode::Tab));
    app.on_key(key(KeyCode::Down));
    assert_eq!(
        app.on_key(key(KeyCode::Enter)),
        [Action::Rewind {
            checkpoint_id: list[0].checkpoint.id,
            scope: RewindScope::Conversation,
            before: false
        }]
    );
    assert!(app.picker.is_none());
    // An empty list is a notice, not a list.
    app.open_picker(
        Picker::rewind(&[], &|_| None, UnixMillis(0)),
        "nothing to rewind",
    );
    assert!(app.picker.is_none());
    assert!(matches!(app.blocks.last(), Some(Block::Notice(n)) if n == "nothing to rewind"));
}

#[test]
fn the_resume_list() {
    let mut app = app();
    let now = UnixMillis(100_000_000);
    let meta = |title: Option<&str>, ago: i64| SessionMeta {
        id: ThreadId::new_v7(),
        project: manthan_store::ProjectKey::for_root(std::path::Path::new("/work/project")),
        project_root: "/work/project".into(),
        cwd: "/work/project".into(),
        title: title.map(str::to_owned),
        model: ModelRef {
            provider: "local".into(),
            model: "tiny".into(),
        },
        mode: manthan_agent_protocol::PermissionMode::Default,
        created_at: UnixMillis(0),
        updated_at: UnixMillis(now.0 - ago),
        turn_count: 1,
        usage: Usage::default(),
        forked_from: None,
    };
    let list = [
        meta(Some("fix the login bug"), 60_000),
        meta(None, 7_200_000),
    ];
    app.open_picker(Picker::resume(&list, now), "none");
    let screen = draw(&app, 100, 14);
    assert!(screen.contains("Resume a session"), "{screen}");
    assert!(screen.contains("› fix the login bug"), "{screen}");
    assert!(screen.contains("(no title)"), "{screen}");
    assert!(screen.contains("2h ago"), "{screen}");
    app.on_key(key(KeyCode::Down));
    assert_eq!(
        app.on_key(key(KeyCode::Enter)),
        [Action::ResumeSession(list[1].id)]
    );
    assert_eq!(picker::scope_name(RewindScope::Files), "files only");
}

fn todos() -> Vec<TodoItem> {
    [
        ("read the code", TodoStatus::Completed),
        ("write the fix", TodoStatus::InProgress),
        ("run the tests", TodoStatus::Pending),
    ]
    .into_iter()
    .map(|(c, s)| TodoItem {
        content: c.into(),
        status: s,
    })
    .collect()
}

#[test]
fn the_plan_panel() {
    let mut app = app();
    app.on_event(&event(Event::TodosUpdated { todos: todos() }));
    // Off by default: only the status line counts them.
    let off = draw(&app, 80, 14);
    assert!(
        !off.contains("Ctrl+T hides") && off.contains("plan 1/3"),
        "{off}"
    );
    app.settings.todo_panel = true;
    snapshot("todo_panel", &draw(&app, 80, 14));
    assert_eq!(app.on_key(ctrl('t')), Vec::<Action>::new());
    assert!(!draw(&app, 80, 14).contains("Ctrl+T hides"));
    app.on_key(ctrl('t'));
    // A long list shows the rows around the item in progress.
    let long: Vec<TodoItem> = (0..20)
        .map(|i| TodoItem {
            content: format!("step {i}"),
            status: match i {
                0..10 => TodoStatus::Completed,
                10 => TodoStatus::InProgress,
                _ => TodoStatus::Pending,
            },
        })
        .collect();
    app.on_event(&event(Event::TodosUpdated { todos: long }));
    let screen = draw(&app, 80, 30);
    assert!(
        screen.contains("earlier") && screen.contains("▶ step 10"),
        "{screen}"
    );
    assert!(screen.contains("more"), "{screen}");
}

fn read_block(lines: usize) -> ToolBlock {
    ToolBlock {
        call_id: "c1".into(),
        tool: "read".into(),
        summary: "read notes.txt".into(),
        diff: None,
        output: (1..=lines)
            .map(|i| format!("line {i}\n"))
            .collect::<Vec<_>>()
            .concat(),
        is_error: false,
        done: true,
        lang: None,
    }
}

#[test]
fn folded_tool_output() {
    let mut app = app();
    app.blocks.push(Block::Tool(read_block(12)));
    let open = draw(&app, 80, 16);
    assert!(
        open.contains("line 12") && open.contains("… 6 more lines"),
        "{open}"
    );
    app.settings.collapse_tool_output = true;
    snapshot("tool_output_folded", &draw(&app, 80, 10));
    app.on_key(ctrl('o'));
    let expanded = draw(&app, 80, 20);
    assert!(
        expanded.contains("line 1\n") || expanded.contains("line 1 "),
        "{expanded}"
    );
    assert!(expanded.contains("line 12"), "{expanded}");
    // Errors are never folded.
    let mut failed = read_block(3);
    failed.is_error = true;
    app.show_reasoning = false;
    app.blocks = vec![Block::Tool(failed)];
    assert!(draw(&app, 80, 10).contains("line 3"));
}

fn diff_app() -> App {
    let mut app = App::new("/work/project".into(), false, true);
    app.starting = false;
    app.blocks.push(Block::Tool(ToolBlock {
        call_id: "c1".into(),
        tool: "edit".into(),
        summary: "edit src/lib.rs".into(),
        diff: Some(
            "@@ -1 +1 @@\n-fn old() -> u32 { 1 }\n+fn new() -> u32 { 42 } // answer\n".into(),
        ),
        output: String::new(),
        is_error: false,
        done: true,
        lang: highlight::lang_for("src/lib.rs"),
    }));
    app
}

/// The colour of the first cell showing `needle` on the screen.
fn colour_of(buffer: &Buffer, needle: &str) -> Option<Color> {
    for y in 0..buffer.area.height {
        let row: String = (0..buffer.area.width)
            .map(|x| buffer[(x, y)].symbol().to_owned())
            .collect();
        if let Some(at) = row.find(needle) {
            let x = u16::try_from(row[..at].chars().count()).ok()?;
            return Some(buffer[(x, y)].fg);
        }
    }
    None
}

#[test]
fn syntax_colours_in_diffs() {
    let mut app = diff_app();
    let plain = terminal(&app, 80, 10);
    // Off: the keyword has the added line's colour.
    assert_eq!(colour_of(&plain, "fn new"), colour_of(&plain, "42"));
    app.settings.syntax_highlight = true;
    let coloured = terminal(&app, 80, 10);
    assert_eq!(text(&plain), text(&coloured), "colours only");
    let keyword = colour_of(&coloured, "fn new");
    let number = colour_of(&coloured, "42");
    let comment = colour_of(&coloured, "// answer");
    assert_ne!(keyword, number);
    assert_ne!(keyword, comment);
    assert_ne!(
        colour_of(&coloured, "new()"),
        keyword,
        "plain text keeps the diff colour"
    );
    // The /diff panel colours each file by its own language.
    app.blocks = vec![Block::Diff {
        title: "Uncommitted changes".into(),
        diff: "diff --git a/x.py b/x.py\n--- a/x.py\n+++ b/x.py\n@@ -1 +1 @@\n+def run(): pass\n"
            .into(),
        footer: Vec::new(),
    }];
    let panel = terminal(&app, 80, 10);
    assert_ne!(colour_of(&panel, "def"), colour_of(&panel, "run"));
}

#[test]
fn themes_change_the_colours() {
    let mut app = diff_app();
    app.blocks.push(Block::Warning("careful".into()));
    let mut seen = Vec::new();
    for theme in [UiTheme::Dark, UiTheme::Light, UiTheme::HighContrast] {
        app.settings.theme = theme;
        let buffer = terminal(&app, 80, 12);
        seen.push((colour_of(&buffer, "+fn new"), colour_of(&buffer, "careful")));
    }
    assert_ne!(seen[0], seen[1]);
    assert_ne!(seen[0], seen[2]);
    assert_ne!(seen[1], seen[2]);
    // With colour off every theme draws the same.
    let mut plain = App::new("/work/project".into(), false, false);
    plain.blocks = app.blocks.clone();
    plain.starting = false;
    let first = terminal(&plain, 80, 12);
    plain.settings.theme = UiTheme::Light;
    assert_eq!(first, terminal(&plain, 80, 12));
}

#[test]
fn the_status_line_parts() {
    let mut app = app();
    app.context = Some(ContextUsage {
        used_tokens: 2100,
        limit_tokens: 8192,
        exact: false,
    });
    app.status.branch = Some("feature-x".into());
    app.status.quota = Some("quota 90k left of 100k".into());
    app.output_style = Some("explanatory".into());
    snapshot("status_parts", &draw(&app, 120, 6));
    // Narrow: the style, the quota and the branch go first.
    let narrow = draw(&app, 60, 6);
    assert!(
        !narrow.contains("explanatory") && narrow.contains("local/tiny"),
        "{narrow}"
    );
    // The command's line takes the place of the built-in parts.
    app.status.line = Some("main ✓ 3 files".into());
    app.running = true;
    let custom = draw(&app, 120, 6);
    assert!(custom.contains("main ✓ 3 files"), "{custom}");
    assert!(custom.contains("working…"), "{custom}");
    assert!(
        !custom.contains("feature-x") && !custom.contains("local/tiny"),
        "{custom}"
    );
}

#[test]
fn vim_mode() {
    let mut app = app();
    app.settings.vim_mode = true;
    typed(&mut app, "fix the bug");
    app.on_key(key(KeyCode::Esc));
    snapshot("vim_normal", &draw(&app, 60, 6));
    // Esc again keeps the text.
    app.on_key(key(KeyCode::Esc));
    assert_eq!(app.input, "fix the bug");
    typed(&mut app, "0dw");
    assert_eq!(app.input, "the bug");
    typed(&mut app, "A!");
    assert_eq!(app.input, "the bug!");
    assert!(!draw(&app, 60, 6).contains("NORMAL"));
    assert_eq!(
        app.on_key(key(KeyCode::Enter)),
        [Action::Send("the bug!".into())]
    );
    // Back in insert mode after sending; Esc on an empty input still interrupts a turn.
    app.running = true;
    assert_eq!(app.on_key(key(KeyCode::Esc)), [Action::Interrupt]);
}

#[test]
fn key_bindings_translate_keys() {
    let (bindings, warnings) = manthan_cli::tui::keybindings::KeyBindings::parse(
        r#"{"bindings": {"submit": "ctrl+s", "toggle_details": ["f2", "ctrl+y"]}, "unbind": ["ctrl+u"]}"#,
        "keybindings.json",
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    let mut app = app();
    app.bindings = bindings;
    typed(&mut app, "hello");
    // Ctrl+U is unbound: the input stays.
    app.on_key(ctrl('u'));
    assert_eq!(app.input, "hello");
    assert_eq!(app.on_key(ctrl('s')), [Action::Send("hello".into())]);
    let before = app.show_reasoning;
    app.on_key(key(KeyCode::F(2)));
    assert_ne!(app.show_reasoning, before);
}

#[test]
fn a_hash_line_is_a_memory_note_when_switched_on() {
    let mut app = app();
    typed(&mut app, "# use pnpm");
    assert_eq!(
        app.on_key(key(KeyCode::Enter)),
        [Action::Send("# use pnpm".into())],
        "off by default"
    );
    app.settings.memory_shortcut = true;
    typed(&mut app, "# use pnpm");
    assert_eq!(
        app.on_key(key(KeyCode::Enter)),
        [Action::AddMemory("use pnpm".into())]
    );
    typed(&mut app, "## not a note");
    assert_eq!(
        app.on_key(key(KeyCode::Enter)),
        [Action::Send("## not a note".into())]
    );
}

#[test]
fn dragged_files_become_chips() {
    let dir = TempDir::new("views-drop");
    std::fs::write(dir.0.join("shot.png"), b"png").unwrap();
    std::fs::write(dir.0.join("main.rs"), b"fn main() {}").unwrap();
    std::fs::create_dir_all(dir.0.join("my docs")).unwrap();
    // Joined name by name: `/` is no separator in a `\\?\` path, which the Windows temp dir
    // becomes once resolved.
    let read_me = dir.0.join("my docs").join("read me.md");
    std::fs::write(&read_me, b"x").unwrap();
    let mut app = app();
    app.cwd = Some(dir.0.clone());
    let paste = format!(
        "'{}' {} '{}'",
        dir.0.join("shot.png").display(),
        dir.0.join("main.rs").display(),
        read_me.display()
    );
    // Off: the paths are text.
    app.paste(&paste);
    assert!(app.input.contains("shot.png'"), "{}", app.input);
    app.on_key(ctrl('u'));
    app.settings.paste_images = true;
    app.paste(&paste);
    assert_eq!(
        app.input,
        "[image 1: shot.png] @main.rs [file: my docs/read me.md] "
    );
    snapshot("input_chips", &draw(&app, 80, 6));
    typed(&mut app, "look");
    let actions = app.on_key(key(KeyCode::Enter));
    let [Action::SendWith(text, parts)] = actions.as_slice() else {
        panic!("{actions:?}")
    };
    assert!(text.ends_with("look"), "{text}");
    assert_eq!(
        parts,
        &[
            UserContent::Image {
                source: ImageSource::Path {
                    path: dir.0.join("shot.png")
                }
            },
            UserContent::Mention {
                path: read_me.clone()
            }
        ]
    );
    // A chip deleted from the input is not sent.
    app.paste(&dir.0.join("shot.png").display().to_string());
    app.on_key(ctrl('u'));
    typed(&mut app, "plain");
    assert_eq!(
        app.on_key(key(KeyCode::Enter)),
        [Action::Send("plain".into())]
    );
    // Ordinary text is pasted as it is.
    app.paste("not a file");
    assert_eq!(app.input, "not a file");
    // Ctrl+V asks the loop to read the clipboard.
    assert_eq!(app.on_key(ctrl('v')), [Action::PasteImage]);
    app.add_clipboard_image(b"\x89PNG\r\n\x1a\n");
    assert!(app.input.ends_with("[image 1] "), "{}", app.input);
}

#[test]
fn long_turns_leave_a_notification() {
    let mut app = app();
    let started = |app: &mut App| {
        app.on_event(&event(Event::TurnStarted {
            turn_id: TurnId::new_v7(),
            model: ModelRef {
                provider: "local".into(),
                model: "tiny".into(),
            },
        }));
    };
    let completed = Event::TurnCompleted {
        turn_id: TurnId::new_v7(),
        status: TurnStatus::Completed,
        usage: Usage::default(),
        error: None,
    };
    started(&mut app);
    app.on_event(&event(completed.clone()));
    assert!(app.notification.is_none(), "off by default");
    app.settings.notify_after_secs = 5;
    started(&mut app);
    app.turn_started = Instant::now().checked_sub(Duration::from_secs(6));
    app.on_event(&event(completed.clone()));
    assert_eq!(
        app.notification.as_deref(),
        Some("the turn finished after 6s")
    );
    app.notification = None;
    started(&mut app);
    app.on_event(&event(completed));
    assert!(app.notification.is_none(), "a short turn");
}

#[test]
fn the_mcp_panel() {
    let status = |name: &str, scope: &str, state, tools, message: Option<&str>| McpServerStatus {
        name: name.into(),
        scope: scope.into(),
        state,
        tools,
        message: message.map(str::to_owned),
    };
    let initial = vec![
        status(
            "github",
            "user",
            McpServerState::Starting,
            0,
            Some("connects with the first message"),
        ),
        status(
            "docs",
            "project",
            McpServerState::Disabled,
            0,
            Some("not approved for this project"),
        ),
    ];
    let mut app = app();
    app.on_event(&event(Event::McpServerUpdated {
        server: status("github", "user", McpServerState::Ready, 12, None),
    }));
    app.on_event(&event(Event::McpServerUpdated {
        server: status(
            "linear",
            "local",
            McpServerState::NeedsAuth,
            0,
            Some("the server asks for sign-in"),
        ),
    }));
    let lines = mcp::panel_lines(true, &initial, &app.mcp_servers);
    app.panel("MCP servers", lines);
    snapshot("mcp_panel", &draw(&app, 100, 12));
    assert_eq!(
        mcp::panel_lines(
            true,
            &[],
            &app.mcp_servers.clone().into_iter().take(0).collect()
        ),
        ["No MCP servers. Add one with `manthan mcp add <name> -- <command>`."]
    );
    assert!(mcp::panel_lines(false, &initial, &app.mcp_servers)[0].starts_with("MCP is off"));
}

#[test]
fn help_lists_the_switched_on_keys_and_no_planned_line() {
    let mut app = app();
    app.settings.vim_mode = true;
    app.settings.todo_panel = true;
    app.help();
    let Some(Block::Panel { lines, .. }) = app.blocks.last() else {
        panic!("no help")
    };
    let text = lines.join("\n");
    assert!(text.contains("/mcp") && text.contains("/sandbox"), "{text}");
    assert!(
        text.contains("Ctrl+T") && text.contains("vim keys"),
        "{text}"
    );
    assert!(
        !text.contains("Esc Esc") && !text.contains("planned"),
        "{text}"
    );
}

#[test]
fn the_sandbox_panel() {
    use manthan_cli::tui::sandbox;
    let config = manthan_sandbox::SandboxConfig {
        enabled: true,
        ..manthan_sandbox::SandboxConfig::default()
    };
    let report = sandbox::report(
        &config,
        &manthan_settings::EffectiveSandbox::default(),
        None,
        manthan_sandbox::SandboxStatus::Unavailable {
            reason: "bwrap is not installed".into(),
        },
    );
    let mut app = app();
    app.panel("Sandbox", sandbox::lines(&report));
    snapshot("sandbox_panel", &draw(&app, 110, 16));
}
