//! The TUI's state and its reactions to agent events and keys. Pure (no I/O): keys turn into
//! [`Action`]s that the loop in [`super::run`] carries out, so the whole UI can be driven in
//! tests with ratatui's `TestBackend`.

use std::collections::HashMap;
use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use manthan_agent_protocol::{
    ApprovalDecision, ApprovalDetail, ApprovalRequest, ContextUsage, Event, EventEnvelope, Item,
    ItemDelta, ItemId, ItemKind, ModelRef, PermissionMode, ThreadId, TodoItem, TurnStatus, Usage,
};
use serde_json::Value;
use tokio::sync::oneshot;

use super::format::{call_diff, tool_summary};
use crate::approval::PendingAsk;

/// One entry of the transcript view.
#[derive(Debug, Clone, PartialEq)]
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
    /// Visible reasoning.
    Reasoning {
        /// Item.
        id: ItemId,
        /// Text so far.
        text: String,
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
}

/// A tool call in the view.
#[derive(Debug, Clone, PartialEq)]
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
}

/// What the approval prompt says after a key that does not answer it (Enter).
pub const ANSWER_HINT: &str = "press y to allow, n to deny";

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
    /// `/help`.
    Help,
    /// `/clear`.
    Clear,
    /// `/compact [instructions]`.
    Compact(Option<String>),
    /// `/mode [mode]`.
    Mode(Option<String>),
    /// `/model [provider/model]`.
    Model(Option<String>),
    /// `/permissions`.
    Permissions,
    /// `/resume [thread id]`.
    Resume(Option<String>),
    /// `/quit`, `/exit`.
    Quit,
}

/// The commands `/help` lists.
pub const COMMANDS: &[(&str, &str)] = &[
    ("/help", "this list"),
    (
        "/clear",
        "forget the conversation (the transcript stays on disk)",
    ),
    ("/compact [instructions]", "summarise older turns now"),
    (
        "/mode [plan|default|accept-edits|bypass]",
        "show or set the permission mode",
    ),
    ("/model [provider/model]", "list models or switch"),
    (
        "/permissions",
        "list the active rules and where they come from",
    ),
    (
        "/resume [thread id]",
        "list this project's sessions or resume one",
    ),
    ("/quit", "leave (also Ctrl-D)"),
];

/// Keys `/help` lists.
pub const KEYS: &[(&str, &str)] = &[
    (
        "Enter",
        "send (while the agent works: add to the running turn)",
    ),
    ("Alt+Enter, Ctrl+J", "new line"),
    ("Esc", "interrupt the agent / clear the input"),
    ("Shift+Tab", "next permission mode"),
    ("PgUp / PgDn", "scroll"),
    ("Up / Down", "input history"),
    ("Ctrl+C", "interrupt, clear, then quit"),
];

impl Slash {
    /// Parses `/name args`. `Err` holds a message for unknown commands.
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        let (name, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        let arg = Some(rest.trim().to_owned()).filter(|a| !a.is_empty());
        Ok(match name {
            "/help" | "/?" => Self::Help,
            "/clear" => Self::Clear,
            "/compact" => Self::Compact(arg),
            "/mode" => Self::Mode(arg),
            "/model" => Self::Model(arg),
            "/permissions" => Self::Permissions,
            "/resume" => Self::Resume(arg),
            "/quit" | "/exit" => Self::Quit,
            other => return Err(format!("unknown command {other}; /help lists them")),
        })
    }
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
    /// Modes Shift+Tab cycles through.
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
    /// Building the agent.
    pub starting: bool,
    /// Project root shown in the header.
    pub project: String,
    /// Tool inputs by call id (for edit-then-allow and diffs).
    call_inputs: HashMap<String, Value>,
    ctrl_c_armed: bool,
}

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
            starting: true,
            project,
            call_inputs: HashMap::new(),
            ctrl_c_armed: false,
        }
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

    /// Shows the `/help` panel.
    pub fn help(&mut self) {
        let mut lines: Vec<String> = COMMANDS
            .iter()
            .map(|(c, d)| format!("{c:<42} {d}"))
            .collect();
        lines.push(String::new());
        lines.extend(KEYS.iter().map(|(k, d)| format!("{k:<42} {d}")));
        lines.push(String::new());
        lines.push("Mention a file with @path. Approvals: y once, s session, a always, n deny, d deny with a note, e edit then allow.".into());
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
        });
        self.scroll = 0;
    }

    /// Drops the prompt when the agent stopped waiting (interrupt).
    pub fn tick(&mut self) {
        if self
            .approval
            .as_ref()
            .is_some_and(|a| a.reply.as_ref().is_none_or(oneshot::Sender::is_closed))
        {
            self.approval = None;
        }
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

    /// Applies one agent event.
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
            }
            Event::ItemStarted { item } => self.item_started(item),
            Event::ItemDelta { item_id, delta } => self.delta(*item_id, delta),
            Event::ItemCompleted { item } => self.item_completed(item),
            Event::TodosUpdated { todos } => self.todos.clone_from(todos),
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
            } => self.notice(format!(
                "context compacted: {} → {} tokens",
                super::format::tokens(*tokens_before),
                super::format::tokens(*tokens_after)
            )),
            Event::ModeChanged { mode } => {
                self.mode = *mode;
            }
            Event::ModelChanged { model } => {
                self.model = Some(model.clone());
                self.notice(format!("model: {}", crate::config::model_label(model)));
            }
            Event::Warning { message } => {
                self.blocks.push(Block::Warning(message.clone()));
            }
            Event::TurnCompleted { status, error, .. } => {
                self.running = false;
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
                    TurnStatus::Completed | TurnStatus::InProgress => {}
                }
            }
            _ => {}
        }
    }

    fn find_text(&mut self, item_id: ItemId) -> Option<&mut String> {
        self.blocks.iter_mut().rev().find_map(|b| match b {
            Block::Assistant { id, text } | Block::Reasoning { id, text } if *id == item_id => {
                Some(text)
            }
            _ => None,
        })
    }

    fn tool_mut(&mut self, call_id: &str) -> Option<&mut ToolBlock> {
        self.blocks.iter_mut().rev().find_map(|b| match b {
            Block::Tool(t) if t.call_id == call_id => Some(t),
            _ => None,
        })
    }

    fn item_started(&mut self, item: &Item) {
        match &item.kind {
            ItemKind::AssistantText { text } => self.blocks.push(Block::Assistant {
                id: item.id,
                text: text.clone(),
            }),
            ItemKind::Reasoning { text, .. } => self.blocks.push(Block::Reasoning {
                id: item.id,
                text: text.clone(),
            }),
            _ => {}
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

    fn item_completed(&mut self, item: &Item) {
        match &item.kind {
            ItemKind::UserMessage { content } => {
                let text = content
                    .iter()
                    .map(|c| match c {
                        manthan_agent_protocol::UserContent::Text { text } => text.clone(),
                        manthan_agent_protocol::UserContent::Mention { path } => {
                            format!("@{}", path.display())
                        }
                        _ => String::new(),
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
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
                    });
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
                    self.notice("conversation cleared");
                } else {
                    self.notice("older turns summarised");
                }
            }
            _ => {}
        }
    }

    /// The next mode for Shift+Tab.
    pub fn next_mode(&self) -> PermissionMode {
        let i = self.modes.iter().position(|m| *m == self.mode);
        let next = i.map_or(0, |i| (i + 1) % self.modes.len().max(1));
        self.modes.get(next).copied().unwrap_or(self.mode)
    }

    /// Reacts to a key.
    #[allow(clippy::too_many_lines)] // one arm per key
    pub fn on_key(&mut self, key: KeyEvent) -> Vec<Action> {
        if key.kind == KeyEventKind::Release {
            return Vec::new();
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if self.trust_prompt.is_some() {
            return Vec::new(); // the loop reads the answer itself
        }
        if self.approval.is_some() {
            return self.approval_key(key);
        }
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
                    return Vec::new();
                }
                if self.ctrl_c_armed {
                    return vec![Action::Quit];
                }
                self.ctrl_c_armed = true;
                self.notice("press Ctrl+C again to quit");
                Vec::new()
            }
            KeyCode::Char('d') if ctrl && self.input.is_empty() => vec![Action::Quit],
            KeyCode::Char('j') if ctrl => {
                self.insert('\n');
                Vec::new()
            }
            KeyCode::Esc => {
                if self.running {
                    vec![Action::Interrupt]
                } else {
                    self.set_input(String::new());
                    Vec::new()
                }
            }
            KeyCode::BackTab => vec![Action::SetMode(self.next_mode())],
            KeyCode::Enter if key.modifiers.contains(KeyModifiers::ALT) => {
                self.insert('\n');
                Vec::new()
            }
            KeyCode::Enter => self.submit(),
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
                Vec::new()
            }
            KeyCode::Down => {
                self.history_step(false);
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// Pasted text goes into the input (or the edit field of the approval prompt).
    pub fn paste(&mut self, text: &str) {
        if let Some(approval) = &mut self.approval {
            if let Some((_, buffer)) = &mut approval.editing {
                buffer.push_str(text);
            }
            return;
        }
        for c in text.chars() {
            self.insert(if c == '\r' { '\n' } else { c });
        }
    }

    fn byte_at(&self, chars: usize) -> usize {
        self.input
            .char_indices()
            .nth(chars)
            .map_or(self.input.len(), |(i, _)| i)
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

    fn submit(&mut self) -> Vec<Action> {
        let text = self.input.trim().to_owned();
        if text.is_empty() {
            return Vec::new();
        }
        self.history.push(text.clone());
        self.history_pos = None;
        self.set_input(String::new());
        self.scroll = 0;
        if text.starts_with('/') && !text.starts_with("//") {
            return match Slash::parse(&text) {
                Ok(Slash::Help) => {
                    self.help();
                    Vec::new()
                }
                Ok(Slash::Quit) => vec![Action::Quit],
                Ok(cmd) => vec![Action::Command(cmd)],
                Err(message) => {
                    self.error(message);
                    Vec::new()
                }
            };
        }
        vec![Action::Send(text)]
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
            KeyCode::Char('n' | 'N') | KeyCode::Esc => {
                self.answer(ApprovalDecision::Deny { note: None })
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
            ("/permissions", Ok(Slash::Permissions)),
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
        answer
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
}
