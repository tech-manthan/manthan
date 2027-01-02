//! The terminal features in the real `manthan` binary in a pseudo-terminal, against a
//! scripted OpenAI-compatible server on 127.0.0.1: questions from the agent, Esc Esc and the
//! rewind list, `#` memory lines, the plan panel, folded tool output, the status line,
//! images and files put into the input, vim keys, key bindings, the notification when a long
//! turn ends, `--continue` and `--resume`, and the `/mcp` and `/sandbox` panels.

mod support;

use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};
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

const CTRL_T: &str = "\x14";
const CTRL_V: &str = "\x16";

struct Rig {
    home: TempDir,
    project: TempDir,
    mock: ChatMock,
}

impl Rig {
    /// A home whose config adds `extra` (TOML tables) after the provider, and a project.
    fn new(script: Vec<Step>, extra: &str) -> Self {
        let home = TempDir::new("terminal-home");
        let project = TempDir::new("terminal-project");
        std::fs::create_dir_all(project.0.join(".git")).unwrap();
        std::fs::write(project.0.join(".git/HEAD"), "ref: refs/heads/feature-x\n").unwrap();
        let mock = ChatMock::start(script);
        let manthan = home.0.join(".manthan");
        std::fs::create_dir_all(&manthan).unwrap();
        let mut extra = extra.to_owned();
        if !extra.contains("[ui]") {
            extra.push_str("\n[ui]\n");
        }
        // Answers are taken at once (the early-key guard has its own unit tests).
        let extra = extra.replacen("[ui]", "[ui]\napproval_key_delay_ms = 0", 1);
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
vision = true

[agent]
retry_backoff_ms = 0

[store]
sync_transcripts = false
{extra}
"#,
                mock.url()
            ),
        )
        .unwrap();
        Self {
            home,
            project,
            mock,
        }
    }

    fn env(&self) -> Vec<(&'static str, String)> {
        vec![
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
        ]
    }

    fn tui_with(&self, args: &[&str]) -> Term {
        let mut all = vec!["--mode", "accept-edits"];
        all.extend_from_slice(args);
        Term::spawn(&bin(), &all, &self.project.0, &self.env(), 110, 32)
    }

    fn tui(&self) -> Term {
        let term = self.tui_with(&[]);
        term.wait_idle();
        term
    }

    fn file(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(self.project.0.join(name)).ok()
    }

    /// The text of every message of the `n`th chat request.
    fn request_text(&self, n: usize) -> String {
        self.mock
            .requests()
            .get(n)
            .map(|r| r["messages"].to_string())
            .unwrap_or_default()
    }
}

fn send(term: &Term, text: &str) {
    term.type_text(text);
    term.wait_for(text);
    term.send(keys::ENTER);
}

/// Esc, then a pause: two at once read as Alt+Esc.
fn esc(term: &Term) {
    term.send(keys::ESC);
    std::thread::sleep(Duration::from_millis(60));
}

fn chat(term: &Term, text: &str, answer: &str) {
    send(term, text);
    term.wait_for(answer);
    term.wait_idle();
}

/// `ask_user` shows a question box; the arrow keys and Enter pick an answer, which the model
/// gets as the tool's result.
#[test]
fn a_question_from_the_agent_is_answered_in_the_terminal() {
    let rig = Rig::new(
        vec![
            Step::tool(
                "call_1",
                "ask_user",
                &json!({"question": "Which database?", "options": ["sqlite", "postgres"]}),
            ),
            Step::text("Using the answer."),
            Step::tool("call_2", "ask_user", &json!({"question": "Any notes?"})),
            Step::text("Noted."),
            Step::tool("call_3", "ask_user", &json!({"question": "Go on?"})),
            Step::text("Stopped asking."),
        ],
        "[tools]\nask_user = true\n",
    );
    let term = rig.tui();
    send(&term, "set up storage");
    // The tool-call line shows the question first; wait for the question box itself.
    term.wait_for("type an answer");
    let screen = term.wait_for("waiting for your answer");
    let text = screen.text();
    assert!(text.contains("The agent asks"), "{text}");
    assert!(text.contains("› 1. sqlite"), "{text}");
    assert!(text.contains("3. type an answer"), "{text}");
    assert!(text.contains("waiting for your answer"), "{text}");
    term.send(keys::DOWN);
    term.wait_for("› 2. postgres");
    term.send(keys::ENTER);
    term.wait_for("Using the answer.");
    term.wait_idle();
    assert!(
        rig.request_text(1).contains("postgres"),
        "{}",
        rig.request_text(1)
    );

    // A free-text question takes typing; Enter sends it.
    send(&term, "anything else?");
    term.wait_for("Any notes?");
    term.wait_for("waiting for your answer");
    term.type_text("use WAL mode");
    term.wait_for("answer: use WAL mode");
    term.send(keys::ENTER);
    term.wait_for("Noted.");
    term.wait_idle();
    assert!(rig.request_text(3).contains("use WAL mode"));

    // Esc declines.
    send(&term, "and then?");
    term.wait_for("Go on?");
    term.wait_for("waiting for your answer");
    term.send(keys::ESC);
    term.wait_for("Stopped asking.");
    term.wait_idle();
    let declined = rig.request_text(5).to_lowercase();
    assert!(declined.contains("declin"), "{declined}");
}

/// Esc twice on an empty input opens the list of checkpoints; its last row goes back to before
/// the first message.
#[test]
fn esc_esc_opens_the_rewind_list() {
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
        "[checkpoints]\nenabled = true\n[ui]\ndouble_esc_rewind = true\n",
    );
    let term = rig.tui();
    chat(&term, "write one", "Wrote one.");
    chat(&term, "write two", "Wrote two.");
    assert_eq!(rig.file("notes.txt").as_deref(), Some("two\n"));

    term.send(keys::ESC);
    term.wait_for("press Esc again to rewind");
    esc(&term);
    let screen = term.wait_for("Rewind to the state after");
    let text = screen.text();
    assert!(text.contains("› write two"), "{text}");
    assert!(text.contains("write one"), "{text}");
    assert!(text.contains("before the first message"), "{text}");
    // Tab changes what is put back; Esc closes.
    term.send(keys::TAB);
    term.wait_for("conversation only");
    term.send(keys::ESC);
    term.wait_gone("Rewind to the state after");

    // To the state after the first turn.
    esc(&term);
    esc(&term);
    term.wait_for("Rewind to the state after");
    term.send(keys::DOWN);
    term.wait_for("› write one");
    term.send(keys::ENTER);
    term.wait_for("rewound the files and the conversation");
    assert_eq!(rig.file("notes.txt").as_deref(), Some("one\n"));

    // Before the first message: the file did not exist.
    esc(&term);
    esc(&term);
    term.wait_for("Rewind to the state after");
    term.send(keys::DOWN);
    term.send(keys::ENTER);
    term.wait_for("to before that turn");
    assert_eq!(rig.file("notes.txt"), None);
}

/// Without the switch, Esc on an empty input does nothing.
#[test]
fn esc_esc_is_off_by_default() {
    let rig = Rig::new(vec![Step::text("Hi.")], "");
    let term = rig.tui();
    chat(&term, "hello", "Hi.");
    term.send(keys::ESC);
    term.send(keys::ESC);
    std::thread::sleep(Duration::from_millis(300));
    let text = term.text();
    assert!(!text.contains("Rewind to the state after"), "{text}");
    assert!(!text.contains("press Esc again"), "{text}");
}

/// `# note` adds a line to AGENTS.md and sends nothing to the model.
#[test]
fn a_hash_line_goes_to_the_project_memory() {
    let rig = Rig::new(vec![Step::text("Hi.")], "[ui]\nmemory_shortcut = true\n");
    let term = rig.tui();
    send(&term, "# run the tests with --locked");
    term.wait_for("added to AGENTS.md");
    let memory = rig.file("AGENTS.md").unwrap();
    assert!(
        memory.ends_with("- run the tests with --locked\n"),
        "{memory}"
    );
    assert_eq!(rig.mock.requests().len(), 0);
    // `##` is still a message.
    chat(&term, "## a heading", "Hi.");
    assert_eq!(rig.mock.requests().len(), 1);
}

/// The plan panel shows the todo list above the input; Ctrl+T hides it.
#[test]
fn the_plan_panel_shows_the_todos() {
    let rig = Rig::new(
        vec![
            Step::tool(
                "call_1",
                "todo",
                &json!({"todos": [
                    {"content": "read the code", "status": "completed"},
                    {"content": "write the fix", "status": "in_progress"},
                    {"content": "run the tests", "status": "pending"}
                ]}),
            ),
            Step::text("Planned."),
        ],
        "[ui]\ntodo_panel = true\n",
    );
    let term = rig.tui();
    chat(&term, "plan it", "Planned.");
    let text = term.wait_for("Plan 1/3").text();
    assert!(text.contains("✔ read the code"), "{text}");
    assert!(text.contains("▶ write the fix"), "{text}");
    assert!(text.contains("○ run the tests"), "{text}");
    term.send(CTRL_T);
    term.wait_gone("Ctrl+T hides");
    term.send(CTRL_T);
    term.wait_for("Ctrl+T hides");
}

/// Folded tool output shows a line count; Ctrl+O opens it.
#[test]
fn tool_output_is_folded_until_ctrl_o() {
    let rig = Rig::new(
        vec![
            Step::tool("call_1", "read", &json!({"path": "list.txt"})),
            Step::text("Read it."),
        ],
        "[ui]\ncollapse_tool_output = true\n",
    );
    let lines = (1..=12)
        .map(|i| format!("entry number {i}\n"))
        .collect::<Vec<_>>()
        .concat();
    std::fs::write(rig.project.0.join("list.txt"), lines).unwrap();
    let term = rig.tui();
    chat(&term, "read the list", "Read it.");
    let text = term.wait_for("lines of output").text();
    assert!(!text.contains("entry number 12"), "{text}");
    term.send(keys::CTRL_O);
    let text = term.wait_for("entry number 12").text();
    assert!(text.contains("entry number 1"), "{text}");
}

/// The status line shows the git branch and the status line command's line.
#[test]
fn the_status_line_shows_the_branch_and_the_command_line() {
    let rig = Rig::new(vec![Step::text("Hi.")], "[ui]\nstatus_git_branch = true\n");
    let term = rig.tui();
    term.wait_for("⎇ feature-x");
    drop(term);

    // The command reads the state as JSON on stdin; `cmd` runs it on Windows.
    let command = if cfg!(windows) {
        "findstr accept-edits >nul && echo custom accept-edits"
    } else {
        r#"grep -o '"mode":"[a-z-]*' | sed 's/.*:.//; s/^/custom /'"#
    };
    let rig = Rig::new(
        vec![Step::text("Hi.")],
        &format!(
            "[ui]\nstatus_line_command = \"{}\"\n",
            command.replace('\\', "\\\\").replace('"', "\\\"")
        ),
    );
    let term = rig.tui();
    term.wait_for("custom accept-edits");
    drop(term);

    // A command that fails is reported once; the built-in line stays.
    let rig = Rig::new(
        vec![Step::text("Hi.")],
        "[ui]\nstatus_line_command = \"exit 4\"\n",
    );
    let term = rig.tui();
    let text = term.wait_for("status line command exited").text();
    assert!(text.contains("local/tiny"), "{text}");
}

/// A dragged-in image becomes a chip and goes to the model as an image; another file becomes
/// an `@` mention.
#[test]
fn dragged_files_become_chips_and_mentions() {
    let rig = Rig::new(
        vec![Step::text("Nice picture.")],
        "[media]\nenabled = true\n[ui]\npaste_images = true\n",
    );
    // A one-pixel PNG.
    let png: &[u8] = &[
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6,
        0, 0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 218, 99, 100, 96, 248, 95, 15,
        0, 2, 135, 1, 128, 235, 71, 186, 146, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];
    std::fs::write(rig.project.0.join("shot.png"), png).unwrap();
    std::fs::write(rig.project.0.join("notes.md"), "# notes\n").unwrap();
    let term = rig.tui();
    let dropped = format!(
        "{} {}",
        rig.project.0.join("shot.png").display(),
        rig.project.0.join("notes.md").display()
    );
    term.send(&keys::paste(&dropped));
    term.wait_for("[image 1: shot.png] @notes.md");
    term.type_text("what is this");
    term.send(keys::ENTER);
    term.wait_for("Nice picture.");
    let body = rig.request_text(0);
    assert!(body.contains("data:image/png;base64,"), "{body}");
    assert!(body.contains("notes.md"), "{body}");
}

/// Ctrl+V with no image on the clipboard says so (the reader is the system's; no image is
/// put there by the test).
#[test]
fn ctrl_v_without_an_image_says_so() {
    let rig = Rig::new(vec![], "[ui]\npaste_images = true\n");
    let term = rig.tui();
    term.send(CTRL_V);
    term.wait_until("the clipboard answer", |s| {
        let t = s.text();
        t.contains("no image pasted") || t.contains("image pasted")
    });
}

/// Vim keys: Esc goes to normal mode (shown on the input box), `b`, `dw` and `i` edit.
#[test]
fn vim_keys_edit_the_input() {
    let rig = Rig::new(vec![Step::text("Done.")], "[ui]\nvim_mode = true\n");
    let term = rig.tui();
    term.type_text("fix the bug now");
    term.wait_for("fix the bug now");
    term.send(keys::ESC);
    term.wait_for("NORMAL");
    term.type_text("bdw");
    term.wait_for("fix the bug");
    term.type_text("bbcw");
    term.wait_gone("NORMAL");
    term.type_text("this");
    term.wait_for("fix this bug");
    term.send(keys::ENTER);
    term.wait_for("Done.");
    assert!(
        rig.request_text(0).contains("fix this bug"),
        "{}",
        rig.request_text(0)
    );
}

/// The bindings file maps keys to actions; a bad entry is a warning.
#[test]
fn key_bindings_come_from_the_file() {
    let rig = Rig::new(vec![Step::text("Sent.")], "[ui]\nkeybindings = true\n");
    std::fs::write(
        rig.home.0.join(".manthan/keybindings.json"),
        r#"{"bindings": {"submit": "ctrl+s", "clear_input": "ctrl+k", "nonsense": "ctrl+q"}}"#,
    )
    .unwrap();
    let term = rig.tui();
    term.wait_for("nonsense");
    term.type_text("drop this");
    term.wait_for("drop this");
    term.send("\x0b"); // Ctrl+K
    term.wait_gone("drop this");
    term.type_text("send this");
    term.wait_for("send this");
    term.send("\x13"); // Ctrl+S
    term.wait_for("Sent.");
}

/// A turn longer than `notify_after_secs` ends with the bell and the notification sequences.
#[test]
fn a_long_turn_notifies_when_it_ends() {
    let rig = Rig::new(
        vec![Step::text("Slow answer here.").paced(Duration::from_millis(400))],
        "[ui]\nnotify_after_secs = 1\n",
    );
    let term = rig.tui();
    chat(&term, "take your time", "Slow answer here.");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let raw = String::from_utf8_lossy(&term.raw()).into_owned();
        if raw.contains("\x1b]9;Manthan: the turn finished after") {
            assert!(raw.contains("\x1b]777;notify;Manthan;the turn finished"));
            break;
        }
        assert!(std::time::Instant::now() < deadline, "no notification");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Short turns, or the switch off, send nothing.
#[test]
fn short_turns_do_not_notify() {
    let rig = Rig::new(vec![Step::text("Quick.")], "[ui]\nnotify_after_secs = 30\n");
    let term = rig.tui();
    chat(&term, "hi", "Quick.");
    std::thread::sleep(Duration::from_millis(200));
    assert!(!String::from_utf8_lossy(&term.raw()).contains("\x1b]9;"));
}

/// `--continue` opens the last session; `--resume` without an id lists them.
#[test]
fn continue_and_resume_open_earlier_sessions() {
    let rig = Rig::new(
        vec![Step::text("First answer."), Step::text("Second answer.")],
        "",
    );
    let mut term = rig.tui();
    chat(&term, "remember the word teapot", "First answer.");
    term.send(keys::CTRL_D);
    term.wait_exit();

    let term = rig.tui_with(&["--continue"]);
    let text = term.wait_for("resumed thr_").text();
    assert!(text.contains("remember the word teapot"), "{text}");
    assert!(text.contains("First answer."), "{text}");
    drop(term);

    let term = rig.tui_with(&["--resume"]);
    let text = term.wait_for("Resume a session").text();
    assert!(text.contains("› remember the word teapot"), "{text}");
    term.send(keys::ENTER);
    term.wait_for("resumed thr_");
    term.wait_for("First answer.");
    drop(term);

    // Not with a command.
    let out = std::process::Command::new(bin())
        .args(["--continue", "status"])
        .current_dir(&rig.project.0)
        .envs(rig.env())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("open the interactive interface"));
}

/// `/sandbox` shows how commands run; `/mcp` lists the servers (none here, MCP off).
#[test]
fn the_sandbox_and_mcp_panels() {
    let rig = Rig::new(vec![], "");
    let term = rig.tui();
    send(&term, "/sandbox");
    let text = term.wait_for("Sandbox").text();
    assert!(text.contains("[sandbox] enabled = false"), "{text}");
    send(&term, "/mcp");
    term.wait_for("MCP is off");
    send(&term, "/help");
    let text = term.wait_for("Questions from the agent").text();
    assert!(!text.contains("planned"), "{text}");
}

/// `/mcp` with a server: this binary's own `manthan mcp serve`. It connects with the first
/// message and then shows its tools.
#[test]
fn the_mcp_panel_shows_a_connected_server() {
    let rig = Rig::new(
        vec![Step::text("Hello."), Step::text("Again.")],
        "[mcp]\nenabled = true\n",
    );
    let manthan = rig.home.0.join(".manthan");
    std::fs::write(
        manthan.join("mcp.json"),
        json!({"mcpServers": {"self": {
            "command": bin().display().to_string(),
            "args": ["mcp", "serve"],
            "env": {
                "HOME": rig.home.0.display().to_string(),
                "MANTHAN_CLI_HOME": manthan.display().to_string()
            }
        }}})
        .to_string(),
    )
    .unwrap();
    let term = rig.tui_with(&[]);
    term.wait_idle();
    send(&term, "/mcp");
    term.wait_for("connects with the first message");
    chat(&term, "hello", "Hello.");
    send(&term, "/mcp");
    let text = term.wait_for("ready,").text();
    assert!(text.contains("self"), "{text}");
    assert!(text.contains("mcp__<server>__<tool>"), "{text}");
}

/// `manthan mcp serve` answers MCP over stdio: it lists the built-in tools and `run_agent`,
/// and runs a read under the project's rules.
#[test]
fn mcp_serve_offers_the_tools() {
    use std::io::{BufRead as _, Write as _};
    let rig = Rig::new(vec![Step::text("The agent's answer.")], "");
    std::fs::write(rig.project.0.join("hello.txt"), "hello from the file\n").unwrap();
    let mut child = std::process::Command::new(bin())
        .args(["mcp", "serve"])
        .current_dir(&rig.project.0)
        .envs(rig.env())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = std::io::BufReader::new(child.stdout.take().unwrap());
    let mut call = |msg: Value| -> Option<Value> {
        writeln!(stdin, "{msg}").unwrap();
        stdin.flush().unwrap();
        msg.get("id")?;
        loop {
            let mut line = String::new();
            assert!(
                stdout.read_line(&mut line).unwrap() > 0,
                "the server closed"
            );
            let v: Value = serde_json::from_str(&line).unwrap();
            if v.get("id") == msg.get("id") {
                return Some(v);
            }
        }
    };
    let init = call(
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": "test", "version": "1"}
        }}),
    )
    .unwrap();
    assert!(
        init["result"]["capabilities"]["tools"].is_object(),
        "{init}"
    );
    call(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    let list = call(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})).unwrap();
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    for want in ["read", "edit", "bash", "run_agent"] {
        assert!(names.contains(&want), "{want}: {names:?}");
    }
    assert!(!names.contains(&"todo"), "{names:?}");
    let read = call(
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {
            "name": "read", "arguments": {"path": "hello.txt"}
        }}),
    )
    .unwrap();
    assert!(read.to_string().contains("hello from the file"), "{read}");
    // A write would ask in the default mode: refused, since nobody can approve.
    let write = call(
        json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {
            "name": "write", "arguments": {"path": "new.txt", "content": "x"}
        }}),
    )
    .unwrap();
    assert!(write.to_string().contains("cannot ask"), "{write}");
    assert!(rig.file("new.txt").is_none());
    let agent = call(
        json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {
            "name": "run_agent", "arguments": {"task": "say something"}
        }}),
    )
    .unwrap();
    assert!(agent.to_string().contains("The agent's answer."), "{agent}");
    drop(stdin);
    let _ = child.wait();
}
