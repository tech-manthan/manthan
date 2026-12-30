//! The TUI's state and its reactions to agent events and keys. Pure (no I/O): keys turn into
//! [`Action`]s that the loop in [`super::run`] carries out, so the whole UI can be driven in
//! tests with ratatui's `TestBackend`.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use manthan_agent_protocol::{
    ApprovalDecision, ApprovalDetail, ApprovalRequest, CheckpointId, ContextUsage, Event,
    EventEnvelope, InputRequestId, InputResponse, Item, ItemDelta, ItemId, ItemKind,
    McpServerStatus, ModelRef, PermissionMode, RewindScope, ThinkingLevel, ThreadId, TodoItem,
    TurnId, TurnStatus, Usage,
};
use serde_json::Value;
use tokio::sync::oneshot;

use manthan_agent_core::UiConfig;
use manthan_store::TranscriptEntry;

use super::format::{call_diff, tool_summary};
use super::suggest::{self, Menu, MenuKind, Suggestion};
use crate::approval::PendingAsk;

/// One entry of the transcript view.
#[derive(Debug, Clone, PartialEq, Hash)]
pub enum Block {
    /// What the user sent.
    User(String),
    /// Assistant markdown (streams in).
    Assistant {
        /// Item.
        id: ItemId,
        /// Text so far.
        text: String,
    },
    /// Visible reasoning ("thinking"): streams in, then folds to "Thought for N s".
    Reasoning {
        /// Item.
        id: ItemId,
        /// Text so far.
        text: String,
        /// When it began streaming (`None` for a replayed session).
        started: Option<Instant>,
        /// How long it took, once it ended (`None` while streaming, or when replayed).
        took: Option<Duration>,
        /// It has ended.
        done: bool,
    },
    /// A tool call and its result.
    Tool(ToolBlock),
    /// Informational line.
    Notice(String),
    /// Something to look at.
    Warning(String),
    /// A failure.
    Error(String),
    /// A multi-line panel (help, permissions, sessions).
    Panel {
        /// Heading.
        title: String,
        /// Lines.
        lines: Vec<String>,
    },
    /// A unified diff shown with the diff colours (`/diff`), and lines after it.
    Diff {
        /// Heading.
        title: String,
        /// The diff.
        diff: String,
        /// Lines under the diff (untracked files).
        footer: Vec<String>,
    },
}

/// A tool call in the view.
#[derive(Debug, Clone, PartialEq, Hash)]
pub struct ToolBlock {
    /// Provider call id.
    pub call_id: String,
    /// Tool name.
    pub tool: String,
    /// One-line summary.
    pub summary: String,
    /// Diff for edits.
    pub diff: Option<String>,
    /// Live or final output.
    pub output: String,
    /// The result is an error.
    pub is_error: bool,
    /// The result arrived.
    pub done: bool,
    /// The language of the file it changes (for syntax colours in its diff).
    pub lang: Option<super::highlight::Lang>,
}

/// Which text the approval prompt is editing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditKind {
    /// The bash command (edit-then-allow).
    Command,
    /// The tool input as JSON (edit-then-allow).
    Json,
    /// A note for the model (deny with note).
    Note,
}

/// The approval prompt.
#[derive(Debug)]
pub struct Approval {
    /// The question.
    pub request: ApprovalRequest,
    /// Where the answer goes.
    pub reply: Option<oneshot::Sender<ApprovalDecision>>,
    /// The tool input, if seen.
    pub input: Option<Value>,
    /// Editing a command, the input, or a note.
    pub editing: Option<(EditKind, String)>,
    /// A problem with the last edit.
    pub error: Option<String>,
    /// A reminder of the answer keys (after a key that does not answer, such as Enter).
    pub hint: Option<String>,
    /// First line of the prompt shown when it is taller than its box (Up/Down scroll it;
    /// the renderer clamps it).
    pub scroll: usize,
    /// When it opened, or when the last key that came too soon after that was ignored.
    pub quiet_since: Instant,
}

/// What the approval prompt says after a key that does not answer it (Enter).
pub const ANSWER_HINT: &str = "press y to allow, n to deny";

/// What the approval prompt says when a key came while the user was still typing.
pub const EARLY_KEY_HINT: &str =
    "this question just opened: keys typed right away are ignored; press your answer again";

/// The answer to "trust this folder?" for a key: `Some(true)` only for a plain `y`;
/// `n`, Esc, Ctrl+C and Ctrl+D are "don't trust"; anything else (Enter included) is no answer.
pub fn trust_answer(key: &KeyEvent) -> Option<bool> {
    if key.kind == KeyEventKind::Release {
        return None;
    }
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let plain = !key
        .modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
    match key.code {
        KeyCode::Char('c' | 'd') if ctrl => Some(false),
        KeyCode::Char('y' | 'Y') if plain => Some(true),
        KeyCode::Char('n' | 'N') if plain => Some(false),
        KeyCode::Esc => Some(false),
        _ => None,
    }
}

/// A slash command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Slash {
    /// `/help`, `/?`.
    Help,
    /// `/clear`, `/reset`.
    Clear,
    /// `/compact [instructions]`.
    Compact(Option<String>),
    /// `/mode [mode]`.
    Mode(Option<String>),
    /// `/model [provider/model]`.
    Model(Option<String>),
    /// `/thinking [low|medium|high|default]`.
    Thinking(Option<String>),
    /// `/permissions [remove <number or rule>]`.
    Permissions(Option<String>),
    /// `/resume [thread id]`.
    Resume(Option<String>),
    /// `/init`: write the project instructions file.
    Init,
    /// `/context`: context used against the window.
    Context,
    /// `/status`: server, login, model, mode, session, settings sources.
    Status,
    /// `/cost`, `/usage`: tokens of the session, the plan's limits and today's use.
    Cost,
    /// `/doctor`: checks the setup.
    Doctor,
    /// `/config [prefix]`, `/config set <key> <value>`, `/settings`.
    Config(Option<String>),
    /// `/export [file]`: the conversation as Markdown.
    Export(Option<String>),
    /// `/copy [all]`: the last answer (or the conversation) to the clipboard.
    Copy(Option<String>),
    /// `/diff`: uncommitted changes.
    Diff,
    /// `/review [target]`: ask the agent for a review.
    Review(Option<String>),
    /// `/memory`: edit `AGENTS.md`.
    Memory,
    /// `/rename <title>`.
    Rename(Option<String>),
    /// `/rewind [<n> [files|conversation|both]]`: list checkpoints or rewind to one.
    Rewind(Option<String>),
    /// `/login [server-url]`.
    Login(Option<String>),
    /// `/logout`.
    Logout,
    /// `/version`.
    Version,
    /// `/release-notes`.
    ReleaseNotes,
    /// `/terminal-setup`.
    TerminalSetup,
    /// `/bug`.
    Bug,
    /// `/hooks`: configured hooks, where each comes from, which are skipped.
    Hooks,
    /// `/skills`: skills and custom commands.
    Skills,
    /// `/tasks [kill <id>]`: background tasks, or stop one.
    Tasks(Option<String>),
    /// `/agents`: the agents subagents can use.
    Agents,
    /// `/plugin [action]`: plugins and marketplaces.
    Plugin(Option<String>),
    /// `/output-style [name]`: list output styles or choose one.
    OutputStyle(Option<String>),
    /// `/mcp [login <server>]`: MCP servers and their state; sign in to one.
    Mcp(Option<String>),
    /// `/sandbox`: the OS sandbox of the session.
    Sandbox,
    /// `/quit`, `/exit`.
    Quit,
}

/// A group of commands in `/help`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    /// The conversation and its sessions.
    Session,
    /// Model and permission mode.
    ModelMode,
    /// The project and its files.
    Project,
    /// The server account.
    Account,
    /// Help and diagnostics.
    Help,
}

impl Group {
    /// All groups, in `/help` order.
    pub const ALL: [Self; 5] = [
        Self::Session,
        Self::ModelMode,
        Self::Project,
        Self::Account,
        Self::Help,
    ];

    /// The heading in `/help`.
    pub fn title(self) -> &'static str {
        match self {
            Self::Session => "Session",
            Self::ModelMode => "Model and mode",
            Self::Project => "Project",
            Self::Account => "Account",
            Self::Help => "Help",
        }
    }
}

/// A slash command as `/help` and the suggestions menu list it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandInfo {
    /// `/name`.
    pub name: &'static str,
    /// The argument, as shown (`[provider/model]`); empty when it takes none.
    pub args: &'static str,
    /// What it does.
    pub about: &'static str,
    /// Where `/help` lists it.
    pub group: Group,
    /// Other names for it.
    pub aliases: &'static [&'static str],
}

const fn cmd(
    group: Group,
    name: &'static str,
    args: &'static str,
    about: &'static str,
) -> CommandInfo {
    CommandInfo {
        name,
        args,
        about,
        group,
        aliases: &[],
    }
}

const fn alias(mut info: CommandInfo, aliases: &'static [&'static str]) -> CommandInfo {
    info.aliases = aliases;
    info
}

/// The commands `/help` and the suggestions menu list.
pub const COMMANDS: &[CommandInfo] = &[
    // Session
    alias(
        cmd(
            Group::Session,
            "/clear",
            "",
            "forget the conversation (the transcript stays on disk)",
        ),
        &["/reset"],
    ),
    cmd(
        Group::Session,
        "/compact",
        "[instructions]",
        "summarise older turns now",
    ),
    cmd(
        Group::Session,
        "/context",
        "",
        "context used against the model's window",
    ),
    alias(
        cmd(
            Group::Session,
            "/cost",
            "",
            "tokens this session, your plan's limits and today's use",
        ),
        &["/usage"],
    ),
    cmd(
        Group::Session,
        "/resume",
        "[thread id]",
        "list this project's sessions or resume one",
    ),
    cmd(Group::Session, "/rename", "<title>", "name this session"),
    cmd(
        Group::Session,
        "/rewind",
        "[<n> [files|conversation|both]]",
        "list checkpoints, or go back to one",
    ),
    cmd(
        Group::Session,
        "/export",
        "[file]",
        "write the conversation to a Markdown file",
    ),
    cmd(
        Group::Session,
        "/copy",
        "[all]",
        "copy the last answer (or all) to the clipboard",
    ),
    alias(
        cmd(Group::Session, "/quit", "", "leave (also Ctrl+D)"),
        &["/exit"],
    ),
    // Model and mode
    cmd(
        Group::ModelMode,
        "/model",
        "[provider/model]",
        "list models or switch",
    ),
    alias(
        cmd(
            Group::ModelMode,
            "/thinking",
            "[low|medium|high|default]",
            "how much the model thinks first (Ctrl+O shows or hides it)",
        ),
        &["/think"],
    ),
    cmd(
        Group::ModelMode,
        "/mode",
        "[default|accept-edits|plan|auto|bypass]",
        "show or set the permission mode",
    ),
    cmd(
        Group::ModelMode,
        "/permissions",
        "[remove <number or rule>]",
        "list the active rules and where they come from; remove one of yours",
    ),
    alias(
        cmd(
            Group::ModelMode,
            "/config",
            "[prefix | set <key> <value>]",
            "settings and where each comes from; set a [ui] key",
        ),
        &["/settings"],
    ),
    // Project
    cmd(
        Group::Project,
        "/init",
        "",
        "have the agent write AGENTS.md, the project instructions",
    ),
    cmd(
        Group::Project,
        "/memory",
        "",
        "edit AGENTS.md in your editor",
    ),
    cmd(
        Group::Project,
        "/diff",
        "",
        "uncommitted changes and untracked files",
    ),
    cmd(
        Group::Project,
        "/review",
        "[branch|commit|range]",
        "have the agent review changes (default: uncommitted)",
    ),
    cmd(
        Group::Project,
        "/hooks",
        "",
        "configured hooks, where each comes from, and which are skipped",
    ),
    cmd(Group::Project, "/skills", "", "skills and custom commands"),
    cmd(
        Group::Project,
        "/tasks",
        "[kill <id>]",
        "background commands, subagents and schedules; stop one",
    ),
    cmd(
        Group::Project,
        "/agents",
        "",
        "agents that subagents can use",
    ),
    cmd(
        Group::Project,
        "/plugin",
        "[list|install|enable|disable|update|uninstall|marketplace]",
        "plugins and marketplaces",
    ),
    cmd(
        Group::ModelMode,
        "/output-style",
        "[name]",
        "list output styles or choose one (from the next session)",
    ),
    cmd(
        Group::Project,
        "/mcp",
        "[login <server>]",
        "MCP servers, their state and tools; sign in to one",
    ),
    cmd(
        Group::Project,
        "/sandbox",
        "",
        "the OS sandbox: files, network, proxy, refused hosts",
    ),
    // Account
    cmd(
        Group::Account,
        "/status",
        "",
        "server, login, model, mode, session, settings",
    ),
    cmd(
        Group::Account,
        "/login",
        "[server-url]",
        "log in to Manthan Server",
    ),
    cmd(Group::Account, "/logout", "", "log out of the server"),
    // Help
    alias(cmd(Group::Help, "/help", "", "commands and keys"), &["/?"]),
    cmd(
        Group::Help,
        "/doctor",
        "",
        "check the server, login, model, config and git",
    ),
    cmd(
        Group::Help,
        "/terminal-setup",
        "",
        "make Shift+Enter add a new line in your terminal",
    ),
    cmd(Group::Help, "/version", "", "the CLI's version"),
    cmd(
        Group::Help,
        "/release-notes",
        "",
        "what is new and where the docs are",
    ),
    cmd(Group::Help, "/bug", "", "how to report a problem"),
];

/// The four modes with what each allows, for the `/mode ` suggestions.
pub const MODES: &[(&str, &str)] = &[
    ("default", "asks before edits and commands"),
    ("accept-edits", "edits in the project without asking"),
    ("plan", "read and search only"),
    (
        "auto",
        "commands in the sandbox and edits in the project without asking (needs [permissions] auto_mode and the sandbox)",
    ),
    ("bypass", "everything (needs MANTHAN_CLI_ALLOW_BYPASS=1)"),
];

/// Keys `/help` lists.
pub const KEYS: &[(&str, &str)] = &[
    (
        "Enter",
        "send (while the agent works: add to the running turn)",
    ),
    ("Shift+Enter, Alt+Enter, Ctrl+J, \\ Enter", "new line"),
    (
        "/",
        "commands menu (Up/Down choose and scroll, Tab complete, Enter pick)",
    ),
    ("@", "mention a file (its contents go to the model)"),
    ("!command", "run a shell command (same permission rules)"),
    (
        "Esc",
        "close the menu / interrupt the agent / clear the input",
    ),
    (
        "Shift+Tab",
        "next mode: default, accept-edits, plan, auto (when allowed)",
    ),
    ("Up / Down", "input history (kept per project)"),
    ("Ctrl+R", "search the input history"),
    ("PgUp / PgDn", "scroll"),
    ("Ctrl+O", "show or hide thinking (and folded tool output)"),
    ("Ctrl+C", "interrupt, clear, then quit"),
];

/// Keys `/help` lists when their switch is on: the switch and the line.
pub const SWITCHED_KEYS: &[(&str, &str, &str)] = &[
    (
        "double_esc_rewind",
        "Esc Esc",
        "rewind to an earlier message (on an empty input)",
    ),
    (
        "memory_shortcut",
        "# note",
        "add a line to the project memory (AGENTS.md)",
    ),
    ("todo_panel", "Ctrl+T", "show or hide the plan panel"),
    (
        "paste_images",
        "Ctrl+V",
        "paste an image from the clipboard; drag files in",
    ),
    (
        "vim_mode",
        "Esc / i",
        "vim keys: Esc normal mode, i insert mode",
    ),
];

impl Slash {
    /// Parses `/name args`. `Err` holds a message for unknown commands.
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        let (name, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        let arg = Some(rest.trim().to_owned()).filter(|a| !a.is_empty());
        Ok(match name {
            "/help" | "/?" => Self::Help,
            "/clear" | "/reset" => Self::Clear,
            "/compact" => Self::Compact(arg),
            "/mode" => Self::Mode(arg),
            "/model" => Self::Model(arg),
            "/thinking" | "/think" => Self::Thinking(arg),
            "/permissions" => Self::Permissions(arg),
            "/resume" => Self::Resume(arg),
            "/init" => Self::Init,
            "/context" => Self::Context,
            "/status" => Self::Status,
            "/cost" | "/usage" => Self::Cost,
            "/doctor" => Self::Doctor,
            "/config" | "/settings" => Self::Config(arg),
            "/export" => Self::Export(arg),
            "/copy" => Self::Copy(arg),
            "/diff" => Self::Diff,
            "/review" => Self::Review(arg),
            "/memory" => Self::Memory,
            "/rename" => Self::Rename(arg),
            "/rewind" => Self::Rewind(arg),
            "/login" => Self::Login(arg),
            "/logout" => Self::Logout,
            "/version" => Self::Version,
            "/release-notes" => Self::ReleaseNotes,
            "/terminal-setup" => Self::TerminalSetup,
            "/bug" => Self::Bug,
            "/hooks" => Self::Hooks,
            "/skills" => Self::Skills,
            "/tasks" => Self::Tasks(arg),
            "/agents" => Self::Agents,
            "/plugin" | "/plugins" => Self::Plugin(arg),
            "/output-style" => Self::OutputStyle(arg),
            "/mcp" => Self::Mcp(arg),
            "/sandbox" => Self::Sandbox,
            "/quit" | "/exit" => Self::Quit,
            other => return Err(format!("unknown command {other}; /help lists them")),
        })
    }

    /// The command's own name (not an alias).
    pub fn name(&self) -> &'static str {
        match self {
            Self::Help => "/help",
            Self::Clear => "/clear",
            Self::Compact(_) => "/compact",
            Self::Mode(_) => "/mode",
            Self::Model(_) => "/model",
            Self::Thinking(_) => "/thinking",
            Self::Permissions(_) => "/permissions",
            Self::Resume(_) => "/resume",
            Self::Init => "/init",
            Self::Context => "/context",
            Self::Status => "/status",
            Self::Cost => "/cost",
            Self::Doctor => "/doctor",
            Self::Config(_) => "/config",
            Self::Export(_) => "/export",
            Self::Copy(_) => "/copy",
            Self::Diff => "/diff",
            Self::Review(_) => "/review",
            Self::Memory => "/memory",
            Self::Rename(_) => "/rename",
            Self::Rewind(_) => "/rewind",
            Self::Login(_) => "/login",
            Self::Logout => "/logout",
            Self::Version => "/version",
            Self::ReleaseNotes => "/release-notes",
            Self::TerminalSetup => "/terminal-setup",
            Self::Bug => "/bug",
            Self::Hooks => "/hooks",
            Self::Skills => "/skills",
            Self::Tasks(_) => "/tasks",
            Self::Agents => "/agents",
            Self::Plugin(_) => "/plugin",
            Self::OutputStyle(_) => "/output-style",
            Self::Mcp(_) => "/mcp",
            Self::Sandbox => "/sandbox",
            Self::Quit => "/quit",
        }
    }
}

/// The `[ui]` switch of a command that has one: its value and its key.
pub fn command_switch(settings: &UiConfig, name: &str) -> Option<(bool, &'static str)> {
    Some(match name {
        "/init" => (settings.init_command, "init_command"),
        "/context" => (settings.context_command, "context_command"),
        "/status" => (settings.status_command, "status_command"),
        "/cost" => (settings.cost_command, "cost_command"),
        "/doctor" => (settings.doctor_command, "doctor_command"),
        "/config" => (settings.config_command, "config_command"),
        "/export" => (settings.export_command, "export_command"),
        "/copy" => (settings.copy_command, "copy_command"),
        "/diff" => (settings.diff_command, "diff_command"),
        "/review" => (settings.review_command, "review_command"),
        "/memory" => (settings.memory_command, "memory_command"),
        "/rename" => (settings.rename_command, "rename_command"),
        "/rewind" => (settings.rewind_command, "rewind_command"),
        "/login" | "/logout" => (settings.login_command, "login_command"),
        "/mcp" => (settings.mcp_command, "mcp_command"),
        "/sandbox" => (settings.sandbox_command, "sandbox_command"),
        _ => return None,
    })
}

/// Something the loop must do.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Send a message (a turn, or a steer while one runs).
    Send(String),
    /// Interrupt the running turn.
    Interrupt,
    /// Switch the permission mode.
    SetMode(PermissionMode),
    /// Run a slash command.
    Command(Slash),
    /// Run a shell command the user typed after `!`.
    Shell(String),
    /// Record more rules for an answer that covered several sub-commands.
    RecordRules {
        /// The approval.
        request: Box<ApprovalRequest>,
        /// Tool input.
        input: Value,
        /// Rules beyond the first.
        rules: Vec<String>,
        /// "Always" (else session).
        always: bool,
    },
    /// Send a message with images and files (chips in the input).
    SendWith(String, Vec<manthan_agent_protocol::UserContent>),
    /// Answer a question from the agent.
    Answer {
        /// The question.
        request_id: InputRequestId,
        /// The answer.
        response: InputResponse,
    },
    /// Open the checkpoint picker (Esc Esc).
    OpenRewind,
    /// Rewind to a checkpoint.
    Rewind {
        /// The checkpoint.
        checkpoint_id: CheckpointId,
        /// What to put back.
        scope: RewindScope,
        /// To the state before the checkpoint's turn.
        before: bool,
    },
    /// Open a session (from the resume picker).
    ResumeSession(ThreadId),
    /// Add a line to the project memory (`# note`).
    AddMemory(String),
    /// Read an image from the clipboard (Ctrl+V).
    PasteImage,
    /// Leave.
    Quit,
}

/// The TUI state.
#[derive(Debug)]
#[allow(clippy::struct_excessive_bools)] // independent UI flags
pub struct App {
    /// The transcript view.
    pub blocks: Vec<Block>,
    /// The input line(s).
    pub input: String,
    /// Cursor position in `input`, in characters.
    pub cursor: usize,
    history: Vec<String>,
    history_pos: Option<usize>,
    /// Current model.
    pub model: Option<ModelRef>,
    /// Current permission mode.
    pub mode: PermissionMode,
    /// Modes that may be selected (Shift+Tab skips bypass).
    pub modes: Vec<PermissionMode>,
    /// Context fill.
    pub context: Option<ContextUsage>,
    /// Usage of the running or last turn.
    pub turn_usage: Usage,
    /// A turn is running.
    pub running: bool,
    /// The thread.
    pub thread: Option<ThreadId>,
    /// The approval prompt, if one is open.
    pub approval: Option<Approval>,
    /// Waiting for "trust this folder?" (the project root).
    pub trust_prompt: Option<PathBuf>,
    /// The project's settings are not trusted, so they are not loaded next time: "always
    /// allow in this project" is a session approval and the prompt says so.
    pub always_session_only: bool,
    /// Lines scrolled up from the bottom.
    pub scroll: usize,
    /// Show reasoning blocks.
    pub show_reasoning: bool,
    /// Colours on.
    pub color: bool,
    /// The plan list.
    pub todos: Vec<TodoItem>,
    /// Background tasks and running subagents of the session.
    pub tasks: super::tasks::TaskView,
    /// Building the agent.
    pub starting: bool,
    /// Project root shown in the header.
    pub project: String,
    /// Tool inputs by call id (for edit-then-allow and diffs).
    call_inputs: HashMap<String, Value>,
    ctrl_c_armed: bool,
    /// A short note in the status line until the next key ("press Ctrl+C again to quit").
    pub status_notice: Option<String>,
    /// The terminal settings (`[ui]`).
    pub settings: UiConfig,
    /// The suggestions menu, if open.
    pub menu: Option<Menu>,
    /// Esc closed the menu; it stays closed until the input changes.
    menu_dismissed: bool,
    /// `<provider>/<model>` of every model the providers listed (for `/model `).
    pub models: Vec<Suggestion>,
    /// Recent sessions of the project (for `/resume `).
    pub sessions: Vec<Suggestion>,
    /// Files under the working directory (for `@`), relative to it.
    pub files: Vec<String>,
    /// Ctrl+R reverse search, if open.
    pub search: Option<Search>,
    /// Collapsed pastes: the placeholder in the input and the text it stands for.
    pastes: Vec<(String, String)>,
    /// The history changed since it was last saved.
    pub history_dirty: bool,
    /// Usage of the turns completed in this run of the TUI.
    pub session_usage: Usage,
    /// What `/copy` put on the clipboard last.
    pub copied: Option<String>,
    /// `/memory` asked for this file to be opened in the editor.
    pub edit_file: Option<PathBuf>,
    /// The transcript's blocks as last drawn, so a frame renders only blocks that changed.
    pub render_cache: std::cell::RefCell<super::render::TranscriptCache>,
    /// Frames drawn so far (the loop draws only when something changed).
    pub frames: u64,
    /// Custom slash commands: `/name`, what the menu says, whether it takes arguments.
    pub custom_commands: Vec<(String, String, bool)>,
    /// Questions from the agent waiting for an answer; the first is shown.
    pub questions: VecDeque<super::question::Question>,
    /// The open picker (rewind, resume).
    pub picker: Option<super::picker::Picker>,
    /// MCP servers of the session by name, as last reported.
    pub mcp_servers: BTreeMap<String, McpServerStatus>,
    /// The message that started each turn (for the rewind picker).
    pub turn_prompts: HashMap<TurnId, String>,
    /// When Esc was last pressed on an empty input (Esc Esc).
    pub last_esc: Option<Instant>,
    /// Ctrl+T hid the plan panel.
    pub todos_hidden: bool,
    /// When the running turn started (for the notification).
    pub turn_started: Option<Instant>,
    /// A notification to send through the terminal (the loop writes it).
    pub notification: Option<String>,
    /// Notifications sent so far.
    pub notified: Vec<String>,
    /// The parts of the status line that come from outside: branch, quota, command line.
    pub status: super::StatusParts,
    /// Vim keys in the input, when on.
    pub vim: Option<super::vim::Vim>,
    /// Key bindings from the bindings file.
    pub bindings: super::keybindings::KeyBindings,
    /// Image and file chips in the input: the label and what it stands for.
    pub images: Vec<(String, manthan_agent_protocol::UserContent)>,
    /// The working directory (dragged-in paths are shown relative to it).
    pub cwd: Option<PathBuf>,
    /// The output style in use, for the status line.
    pub output_style: Option<String>,
    /// The turn ended or the mode or model changed since the status line command last ran.
    pub status_dirty: bool,
}

/// Ctrl+R reverse search through the history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Search {
    /// What was typed.
    pub query: String,
    /// The history entry shown, if any matches.
    pub found: Option<usize>,
    /// The input before the search (Esc puts it back).
    saved: (String, usize),
}

/// The context fill a session's transcript ends with, the way the meter followed it live: the
/// last turn that reported one, then any summary after it (`/compact` shrinks it to the
/// summary's size, `/clear` empties the meter until the next turn reports). `None` when no
/// turn reported one (nothing sent yet, or a transcript from before this was kept).
pub fn resumed_context(entries: &[TranscriptEntry]) -> Option<ContextUsage> {
    let mut context = None;
    for entry in entries {
        match entry {
            TranscriptEntry::TurnCompleted {
                context: Some(c), ..
            } => context = Some(*c),
            TranscriptEntry::Item { item } => {
                if let ItemKind::ContextSummary(summary) = &item.kind {
                    if summary.text.is_empty() {
                        context = None;
                    } else if let Some(c) = &mut context {
                        c.used_tokens = summary.tokens_after;
                        c.exact = false;
                    }
                }
            }
            _ => {}
        }
    }
    context
}

/// The `/thinking` levels and what they mean.
pub const THINKING: &[(&str, &str)] = &[
    ("low", "think briefly"),
    ("medium", "think as usual"),
    ("high", "think thoroughly (slower)"),
    ("default", "back to the configured level"),
];

/// `low`, `medium`, `high`, or `default` for none.
pub fn parse_thinking(name: &str) -> Option<Option<ThinkingLevel>> {
    match name.trim().to_ascii_lowercase().as_str() {
        "low" => Some(Some(ThinkingLevel::Low)),
        "medium" | "normal" => Some(Some(ThinkingLevel::Medium)),
        "high" | "deep" => Some(Some(ThinkingLevel::High)),
        "default" | "off" | "auto" => Some(None),
        _ => None,
    }
}

/// The name `/thinking` shows for a level.
pub fn thinking_name(level: Option<ThinkingLevel>) -> &'static str {
    match level {
        Some(ThinkingLevel::Low) => "low",
        Some(ThinkingLevel::Medium) => "medium",
        Some(ThinkingLevel::High) => "high",
        None => "default",
    }
}

/// The prompt `/init` sends.
pub const INIT_PROMPT: &str = "Look at this project: its layout, how to build, test and lint \
it, the code style and conventions, and anything a new contributor must know. Then write a \
concise AGENTS.md at the project root with instructions for coding agents working here (this \
file is loaded into every session). If AGENTS.md already exists, improve it and keep what is \
still right. Be specific to this project; leave out generic advice.";

impl App {
    /// A fresh UI.
    pub fn new(project: String, show_reasoning: bool, color: bool) -> Self {
        Self {
            blocks: Vec::new(),
            input: String::new(),
            cursor: 0,
            history: Vec::new(),
            history_pos: None,
            model: None,
            mode: PermissionMode::Default,
            modes: vec![
                PermissionMode::Default,
                PermissionMode::AcceptEdits,
                PermissionMode::Plan,
            ],
            context: None,
            turn_usage: Usage::default(),
            running: false,
            thread: None,
            approval: None,
            trust_prompt: None,
            always_session_only: false,
            scroll: 0,
            show_reasoning,
            color,
            todos: Vec::new(),
            tasks: super::tasks::TaskView::default(),
            starting: true,
            project,
            call_inputs: HashMap::new(),
            ctrl_c_armed: false,
            status_notice: None,
            settings: UiConfig::default(),
            menu: None,
            menu_dismissed: false,
            models: Vec::new(),
            sessions: Vec::new(),
            files: Vec::new(),
            search: None,
            pastes: Vec::new(),
            history_dirty: false,
            session_usage: Usage::default(),
            copied: None,
            edit_file: None,
            render_cache: std::cell::RefCell::default(),
            frames: 0,
            custom_commands: Vec::new(),
            questions: VecDeque::new(),
            picker: None,
            mcp_servers: BTreeMap::new(),
            turn_prompts: HashMap::new(),
            last_esc: None,
            todos_hidden: false,
            turn_started: None,
            notification: None,
            notified: Vec::new(),
            status: super::StatusParts::default(),
            vim: None,
            bindings: super::keybindings::KeyBindings::default(),
            images: Vec::new(),
            cwd: None,
            output_style: None,
            status_dirty: true,
        }
    }

    /// The input history, oldest first.
    pub fn history(&self) -> &[String] {
        &self.history
    }

    /// Replaces the history (loaded from disk at start).
    pub fn set_history(&mut self, history: Vec<String>) {
        self.history = history;
        self.history_pos = None;
    }

    /// More files for `@` suggestions arrived from the background index.
    pub fn add_files(&mut self, files: Vec<String>) {
        self.files.extend(files);
        if matches!(
            self.menu,
            Some(Menu {
                kind: MenuKind::File,
                ..
            })
        ) || self.at_mention()
        {
            self.refresh_menu();
        }
    }

    /// The models for `/model ` suggestions arrived.
    pub fn set_models(&mut self, models: Vec<Suggestion>) {
        self.models = models;
        self.refresh_menu();
    }

    /// The sessions for `/resume ` suggestions arrived.
    pub fn set_sessions(&mut self, sessions: Vec<Suggestion>) {
        self.sessions = sessions;
        self.refresh_menu();
    }

    /// Shows `name` as the output style in use (`default`: none).
    pub fn set_output_style(&mut self, name: &str) {
        self.output_style = Some(name.to_owned()).filter(|n| n != "default");
        self.status_dirty = true;
    }

    /// Adds a notice line.
    pub fn notice(&mut self, text: impl Into<String>) {
        self.blocks.push(Block::Notice(text.into()));
        self.scroll = 0;
    }

    /// Whether an error line with `message` was added since the user's last message.
    fn error_shown_this_turn(&self, message: &str) -> bool {
        self.blocks
            .iter()
            .rev()
            .take_while(|b| !matches!(b, Block::User(_)))
            .any(|b| matches!(b, Block::Error(text) if text == message))
    }

    /// Adds an error line.
    pub fn error(&mut self, text: impl Into<String>) {
        self.blocks.push(Block::Error(text.into()));
        self.scroll = 0;
    }

    /// Adds a panel.
    pub fn panel(&mut self, title: impl Into<String>, lines: Vec<String>) {
        self.blocks.push(Block::Panel {
            title: title.into(),
            lines,
        });
        self.scroll = 0;
    }

    /// Shows the `/help` panel: the commands by group, the keys, the approval answers.
    pub fn help(&mut self) {
        let mut lines: Vec<String> = Vec::new();
        for group in Group::ALL {
            let in_group: Vec<&CommandInfo> =
                self.commands().filter(|c| c.group == group).collect();
            if in_group.is_empty() {
                continue;
            }
            lines.push(group.title().to_owned());
            for c in in_group {
                let about = if c.aliases.is_empty() {
                    c.about.to_owned()
                } else {
                    format!("{} (also {})", c.about, c.aliases.join(", "))
                };
                lines.push(format!(
                    "  {:<40} {about}",
                    format!("{} {}", c.name, c.args).trim_end(),
                ));
            }
            lines.push(String::new());
        }
        lines.push("Keys".into());
        lines.extend(KEYS.iter().map(|(k, d)| format!("  {k:<40} {d}")));
        let ui = serde_json::to_value(&self.settings).unwrap_or_default();
        for (switch, k, d) in SWITCHED_KEYS {
            if ui.get(*switch).and_then(Value::as_bool) == Some(true) {
                lines.push(format!("  {k:<40} {d}"));
            }
        }
        lines.push(String::new());
        lines.push("Approvals: y once, s session, a always, n deny, d deny with a note, e edit then allow.".into());
        lines.push("Questions from the agent: Up/Down and Enter (or 1-9) pick, type to answer, Esc declines.".into());
        self.panel("Help", lines);
    }

    /// An approval question arrived.
    pub fn ask(&mut self, pending: PendingAsk) {
        let input = self.call_inputs.get(&pending.request.call_id.0).cloned();
        self.approval = Some(Approval {
            request: pending.request,
            reply: Some(pending.reply),
            input,
            editing: None,
            error: None,
            hint: None,
            scroll: 0,
            quiet_since: Instant::now(),
        });
        self.scroll = 0;
    }

    /// Drops the prompt when the agent stopped waiting (interrupt). `true` when that changed
    /// what is on screen (the loop then draws).
    pub fn tick(&mut self) -> bool {
        if self
            .approval
            .as_ref()
            .is_some_and(|a| a.reply.as_ref().is_none_or(oneshot::Sender::is_closed))
        {
            self.approval = None;
            return true;
        }
        false
    }

    /// Shows a resumed transcript: its items, and the context meter as the session left it.
    pub fn resume(&mut self, entries: &[TranscriptEntry]) {
        let items: Vec<Item> = entries
            .iter()
            .filter_map(|e| match e {
                TranscriptEntry::Item { item } => Some(item.clone()),
                _ => None,
            })
            .collect();
        self.replay(&items);
        self.context = resumed_context(entries);
    }

    /// Shows the items of a resumed transcript.
    pub fn replay(&mut self, items: &[Item]) {
        for item in items {
            self.item_completed(item);
        }
        for block in &mut self.blocks {
            if let Block::Tool(t) = block {
                t.done = true;
            }
        }
    }

    /// The session list shows this session's new title.
    fn retitle(&mut self, title: &str) {
        if let Some(id) = self.thread {
            for item in &mut self.sessions {
                if item.value == id.to_string() {
                    title.clone_into(&mut item.detail);
                }
            }
        }
    }

    /// Applies one agent event.
    #[allow(clippy::too_many_lines)] // one arm per event
    pub fn on_event(&mut self, envelope: &EventEnvelope) {
        match &envelope.event {
            Event::ThreadStarted { thread } => {
                self.thread = Some(thread.id);
                self.model = Some(thread.model.clone());
                self.mode = thread.mode;
            }
            Event::TurnStarted { model, .. } => {
                self.running = true;
                self.model = Some(model.clone());
                self.turn_usage = Usage::default();
                self.turn_started = Some(Instant::now());
            }
            Event::InputRequested { request } => {
                self.questions
                    .push_back(super::question::Question::new(request.clone()));
                self.scroll = 0;
            }
            Event::InputResolved { request_id } => {
                self.questions.retain(|q| q.request.id != *request_id);
            }
            Event::McpServerUpdated { server } => {
                self.mcp_servers.insert(server.name.clone(), server.clone());
            }
            Event::ItemStarted { item } => self.item_started(item),
            Event::ItemDelta { item_id, delta } => self.delta(*item_id, delta),
            Event::ItemCompleted { item } => self.item_completed(item),
            Event::TodosUpdated { todos } => self.todos.clone_from(todos),
            e @ (Event::TaskUpdated { .. }
            | Event::SubagentStarted { .. }
            | Event::SubagentCompleted { .. }) => super::tasks::on_event(self, e),
            Event::TokenUsage {
                turn_total,
                context,
                ..
            } => {
                self.turn_usage = *turn_total;
                self.context = Some(*context);
            }
            Event::Compacted {
                tokens_before,
                tokens_after,
            } => {
                // The meter shows the context as it is now, not before the summary.
                if let Some(context) = &mut self.context {
                    context.used_tokens = *tokens_after;
                    context.exact = false;
                }
                self.notice(format!(
                    "context compacted: {} → {} tokens",
                    super::format::tokens(*tokens_before),
                    super::format::tokens(*tokens_after)
                ));
            }
            Event::ModeChanged { mode } => {
                self.mode = *mode;
                self.status_dirty = true;
            }
            Event::ModelChanged { model } => {
                self.model = Some(model.clone());
                self.notice(format!("model: {}", crate::config::model_label(model)));
            }
            Event::Warning { message } => {
                self.blocks.push(Block::Warning(message.clone()));
            }
            Event::Rewound { scope, before, .. } => {
                self.notice(super::rewind::done(*scope, *before));
            }
            Event::TitleChanged { title } => self.retitle(title),
            Event::OutputStyleChanged { name } => self.set_output_style(name),
            Event::ThinkingChanged { level } => {
                self.notice(format!("thinking: {}", thinking_name(*level)));
            }
            Event::TurnCompleted {
                status,
                error,
                usage,
                ..
            } => {
                self.end_thinking();
                self.running = false;
                self.questions.clear();
                self.status_dirty = true;
                if let Some(started) = self.turn_started.take() {
                    let took = started.elapsed();
                    if super::notify::due(self.settings.notify_after_secs, took) {
                        self.notification = Some(super::notify::body(*status, took));
                    }
                }
                self.session_usage.input_tokens += usage.input_tokens;
                self.session_usage.output_tokens += usage.output_tokens;
                self.session_usage.cache_read_tokens += usage.cache_read_tokens;
                self.session_usage.cache_write_tokens += usage.cache_write_tokens;
                self.approval = None;
                for block in &mut self.blocks {
                    if let Block::Tool(t) = block {
                        t.done = true;
                    }
                }
                match status {
                    TurnStatus::Interrupted => self.notice("interrupted"),
                    TurnStatus::Failed => {
                        let message = error
                            .as_ref()
                            .map_or_else(|| "the turn failed".to_owned(), |e| e.message.clone());
                        // The error item of the turn usually said it already.
                        if !self.error_shown_this_turn(&message) {
                            self.error(message);
                        }
                    }
                    TurnStatus::Completed => {
                        if self.turn_was_silent() {
                            self.notice("the model sent an empty answer");
                        }
                    }
                    TurnStatus::InProgress => {}
                }
            }
            _ => {}
        }
    }

    /// Whether nothing at all (no text, thinking, tool call or message) came after the
    /// user's last message.
    fn turn_was_silent(&self) -> bool {
        let mut after = self
            .blocks
            .iter()
            .rev()
            .take_while(|b| !matches!(b, Block::User(_)));
        let shown = after.any(|b| match b {
            Block::Assistant { text, .. } | Block::Reasoning { text, .. } => {
                !text.trim().is_empty()
            }
            Block::User(_) => false,
            _ => true,
        });
        !shown && self.blocks.iter().any(|b| matches!(b, Block::User(_)))
    }

    fn find_text(&mut self, item_id: ItemId) -> Option<&mut String> {
        self.blocks.iter_mut().rev().find_map(|b| match b {
            Block::Assistant { id, text } | Block::Reasoning { id, text, .. } if *id == item_id => {
                Some(text)
            }
            _ => None,
        })
    }

    /// Folds every thinking block that is still streaming: the answer, a tool call or the end
    /// of the turn has come.
    fn end_thinking(&mut self) {
        for b in &mut self.blocks {
            if let Block::Reasoning {
                started,
                took,
                done,
                ..
            } = b
                && !*done
            {
                *done = true;
                *took = started.map(|s| s.elapsed());
            }
        }
    }

    fn tool_mut(&mut self, call_id: &str) -> Option<&mut ToolBlock> {
        self.blocks.iter_mut().rev().find_map(|b| match b {
            Block::Tool(t) if t.call_id == call_id => Some(t),
            _ => None,
        })
    }

    fn item_started(&mut self, item: &Item) {
        match &item.kind {
            ItemKind::AssistantText { text } => {
                self.end_thinking();
                self.blocks.push(Block::Assistant {
                    id: item.id,
                    text: text.clone(),
                });
            }
            ItemKind::Reasoning { text, .. } => self.blocks.push(Block::Reasoning {
                id: item.id,
                text: text.clone(),
                started: Some(Instant::now()),
                took: None,
                done: false,
            }),
            _ => self.end_thinking(),
        }
    }

    fn delta(&mut self, item_id: ItemId, delta: &ItemDelta) {
        match delta {
            ItemDelta::Text { text } | ItemDelta::Reasoning { text } => {
                if let Some(t) = self.find_text(item_id) {
                    t.push_str(text);
                }
            }
            ItemDelta::ToolOutput { text } => {
                if let Some(t) = self.blocks.iter_mut().rev().find_map(|b| match b {
                    Block::Tool(t) if !t.done => Some(t),
                    _ => None,
                }) {
                    t.output.push_str(text);
                }
            }
            _ => {}
        }
    }

    #[allow(clippy::too_many_lines)] // one arm per item kind
    fn item_completed(&mut self, item: &Item) {
        match &item.kind {
            ItemKind::UserMessage { content } => {
                let text = content
                    .iter()
                    .filter(|c| {
                        !matches!(c, manthan_agent_protocol::UserContent::Text { text }
                            if text.starts_with(super::shell::CONTEXT_MARK))
                    })
                    .map(|c| match c {
                        manthan_agent_protocol::UserContent::Text { text } => text.clone(),
                        manthan_agent_protocol::UserContent::Mention { path } => {
                            format!("@{}", path.display())
                        }
                        _ => String::new(),
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                self.turn_prompts
                    .entry(item.turn_id)
                    .or_insert_with(|| text.clone());
                self.blocks.push(Block::User(text));
                self.scroll = 0;
            }
            ItemKind::AssistantText { text } | ItemKind::Reasoning { text, .. } => {
                if let Some(t) = self.find_text(item.id) {
                    t.clone_from(text);
                } else if matches!(item.kind, ItemKind::AssistantText { .. }) {
                    self.blocks.push(Block::Assistant {
                        id: item.id,
                        text: text.clone(),
                    });
                } else {
                    self.blocks.push(Block::Reasoning {
                        id: item.id,
                        text: text.clone(),
                        started: None,
                        took: None,
                        done: true,
                    });
                }
                if matches!(item.kind, ItemKind::Reasoning { .. }) {
                    self.end_thinking();
                }
            }
            ItemKind::ToolCall(call) => {
                self.call_inputs
                    .insert(call.call_id.0.clone(), call.input.clone());
                self.blocks.push(Block::Tool(ToolBlock {
                    call_id: call.call_id.0.clone(),
                    tool: call.tool.clone(),
                    summary: tool_summary(&call.tool, &call.input),
                    diff: call_diff(&call.tool, &call.input),
                    output: String::new(),
                    is_error: false,
                    done: false,
                    lang: call
                        .input
                        .get("path")
                        .or_else(|| call.input.get("file_path"))
                        .and_then(Value::as_str)
                        .and_then(super::highlight::lang_for),
                }));
            }
            ItemKind::ToolResult(result) => {
                if let Some(t) = self.tool_mut(&result.call_id.0) {
                    t.output.clone_from(&result.output.content);
                    t.is_error = result.output.is_error;
                    t.done = true;
                }
            }
            ItemKind::ApprovalRequest { prompt, .. } => {
                // The prompt's diff is the real one (against the file); prefer it.
                if let ApprovalDetail::FileChange { diff, .. } = &prompt.detail
                    && let Some(t) = self.blocks.iter_mut().rev().find_map(|b| match b {
                        Block::Tool(t) if !t.done => Some(t),
                        _ => None,
                    })
                {
                    t.diff = Some(diff.clone());
                }
            }
            ItemKind::ApprovalDecision(outcome) => {
                let text = match &outcome.decision {
                    ApprovalDecision::AllowOnce => "allowed once".to_owned(),
                    ApprovalDecision::AllowSession { rule } => {
                        format!("allowed for this session: {rule}")
                    }
                    ApprovalDecision::AllowAlways { rule } => {
                        format!("always allowed in this project: {rule}")
                    }
                    ApprovalDecision::EditThenAllow { .. } => "allowed after editing".to_owned(),
                    ApprovalDecision::Deny { note } => match note {
                        Some(n) => format!("denied: {n}"),
                        None => "denied".to_owned(),
                    },
                };
                self.notice(text);
            }
            ItemKind::Error { error } => self.error(error.message.clone()),
            ItemKind::ContextSummary(summary) => {
                if summary.text.is_empty() {
                    self.blocks.clear();
                    self.todos.clear();
                    // The next turn reports the new size.
                    self.context = None;
                    self.notice("conversation cleared");
                } else {
                    self.notice("older turns summarised");
                }
            }
            _ => {}
        }
    }

    /// The next mode for Shift+Tab: default → accept-edits → plan → auto (when it may be
    /// chosen) → default. Bypass is never reached by cycling (only `/mode bypass` selects it);
    /// from bypass the next is default.
    pub fn next_mode(&self) -> PermissionMode {
        let cycle: Vec<PermissionMode> = [
            PermissionMode::Default,
            PermissionMode::AcceptEdits,
            PermissionMode::Plan,
            PermissionMode::Auto,
        ]
        .into_iter()
        .filter(|m| self.modes.contains(m))
        .collect();
        let next = cycle
            .iter()
            .position(|m| *m == self.mode)
            .map_or(0, |i| (i + 1) % cycle.len().max(1));
        cycle.get(next).copied().unwrap_or(self.mode)
    }

    /// The commands that are switched on.
    pub fn commands(&self) -> impl Iterator<Item = &'static CommandInfo> + '_ {
        COMMANDS
            .iter()
            .filter(|c| command_switch(&self.settings, c.name).is_none_or(|(on, _)| on))
    }

    /// Reacts to a key.
    pub fn on_key(&mut self, key: KeyEvent) -> Vec<Action> {
        if key.kind == KeyEventKind::Release {
            return Vec::new();
        }
        let Some(key) = self.bindings.translate(key) else {
            return Vec::new();
        };
        self.status_notice = None;
        if self.trust_prompt.is_some() {
            return Vec::new(); // the loop reads the answer itself
        }
        if self.approval.is_some() {
            return self.approval_key(key);
        }
        if !self.questions.is_empty() {
            return self.question_key(key);
        }
        if self.picker.is_some() {
            return self.picker_key(key);
        }
        if self.search.is_some() {
            return self.search_key(key);
        }
        if let Some(actions) = self.menu_key(key) {
            return actions;
        }
        let before = (self.input.clone(), self.cursor);
        let mut keep_menu_closed = false;
        let Some(key) = self.vim_key(key) else {
            if (self.input.as_str(), self.cursor) != (before.0.as_str(), before.1) {
                self.refresh_menu();
            }
            return Vec::new();
        };
        let actions = self.edit_key(key, &mut keep_menu_closed);
        if keep_menu_closed {
            self.menu = None;
        } else if (self.input.as_str(), self.cursor) != (before.0.as_str(), before.1) {
            self.menu_dismissed = false;
            self.refresh_menu();
        }
        actions
    }

    /// Keys the open menu takes: Up/Down choose, Tab completes, Enter picks, Esc closes.
    fn menu_key(&mut self, key: KeyEvent) -> Option<Vec<Action>> {
        let menu = self.menu.as_mut()?;
        let plain = key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT;
        match key.code {
            KeyCode::Up if plain => menu.step(false),
            KeyCode::Down if plain => menu.step(true),
            KeyCode::Tab if plain => return Some(self.pick(false)),
            KeyCode::Enter if key.modifiers.is_empty() => return Some(self.pick(true)),
            KeyCode::Esc => {
                self.menu = None;
                self.menu_dismissed = true;
            }
            _ => return None,
        }
        Some(Vec::new())
    }

    /// Takes the highlighted suggestion. `enter`: also run what is complete (a command that
    /// needs no argument, or a command with its argument).
    fn pick(&mut self, enter: bool) -> Vec<Action> {
        let Some(menu) = self.menu.take() else {
            return Vec::new();
        };
        let Some(item) = menu.current().cloned() else {
            return Vec::new();
        };
        match &menu.kind {
            MenuKind::Command => {
                let takes_arg = COMMANDS
                    .iter()
                    .find(|c| c.name == item.value || c.aliases.contains(&item.value.as_str()))
                    .is_some_and(|c| !c.args.is_empty())
                    || self.custom_takes_arguments(&item.value);
                // Only these wait for their argument on Enter; the others run as they are
                // (Tab still lists their arguments).
                let has_choices = matches!(
                    item.value.as_str(),
                    "/mode" | "/model" | "/thinking" | "/resume"
                ) && !self.argument_items(&item.value).is_empty();
                if enter && !(takes_arg && has_choices) && !self.custom_takes_arguments(&item.value)
                {
                    self.set_input(item.value);
                    return self.submit();
                }
                let text = if takes_arg {
                    format!("{} ", item.value)
                } else {
                    item.value
                };
                self.replace_word(menu.start, &text);
                self.menu_dismissed = false;
                self.refresh_menu();
            }
            MenuKind::Argument(_) => {
                self.replace_word(menu.start, &item.value);
                if enter {
                    return self.submit();
                }
                self.menu_dismissed = true;
            }
            MenuKind::File => {
                self.replace_word(menu.start, &format!("@{} ", item.value));
                self.menu_dismissed = true;
            }
        }
        Vec::new()
    }

    /// Replaces the input from character `start` to the end of the word at the cursor.
    fn replace_word(&mut self, start: usize, text: &str) {
        let chars: Vec<char> = self.input.chars().collect();
        let mut end = self.cursor.min(chars.len());
        while end < chars.len() && !chars[end].is_whitespace() {
            end += 1;
        }
        let start = start.min(end);
        let mut out: String = chars[..start].iter().collect();
        out.push_str(text);
        let cursor = out.chars().count();
        out.extend(&chars[end..]);
        self.input = out;
        self.cursor = cursor;
    }

    /// The choices for the argument of `command`.
    fn argument_items(&self, command: &str) -> Vec<Suggestion> {
        match command {
            "/mode" => {
                // The current mode first, so Enter on the open menu changes nothing.
                let current = mode_name(self.mode);
                let mut items: Vec<Suggestion> = MODES
                    .iter()
                    .map(|(m, d)| {
                        let d = if *m == current {
                            format!("{d}  (current)")
                        } else {
                            (*d).to_owned()
                        };
                        Suggestion::new(*m, d)
                    })
                    .collect();
                items.sort_by_key(|s| s.value != current);
                items
            }
            "/model" => self.models.clone(),
            "/thinking" => THINKING
                .iter()
                .map(|(v, d)| Suggestion::new(*v, *d))
                .collect(),
            "/resume" => self.sessions.clone(),
            "/copy" => vec![Suggestion::new("all", "the whole conversation as Markdown")],
            "/config" | "/settings" => {
                let mut items = vec![Suggestion::new(
                    "set",
                    "set a [ui] key: set ui.<key> <value>",
                )];
                items.extend(
                    [
                        "ui",
                        "agent",
                        "context",
                        "tools",
                        "server",
                        "store",
                        "providers",
                        "model",
                    ]
                    .into_iter()
                    .map(|p| Suggestion::new(p, "show only these settings")),
                );
                items
            }
            _ => Vec::new(),
        }
    }

    /// Whether the word at the cursor is an `@` mention.
    fn at_mention(&self) -> bool {
        let before: String = self.input.chars().take(self.cursor).collect();
        before
            .rsplit(char::is_whitespace)
            .next()
            .is_some_and(|w| w.starts_with('@'))
    }

    /// Opens, filters or closes the menu for the input and cursor.
    pub fn refresh_menu(&mut self) {
        self.menu = None;
        if self.menu_dismissed || self.search.is_some() || self.approval.is_some() {
            return;
        }
        let before: String = self.input.chars().take(self.cursor).collect();
        let (kind, start, items) =
            if self.settings.suggestions && before.starts_with('/') && !before.starts_with("//") {
                match before.split_once(char::is_whitespace) {
                    None => {
                        let mut items = self
                            .commands()
                            .map(|c| {
                                let detail = if c.args.is_empty() {
                                    c.about.to_owned()
                                } else {
                                    format!("{}  {}", c.args, c.about)
                                };
                                Suggestion::new(c.name, detail)
                            })
                            .collect::<Vec<_>>();
                        items.extend(self.custom_suggestions());
                        // Aliases (`/usage`) are matched only once something is typed, so the
                        // full list shows each command once.
                        if before.len() > 1 {
                            for c in self.commands() {
                                for a in c.aliases {
                                    items.push(Suggestion::new(*a, format!("same as {}", c.name)));
                                }
                            }
                        }
                        let mut found = suggest::filter(&before, items);
                        let shown: Vec<String> = found.iter().map(|s| s.value.clone()).collect();
                        found.retain(|s| {
                            s.detail
                                .strip_prefix("same as ")
                                .is_none_or(|name| !shown.iter().any(|v| v == name))
                        });
                        (MenuKind::Command, 0, found)
                    }
                    Some((name, rest)) => {
                        let arg = rest.trim_start();
                        if arg.contains(char::is_whitespace) {
                            return;
                        }
                        let start = before.chars().count() - arg.chars().count();
                        let items = suggest::filter(arg, self.argument_items(name));
                        (MenuKind::Argument(name.to_owned()), start, items)
                    }
                }
            } else if self.settings.file_suggestions && self.at_mention() {
                let word = before
                    .rsplit(char::is_whitespace)
                    .next()
                    .unwrap_or_default();
                let query = &word[1..];
                let start = before.chars().count() - word.chars().count();
                let items = suggest::filter(
                    query,
                    self.files.iter().map(|f| Suggestion::new(f.clone(), "")),
                );
                (MenuKind::File, start, items)
            } else {
                return;
            };
        if !items.is_empty() {
            self.menu = Some(Menu {
                kind,
                items,
                selected: 0,
                start,
            });
        }
    }

    /// Keys while Ctrl+R search is open: typing narrows, Ctrl+R finds an older match, Enter
    /// (or Tab, or an arrow) keeps the match in the input, Esc puts the input back.
    fn search_key(&mut self, key: KeyEvent) -> Vec<Action> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let Some(search) = &mut self.search else {
            return Vec::new();
        };
        match key.code {
            KeyCode::Char('r') if ctrl => {
                let below = search.found.unwrap_or(self.history.len());
                search.found = find_in(&self.history, &search.query, below).or(search.found);
            }
            KeyCode::Char('c' | 'g') if ctrl => return self.close_search(false),
            KeyCode::Esc => return self.close_search(false),
            KeyCode::Char(c) if !ctrl => {
                search.query.push(c);
                search.found = find_in(&self.history, &search.query, self.history.len());
            }
            KeyCode::Backspace => {
                search.query.pop();
                search.found = find_in(&self.history, &search.query, self.history.len());
            }
            _ => return self.close_search(true),
        }
        let shown = self
            .search
            .as_ref()
            .and_then(|s| s.found)
            .and_then(|i| self.history.get(i).cloned());
        if let Some(text) = shown {
            self.set_input(text);
        }
        Vec::new()
    }

    fn close_search(&mut self, keep: bool) -> Vec<Action> {
        if let Some(search) = self.search.take() {
            if keep && search.found.is_some() {
                self.cursor = self.input.chars().count();
            } else {
                self.input = search.saved.0;
                self.cursor = search.saved.1;
            }
        }
        self.history_pos = None;
        Vec::new()
    }

    #[allow(clippy::too_many_lines)] // one arm per key
    fn edit_key(&mut self, key: KeyEvent, keep_menu_closed: &mut bool) -> Vec<Action> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if !matches!(key.code, KeyCode::Char('c')) || !ctrl {
            self.ctrl_c_armed = false;
        }
        match key.code {
            KeyCode::Char('c') if ctrl => {
                if self.running {
                    return vec![Action::Interrupt];
                }
                if !self.input.is_empty() {
                    self.set_input(String::new());
                    self.pastes.clear();
                    return Vec::new();
                }
                if self.ctrl_c_armed {
                    return vec![Action::Quit];
                }
                self.ctrl_c_armed = true;
                self.status_notice = Some("press Ctrl+C again to quit".into());
                Vec::new()
            }
            KeyCode::Char('d') if ctrl && self.input.is_empty() => vec![Action::Quit],
            KeyCode::Char('o') if ctrl => {
                self.show_reasoning = !self.show_reasoning;
                Vec::new()
            }
            KeyCode::Char('r') if ctrl => {
                self.search = Some(Search {
                    query: String::new(),
                    found: None,
                    saved: (self.input.clone(), self.cursor),
                });
                *keep_menu_closed = true;
                Vec::new()
            }
            KeyCode::Char('j') if ctrl => {
                self.insert('\n');
                Vec::new()
            }
            KeyCode::Esc => {
                if self.running {
                    vec![Action::Interrupt]
                } else if self.input.is_empty() {
                    // Two quick presses can arrive as one Alt+Esc.
                    if key.modifiers.contains(KeyModifiers::ALT) && self.settings.double_esc_rewind
                    {
                        vec![Action::OpenRewind]
                    } else {
                        self.double_esc()
                    }
                } else {
                    self.set_input(String::new());
                    self.pastes.clear();
                    self.images.clear();
                    Vec::new()
                }
            }
            KeyCode::Char('t') if ctrl && self.settings.todo_panel => {
                self.todos_hidden = !self.todos_hidden;
                Vec::new()
            }
            KeyCode::Char('v') if ctrl && self.settings.paste_images => vec![Action::PasteImage],
            KeyCode::BackTab => {
                if self.settings.mode_cycle {
                    vec![Action::SetMode(self.next_mode())]
                } else {
                    Vec::new()
                }
            }
            KeyCode::Enter if key.modifiers.contains(KeyModifiers::ALT) => {
                self.insert('\n');
                Vec::new()
            }
            KeyCode::Enter
                if self.settings.multiline && key.modifiers.contains(KeyModifiers::SHIFT) =>
            {
                self.insert('\n');
                Vec::new()
            }
            KeyCode::Enter => {
                let at_end = self.cursor == self.input.chars().count();
                if self.settings.multiline && at_end && self.input.ends_with('\\') {
                    self.input.pop();
                    self.cursor -= 1;
                    self.insert('\n');
                    return Vec::new();
                }
                self.submit()
            }
            KeyCode::Char(c) if !ctrl => {
                self.insert(c);
                Vec::new()
            }
            KeyCode::Backspace => {
                if self.cursor > 0 {
                    let at = self.byte_at(self.cursor - 1);
                    self.input.remove(at);
                    self.cursor -= 1;
                }
                Vec::new()
            }
            KeyCode::Delete => {
                if self.cursor < self.input.chars().count() {
                    let at = self.byte_at(self.cursor);
                    self.input.remove(at);
                }
                Vec::new()
            }
            KeyCode::Left => {
                self.cursor = self.cursor.saturating_sub(1);
                Vec::new()
            }
            KeyCode::Right => {
                self.cursor = (self.cursor + 1).min(self.input.chars().count());
                Vec::new()
            }
            KeyCode::Home => {
                self.cursor = 0;
                Vec::new()
            }
            KeyCode::End => {
                self.cursor = self.input.chars().count();
                Vec::new()
            }
            KeyCode::Char('a') if ctrl => {
                self.cursor = 0;
                Vec::new()
            }
            KeyCode::Char('e') if ctrl => {
                self.cursor = self.input.chars().count();
                Vec::new()
            }
            KeyCode::Char('u') if ctrl => {
                self.set_input(String::new());
                self.pastes.clear();
                self.images.clear();
                Vec::new()
            }
            KeyCode::PageUp => {
                self.scroll += 10;
                Vec::new()
            }
            KeyCode::PageDown => {
                self.scroll = self.scroll.saturating_sub(10);
                Vec::new()
            }
            KeyCode::Up => {
                self.history_step(true);
                *keep_menu_closed = true;
                Vec::new()
            }
            KeyCode::Down => {
                self.history_step(false);
                *keep_menu_closed = true;
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// Pasted text goes into the input (or the edit field of the approval prompt). Line ends
    /// become `\n`; a paste of `ui.paste_collapse_lines` lines or more is shown as
    /// `[pasted N lines]` and sent in full.
    pub fn paste(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        if let Some(approval) = &mut self.approval {
            if let Some((_, buffer)) = &mut approval.editing {
                buffer.push_str(&text);
            }
            return;
        }
        if let Some(q) = self.questions.front_mut() {
            q.paste(&text);
            return;
        }
        if self.settings.paste_images && self.drop_files(&text) {
            self.menu = None;
            return;
        }
        let lines = text.trim_end_matches('\n').lines().count();
        let threshold = usize::try_from(self.settings.paste_collapse_lines).unwrap_or(usize::MAX);
        if threshold > 0 && lines >= threshold {
            let mut label = format!("[pasted {lines} lines]");
            let mut n = 2;
            while self.input.contains(&label) || self.pastes.iter().any(|(l, _)| *l == label) {
                label = format!("[pasted {lines} lines #{n}]");
                n += 1;
            }
            for c in label.chars() {
                self.insert(c);
            }
            self.pastes.push((label, text));
        } else {
            for c in text.chars() {
                self.insert(c);
            }
        }
        self.menu = None;
    }

    /// `text` with every collapsed paste put back in full.
    fn expand_pastes(&self, text: &str) -> String {
        let mut out = text.to_owned();
        for (label, full) in &self.pastes {
            out = out.replacen(label.as_str(), full, 1);
        }
        out
    }

    fn byte_at(&self, chars: usize) -> usize {
        self.input
            .char_indices()
            .nth(chars)
            .map_or(self.input.len(), |(i, _)| i)
    }

    /// Types `c` at the cursor.
    pub(crate) fn insert_char(&mut self, c: char) {
        self.insert(c);
    }

    fn insert(&mut self, c: char) {
        let at = self.byte_at(self.cursor);
        self.input.insert(at, c);
        self.cursor += 1;
    }

    fn set_input(&mut self, text: String) {
        self.cursor = text.chars().count();
        self.input = text;
    }

    fn history_step(&mut self, back: bool) {
        if self.history.is_empty() {
            return;
        }
        let pos = match (self.history_pos, back) {
            (None, true) => Some(self.history.len() - 1),
            (Some(p), true) => Some(p.saturating_sub(1)),
            (Some(p), false) if p + 1 < self.history.len() => Some(p + 1),
            (None | Some(_), false) => None,
        };
        self.history_pos = pos;
        let text = pos.map(|p| self.history[p].clone()).unwrap_or_default();
        self.set_input(text);
    }

    fn remember(&mut self, text: &str) {
        self.history_pos = None;
        if self.history.last().is_some_and(|l| l == text) {
            return;
        }
        self.history.push(text.to_owned());
        let cap = usize::try_from(self.settings.history_size).unwrap_or(usize::MAX);
        let extra = self.history.len().saturating_sub(cap.max(1));
        self.history.drain(..extra);
        self.history_dirty = true;
    }

    fn submit(&mut self) -> Vec<Action> {
        let typed = self.input.trim().to_owned();
        if typed.is_empty() {
            return Vec::new();
        }
        let text = self.expand_pastes(&typed).trim().to_owned();
        self.pastes.clear();
        self.menu = None;
        self.menu_dismissed = false;
        self.remember(&text);
        self.set_input(String::new());
        self.scroll = 0;
        if let Some(vim) = &mut self.vim {
            vim.reset();
        }
        let images = self.take_images(&text);
        if self.settings.memory_shortcut
            && let Some(note) = super::memory_line::note(&text)
        {
            return vec![Action::AddMemory(note.to_owned())];
        }
        if self.settings.shell_mode
            && let Some(command) = text.strip_prefix('!')
        {
            let command = command.trim();
            if command.is_empty() {
                self.error("type a command after !, e.g. !git status");
                return Vec::new();
            }
            return vec![Action::Shell(command.to_owned())];
        }
        if text.starts_with('/') && !text.starts_with("//") {
            return match Slash::parse(&text) {
                Ok(Slash::Help) => {
                    self.help();
                    Vec::new()
                }
                Ok(Slash::Quit) => vec![Action::Quit],
                Ok(cmd)
                    if command_switch(&self.settings, cmd.name()).is_some_and(|(on, _)| !on) =>
                {
                    let key = command_switch(&self.settings, cmd.name()).map_or("", |(_, k)| k);
                    self.error(format!("{} is turned off (ui.{key})", cmd.name()));
                    Vec::new()
                }
                Ok(cmd) => vec![Action::Command(cmd)],
                Err(_) if self.is_custom_command(&text) => vec![Action::Send(text)],
                Err(message) => {
                    self.error(message);
                    Vec::new()
                }
            };
        }
        if images.is_empty() {
            vec![Action::Send(text)]
        } else {
            vec![Action::SendWith(text, images)]
        }
    }

    #[allow(clippy::too_many_lines)] // one arm per answer key
    fn approval_key(&mut self, key: KeyEvent) -> Vec<Action> {
        let Some(approval) = &mut self.approval else {
            return Vec::new();
        };
        if let Some((kind, buffer)) = &mut approval.editing {
            match key.code {
                KeyCode::Esc => approval.editing = None,
                KeyCode::Enter if !key.modifiers.contains(KeyModifiers::ALT) => {
                    let (kind, buffer) = (*kind, buffer.clone());
                    return self.finish_edit(kind, buffer);
                }
                KeyCode::Enter => buffer.push('\n'),
                KeyCode::Backspace => {
                    buffer.pop();
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    buffer.push(c);
                }
                KeyCode::Char('u') => buffer.clear(),
                _ => {}
            }
            return Vec::new();
        }
        let rules = approval.request.prompt.suggested_rules.clone();
        // Keys typed into the input just as the question opened (the user was writing a
        // message) are not answers: an answer counts once the keyboard was quiet for
        // `ui.approval_key_delay_ms`. Every key that comes too soon restarts the wait.
        let delay = std::time::Duration::from_millis(self.settings.approval_key_delay_ms);
        let answers = matches!(key.code, KeyCode::Char(_) | KeyCode::Esc | KeyCode::Enter)
            && !key.modifiers.contains(KeyModifiers::CONTROL);
        if answers && approval.quiet_since.elapsed() < delay {
            approval.quiet_since = Instant::now();
            approval.hint = Some(EARLY_KEY_HINT.into());
            return Vec::new();
        }
        // Answer letters count only unmodified (Shift is fine): Ctrl+A, Ctrl+E, ... are line
        // editing habits and must not approve anything.
        let plain = !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        match key.code {
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                vec![Action::Interrupt]
            }
            KeyCode::Char(_) if !plain => Vec::new(),
            KeyCode::Enter => {
                // Enter never approves: it is what a user presses after typing, or what a
                // paste ends with.
                approval.hint = Some(ANSWER_HINT.into());
                Vec::new()
            }
            KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown => {
                approval.scroll = match key.code {
                    KeyCode::Up => approval.scroll.saturating_sub(1),
                    KeyCode::Down => approval.scroll.saturating_add(1),
                    KeyCode::PageUp => approval.scroll.saturating_sub(10),
                    _ => approval.scroll.saturating_add(10),
                };
                Vec::new()
            }
            KeyCode::Char('y' | 'Y') => self.answer(ApprovalDecision::AllowOnce),
            KeyCode::Char('s' | 'S') if !rules.is_empty() => self.answer_rules(&rules, false),
            KeyCode::Char('a' | 'A') if !rules.is_empty() => self.answer_rules(&rules, true),
            KeyCode::Char('n' | 'N') => self.answer(ApprovalDecision::Deny { note: None }),
            KeyCode::Esc => {
                // Esc stops the agent, as everywhere else: the call is denied and the turn
                // interrupted.
                let mut actions = self.answer(ApprovalDecision::Deny { note: None });
                actions.push(Action::Interrupt);
                actions
            }
            KeyCode::Char('d' | 'D') => {
                approval.editing = Some((EditKind::Note, String::new()));
                Vec::new()
            }
            KeyCode::Char('e' | 'E') => {
                let start = match (&approval.request.prompt.detail, &approval.input) {
                    (ApprovalDetail::Command { command, .. }, _) => {
                        Some((EditKind::Command, command.clone()))
                    }
                    (_, Some(input)) => Some((
                        EditKind::Json,
                        serde_json::to_string(input).unwrap_or_default(),
                    )),
                    _ => None,
                };
                approval.editing = start;
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn finish_edit(&mut self, kind: EditKind, buffer: String) -> Vec<Action> {
        let Some(approval) = &mut self.approval else {
            return Vec::new();
        };
        match kind {
            EditKind::Note => self.answer(ApprovalDecision::Deny {
                note: Some(buffer.trim().to_owned()).filter(|n| !n.is_empty()),
            }),
            EditKind::Command => {
                let mut input = approval
                    .input
                    .clone()
                    .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
                if let Value::Object(map) = &mut input {
                    map.insert("command".into(), Value::String(buffer));
                }
                self.answer(ApprovalDecision::EditThenAllow { input })
            }
            EditKind::Json => match serde_json::from_str::<Value>(&buffer) {
                Ok(input) if input.is_object() => {
                    self.answer(ApprovalDecision::EditThenAllow { input })
                }
                Ok(_) => {
                    approval.error = Some("the input must be a JSON object".into());
                    Vec::new()
                }
                Err(e) => {
                    approval.error = Some(format!("not JSON: {e}"));
                    Vec::new()
                }
            },
        }
    }

    fn answer_rules(&mut self, rules: &[String], always: bool) -> Vec<Action> {
        let Some(first) = rules.first().cloned() else {
            return Vec::new();
        };
        let always = always && !self.always_session_only;
        let decision = if always {
            ApprovalDecision::AllowAlways { rule: first }
        } else {
            ApprovalDecision::AllowSession { rule: first }
        };
        let (request, input) = match &self.approval {
            Some(a) => (a.request.clone(), a.input.clone().unwrap_or(Value::Null)),
            None => return Vec::new(),
        };
        let mut actions = self.answer(decision);
        if rules.len() > 1 {
            actions.push(Action::RecordRules {
                request: Box::new(request),
                input,
                rules: rules[1..].to_vec(),
                always,
            });
        }
        actions
    }

    fn answer(&mut self, decision: ApprovalDecision) -> Vec<Action> {
        if let Some(mut approval) = self.approval.take()
            && let Some(reply) = approval.reply.take()
        {
            let _ = reply.send(decision);
        }
        Vec::new()
    }
}

/// The name of a mode as `/mode` takes it.
pub fn mode_name(mode: PermissionMode) -> &'static str {
    mode.as_str()
}

/// The newest entry of `history` below index `below` that contains `query` (any case).
fn find_in(history: &[String], query: &str, below: usize) -> Option<usize> {
    let q = query.to_lowercase();
    history[..below.min(history.len())]
        .iter()
        .rposition(|h| h.to_lowercase().contains(&q))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::assert_is_empty)]

    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn typed(app: &mut App, text: &str) {
        for c in text.chars() {
            app.on_key(key(KeyCode::Char(c)));
        }
    }

    #[test]
    fn slash_commands_parse() {
        for (text, want) in [
            ("/help", Ok(Slash::Help)),
            ("/clear", Ok(Slash::Clear)),
            ("/compact", Ok(Slash::Compact(None))),
            (
                "/compact keep the API notes",
                Ok(Slash::Compact(Some("keep the API notes".into()))),
            ),
            ("/mode plan", Ok(Slash::Mode(Some("plan".into())))),
            ("/model", Ok(Slash::Model(None))),
            (
                "/model manthan/m",
                Ok(Slash::Model(Some("manthan/m".into()))),
            ),
            ("/permissions", Ok(Slash::Permissions(None))),
            (
                "/permissions remove 3",
                Ok(Slash::Permissions(Some("remove 3".into()))),
            ),
            ("/resume", Ok(Slash::Resume(None))),
            ("/exit", Ok(Slash::Quit)),
        ] {
            assert_eq!(Slash::parse(text), want, "{text}");
        }
        assert!(Slash::parse("/nope").is_err());
    }

    #[test]
    fn typing_and_sending() {
        let mut app = App::new("p".into(), true, false);
        typed(&mut app, "hi there");
        app.on_key(key(KeyCode::Left));
        app.on_key(key(KeyCode::Backspace));
        assert_eq!(app.input, "hi thee");
        let actions = app.on_key(key(KeyCode::Enter));
        assert_eq!(actions, vec![Action::Send("hi thee".into())]);
        assert!(app.input.is_empty());
        app.on_key(key(KeyCode::Up));
        assert_eq!(app.input, "hi thee");
        typed(&mut app, "/compact now");
        app.set_input("/compact now".into());
        assert_eq!(
            app.on_key(key(KeyCode::Enter)),
            vec![Action::Command(Slash::Compact(Some("now".into())))]
        );
    }

    #[test]
    fn shift_tab_cycles_modes() {
        let mut app = App::new("p".into(), true, false);
        let mut seen = Vec::new();
        for _ in 0..3 {
            let actions = app.on_key(key(KeyCode::BackTab));
            let [Action::SetMode(mode)] = actions.as_slice() else {
                panic!("{actions:?}")
            };
            seen.push(*mode);
            app.mode = *mode;
        }
        assert_eq!(
            seen,
            vec![
                PermissionMode::AcceptEdits,
                PermissionMode::Plan,
                PermissionMode::Default
            ]
        );
    }

    /// A failed turn whose error item already showed the message shows it once, not twice;
    /// a different turn error is still shown.
    #[test]
    fn a_failed_turn_shows_its_error_once() {
        use manthan_agent_protocol::{
            AgentError, AgentErrorCode, Item, ItemId, ThreadId, TurnId, UnixMillis, Usage,
        };
        let thread_id = ThreadId::new_v7();
        let turn_id = TurnId::new_v7();
        let envelope = |seq, event| EventEnvelope {
            thread_id,
            seq,
            at: UnixMillis(0),
            event,
        };
        let failed = |message: &str| AgentError {
            code: AgentErrorCode::ProviderInvalidRequest,
            message: message.into(),
        };
        let completed = |seq, message: &str| {
            envelope(
                seq,
                Event::TurnCompleted {
                    turn_id,
                    status: TurnStatus::Failed,
                    usage: Usage::default(),
                    error: Some(failed(message)),
                },
            )
        };
        let mut app = App::new("p".into(), true, false);
        app.on_event(&envelope(
            0,
            Event::ItemCompleted {
                item: Item {
                    id: ItemId::new_v7(),
                    turn_id,
                    created_at: UnixMillis(0),
                    kind: ItemKind::Error {
                        error: failed("unknown model"),
                    },
                },
            },
        ));
        app.on_event(&completed(1, "unknown model"));
        let errors = |app: &App| {
            app.blocks
                .iter()
                .filter(|b| matches!(b, Block::Error(_)))
                .count()
        };
        assert_eq!(errors(&app), 1);
        app.on_event(&completed(2, "something else"));
        assert_eq!(errors(&app), 2);
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    fn open_ask(app: &mut App, rules: &[&str]) -> oneshot::Receiver<ApprovalDecision> {
        use manthan_agent_protocol::{
            ApprovalId, ApprovalPrompt, PermissionTarget, ThreadId, ToolCallId, ToolKind, TurnId,
        };
        let (reply, answer) = oneshot::channel();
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
                    summary: "npm test".into(),
                    reason: "commands need approval".into(),
                    detail: ApprovalDetail::Command {
                        command: "npm test".into(),
                        cwd: "/w".into(),
                    },
                    suggested_rules: rules.iter().map(|r| (*r).to_owned()).collect(),
                },
            },
            reply,
        });
        age_prompt(app);
        answer
    }

    /// The question has been open a while (its answer keys count).
    fn age_prompt(app: &mut App) {
        if let Some(a) = &mut app.approval {
            a.quiet_since = Instant::now()
                .checked_sub(std::time::Duration::from_secs(5))
                .unwrap_or_else(Instant::now);
        }
    }

    /// Enter (and modified letters such as Ctrl+A or Ctrl+Y, which are line-editing
    /// habits) never answer an approval; they leave it open and say which key does.
    #[test]
    fn only_a_plain_y_approves_once() {
        for stray in [
            key(KeyCode::Enter),
            KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT),
            ctrl('y'),
            ctrl('a'),
            ctrl('s'),
            ctrl('e'),
            ctrl('d'),
            KeyEvent::new(KeyCode::Char('y'), KeyModifiers::ALT),
        ] {
            let mut app = App::new("p".into(), true, false);
            let mut answer = open_ask(&mut app, &["Bash(npm test:*)"]);
            assert!(app.on_key(stray).is_empty(), "{stray:?}");
            assert!(app.approval.is_some(), "{stray:?} closed the prompt");
            assert!(
                answer.try_recv().is_err(),
                "{stray:?} answered the approval"
            );
            let approval = app.approval.as_ref().unwrap();
            assert!(approval.editing.is_none(), "{stray:?} opened an editor");
            if stray.code == KeyCode::Enter {
                assert_eq!(
                    approval.hint.as_deref(),
                    Some("press y to allow, n to deny"),
                    "{stray:?}"
                );
            }
        }
        let mut app = App::new("p".into(), true, false);
        let mut answer = open_ask(&mut app, &[]);
        app.on_key(key(KeyCode::Char('y')));
        assert!(app.approval.is_none());
        assert_eq!(answer.try_recv().unwrap(), ApprovalDecision::AllowOnce);
    }

    /// The trust prompt takes only a plain y as yes; Ctrl+C and Esc are "don't trust".
    #[test]
    fn trust_prompt_keys() {
        for (event, want) in [
            (key(KeyCode::Char('y')), Some(true)),
            (key(KeyCode::Char('Y')), Some(true)),
            (key(KeyCode::Char('n')), Some(false)),
            (key(KeyCode::Esc), Some(false)),
            (ctrl('c'), Some(false)),
            (ctrl('d'), Some(false)),
            (ctrl('y'), None),
            (key(KeyCode::Enter), None),
            (key(KeyCode::Char('x')), None),
        ] {
            assert_eq!(trust_answer(&event), want, "{event:?}");
        }
    }

    /// In a folder that is not trusted, [a] is a session approval (the local settings file
    /// would not be loaded next time), and so are the extra rules.
    #[test]
    fn always_is_session_only_in_an_untrusted_folder() {
        let mut app = App::new("p".into(), true, false);
        app.always_session_only = true;
        let mut answer = open_ask(&mut app, &["Bash(npm test:*)", "Bash(ls:*)"]);
        let actions = app.on_key(key(KeyCode::Char('a')));
        assert_eq!(
            answer.try_recv().unwrap(),
            ApprovalDecision::AllowSession {
                rule: "Bash(npm test:*)".into()
            }
        );
        let [Action::RecordRules { rules, always, .. }] = actions.as_slice() else {
            panic!("{actions:?}")
        };
        assert_eq!(rules, &vec!["Bash(ls:*)".to_owned()]);
        assert!(!always);

        let mut app = App::new("p".into(), true, false);
        let mut answer = open_ask(&mut app, &["Bash(npm test:*)"]);
        app.on_key(key(KeyCode::Char('a')));
        assert_eq!(
            answer.try_recv().unwrap(),
            ApprovalDecision::AllowAlways {
                rule: "Bash(npm test:*)".into()
            }
        );
    }

    #[test]
    fn esc_interrupts_only_while_running() {
        let mut app = App::new("p".into(), true, false);
        typed(&mut app, "draft");
        assert!(app.on_key(key(KeyCode::Esc)).is_empty());
        assert!(app.input.is_empty());
        app.running = true;
        assert_eq!(app.on_key(key(KeyCode::Esc)), vec![Action::Interrupt]);
    }

    fn with(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    fn menu_values(app: &App) -> Vec<String> {
        app.menu
            .as_ref()
            .map(|m| m.items.iter().map(|s| s.value.clone()).collect())
            .unwrap_or_default()
    }

    /// `/` opens the commands menu, filtered as you type; Up/Down move, Tab completes, Esc
    /// closes until the input changes, Enter runs a command that needs no argument.
    #[test]
    fn slash_menu_filters_and_keys() {
        let mut app = App::new("p".into(), true, false);
        typed(&mut app, "/");
        assert_eq!(menu_values(&app).len(), COMMANDS.len());
        typed(&mut app, "con");
        assert_eq!(menu_values(&app), ["/context", "/config"]);
        app.on_key(key(KeyCode::Down));
        assert_eq!(app.menu.as_ref().unwrap().selected, 1);
        app.on_key(key(KeyCode::Down));
        assert_eq!(app.menu.as_ref().unwrap().selected, 0, "wraps");
        app.on_key(key(KeyCode::Up));
        assert_eq!(app.menu.as_ref().unwrap().selected, 1);
        app.on_key(key(KeyCode::Up));
        assert!(app.on_key(key(KeyCode::Tab)).is_empty());
        assert_eq!(app.input, "/context");
        assert_eq!(
            app.on_key(key(KeyCode::Enter)),
            vec![Action::Command(Slash::Context)]
        );
        assert!(app.input.is_empty() && app.menu.is_none());

        // Tab on a command that takes an argument adds the space.
        typed(&mut app, "/comp");
        app.on_key(key(KeyCode::Tab));
        assert_eq!(app.input, "/compact ");
        assert!(app.menu.is_none(), "no suggestions for free text");
        app.on_key(ctrl('u'));

        // Esc closes the menu and keeps the input; typing opens it again.
        typed(&mut app, "/he");
        assert!(app.menu.is_some());
        assert!(app.on_key(key(KeyCode::Esc)).is_empty());
        assert!(app.menu.is_none());
        assert_eq!(app.input, "/he");
        typed(&mut app, "l");
        assert_eq!(menu_values(&app), ["/help"]);
        assert!(app.on_key(key(KeyCode::Enter)).is_empty());
        assert!(matches!(app.blocks.last(), Some(Block::Panel { title, .. }) if title == "Help"));

        typed(&mut app, "/cl");
        assert_eq!(
            app.on_key(key(KeyCode::Enter)),
            vec![Action::Command(Slash::Clear)]
        );

        // No match: no menu, Enter sends as typed (an unknown command is an error).
        typed(&mut app, "/zz");
        assert!(app.menu.is_none());
        assert!(app.on_key(key(KeyCode::Enter)).is_empty());
        assert!(matches!(app.blocks.last(), Some(Block::Error(_))));

        // Switched off: no menu.
        let mut app = App::new("p".into(), true, false);
        app.settings.suggestions = false;
        typed(&mut app, "/");
        assert!(app.menu.is_none());
    }

    /// After `/mode `, `/model ` and `/resume ` the menu lists the arguments (current first);
    /// Enter picks one and runs the command.
    #[test]
    fn argument_suggestions() {
        let mut app = App::new("p".into(), true, false);
        app.mode = PermissionMode::Plan;
        typed(&mut app, "/mode ");
        assert_eq!(
            menu_values(&app),
            ["plan", "default", "accept-edits", "auto", "bypass"]
        );
        typed(&mut app, "acc");
        assert_eq!(
            app.on_key(key(KeyCode::Enter)),
            vec![Action::Command(Slash::Mode(Some("accept-edits".into())))]
        );

        // Without a model list yet, /model + Enter runs (lists them).
        typed(&mut app, "/model");
        assert_eq!(
            app.on_key(key(KeyCode::Enter)),
            vec![Action::Command(Slash::Model(None))]
        );
        app.set_models(vec![
            Suggestion::new("srv/small", "(current)"),
            Suggestion::new("srv/large", ""),
        ]);
        typed(&mut app, "/model");
        assert!(app.on_key(key(KeyCode::Enter)).is_empty());
        assert_eq!(app.input, "/model ");
        assert_eq!(menu_values(&app), ["srv/small", "srv/large"]);
        typed(&mut app, "lar");
        app.on_key(key(KeyCode::Tab));
        assert_eq!(app.input, "/model srv/large");
        assert_eq!(
            app.on_key(key(KeyCode::Enter)),
            vec![Action::Command(Slash::Model(Some("srv/large".into())))]
        );

        app.set_sessions(vec![Suggestion::new("thr_1", "fix the parser")]);
        typed(&mut app, "/resume ");
        let menu = app.menu.as_ref().unwrap();
        assert_eq!(menu.items[0].detail, "fix the parser");
        assert_eq!(
            app.on_key(key(KeyCode::Enter)),
            vec![Action::Command(Slash::Resume(Some("thr_1".into())))]
        );
    }

    /// `@` anywhere suggests files; Tab or Enter inserts the path and does not send.
    #[test]
    fn file_mentions_complete() {
        let mut app = App::new("p".into(), true, false);
        typed(&mut app, "look at @");
        assert!(app.menu.is_none(), "no files indexed yet");
        app.add_files(vec![
            "src/main.rs".into(),
            "README.md".into(),
            "src/lib.rs".into(),
        ]);
        assert_eq!(
            menu_values(&app).len(),
            3,
            "the menu opens when files arrive"
        );
        typed(&mut app, "mai");
        assert_eq!(menu_values(&app), ["src/main.rs"]);
        assert!(app.on_key(key(KeyCode::Enter)).is_empty());
        assert_eq!(app.input, "look at @src/main.rs ");
        assert!(app.menu.is_none());
        typed(&mut app, "and @read");
        app.on_key(key(KeyCode::Tab));
        assert_eq!(app.input, "look at @src/main.rs and @README.md ");
        assert_eq!(
            app.on_key(key(KeyCode::Enter)),
            vec![Action::Send("look at @src/main.rs and @README.md".into())]
        );
        let mut app = App::new("p".into(), true, false);
        app.settings.file_suggestions = false;
        app.add_files(vec!["a.rs".into()]);
        typed(&mut app, "@a");
        assert!(app.menu.is_none());
    }

    /// Shift+Tab never reaches bypass, even when bypass is allowed, and leaves it for default.
    #[test]
    fn shift_tab_skips_bypass_and_can_be_off() {
        let mut app = App::new("p".into(), true, false);
        app.modes.push(PermissionMode::Bypass);
        let mut seen = Vec::new();
        for _ in 0..4 {
            let actions = app.on_key(key(KeyCode::BackTab));
            let [Action::SetMode(mode)] = actions.as_slice() else {
                panic!("{actions:?}")
            };
            seen.push(*mode);
            app.mode = *mode;
        }
        assert!(!seen.contains(&PermissionMode::Bypass), "{seen:?}");
        assert!(!seen.contains(&PermissionMode::Auto), "{seen:?}");
        app.mode = PermissionMode::Bypass;
        assert_eq!(app.next_mode(), PermissionMode::Default);
        // Auto joins the cycle after plan once it may be chosen.
        app.modes.push(PermissionMode::Auto);
        app.mode = PermissionMode::Plan;
        assert_eq!(app.next_mode(), PermissionMode::Auto);
        app.mode = PermissionMode::Auto;
        assert_eq!(app.next_mode(), PermissionMode::Default);
        app.settings.mode_cycle = false;
        assert!(app.on_key(key(KeyCode::BackTab)).is_empty());
    }

    /// Sent lines are remembered (capped, without repeats) and marked for saving; Ctrl+R
    /// finds the newest match, Ctrl+R again an older one, Enter keeps it, Esc restores.
    #[test]
    fn history_and_reverse_search() {
        let mut app = App::new("p".into(), true, false);
        app.settings.history_size = 3;
        app.set_history(vec!["cargo build".into(), "git status".into()]);
        for line in ["cargo test", "cargo test", "fix the bug"] {
            typed(&mut app, line);
            app.on_key(key(KeyCode::Enter));
        }
        assert!(app.history_dirty);
        assert_eq!(app.history(), ["git status", "cargo test", "fix the bug"]);

        typed(&mut app, "draft");
        app.on_key(ctrl('r'));
        assert!(app.search.is_some());
        typed(&mut app, "T");
        assert_eq!(app.input, "fix the bug", "newest match, any case");
        typed(&mut app, "es");
        assert_eq!(app.input, "cargo test");
        app.on_key(ctrl('r'));
        assert_eq!(app.input, "cargo test", "no older match keeps the last");
        app.on_key(key(KeyCode::Esc));
        assert!(app.search.is_none());
        assert_eq!(app.input, "draft");

        app.on_key(ctrl('r'));
        typed(&mut app, "git");
        app.on_key(key(KeyCode::Enter));
        assert!(app.search.is_none());
        assert_eq!(app.input, "git status");
        assert_eq!(app.cursor, "git status".len());

        // The saved file round-trips what the app remembers.
        let dir = std::env::temp_dir().join(format!(
            "manthan-cli-app-history-{}-{}",
            std::process::id(),
            crate::files::now_ms()
        ));
        let file = dir.join("h.jsonl");
        super::super::history::save(&file, app.history(), 3).unwrap();
        let mut again = App::new("p".into(), true, false);
        again.set_history(super::super::history::load(&file, 3));
        again.on_key(key(KeyCode::Up));
        assert_eq!(again.input, "fix the bug");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Shift+Enter, Alt+Enter, Ctrl+J and a trailing backslash add a line; Enter sends all.
    #[test]
    fn multi_line_input() {
        let mut app = App::new("p".into(), true, false);
        typed(&mut app, "one");
        app.on_key(with(KeyCode::Enter, KeyModifiers::SHIFT));
        typed(&mut app, "two\\");
        app.on_key(key(KeyCode::Enter));
        typed(&mut app, "three");
        app.on_key(with(KeyCode::Enter, KeyModifiers::ALT));
        typed(&mut app, "four");
        assert_eq!(app.input, "one\ntwo\nthree\nfour");
        assert_eq!(
            app.on_key(key(KeyCode::Enter)),
            vec![Action::Send("one\ntwo\nthree\nfour".into())]
        );
        app.settings.multiline = false;
        typed(&mut app, "a\\");
        assert_eq!(
            app.on_key(key(KeyCode::Enter)),
            vec![Action::Send("a\\".into())]
        );
        typed(&mut app, "b");
        app.on_key(with(KeyCode::Enter, KeyModifiers::SHIFT));
        assert!(
            app.input.is_empty(),
            "Shift+Enter sends when multi-line is off"
        );
    }

    /// A big paste shows as one placeholder and is sent in full; a small one goes in as is,
    /// with line ends normalised.
    #[test]
    fn large_pastes_collapse() {
        let mut app = App::new("p".into(), true, false);
        let big: String = (1..=12)
            .map(|i| ["line ", &i.to_string(), "\r\n"].concat())
            .collect();
        typed(&mut app, "explain ");
        app.paste(&big);
        assert_eq!(app.input, "explain [pasted 12 lines]");
        app.paste(&big);
        assert_eq!(app.input, "explain [pasted 12 lines][pasted 12 lines #2]");
        let full = big.replace("\r\n", "\n");
        assert_eq!(
            app.on_key(key(KeyCode::Enter)),
            vec![Action::Send(
                format!("explain {full}{full}").trim().to_owned()
            )]
        );
        app.paste("a\r\nb");
        assert_eq!(app.input, "a\nb");
        app.on_key(ctrl('u'));
        app.settings.paste_collapse_lines = 0;
        app.paste(&big);
        assert_eq!(app.input, full);
    }

    /// `!command` becomes a shell action (run with the permission checks by the loop); with
    /// shell mode off it is an ordinary message.
    #[test]
    fn bang_runs_a_shell_command() {
        let mut app = App::new("p".into(), true, false);
        typed(&mut app, "! git status ");
        assert_eq!(
            app.on_key(key(KeyCode::Enter)),
            vec![Action::Shell("git status".into())]
        );
        typed(&mut app, "!");
        assert!(app.on_key(key(KeyCode::Enter)).is_empty());
        assert!(matches!(app.blocks.last(), Some(Block::Error(_))));
        app.settings.shell_mode = false;
        typed(&mut app, "!ls");
        assert_eq!(
            app.on_key(key(KeyCode::Enter)),
            vec![Action::Send("!ls".into())]
        );
    }

    /// `/init` and `/context` parse, and say so when switched off.
    #[test]
    fn init_and_context_commands() {
        assert_eq!(Slash::parse("/init"), Ok(Slash::Init));
        assert_eq!(Slash::parse("/context"), Ok(Slash::Context));
        let mut app = App::new("p".into(), true, false);
        app.settings.init_command = false;
        typed(&mut app, "/");
        assert!(!menu_values(&app).contains(&"/init".to_owned()));
        app.on_key(ctrl('u'));
        typed(&mut app, "/init");
        assert!(app.on_key(key(KeyCode::Enter)).is_empty());
        assert!(
            matches!(app.blocks.last(), Some(Block::Error(e)) if e.contains("ui.init_command"))
        );
    }

    /// Every new command and alias parses; each listed command parses to itself.
    #[test]
    fn new_commands_and_aliases_parse() {
        let cases = [
            ("/status", Slash::Status),
            ("/cost", Slash::Cost),
            ("/usage", Slash::Cost),
            ("/doctor", Slash::Doctor),
            ("/config", Slash::Config(None)),
            ("/settings ui", Slash::Config(Some("ui".into()))),
            (
                "/config set ui.multiline false",
                Slash::Config(Some("set ui.multiline false".into())),
            ),
            ("/export", Slash::Export(None)),
            ("/export notes.md", Slash::Export(Some("notes.md".into()))),
            ("/copy", Slash::Copy(None)),
            ("/copy all", Slash::Copy(Some("all".into()))),
            ("/diff", Slash::Diff),
            ("/review", Slash::Review(None)),
            (
                "/review main..HEAD",
                Slash::Review(Some("main..HEAD".into())),
            ),
            ("/memory", Slash::Memory),
            (
                "/rename fix the parser",
                Slash::Rename(Some("fix the parser".into())),
            ),
            ("/login", Slash::Login(None)),
            ("/logout", Slash::Logout),
            ("/version", Slash::Version),
            ("/release-notes", Slash::ReleaseNotes),
            ("/terminal-setup", Slash::TerminalSetup),
            ("/bug", Slash::Bug),
            ("/reset", Slash::Clear),
            ("/?", Slash::Help),
            ("/exit", Slash::Quit),
        ];
        for (text, want) in cases {
            assert_eq!(Slash::parse(text), Ok(want), "{text}");
        }
        for c in COMMANDS {
            let parsed = Slash::parse(c.name).unwrap();
            assert_eq!(parsed.name(), c.name);
            for a in c.aliases {
                assert_eq!(Slash::parse(a).unwrap().name(), c.name, "{a}");
            }
        }
    }

    /// `/help` lists the commands by group, the aliases, and the planned line; a command that
    /// is switched off is neither listed nor run.
    #[test]
    fn help_groups_and_switches() {
        let mut app = App::new("p".into(), true, false);
        app.help();
        let Some(Block::Panel { lines, .. }) = app.blocks.last() else {
            panic!("no help")
        };
        let text = lines.join("\n");
        for heading in [
            "Session",
            "Model and mode",
            "Project",
            "Account",
            "Help",
            "Keys",
        ] {
            assert!(lines.iter().any(|l| l == heading), "{heading}: {text}");
        }
        for c in COMMANDS {
            assert!(text.contains(c.name), "{}", c.name);
        }
        assert!(text.contains("(also /usage)"), "{text}");
        assert!(!text.contains("planned"), "{text}");
        assert!(!text.contains("Esc Esc"), "switched off: {text}");
        app.settings.double_esc_rewind = true;
        app.help();
        let Some(Block::Panel { lines, .. }) = app.blocks.last() else {
            panic!("no help")
        };
        assert!(lines.iter().any(|l| l.contains("Esc Esc")));

        app.settings.doctor_command = false;
        app.settings.login_command = false;
        typed(&mut app, "/");
        let values = menu_values(&app);
        assert!(!values.contains(&"/doctor".to_owned()));
        assert!(!values.contains(&"/logout".to_owned()));
        assert!(values.contains(&"/status".to_owned()));
        app.on_key(ctrl('u'));
        typed(&mut app, "/logout");
        assert!(app.on_key(key(KeyCode::Enter)).is_empty());
        assert!(
            matches!(app.blocks.last(), Some(Block::Error(e)) if e.contains("ui.login_command")),
            "{:?}",
            app.blocks.last()
        );
    }

    /// The menu lists every command and scrolls with the highlight; aliases appear when typed;
    /// Enter on `/copy` runs it (its argument is optional).
    #[test]
    fn menu_scrolls_and_offers_aliases() {
        let mut app = App::new("p".into(), true, false);
        typed(&mut app, "/");
        let menu = app.menu.as_ref().unwrap();
        assert_eq!(menu.items.len(), COMMANDS.len());
        assert!(COMMANDS.len() > suggest::VISIBLE);
        assert_eq!(menu.first_visible(), 0);
        for _ in 0..COMMANDS.len() - 1 {
            app.on_key(key(KeyCode::Down));
        }
        let menu = app.menu.as_ref().unwrap();
        assert_eq!(menu.selected, COMMANDS.len() - 1);
        assert_eq!(menu.first_visible(), COMMANDS.len() - suggest::VISIBLE);
        app.on_key(key(KeyCode::Down));
        assert_eq!(
            app.menu.as_ref().unwrap().first_visible(),
            0,
            "wraps to the top"
        );
        app.on_key(ctrl('u'));

        typed(&mut app, "/us");
        assert_eq!(menu_values(&app), ["/usage"]);
        assert_eq!(
            app.on_key(key(KeyCode::Enter)),
            vec![Action::Command(Slash::Cost)]
        );
        typed(&mut app, "/res");
        assert!(menu_values(&app).contains(&"/reset".to_owned()));
        app.on_key(ctrl('u'));

        typed(&mut app, "/copy");
        assert_eq!(
            app.on_key(key(KeyCode::Enter)),
            vec![Action::Command(Slash::Copy(None))]
        );
        typed(&mut app, "/copy ");
        assert_eq!(menu_values(&app), ["all"]);
    }

    fn event(event: Event) -> EventEnvelope {
        use manthan_agent_protocol::{ThreadId, UnixMillis};
        EventEnvelope {
            thread_id: ThreadId::new_v7(),
            seq: 0,
            at: UnixMillis(0),
            event,
        }
    }

    fn completed(status: TurnStatus) -> Event {
        Event::TurnCompleted {
            turn_id: manthan_agent_protocol::TurnId::new_v7(),
            status,
            usage: Usage::default(),
            error: None,
        }
    }

    /// `/mode` typed in full and Enter is `/mode`, not the longer `/model` listed first.
    #[test]
    fn a_command_typed_in_full_is_picked_over_longer_ones() {
        let mut app = App::new("p".into(), true, false);
        typed(&mut app, "/mode");
        assert_eq!(
            app.menu
                .as_ref()
                .and_then(Menu::current)
                .map(|s| s.value.as_str()),
            Some("/mode")
        );
        app.on_key(key(KeyCode::Enter));
        // `/mode` waits for its argument with the modes listed.
        assert_eq!(app.input, "/mode ");
        assert!(matches!(
            app.menu.as_ref().map(|m| &m.kind),
            Some(MenuKind::Argument(c)) if c == "/mode"
        ));
        app.set_input(String::new());
        typed(&mut app, "/mod");
        assert_eq!(
            app.menu
                .as_ref()
                .and_then(Menu::current)
                .map(|s| s.value.as_str()),
            Some("/model")
        );
    }

    /// Keys that come as a question opens are not answers; once the keyboard was quiet they
    /// are. Every early key restarts the wait.
    #[test]
    fn early_keys_do_not_answer_a_question() {
        let mut app = App::new("p".into(), true, false);
        app.settings.approval_key_delay_ms = 10_000;
        let mut answer = open_ask(&mut app, &["Bash(npm test:*)"]);
        // Opened just now (`open_ask` aged it; make it new again).
        app.approval.as_mut().unwrap().quiet_since = Instant::now();
        for c in ['s', 'a', 'y', 'n'] {
            assert!(app.on_key(key(KeyCode::Char(c))).is_empty());
        }
        assert!(app.on_key(key(KeyCode::Esc)).is_empty());
        assert!(answer.try_recv().is_err(), "nothing was answered");
        let approval = app.approval.as_ref().unwrap();
        assert_eq!(approval.hint.as_deref(), Some(EARLY_KEY_HINT));
        // Ctrl+C still interrupts at once.
        assert_eq!(app.on_key(ctrl('c')), vec![Action::Interrupt]);
        // After the quiet time the answer counts.
        app.settings.approval_key_delay_ms = 0;
        app.on_key(key(KeyCode::Char('n')));
        assert_eq!(
            answer.try_recv().unwrap(),
            ApprovalDecision::Deny { note: None }
        );
    }

    /// Esc on a question denies the call and interrupts the turn.
    #[test]
    fn esc_on_a_question_denies_and_interrupts() {
        let mut app = App::new("p".into(), true, false);
        let mut answer = open_ask(&mut app, &[]);
        assert_eq!(app.on_key(key(KeyCode::Esc)), vec![Action::Interrupt]);
        assert_eq!(
            answer.try_recv().unwrap(),
            ApprovalDecision::Deny { note: None }
        );
        assert!(app.approval.is_none());
    }

    /// The Ctrl+C reminder lives in the status line until the next key, not in the
    /// conversation.
    #[test]
    fn the_ctrl_c_reminder_is_a_status_note() {
        let mut app = App::new("p".into(), true, false);
        assert!(app.on_key(ctrl('c')).is_empty());
        assert_eq!(
            app.status_notice.as_deref(),
            Some("press Ctrl+C again to quit")
        );
        assert!(app.blocks.is_empty());
        assert_eq!(app.on_key(ctrl('c')), vec![Action::Quit]);
        app.on_key(ctrl('c'));
        app.on_key(key(KeyCode::Char('x')));
        assert_eq!(app.status_notice, None);
    }

    /// The meter shows the size after a summary, and nothing after `/clear` until the next
    /// turn reports it (it kept showing the old size).
    #[test]
    fn the_context_meter_follows_compaction_and_clear() {
        use manthan_agent_protocol::{ContextSummary, Item, ItemId, UnixMillis};
        let mut app = App::new("p".into(), true, false);
        app.context = Some(ContextUsage {
            used_tokens: 6000,
            limit_tokens: 8000,
            exact: true,
        });
        app.on_event(&event(Event::Compacted {
            tokens_before: 6000,
            tokens_after: 2000,
        }));
        let context = app.context.unwrap();
        assert_eq!((context.used_tokens, context.exact), (2000, false));
        let summary = ContextSummary {
            text: String::new(),
            replaces_through: ItemId::new_v7(),
            tokens_before: 2000,
            tokens_after: 0,
        };
        app.on_event(&event(Event::ItemCompleted {
            item: Item {
                id: ItemId::new_v7(),
                turn_id: manthan_agent_protocol::TurnId::new_v7(),
                created_at: UnixMillis(0),
                kind: ItemKind::ContextSummary(summary),
            },
        }));
        assert_eq!(app.context, None);
    }

    /// A resumed session's meter starts where the session left it (it was empty until the
    /// first turn reported): the last turn's context, then summaries after it.
    #[test]
    fn a_resumed_session_fills_the_context_meter() {
        use manthan_agent_protocol::{ContextSummary, Item, ItemId, TurnId, UnixMillis};
        let turn = |used: Option<u64>| TranscriptEntry::TurnCompleted {
            turn_id: TurnId::new_v7(),
            status: TurnStatus::Completed,
            usage: Usage::default(),
            error: None,
            context: used.map(|used_tokens| ContextUsage {
                used_tokens,
                limit_tokens: 8000,
                exact: true,
            }),
            at: UnixMillis(0),
        };
        let summary = |text: &str, after: u64| TranscriptEntry::Item {
            item: Item {
                id: ItemId::new_v7(),
                turn_id: TurnId::new_v7(),
                created_at: UnixMillis(0),
                kind: ItemKind::ContextSummary(ContextSummary {
                    text: text.into(),
                    replaces_through: ItemId::new_v7(),
                    tokens_before: 0,
                    tokens_after: after,
                }),
            },
        };
        let used = |entries: &[TranscriptEntry]| {
            resumed_context(entries).map(|c| (c.used_tokens, c.limit_tokens, c.exact))
        };
        assert_eq!(used(&[]), None);
        assert_eq!(used(&[turn(Some(3000))]), Some((3000, 8000, true)));
        // A turn that reported nothing (a failed call, `/compact` itself) keeps the last.
        assert_eq!(
            used(&[turn(Some(3000)), turn(None)]),
            Some((3000, 8000, true))
        );
        assert_eq!(
            used(&[turn(Some(6000)), summary("## Goal", 1500), turn(None)]),
            Some((1500, 8000, false))
        );
        assert_eq!(used(&[turn(Some(6000)), summary("", 0)]), None);
        assert_eq!(
            used(&[turn(Some(6000)), summary("", 0), turn(Some(900))]),
            Some((900, 8000, true))
        );

        let mut app = App::new("p".into(), true, false);
        app.resume(&[turn(Some(3000))]);
        let line =
            super::super::render::status_line(&app, &super::super::theme::Theme::new(false), 200);
        assert!(line.to_string().contains("ctx 37% 3.0k/8.0k"), "{line}");
    }

    /// A turn with nothing in it says so; one with an answer does not.
    #[test]
    fn an_empty_answer_gets_a_notice() {
        let mut app = App::new("p".into(), true, false);
        app.blocks.push(Block::User("hi".into()));
        app.on_event(&event(completed(TurnStatus::Completed)));
        assert_eq!(
            app.blocks.last(),
            Some(&Block::Notice("the model sent an empty answer".into()))
        );
        app.blocks.push(Block::User("again".into()));
        app.blocks.push(Block::Assistant {
            id: ItemId::new_v7(),
            text: "an answer".into(),
        });
        app.on_event(&event(completed(TurnStatus::Completed)));
        assert!(matches!(app.blocks.last(), Some(Block::Assistant { .. })));
        // Interrupted turns say "interrupted", not "empty".
        app.blocks.push(Block::User("third".into()));
        app.on_event(&event(completed(TurnStatus::Interrupted)));
        assert_eq!(
            app.blocks.last(),
            Some(&Block::Notice("interrupted".into()))
        );
    }
}
