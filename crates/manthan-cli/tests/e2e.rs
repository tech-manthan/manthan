//! End to end: the real `manthan` binary in a pseudo-terminal against a scripted
//! OpenAI-compatible server on 127.0.0.1. Each test drives keys and reads the screen as a
//! terminal would show it. Most are regression tests for defects found by using the CLI by
//! hand; the defect each one guards is named in its comment.

#![allow(clippy::too_many_lines)]

mod support;

use std::io::Read as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::json;
use support::TempDir;
use support::chat::{ChatMock, Step};
use support::pty::{Term, keys};

/// A home, a project and a config pointing at a [`ChatMock`].
struct Rig {
    home: TempDir,
    project: TempDir,
    mock: ChatMock,
    extra_env: Vec<(&'static str, String)>,
}

impl Rig {
    fn new(script: Vec<Step>) -> Self {
        Self::with_config(script, "")
    }

    /// `extra` is appended to `config.toml`.
    fn with_config(script: Vec<Step>, extra: &str) -> Self {
        let home = TempDir::new("e2e-home");
        let project = TempDir::new("e2e-project");
        std::fs::create_dir_all(project.0.join(".git")).unwrap();
        std::fs::write(project.0.join("README.md"), "hello world readme\n").unwrap();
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
            extra_env: Vec::new(),
        }
    }

    fn env(&self) -> Vec<(&'static str, String)> {
        let mut env = vec![
            ("HOME", self.home.0.display().to_string()),
            (
                "MANTHAN_CLI_HOME",
                self.home.0.join(".manthan").display().to_string(),
            ),
            ("LANG", "en_US.UTF-8".to_owned()),
            // Never the machine's own managed settings; a test writes this file to have one.
            (
                "MANTHAN_CLI_MANAGED_SETTINGS",
                self.home
                    .0
                    .join("managed-settings.json")
                    .display()
                    .to_string(),
            ),
        ];
        env.extend(self.extra_env.iter().cloned());
        env
    }

    /// The TUI (`manthan args`) on a `cols` × `rows` terminal, ready for input.
    fn tui(&self, args: &[&str], cols: u16, rows: u16) -> Term {
        let term = Term::spawn(&bin(), args, &self.project.0, &self.env(), cols, rows);
        term.wait_idle();
        term
    }

    /// `manthan args` without a terminal: (exit code, stdout, stderr).
    fn run(&self, args: &[&str], stdin: Stdio) -> (i32, String, String) {
        let out = Command::new(bin())
            .args(args)
            .current_dir(&self.project.0)
            .env_clear()
            .envs(support::system_env())
            .envs(self.env())
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .stdin(stdin)
            .output()
            .unwrap();
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }
}

/// `text` without escape sequences (CSI and OSC).
fn strip_ansi(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('[') => {
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            Some(']') => {
                while let Some(c) = chars.next() {
                    if c == '\x07' || (c == '\x1b' && chars.next_if_eq(&'\\').is_some()) {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// The binary under test: this build, or `MANTHAN_E2E_BIN` (to run the tests against another
/// build, such as one from before a fix).
fn bin() -> PathBuf {
    std::env::var_os("MANTHAN_E2E_BIN")
        .filter(|v| !v.is_empty())
        .map_or_else(
            || PathBuf::from(env!("CARGO_BIN_EXE_manthan")),
            PathBuf::from,
        )
}

/// Sends a message and waits for the turn to end.
fn ask(term: &Term, text: &str) {
    term.type_text(text);
    term.send(keys::ENTER);
    term.wait_for(&format!("› {text}"));
    term.wait_idle();
}

/// Longer than `ui.approval_key_delay_ms` (500 ms by default).
fn past_the_key_delay() {
    std::thread::sleep(Duration::from_millis(700));
}

/// Thinking left in the answer as `<think>…</think>` (a vLLM worker without a reasoning
/// parser) was shown as raw `<think>` text in the answer. It is folded thinking now, the tags
/// split across stream chunks.
#[test]
fn think_tags_in_the_answer_show_as_thinking() {
    let text =
        "<think>\nThe user says hi. Mention <b>tags</b>.\n</think>\n\nHi there! The real answer.";
    let rig = Rig::new(vec![Step::content_in_pieces(text, 4)]);
    let term = rig.tui(&[], 100, 30);
    ask(&term, "hello");
    let screen = term.wait_for("Hi there! The real answer.");
    let shown = screen.text();
    assert!(!shown.contains("<think>"), "{shown}");
    assert!(!shown.contains("</think>"), "{shown}");
    assert!(shown.contains("▸ Thought"), "{shown}");
    assert!(!shown.contains("The user says hi"), "{shown}");
    // Ctrl+O opens the thinking.
    term.send(keys::CTRL_O);
    let open = term.wait_for("The user says hi. Mention <b>tags</b>.");
    assert!(open.text().contains("▾ Thought"), "{}", open.text());
}

/// `reasoning_content` streams as "Thinking…" and folds once the answer starts.
#[test]
fn streamed_reasoning_folds_when_the_answer_starts() {
    let rig = Rig::new(vec![
        Step::reasoning(
            "First weigh the question. Then answer briefly.",
            "Here is the answer.",
        )
        .paced(Duration::from_millis(60)),
    ]);
    let term = rig.tui(&[], 100, 30);
    term.type_text("think first");
    term.send(keys::ENTER);
    term.wait_for("✻ Thinking…");
    let done = term.wait_for("Here is the answer.");
    term.wait_idle();
    let text = term.text();
    assert!(text.contains("▸ Thought"), "{text}");
    assert!(!text.contains("✻ Thinking…"), "{}", done.text());
}

/// Typing `/mode` and Enter ran `/model`: the menu put the longer `/model` first. The name
/// typed in full wins now.
#[test]
fn a_command_typed_in_full_runs_that_command() {
    let rig = Rig::new(vec![]);
    let term = rig.tui(&[], 100, 30);
    term.type_text("/mode");
    term.wait_for("› /mode ");
    term.send(keys::ENTER);
    // `/mode` with choices waits for its argument: the menu lists the modes.
    let screen = term.wait_for("accept-edits");
    assert!(!screen.text().contains("Models"), "{}", screen.text());
    term.send(keys::ENTER);
    term.wait_idle();
    term.type_text("/cost");
    term.send(keys::ENTER);
    let screen = term.wait_for("Usage");
    assert!(screen.text().contains("this session:"), "{}", screen.text());
}

/// `/permissions` shows where each rule comes from (managed file, `--settings`, the local and
/// user files) and removes the user's own; managed rules stay. `/mode auto` says why it is not
/// available.
#[test]
fn permissions_show_sources_and_remove_the_users_rules() {
    let rig = Rig::new(vec![]);
    std::fs::write(
        rig.home.0.join("managed-settings.json"),
        r#"{"permissions": {"deny": ["Bash(curl:*)"]}}"#,
    )
    .unwrap();
    std::fs::write(
        rig.home.0.join(".manthan/settings.json"),
        r#"{"permissions": {"deny": ["WebFetch"]}}"#,
    )
    .unwrap();
    let local = rig.project.0.join(".manthan/settings.local.json");
    std::fs::create_dir_all(local.parent().unwrap()).unwrap();
    std::fs::write(
        &local,
        r#"{"permissions": {"allow": ["Bash(make:*)", "Read"]}}"#,
    )
    .unwrap();
    let term = rig.tui(
        &[
            "--trust-project",
            "--settings",
            r#"{"permissions": {"ask": ["Bash(git push:*)"]}}"#,
        ],
        140,
        100,
    );
    term.type_text("/permissions");
    term.send(keys::ENTER);
    let screen = term.wait_for("removes one of your own rules");
    let text = screen.text();
    for want in [
        "deny   Bash(curl:*)",
        "managed settings  (fixed)",
        "ask    Bash(git push:*)",
        "a command-line flag",
        "allow  Bash(make:*)",
        ".manthan/settings.local.json",
        "deny   WebFetch",
        "~/.manthan/settings.json",
        "audit log:",
    ] {
        assert!(text.contains(want), "{want}:\n{text}");
    }

    term.type_text("/permissions remove Bash(make:*)");
    term.send(keys::ENTER);
    term.wait_for("removed allow Bash(make:*) from .manthan/settings.local.json");
    let file = std::fs::read_to_string(&local).unwrap();
    assert!(
        !file.contains("Bash(make:*)") && file.contains("Read"),
        "{file}"
    );

    term.type_text("/permissions remove Bash(curl:*)");
    term.send(keys::ENTER);
    term.wait_for("Bash(curl:*) comes from managed settings and cannot be removed here");

    term.type_text("/mode auto");
    term.send(keys::ENTER);
    term.wait_for("cannot switch to auto:");
}

/// Markdown tables were run together into one paragraph of pipes and dashes.
#[test]
fn markdown_tables_are_drawn_as_tables() {
    let answer = "Results:\n\n| Name | Value | Notes |\n|------|------:|-------|\n| alpha | 1 | first |\n| beta | 22 | second, longer cell |\n\nDone.";
    let rig = Rig::new(vec![Step::text(answer)]);
    let term = rig.tui(&[], 100, 30);
    ask(&term, "show a table");
    let text = term.wait_for("Done.").text();
    assert!(!text.contains("|------"), "{text}");
    assert!(text.contains("Name  │ Value │ Notes"), "{text}");
    assert!(text.contains("alpha │     1 │ first"), "{text}");
    assert!(text.contains("──────┼───────┼"), "{text}");
}

/// Tabs vanished from tool output: `read` showed `1hello` (its line-number tab lost) and
/// `ls` ran its columns together.
#[test]
fn tabs_in_tool_output_are_spaces_on_screen() {
    let rig = Rig::new(vec![
        Step::tool("call_1", "read", &json!({"path": "README.md"})),
        Step::text("Read it."),
    ]);
    let term = rig.tui(&[], 100, 30);
    ask(&term, "read the readme");
    let text = term.wait_for("Read it.").text();
    assert!(text.contains("hello world readme"), "{text}");
    assert!(!text.contains("1hello"), "{text}");
}

/// Wrapped list items and thinking lines started again at column 0; they keep their indent.
#[test]
fn wrapped_lines_keep_their_indent_on_a_narrow_terminal() {
    let answer =
        "- a list item that is long enough to wrap onto a second row on a narrow screen\n- short";
    let rig = Rig::new(vec![Step::text(answer)]);
    let term = rig.tui(&[], 60, 20);
    ask(&term, "list");
    let screen = term.wait_for("• short");
    let rows: Vec<String> = (0..screen.rows).map(|y| screen.row(y)).collect();
    let first = rows
        .iter()
        .position(|r| r.starts_with("• a list item"))
        .unwrap_or_else(|| panic!("{}", screen.text()));
    assert!(
        rows[first + 1].starts_with("  ") && !rows[first + 1].starts_with("   "),
        "{}",
        screen.text()
    );
}

/// The status line was cut in the middle of a word ("ente") when it did not fit; now the
/// least needed parts are left out whole.
#[test]
fn the_status_line_fits_narrow_terminals() {
    let rig = Rig::new(vec![Step::text("hi")]);
    let term = rig.tui(&[], 60, 20);
    ask(&term, "hello");
    term.type_text("/");
    let screen = term.wait_for("/clear");
    let status = screen.row(screen.rows - 1);
    let hint = "↑↓ choose · tab complete · enter pick · esc close";
    assert!(
        status.contains(hint) || !status.contains("choose"),
        "status: {status:?}"
    );
    assert!(status.contains("local/tiny"), "status: {status:?}");
    for (cols, rows) in [(200, 60), (100, 30), (60, 20)] {
        term.resize(cols, rows);
        let screen = term.wait_until("a redraw at the new size", |s| {
            s.row(s.rows - 1).contains("local/tiny")
        });
        let status = screen.row(screen.rows - 1);
        assert!(
            status.contains(hint) || !status.contains("choose"),
            "{cols}x{rows} status: {status:?}"
        );
    }
}

/// `/output-style` used to apply only from the next session; now the next reply already
/// uses the chosen style, and the status line shows it.
#[test]
fn an_output_style_chosen_mid_session_applies_to_the_next_reply() {
    let rig = Rig::new(vec![Step::text("first"), Step::text("second")]);
    let term = rig.tui(&[], 100, 30);
    ask(&term, "hello");
    term.wait_for("first");
    term.type_text("/output-style concise");
    term.send(keys::ENTER);
    term.wait_for("output style concise from the next reply");
    ask(&term, "again");
    term.wait_for("second");
    let systems: Vec<String> = rig
        .mock
        .requests()
        .iter()
        .map(|r| {
            r["messages"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|m| m["role"] == "system")
                .map(|m| m["content"].as_str().unwrap_or_default().to_owned())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .collect();
    assert_eq!(systems.len(), 2, "{systems:?}");
    assert!(!systems[0].contains("# Output style:"), "{}", systems[0]);
    assert!(
        systems[1].contains("# Output style: concise"),
        "{}",
        systems[1]
    );
    let saved =
        std::fs::read_to_string(rig.project.0.join(".manthan/settings.local.json")).unwrap();
    assert!(saved.contains("\"outputStyle\": \"concise\""), "{saved}");
}

/// Letters typed into the input just as an approval question opened answered it: `s` gave a
/// session-wide rule. Keys are taken only once the keyboard was quiet for a moment.
#[test]
fn keys_typed_as_a_question_opens_do_not_answer_it() {
    // A long delay, so the keys below arrive inside it even on a slow machine.
    let rig = Rig::with_config(
        vec![
            Step::tool(
                "call_w",
                "write",
                &json!({"path": "new.txt", "content": "one\n"}),
            ),
            Step::text("Done after the tool."),
        ],
        "\n[ui]\napproval_key_delay_ms = 3000\n",
    );
    let term = rig.tui(&[], 100, 30);
    term.type_text("write a file");
    term.send(keys::ENTER);
    term.wait_for("Allow write?");
    // Still typing a message: "sas".
    term.send("s");
    std::thread::sleep(Duration::from_millis(60));
    term.send("a");
    std::thread::sleep(Duration::from_millis(60));
    term.send("s");
    let screen = term.wait_for("keys typed right away are ignored");
    assert!(screen.text().contains("Allow write?"), "{}", screen.text());
    assert!(!rig.project.0.join("new.txt").exists());
    // A deliberate answer after a pause counts.
    std::thread::sleep(Duration::from_millis(3300));
    term.send("n");
    term.wait_for("Done after the tool.");
    let text = term.wait_idle().text();
    assert!(text.contains("denied"), "{text}");
    assert!(!text.contains("allowed for this session"), "{text}");
    assert!(!rig.project.0.join("new.txt").exists());
}

/// Esc on an approval question denied the call but the agent went on; Esc stops the turn
/// everywhere else, and now here too.
#[test]
fn esc_on_a_question_denies_and_stops_the_turn() {
    let rig = Rig::new(vec![
        Step::tool(
            "call_w",
            "write",
            &json!({"path": "new.txt", "content": "one\n"}),
        ),
        Step::text("this answer must not be asked for"),
    ]);
    let term = rig.tui(&[], 100, 30);
    term.type_text("write a file");
    term.send(keys::ENTER);
    let screen = term.wait_for("Allow write?");
    assert!(
        screen.text().contains("waiting for your answer"),
        "{}",
        screen.text()
    );
    past_the_key_delay();
    term.send(keys::ESC);
    term.wait_for("interrupted");
    term.wait_idle();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(rig.mock.requests().len(), 1, "{:?}", rig.mock.requests());
    assert!(!rig.project.0.join("new.txt").exists());
}

/// Approve once: the file is written and the answer after the tool shows.
#[test]
fn approving_a_write_writes_the_file() {
    let rig = Rig::new(vec![
        Step::tool(
            "call_w",
            "write",
            &json!({"path": "new.txt", "content": "line one\n"}),
        ),
        Step::text("Wrote it."),
    ]);
    let term = rig.tui(&[], 100, 30);
    term.type_text("write a file");
    term.send(keys::ENTER);
    term.wait_for("Allow write?");
    past_the_key_delay();
    term.send("y");
    term.wait_for("Wrote it.");
    assert_eq!(
        std::fs::read_to_string(rig.project.0.join("new.txt")).unwrap(),
        "line one\n"
    );
    assert!(term.text().contains("allowed once"), "{}", term.text());
}

/// "press Ctrl+C again to quit" stayed in the conversation for good; it is a note in the
/// status line until the next key. A second Ctrl+C quits with code 0 and the resume hint.
#[test]
fn ctrl_c_twice_quits_and_the_reminder_is_not_kept() {
    let rig = Rig::new(vec![Step::text("hi there")]);
    let mut term = rig.tui(&[], 100, 30);
    ask(&term, "hello");
    term.send(keys::CTRL_C);
    let screen = term.wait_for("press Ctrl+C again to quit");
    assert!(
        screen.row(screen.rows - 1).contains("press Ctrl+C again"),
        "{}",
        screen.text()
    );
    term.send("x");
    term.wait_gone("press Ctrl+C again to quit");
    term.send(keys::CTRL_U);
    term.send(keys::CTRL_C);
    term.wait_for("press Ctrl+C again to quit");
    term.send(keys::CTRL_C);
    assert_eq!(term.wait_exit(), 0);
    let out = String::from_utf8_lossy(&term.raw()).into_owned();
    assert!(
        out.contains("Resume this session with: manthan resume thr_"),
        "{out}"
    );
}

/// A model that sends nothing at all left no trace; now a notice says so.
#[test]
fn an_empty_answer_says_so() {
    let rig = Rig::new(vec![Step::stream(Vec::new(), "stop")]);
    let term = rig.tui(&[], 100, 30);
    ask(&term, "say nothing");
    term.wait_for("the model sent an empty answer");
}

/// A stream cut off mid-way: the partial answer stays and the error says the connection
/// closed early (it said "protocol error: the stream ended without a finish_reason").
#[test]
fn a_stream_cut_off_midway_keeps_the_partial_answer() {
    let rig = Rig::new(vec![
        Step::text("This answer will be cut off in the middle of a sentence").cut_after(3),
    ]);
    let term = rig.tui(&[], 100, 30);
    ask(&term, "go");
    let text = term
        .wait_for("connection closed before the answer was complete")
        .text();
    assert!(text.contains("This answer will"), "{text}");
}

/// Server errors: shown once, as errors, and the next message works.
#[test]
fn errors_are_shown_and_the_session_goes_on() {
    let rig = Rig::new(vec![
        Step::error(401, "bad key"),
        Step::error(500, "boom"),
        Step::text("Back to normal."),
    ]);
    let term = rig.tui(&[], 100, 30);
    ask(&term, "first");
    // A 401 says what to do: this provider has no API key configured.
    term.wait_for("authentication failed: bad key; the server wants an API key");
    ask(&term, "second");
    term.wait_for("boom");
    ask(&term, "third");
    term.wait_for("Back to normal.");
}

/// A Manthan Server that rejects the login (after a token refresh that worked) says to run
/// `manthan login` (it said only "authentication failed: ..."), in the TUI and in `exec`,
/// which exits 2 like a missing login.
#[test]
fn a_rejected_login_says_to_run_manthan_login() {
    let rig = Rig::new(vec![
        Step::error(401, "token revoked"),
        Step::error(401, "token revoked"),
        Step::error(401, "token revoked"),
        Step::error(401, "token revoked"),
    ]);
    let manthan = rig.home.0.join(".manthan");
    let config = std::fs::read_to_string(manthan.join("config.toml"))
        .unwrap()
        .replace("kind = \"openai-compatible\"", "kind = \"manthan-server\"");
    std::fs::write(manthan.join("config.toml"), config).unwrap();
    std::fs::write(
        manthan.join("credentials.json"),
        json!({"servers": {rig.mock.url(): {
            "access_token": "old-token", "refresh_token": "refresh-1", "expires_at": 0}}})
        .to_string(),
    )
    .unwrap();
    let term = rig.tui(&[], 100, 30);
    ask(&term, "first");
    term.wait_for("authentication failed: token revoked; run `manthan login` to sign in");
    drop(term);
    let (code, _, err) = rig.run(&["exec", "go"], Stdio::null());
    assert_eq!(code, 2, "{err}");
    assert!(
        err.contains("token revoked; run `manthan login` to sign in again"),
        "{err}"
    );
}

/// `max_retries = 0` means no retry at all: the agent retried a broken stream on its own
/// count ("attempt 1 of 2") and the second request got an answer.
#[test]
fn max_retries_zero_sends_one_request() {
    let rig = Rig::new(vec![
        Step::text("never shown").cut_after(1),
        Step::text("A retry answered."),
    ]);
    let (code, out, err) = rig.run(&["exec", "go"], Stdio::null());
    assert_eq!(code, 1, "{out}{err}");
    assert!(!err.contains("retrying"), "{err}");
    assert!(
        err.contains("connection closed before the answer was complete"),
        "{err}"
    );
    assert!(!out.contains("A retry answered."), "{out}");
    assert_eq!(rig.mock.requests().len(), 1);
}

/// A stream chunk that does not parse is not retried even with retries on (it was retried
/// like a dropped connection), and the error quotes what the server sent.
#[test]
fn an_unreadable_chunk_is_not_retried_and_says_what_came() {
    let mut rig = Rig::new(vec![
        Step::Stream {
            chunks: vec!["data: <html>proxy error</html>\n\n".to_owned()],
            pause: Duration::ZERO,
            cut: true,
        },
        Step::text("A retry answered."),
    ]);
    rig.extra_env
        .push(("MANTHAN_CLI_AGENT__STREAM_RETRIES", "3".to_owned()));
    let (code, out, err) = rig.run(&["exec", "go"], Stdio::null());
    assert_eq!(code, 1, "{out}{err}");
    assert!(!err.contains("retrying"), "{err}");
    assert!(
        err.contains("the server sent a stream event that could not be read")
            && err.contains("<html>proxy error</html>"),
        "{err}"
    );
    assert_eq!(rig.mock.requests().len(), 1);
}

/// A multi-line paste (terminals send its line breaks as `\r`) is one message.
#[test]
fn a_multi_line_paste_is_one_message() {
    let rig = Rig::new(vec![Step::text("Got three lines.")]);
    let term = rig.tui(&[], 100, 30);
    term.send(&keys::paste("alpha\rbeta\r\ngamma"));
    term.wait_for("gamma");
    term.send(keys::ENTER);
    term.wait_for("Got three lines.");
    let request = &rig.mock.requests()[0];
    let last = request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|m| m["role"] == "user")
        .unwrap()
        .to_string();
    assert!(last.contains(r"alpha\nbeta\ngamma"), "{last}");
}

/// The conversation redraws for each size, down to 60×20 and up to 200×60, without losing
/// the latest answer.
#[test]
fn resizing_redraws_the_conversation() {
    let rig = Rig::new(vec![Step::text(
        "A reasonably long answer that wraps differently at each terminal width, ending here.",
    )]);
    let term = rig.tui(&[], 100, 30);
    ask(&term, "wrap");
    for (cols, rows) in [(60, 20), (200, 60), (80, 24)] {
        term.resize(cols, rows);
        let screen = term.wait_until("the answer at the new size", |s| {
            s.cols == usize::from(cols)
                && s.text().contains("A reasonably long answer")
                && s.text().contains("here.")
        });
        assert_eq!(screen.cols, usize::from(cols));
        for y in 0..screen.rows {
            assert!(
                ratatui::text::Span::raw(screen.row(y)).width() <= usize::from(cols),
                "row {y} too wide at {cols}x{rows}"
            );
        }
    }
}

/// `NO_COLOR` turns every colour off (bold and reverse stay).
#[test]
fn no_color_draws_without_colours() {
    let mut rig = Rig::new(vec![Step::text("**bold** and `code`")]);
    rig.extra_env.push(("NO_COLOR", "1".into()));
    let term = rig.tui(&[], 100, 30);
    ask(&term, "colour?");
    term.wait_for("bold and code");
    assert!(!term.screen().used_colour(), "{:?}", term.screen().sgr);

    let rig = Rig::new(vec![Step::text("**bold**")]);
    let term = rig.tui(&[], 100, 30);
    ask(&term, "colour?");
    assert!(term.screen().used_colour());
}

/// `manthan` with no terminal said "terminal: Device not configured (os error 6)"; it says
/// what to use instead and exits with 2.
#[test]
fn without_a_terminal_the_tui_says_to_use_exec() {
    let rig = Rig::new(vec![]);
    let (code, _, err) = rig.run(&[], Stdio::null());
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("needs a terminal"), "{err}");
    assert!(err.contains("manthan exec"), "{err}");
}

/// `manthan exec ... | head` printed "stdout: Broken pipe (os error 32)"; it stops quietly
/// with the exit code of a program ended by SIGPIPE.
#[test]
fn exec_stops_quietly_when_its_reader_goes_away() {
    let long = "word ".repeat(400);
    let rig = Rig::new(vec![Step::text(&long).paced(Duration::from_millis(2))]);
    let mut child = Command::new(bin())
        .args(["exec", "-o", "stream-json", "go"])
        .current_dir(&rig.project.0)
        .env_clear()
        .envs(support::system_env())
        .envs(rig.env())
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let mut first = [0u8; 64];
    stdout.read_exact(&mut first).unwrap();
    drop(stdout);
    let status = child.wait().unwrap();
    let mut err = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut err)
        .unwrap();
    assert!(!err.contains("Broken pipe"), "{err}");
    assert_eq!(status.code(), Some(141), "{err}");
}

/// `exec` prints the answer without `<think>` tags, and its exit codes are as documented.
#[test]
fn exec_prints_the_answer_without_thinking_and_exits_by_status() {
    let rig = Rig::new(vec![
        Step::content_in_pieces("<think>\nhidden\n</think>\n\nVisible answer.", 5),
        Step::error(500, "boom"),
    ]);
    let (code, out, err) = rig.run(&["exec", "go"], Stdio::null());
    assert_eq!(code, 0, "{err}");
    assert_eq!(out.trim(), "Visible answer.");
    let (code, _, err) = rig.run(&["exec", "again"], Stdio::null());
    assert_eq!(code, 1);
    assert!(err.contains("boom"), "{err}");
    let (code, _, err) = rig.run(&["exec", ""], Stdio::null());
    assert_eq!(code, 2, "{err}");
}

/// `--help` wraps to the terminal (it was cut in the middle of words) and opens with what the
/// program is, not the crate's description.
#[test]
fn help_wraps_to_the_terminal() {
    let rig = Rig::new(vec![]);
    let mut term = Term::spawn(&bin(), &["--help"], &rig.project.0, &rig.env(), 60, 40);
    assert_eq!(term.wait_exit(), 0);
    let out = strip_ansi(&String::from_utf8_lossy(&term.raw()));
    assert!(out.starts_with("A coding agent for your terminal"), "{out}");
    for line in out.lines() {
        assert!(
            ratatui::text::Span::raw(line.to_owned()).width() <= 60,
            "{line:?}"
        );
    }
    assert!(out.contains("Exit codes:"), "{out}");
}

/// Sessions resume with their conversation, thinking folded, tool calls shown and the context
/// meter filled.
#[test]
fn a_resumed_session_shows_its_conversation() {
    let rig = Rig::new(vec![Step::content_in_pieces(
        "<think>\nponder\n</think>\nFirst answer.",
        6,
    )]);
    let mut term = rig.tui(&[], 100, 30);
    ask(&term, "first question");
    term.wait_for("First answer.");
    term.send(keys::CTRL_D);
    assert_eq!(term.wait_exit(), 0);
    let term = rig.tui(&["resume"], 100, 30);
    let text = term.wait_for("First answer.").text();
    assert!(text.contains("› first question"), "{text}");
    assert!(!text.contains("<think>"), "{text}");
    // The context meter shows the session's fill at once (it stayed empty until a turn ran).
    let text = term.wait_for("ctx ").text();
    assert!(text.contains("/8.2k"), "{text}");
}

/// `/model` lists the providers' models without holding up the input (it awaited the
/// network on the input loop).
#[test]
fn slash_model_lists_the_models() {
    let rig = Rig::new(vec![]);
    let term = rig.tui(&[], 100, 30);
    term.type_text("/model");
    term.wait_for("› /model ");
    // Esc closes the menu; a pause so the terminal does not read Esc + Enter as Alt+Enter.
    term.send(keys::ESC);
    term.wait_gone("› /model ");
    std::thread::sleep(Duration::from_millis(100));
    term.send(keys::ENTER);
    let text = term.wait_for("Switch with /model").text();
    assert!(text.contains("local/other"), "{text}");
    assert!(text.contains("local/tiny  (current)"), "{text}");
}
