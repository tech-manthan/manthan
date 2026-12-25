//! The interactive TUI (ratatui + crossterm).
//!
//! Startup draws the first frame before anything slow happens (opening `sessions.db`,
//! building HTTP clients): config is read, the terminal is set up, a frame is drawn, and only
//! then is the agent built. `manthan --exit-after-first-frame` prints the time to that frame.

pub mod app;
pub mod format;
pub mod history;
pub mod markdown;
pub mod render;
pub mod shell;
pub mod suggest;
pub mod theme;
pub mod wrap;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::Event as TermEvent;
use futures::StreamExt;
use futures::stream::BoxStream;
use manthan_agent_core::{Agent, ThreadHandle};
use manthan_agent_protocol::{
    ApprovalDecision, EventEnvelope, Op, PermissionMode, ThreadId, UnixMillis, UserContent,
    UserInput,
};
use manthan_permissions::{ApprovalUi, CliRules, PermissionRequest, RuleEffect, RuleSource};
use manthan_providers::ModelProvider;
use manthan_store::{ManthanHome, ProjectKey, TranscriptEntry, TranscriptStore};
use ratatui::Terminal;
use ratatui::backend::Backend;
use tokio::sync::mpsc;

use self::app::{Action, App, Slash};
use self::shell::{Shell, ShellOutcome};
use self::suggest::Suggestion;
use crate::approval::ChannelApprovalUi;
use crate::config::{model_label, parse_model_ref};
use crate::project::Project;
use crate::runtime::{Runtime, RuntimeSpec};
use crate::{CliError, flags, sessions, trust};

/// Which session to open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resume {
    /// A new session.
    New,
    /// The project's most recent session.
    Latest,
    /// This session.
    Id(ThreadId),
}

/// Everything the TUI needs to build the agent.
pub struct TuiOptions {
    /// The Manthan home.
    pub home: ManthanHome,
    /// Loaded config.
    pub config: manthan_agent_core::AgentConfig,
    /// The project.
    pub project: Project,
    /// `--allow`, `--deny`, `--mode`.
    pub cli_rules: CliRules,
    /// `--model`.
    pub model: Option<manthan_agent_protocol::ModelRef>,
    /// `MANTHAN_CLI_ALLOW_BYPASS=1`.
    pub allow_bypass: bool,
    /// `--trust-project`: trust without asking.
    pub trust_project: bool,
    /// Session to open.
    pub resume: Resume,
    /// Providers instead of the configured ones (tests).
    pub providers: Option<std::collections::BTreeMap<String, Arc<dyn ModelProvider>>>,
    /// Colours (config `ui.color` and `NO_COLOR`).
    pub color: bool,
}

/// What the loop ended with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TuiExit {
    /// The session, for "resume with".
    pub thread: Option<ThreadId>,
}

/// Runs the TUI in the real terminal. `started` is when the process started (for the
/// first-frame measurement); with `exit_after_first_frame` it draws one frame and returns.
pub async fn run(
    options: TuiOptions,
    started: Instant,
    exit_after_first_frame: bool,
) -> Result<TuiExit, CliError> {
    let mut terminal = ratatui::try_init().map_err(CliError::Terminal)?;
    let _ = crossterm::execute!(std::io::stdout(), crossterm::event::EnableBracketedPaste);
    // ratatui's panic hook leaves raw mode and the alternate screen; bracketed paste and the
    // keyboard mode must go too, or the shell gets `^[[200~` around every paste after a panic.
    let restore_terminal = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        pop_keyboard_mode();
        let _ = crossterm::execute!(std::io::stdout(), crossterm::event::DisableBracketedPaste);
        restore_terminal(info);
    }));
    let mut app = App::new(
        options.project.root.display().to_string(),
        options.config.ui.show_reasoning,
        options.color,
    );
    app.settings = options.config.ui.clone();
    let multiline = options.config.ui.multiline;
    let drawn = terminal.draw(|f| render::draw(f, &app));
    let first_frame = started.elapsed();
    if let Err(e) = drawn {
        restore();
        return Err(CliError::Terminal(e));
    }
    if exit_after_first_frame {
        restore();
        eprintln!(
            "first frame after {:.1} ms",
            first_frame.as_secs_f64() * 1000.0
        );
        return Ok(TuiExit { thread: None });
    }
    // After the first frame (the terminal is asked, which can take a moment).
    // Terminals that can tell Shift+Enter from Enter (the kitty keyboard protocol) report it
    // once asked to; others send a plain Enter, and `\` before Enter or Alt+Enter is used.
    if multiline && crossterm::terminal::supports_keyboard_enhancement().unwrap_or(false) {
        let pushed = crossterm::execute!(
            std::io::stdout(),
            crossterm::event::PushKeyboardEnhancementFlags(
                crossterm::event::KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
            )
        );
        KEYBOARD_MODE_PUSHED.store(pushed.is_ok(), std::sync::atomic::Ordering::SeqCst);
    }
    let (tx, rx) = mpsc::unbounded_channel();
    std::thread::spawn(move || {
        while let Ok(event) = crossterm::event::read() {
            if tx.send(event).is_err() {
                break;
            }
        }
    });
    let result = run_loop(&mut terminal, &mut app, options, rx).await;
    restore();
    result
}

/// The keyboard mode was changed (and must be put back on exit).
static KEYBOARD_MODE_PUSHED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

fn pop_keyboard_mode() {
    if KEYBOARD_MODE_PUSHED.swap(false, std::sync::atomic::Ordering::SeqCst) {
        let _ = crossterm::execute!(
            std::io::stdout(),
            crossterm::event::PopKeyboardEnhancementFlags
        );
    }
}

fn restore() {
    pop_keyboard_mode();
    let _ = crossterm::execute!(std::io::stdout(), crossterm::event::DisableBracketedPaste);
    ratatui::restore();
}

fn draw<B: Backend>(terminal: &mut Terminal<B>, app: &App) -> Result<(), CliError> {
    terminal
        .draw(|f| render::draw(f, app))
        .map(|_| ())
        .map_err(|e| CliError::Terminal(std::io::Error::other(e.to_string())))
}

struct Session {
    runtime: Runtime,
    thread: Option<Arc<dyn ThreadHandle>>,
    events: Option<BoxStream<'static, EventEnvelope>>,
    /// Runs `!` commands (when `ui.shell_mode` is on).
    shell: Option<Shell>,
    /// Output of `!` commands, sent to the model with the next message.
    shell_context: Vec<String>,
    /// `!` commands run so far (for their ids).
    shell_count: usize,
    /// Where finished `!` commands report.
    background: mpsc::UnboundedSender<Background>,
}

/// Results of work done off the input loop.
#[derive(Debug)]
pub enum Background {
    /// Files found for `@` suggestions.
    Files(Vec<String>),
    /// Models the providers list.
    Models(Vec<Suggestion>),
    /// Recent sessions.
    Sessions(Vec<Suggestion>),
    /// A `!` command finished.
    Shell {
        /// Its id (the tool block).
        id: String,
        /// The command.
        command: String,
        /// What it came to.
        outcome: ShellOutcome,
    },
}

impl Session {
    async fn open(&mut self, app: &mut App, resume: Option<ThreadId>) -> Result<(), CliError> {
        let options = self.runtime.thread_options()?;
        if let Some(old) = self.thread.take() {
            let _ = old.shutdown().await;
        }
        self.events = None;
        let thread = match resume {
            Some(id) => {
                let entries = self.runtime.transcripts.load(id).await?;
                let items: Vec<_> = entries
                    .into_iter()
                    .filter_map(|e| match e {
                        TranscriptEntry::Item { item } => Some(item),
                        _ => None,
                    })
                    .collect();
                app.blocks.clear();
                app.replay(&items);
                app.notice(format!("resumed {id}"));
                self.runtime.agent.resume_thread(id, options).await?
            }
            None => self.runtime.agent.start_thread(options).await?,
        };
        self.events = Some(thread.subscribe());
        app.thread = Some(thread.id());
        self.thread = Some(thread);
        Ok(())
    }

    async fn submit(&mut self, app: &mut App, op: Op) {
        if self.thread.is_none()
            && let Err(e) = self.open(app, None).await
        {
            app.error(e.to_string());
            return;
        }
        if let Some(thread) = &self.thread
            && let Err(e) = thread.submit(op).await
        {
            app.error(e.message);
        }
    }
}

/// The input as a message: the text, plus a mention for every `@path` word.
pub fn user_input(text: &str) -> UserInput {
    user_input_with(text, Vec::new())
}

/// The input as a message after `context` (output of `!` commands, each its own text part,
/// which the transcript view does not repeat under the message).
pub fn user_input_with(text: &str, shell_output: Vec<String>) -> UserInput {
    let mut content: Vec<UserContent> = shell_output
        .into_iter()
        .map(|text| UserContent::Text { text })
        .collect();
    content.push(UserContent::Text {
        text: text.to_owned(),
    });
    for word in text.split_whitespace() {
        if let Some(path) = word.strip_prefix('@') {
            let path = path.trim_end_matches([',', '.', ';', ':', ')', '!', '?']);
            if !path.is_empty() {
                content.push(UserContent::Mention { path: path.into() });
            }
        }
    }
    UserInput { content }
}

/// The loop over terminal input, agent events and approval questions, generic over the
/// backend so tests drive it with `TestBackend` and scripted keys.
#[allow(clippy::too_many_lines)] // trust prompt, build, then the select loop
pub async fn run_loop<B: Backend>(
    terminal: &mut Terminal<B>,
    app: &mut App,
    options: TuiOptions,
    mut input: mpsc::UnboundedReceiver<TermEvent>,
) -> Result<TuiExit, CliError> {
    let root = options.project.root.clone();
    let home_root = options.home.root().to_path_buf();
    app.settings = options.config.ui.clone();
    let (background_tx, mut background) = mpsc::unbounded_channel();
    let history_file = history::path(&options.home, &root);
    let history_cap = usize::try_from(options.config.ui.history_size).unwrap_or(usize::MAX);
    if options.config.ui.save_history {
        app.set_history(history::load(&history_file, history_cap));
    }
    if options.config.ui.file_suggestions {
        let cwd = options.project.cwd.clone();
        let limit = usize::try_from(options.config.ui.file_index_limit).unwrap_or(usize::MAX);
        let sensitive = options.config.tools.search_skip_sensitive;
        let tx = background_tx.clone();
        std::thread::spawn(move || {
            suggest::index_files(&cwd, limit, sensitive, |batch| {
                let _ = tx.send(Background::Files(batch));
            });
        });
    }
    let mut trusted = options.trust_project;
    if !trusted {
        match trust::state(&home_root, &root)? {
            trust::TrustState::Unknown => {
                app.trust_prompt = Some(root.clone());
                draw(terminal, app)?;
                trusted = loop {
                    match input.recv().await {
                        Some(TermEvent::Key(k)) => {
                            if let Some(answer) = app::trust_answer(&k) {
                                break answer;
                            }
                        }
                        Some(_) => {}
                        None => return Ok(TuiExit { thread: None }),
                    }
                };
                trust::decide(&home_root, &root, trusted)?;
                app.trust_prompt = None;
                if !trusted {
                    app.notice("project settings not trusted: they can only tighten permissions");
                }
            }
            state => trusted = state.trusted(),
        }
    }
    app.always_session_only = !trusted;

    let (ui, mut asks) = ChannelApprovalUi::new();
    let ui: Arc<dyn ApprovalUi> = Arc::new(ui);
    let server = options.config.server.url.clone();
    let refresh = options.config.server.flags_refresh_secs;
    let built = Runtime::build(RuntimeSpec {
        home: options.home,
        config: options.config,
        project: options.project,
        cli_rules: options.cli_rules,
        model: options.model,
        trust_project: trusted,
        allow_bypass: options.allow_bypass,
        approvals: Arc::clone(&ui),
        providers: options.providers,
    })
    .await;
    app.starting = false;
    let mut session = match built {
        Ok(runtime) => {
            flags::refresh_in_background(&home_root, server, refresh);
            app.modes = runtime.modes();
            app.mode = runtime.permissions.mode();
            app.model.clone_from(&runtime.model);
            for w in &runtime.warnings {
                app.blocks.push(app::Block::Warning(w.clone()));
            }
            let shell = app.settings.shell_mode.then(|| Shell {
                tool: Arc::new(manthan_tools::bash::BashTool::new()),
                id: ThreadId::new_v7(),
                permissions: Arc::clone(&runtime.permissions),
                approvals: Arc::clone(&ui),
                config: Arc::new(manthan_agent_core::setup::effective_tools_config(
                    &runtime.config,
                )),
                project_root: runtime.project.root.clone(),
                cwd: runtime.project.cwd.clone(),
                spill_dir: runtime
                    .home
                    .outputs_dir(&ProjectKey::for_root(&runtime.project.root))
                    .join("shell"),
            });
            if app.settings.suggestions {
                suggestions_in_background(&runtime, app, background_tx.clone());
            }
            Some(Session {
                runtime,
                thread: None,
                events: None,
                shell,
                shell_context: Vec::new(),
                shell_count: 0,
                background: background_tx.clone(),
            })
        }
        Err(e) => {
            app.error(e.to_string());
            None
        }
    };
    if let Some(s) = &mut session {
        let resume = match &options.resume {
            Resume::New => Ok(None),
            Resume::Id(id) => Ok(Some(*id)),
            Resume::Latest => latest(&s.runtime).await,
        };
        let opened = match resume {
            Ok(id) => s.open(app, id).await,
            Err(e) => Err(e),
        };
        if let Err(e) = opened {
            app.error(e.to_string());
        }
    }

    let mut tick = tokio::time::interval(Duration::from_millis(200));
    loop {
        draw(terminal, app)?;
        let events = async {
            match session.as_mut().and_then(|s| s.events.as_mut()) {
                Some(events) => events.next().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            envelope = events => {
                match envelope {
                    Some(envelope) => app.on_event(&envelope),
                    None => if let Some(s) = &mut session { s.events = None },
                }
            }
            ask = asks.recv() => {
                if let Some(ask) = ask {
                    app.ask(ask);
                }
            }
            event = input.recv() => {
                let Some(event) = event else { break };
                let actions = match event {
                    TermEvent::Key(key) => app.on_key(key),
                    TermEvent::Paste(text) => { app.paste(&text); Vec::new() }
                    _ => Vec::new(),
                };
                let mut quit = false;
                for action in actions {
                    if action == Action::Quit {
                        quit = true;
                        break;
                    }
                    match &mut session {
                        Some(s) => perform(s, app, action).await,
                        None => app.error("the agent could not start; /quit and fix the problem above"),
                    }
                }
                if quit { break; }
            }
            done = background.recv() => {
                if let Some(done) = done {
                    on_background(app, session.as_mut(), done);
                }
            }
            _ = tick.tick() => app.tick(),
        }
        if app.history_dirty {
            app.history_dirty = false;
            if app.settings.save_history
                && let Err(e) = history::save(&history_file, app.history(), history_cap)
            {
                tracing::warn!("could not save the input history: {e}");
            }
        }
    }
    if let Some(shell) = session.as_ref().and_then(|s| s.shell.clone()) {
        shell.close().await;
    }
    let thread = match &mut session {
        Some(s) => match s.thread.take() {
            Some(t) => {
                let id = t.id();
                let _ = t.shutdown().await;
                Some(id)
            }
            None => None,
        },
        None => None,
    };
    Ok(TuiExit { thread })
}

async fn latest(runtime: &Runtime) -> Result<Option<ThreadId>, CliError> {
    let key = ProjectKey::for_root(&runtime.project.root);
    let list = sessions::list(&*runtime.sessions, Some(key), 1).await?;
    match list.first() {
        Some(meta) => Ok(Some(meta.id)),
        None => Err(CliError::Config(
            "no earlier session in this project".into(),
        )),
    }
}

fn parse_mode(text: &str) -> Option<PermissionMode> {
    serde_json::from_value(serde_json::Value::String(text.trim().to_owned())).ok()
}

async fn perform(s: &mut Session, app: &mut App, action: Action) {
    match action {
        Action::Send(text) => {
            let context = std::mem::take(&mut s.shell_context);
            s.submit(
                app,
                Op::StartTurn {
                    input: user_input_with(&text, context),
                },
            )
            .await;
        }
        Action::Shell(command) => run_shell(s, app, command),
        Action::Interrupt => {
            if let Some(thread) = &s.thread {
                let _ = thread.submit(Op::Interrupt).await;
            }
        }
        Action::SetMode(mode) => set_mode(s, app, mode).await,
        Action::RecordRules {
            request,
            input,
            rules,
            always,
        } => {
            let req = PermissionRequest {
                tool: request.prompt.tool.clone(),
                kind: request.prompt.kind,
                target: request.prompt.target.clone(),
                input,
                project_root: s.runtime.project.root.clone(),
            };
            for rule in rules {
                let decision = if always {
                    ApprovalDecision::AllowAlways { rule }
                } else {
                    ApprovalDecision::AllowSession { rule }
                };
                if let Err(e) = s.runtime.permissions.record(&req, &decision) {
                    app.error(e.to_string());
                }
            }
        }
        Action::Command(cmd) => command(s, app, cmd).await,
        Action::Quit => {}
    }
}

async fn set_mode(s: &mut Session, app: &mut App, mode: PermissionMode) {
    match &s.thread {
        Some(thread) => {
            if let Err(e) = thread.submit(Op::SetMode { mode }).await {
                app.error(e.message);
            }
        }
        None => match s.runtime.permissions.set_mode(mode) {
            Ok(()) => app.mode = mode,
            Err(e) => app.error(e.to_string()),
        },
    }
}

#[allow(clippy::too_many_lines)] // one arm per slash command
async fn command(s: &mut Session, app: &mut App, cmd: Slash) {
    match cmd {
        Slash::Help => app.help(),
        Slash::Quit => {}
        Slash::Clear => s.submit(app, Op::Clear).await,
        Slash::Compact(instructions) => s.submit(app, Op::Compact { instructions }).await,
        Slash::Mode(None) => {
            let modes: Vec<String> = s
                .runtime
                .modes()
                .iter()
                .map(|m| {
                    let name = serde_json::to_value(m)
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_owned))
                        .unwrap_or_default();
                    if *m == app.mode {
                        format!("{name}  (current)")
                    } else {
                        name
                    }
                })
                .collect();
            app.panel(
                "Modes (Shift+Tab cycles default, accept-edits, plan; bypass needs MANTHAN_CLI_ALLOW_BYPASS=1 and /mode bypass)",
                modes,
            );
        }
        Slash::Mode(Some(name)) => match parse_mode(&name) {
            Some(mode) => set_mode(s, app, mode).await,
            None => app.error(format!(
                "unknown mode {name}; use plan, default, accept-edits or bypass"
            )),
        },
        Slash::Model(None) => {
            let mut lines = Vec::new();
            for (name, provider) in &s.runtime.providers {
                match provider.list_models().await {
                    Ok(models) => {
                        for m in models {
                            let label = format!("{name}/{}", m.id);
                            let current = app
                                .model
                                .as_ref()
                                .is_some_and(|c| c.provider == *name && c.model == m.id);
                            lines.push(if current {
                                format!("{label}  (current)")
                            } else {
                                label
                            });
                        }
                    }
                    Err(e) => lines.push(format!("{name}: {e}")),
                }
            }
            if lines.is_empty() {
                lines.push("no providers configured (run `manthan login`)".into());
            }
            lines.push(String::new());
            lines.push("Switch with /model <provider>/<model>.".into());
            app.panel("Models", lines);
        }
        Slash::Model(Some(text)) => {
            let model = match parse_model_ref(&text) {
                Ok(m) => m,
                Err(e) => return app.error(e.to_string()),
            };
            if let Err(e) = s.runtime.check_model(&model) {
                return app.error(e.to_string());
            }
            s.runtime.model = Some(model.clone());
            if let Some(thread) = &s.thread {
                if let Err(e) = thread.submit(Op::SetModel { model }).await {
                    app.error(e.message);
                }
            } else {
                app.model = Some(model.clone());
                app.notice(format!("model: {}", model_label(&model)));
            }
        }
        Slash::Init => {
            s.submit(
                app,
                Op::StartTurn {
                    input: user_input(app::INIT_PROMPT),
                },
            )
            .await;
        }
        Slash::Context => context_panel(s, app).await,
        Slash::Permissions => {
            let mut lines: Vec<String> = s
                .runtime
                .permissions
                .rules()
                .iter()
                .map(|r| {
                    let effect = match r.effect {
                        RuleEffect::Allow => "allow",
                        RuleEffect::Ask => "ask",
                        RuleEffect::Deny => "deny",
                    };
                    let source = match r.source {
                        RuleSource::Builtin => "built in",
                        RuleSource::Org => "server policy",
                        RuleSource::User => "~/.manthan/settings.json",
                        RuleSource::Project => ".manthan/settings.json",
                        RuleSource::Local => ".manthan/settings.local.json",
                        RuleSource::CliFlag => "command line",
                        RuleSource::Session => "this session",
                    };
                    format!("{effect:<5}  {:<40}  {source}", r.pattern)
                })
                .collect();
            if lines.is_empty() {
                lines.push("no rules".into());
            }
            lines.insert(0, format!("mode: {:?}", app.mode).to_lowercase());
            app.panel("Permissions", lines);
        }
        Slash::Resume(None) => {
            let key = ProjectKey::for_root(&s.runtime.project.root);
            match sessions::list(&*s.runtime.sessions, Some(key), 20).await {
                Ok(list) => {
                    let now = UnixMillis(crate::files::now_ms());
                    let mut lines: Vec<String> =
                        list.iter().map(|m| sessions::line(m, now)).collect();
                    if lines.is_empty() {
                        lines.push("no sessions in this project yet".into());
                    } else {
                        lines.push(String::new());
                        lines.push("Resume one with /resume <thread id>.".into());
                    }
                    app.panel("Sessions", lines);
                }
                Err(e) => app.error(e.to_string()),
            }
        }
        Slash::Resume(Some(text)) => match text.trim().parse::<ThreadId>() {
            Ok(id) => {
                if app.running {
                    return app.error("a turn is running; interrupt it first (Esc)");
                }
                if let Err(e) = s.open(app, Some(id)).await {
                    app.error(e.to_string());
                }
            }
            Err(_) => app.error(format!("{text} is not a thread id (thr_…)")),
        },
    }
}

/// Starts a `!` command off the loop (the approval prompt must keep working while it waits)
/// and shows it as a tool call that fills in when it finishes.
fn run_shell(s: &mut Session, app: &mut App, command: String) {
    let Some(shell) = s.shell.clone() else {
        return app.error("shell commands are turned off (ui.shell_mode)");
    };
    s.shell_count += 1;
    let id = format!("shell-{}", s.shell_count);
    app.blocks.push(app::Block::User(format!("!{command}")));
    app.blocks.push(app::Block::Tool(app::ToolBlock {
        call_id: id.clone(),
        tool: "bash".into(),
        summary: format!("$ {command}"),
        diff: None,
        output: String::new(),
        is_error: false,
        done: false,
    }));
    app.scroll = 0;
    let tx = s.background.clone();
    tokio::spawn(async move {
        let outcome = shell.run(&id, &command).await;
        let _ = tx.send(Background::Shell {
            id,
            command,
            outcome,
        });
    });
}

fn on_background(app: &mut App, session: Option<&mut Session>, done: Background) {
    match done {
        Background::Files(files) => app.add_files(files),
        Background::Models(models) => app.set_models(models),
        Background::Sessions(sessions) => app.set_sessions(sessions),
        Background::Shell {
            id,
            command,
            outcome,
        } => {
            if let Some(block) = app.blocks.iter_mut().rev().find_map(|b| match b {
                app::Block::Tool(t) if t.call_id == id => Some(t),
                _ => None,
            }) {
                block.output.clone_from(&outcome.output);
                block.is_error = outcome.is_error;
                block.done = true;
            }
            if outcome.ran
                && let Some(s) = session
            {
                s.shell_context
                    .push(shell::context_text(&command, &outcome));
                app.notice("the output goes to the model with your next message");
            }
            app.scroll = 0;
        }
    }
}

/// Fetches the model list and the recent sessions for the suggestions menu without holding
/// up typing; the menu fills in when they arrive.
fn suggestions_in_background(runtime: &Runtime, app: &App, tx: mpsc::UnboundedSender<Background>) {
    let providers = runtime.providers.clone();
    let current = runtime.model.clone().or_else(|| app.model.clone());
    let models_tx = tx.clone();
    tokio::spawn(async move {
        let mut models = Vec::new();
        for (name, provider) in &providers {
            if let Ok(list) = provider.list_models().await {
                for m in list {
                    let is_current = current
                        .as_ref()
                        .is_some_and(|c| c.provider == *name && c.model == m.id);
                    let window = m
                        .capabilities
                        .as_ref()
                        .map(|c| format!("{} context", format::tokens(c.context_window)))
                        .unwrap_or_default();
                    let detail = if is_current {
                        format!("{window}  (current)").trim().to_owned()
                    } else {
                        window
                    };
                    models.push((
                        is_current,
                        Suggestion::new(format!("{name}/{}", m.id), detail),
                    ));
                }
            }
        }
        // The current model first, so Enter on the open menu changes nothing.
        models.sort_by_key(|(current, _)| !*current);
        let _ = models_tx.send(Background::Models(
            models.into_iter().map(|(_, m)| m).collect(),
        ));
    });
    let store = Arc::clone(&runtime.sessions);
    let key = ProjectKey::for_root(&runtime.project.root);
    tokio::spawn(async move {
        if let Ok(list) = sessions::list(&*store, Some(key), 20).await {
            let items = list
                .iter()
                .map(|m| {
                    Suggestion::new(
                        m.id.to_string(),
                        m.title.clone().unwrap_or_else(|| "(no title)".into()),
                    )
                })
                .collect();
            let _ = tx.send(Background::Sessions(items));
        }
    });
}

/// `/context`: tokens the next request would send against the model's window.
async fn context_panel(s: &Session, app: &mut App) {
    let mut lines = Vec::new();
    let model = app.model.clone().or_else(|| s.runtime.model.clone());
    if let Some(m) = &model {
        lines.push(format!("model: {}", model_label(m)));
    }
    let compact = s.runtime.config.context.compact_percent;
    if let Some(context) = app.context {
        let percent = format::percent(&context);
        let free = context.limit_tokens.saturating_sub(context.used_tokens);
        lines.push(format!(
            "used: {} of {} tokens ({percent}%){}",
            format::tokens(context.used_tokens),
            format::tokens(context.limit_tokens),
            if context.exact { "" } else { ", estimated" }
        ));
        lines.push(format!("free: {} tokens", format::tokens(free)));
        lines.push(bar(percent, 40));
    } else {
        let window = match &model {
            Some(m) => match s.runtime.providers.get(&m.provider) {
                Some(p) => p
                    .capabilities(&m.model)
                    .await
                    .ok()
                    .map(|c| c.context_window),
                None => None,
            },
            None => None,
        };
        lines.push(match window {
            Some(w) => format!(
                "window: {} tokens; nothing sent yet in this session",
                format::tokens(w)
            ),
            None => "nothing sent yet in this session".into(),
        });
    }
    lines.push(format!(
        "older turns are summarised above {compact}% (context.compact_percent); /compact does it now"
    ));
    let turn = app.turn_usage;
    if turn.input_tokens + turn.output_tokens > 0 {
        lines.push(format!(
            "last turn: {} in, {} out",
            format::tokens(turn.input_tokens),
            format::tokens(turn.output_tokens)
        ));
    }
    lines.push(
        "The count covers the system prompt, tools, project instructions and the conversation \
         together; the agent does not report them separately yet."
            .into(),
    );
    app.panel("Context", lines);
}

/// A text bar `[#####.....]` for `percent`.
fn bar(percent: u64, width: usize) -> String {
    let filled = usize::try_from(percent.min(100)).unwrap_or(0) * width / 100;
    format!("[{}{}]", "#".repeat(filled), ".".repeat(width - filled))
}

/// Where the TUI writes logs when `RUST_LOG` is set (stderr would garble the screen).
pub fn log_file(home: &ManthanHome) -> PathBuf {
    home.root().join("manthan.log")
}
