//! The interactive TUI (ratatui + crossterm).
//!
//! Startup draws the first frame before anything slow happens (opening `sessions.db`,
//! building HTTP clients): config is read, the terminal is set up, a frame is drawn, and only
//! then is the agent built. `manthan --exit-after-first-frame` prints the time to that frame.

pub mod app;
pub mod clipboard;
pub mod extensions;
mod features;
pub mod format;
pub mod highlight;
pub mod history;
pub mod images;
pub mod keybindings;
pub mod markdown;
pub mod mcp;
pub mod memory_line;
pub mod notify;
pub mod panels;
pub mod panes;
pub mod permissions;
pub mod picker;
pub mod question;
pub mod render;
pub mod rewind;
pub mod sandbox;
mod session_ops;
pub mod shell;
pub mod statusline;
pub mod suggest;
pub mod tasks;
pub mod theme;
pub mod vim;
pub mod wrap;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::Event as TermEvent;
use futures::StreamExt;
use futures::stream::BoxStream;
use manthan_agent_core::{Agent, ThreadHandle};
use manthan_agent_protocol::{
    ApprovalDecision, EventEnvelope, Op, PermissionMode, ThinkingLevel, ThreadId, UnixMillis,
    UserContent, UserInput,
};
use manthan_permissions::{ApprovalUi, CliRules, PermissionRequest};
use manthan_providers::ModelProvider;
use manthan_store::{ManthanHome, ProjectKey, TranscriptStore};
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
    /// Choose one of the project's sessions from a list (`--resume` without an id).
    Pick,
}

/// The parts of the status line that come from outside the session's events.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StatusParts {
    /// The git branch (`ui.status_git_branch`).
    pub branch: Option<String>,
    /// What is left of the plan's quota (`ui.status_quota`).
    pub quota: Option<String>,
    /// The status line command's line, replacing the built-in line.
    pub line: Option<String>,
    /// Tokens of the plan left today, for the status line command.
    pub quota_left: Option<u64>,
    /// The status line command failed (its error was shown once).
    pub failed: bool,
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
    /// `--settings`.
    pub settings: Option<String>,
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
    /// The config file (for `/config`, `/doctor`, `/login`).
    pub config_path: PathBuf,
    /// The `MANTHAN_CLI_*` variables the config was loaded with.
    pub env: Vec<(String, String)>,
    /// The `--set` values, as the variables they stand for.
    pub sets: Vec<(String, String)>,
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
    REAL_TERMINAL.store(true, std::sync::atomic::Ordering::SeqCst);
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
        loop {
            // While an editor runs (`/memory`) the keys are its own.
            if INPUT_PAUSED.load(std::sync::atomic::Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(30));
                continue;
            }
            match crossterm::event::poll(Duration::from_millis(50)) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(_) => break,
            }
            let Ok(event) = crossterm::event::read() else {
                break;
            };
            if tx.send(event).is_err() {
                break;
            }
        }
    });
    let result = run_loop(&mut terminal, &mut app, options, rx).await;
    restore();
    result
}

/// The TUI runs in the real terminal (not a test backend): `/copy` writes the escape
/// sequence and `/memory` can hand the terminal to an editor.
static REAL_TERMINAL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The input thread stops reading keys (an editor has the terminal).
static INPUT_PAUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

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

fn draw<B: Backend>(terminal: &mut Terminal<B>, app: &mut App) -> Result<(), CliError> {
    app.frames += 1;
    let app = &*app;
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
    /// The config file.
    config_path: PathBuf,
    /// `MANTHAN_CLI_*` variables the config was loaded with.
    env: Vec<(String, String)>,
    /// `--set` values.
    sets: Vec<(String, String)>,
    /// A `/login` or `/logout` is running.
    account_busy: Arc<std::sync::atomic::AtomicBool>,
    /// The `/thinking` level chosen in this run, applied to every thread it opens.
    thinking: Option<ThinkingLevel>,
    /// The output style chosen with `/output-style` in this session, if any.
    output_style: Option<String>,
    /// The status line command, when one is set.
    status_command: Option<statusline::StatusCommand>,
    /// When the status line command last started, and whether it still runs.
    status_ran: Option<Instant>,
    status_running: Arc<std::sync::atomic::AtomicBool>,
    /// An `/mcp login` is running.
    mcp_login_busy: Arc<std::sync::atomic::AtomicBool>,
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
    /// A panel to show (from `/cost`, `/doctor`).
    Panel {
        /// Heading.
        title: String,
        /// Lines.
        lines: Vec<String>,
    },
    /// A line of output (from `/login`, `/logout`).
    Notice(String),
    /// A failure (from `/login`, `/logout`).
    Error(String),
    /// The status line command answered.
    StatusLine(Result<String, String>),
    /// The quota for the status line: tokens left, and the text.
    Quota(Option<u64>, String),
    /// An image read from the clipboard (Ctrl+V).
    ClipboardImage(Result<Vec<u8>, String>),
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
                app.blocks.clear();
                app.resume(&entries);
                app.notice(format!("resumed {id}"));
                self.runtime.agent.resume_thread(id, options).await?
            }
            None => self.runtime.agent.start_thread(options).await?,
        };
        self.events = Some(thread.subscribe());
        if self.thinking.is_some() {
            thread
                .submit(Op::SetThinking {
                    level: self.thinking,
                })
                .await?;
        }
        if let Some(name) = &self.output_style {
            thread
                .submit(Op::SetOutputStyle { name: name.clone() })
                .await?;
        }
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
    let config_path = options.config_path.clone();
    let config_env = options.env.clone();
    let config_sets = options.sets.clone();
    let built = Runtime::build(RuntimeSpec {
        home: options.home,
        config: options.config,
        project: options.project,
        cli_rules: options.cli_rules,
        settings: options.settings,
        model: options.model,
        trust_project: trusted,
        allow_bypass: options.allow_bypass,
        approvals: Arc::clone(&ui),
        providers: options.providers,
        mcp_servers: Vec::new(),
    })
    .await;
    app.starting = false;
    let mut session = match built {
        Ok(mut runtime) => {
            // The terminal shows questions from the agent (ask_user, MCP servers).
            runtime.agent = runtime.agent.with_input_requests();
            flags::refresh_in_background(&home_root, server, refresh);
            app.modes = runtime.modes();
            app.mode = runtime.permissions.mode();
            app.model.clone_from(&runtime.model);
            for w in &runtime.warnings {
                app.blocks.push(app::Block::Warning(w.clone()));
            }
            app.custom_commands = runtime.extensions.menu_commands(&runtime.config);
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
                config_path,
                env: config_env,
                sets: config_sets,
                account_busy: Arc::default(),
                thinking: None,
                output_style: None,
                status_command: None,
                status_ran: None,
                status_running: Arc::default(),
                mcp_login_busy: Arc::default(),
            })
        }
        Err(e) => {
            app.error(e.to_string());
            None
        }
    };
    if let Some(s) = &mut session {
        session_ops::setup(s, app);
        let resume = match &options.resume {
            Resume::New => Ok(None),
            Resume::Id(id) => Ok(Some(*id)),
            Resume::Latest => latest(&s.runtime).await,
            Resume::Pick => {
                session_ops::open_resume_picker(s, app).await;
                Ok(None)
            }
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
    // Draw only after something changed: an agent event, a key, a question, background
    // work, or a tick that changed the state. An idle screen is not drawn again (nothing on
    // it moves by itself: no spinner or clock).
    let mut changed = true;
    loop {
        if changed {
            draw(terminal, app)?;
        }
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
                if let Some(path) = app.edit_file.take() {
                    edit_in_terminal(terminal, app, &path);
                }
            }
            done = background.recv() => {
                if let Some(done) = done {
                    on_background(app, session.as_mut(), done);
                }
            }
            _ = tick.tick() => {
                changed = app.tick();
                if let Some(s) = &mut session {
                    changed |= session_ops::tick(s, app);
                }
                continue;
            }
        }
        changed = true;
        session_ops::notify(app);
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

/// The `/model` panel: every model of every provider, the current one marked.
async fn model_lines(
    providers: &std::collections::BTreeMap<String, Arc<dyn ModelProvider>>,
    current: Option<&manthan_agent_protocol::ModelRef>,
) -> Vec<String> {
    let mut lines = Vec::new();
    for (name, provider) in providers {
        match provider.list_models().await {
            Ok(models) => {
                for m in models {
                    let label = format!("{name}/{}", m.id);
                    let is_current =
                        current.is_some_and(|c| c.provider == *name && c.model == m.id);
                    lines.push(if is_current {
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
    lines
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
        other => session_ops::perform(s, app, other).await,
    }
}

async fn set_mode(s: &mut Session, app: &mut App, mode: PermissionMode) {
    if let Some(why) = s.runtime.permissions.mode_refusal(mode) {
        return app.error(format!("cannot switch to {mode}: {why}"));
    }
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

/// `/hooks`, `/skills`, `/plugin`, `/output-style`.
async fn extensions_command(s: &mut Session, app: &mut App, cmd: Slash) {
    match cmd {
        Slash::Hooks => app.panel(
            "Hooks",
            extensions::hooks_panel(&s.runtime.extensions, &s.runtime.config),
        ),
        Slash::Skills => app.panel(
            "Skills and commands",
            extensions::skills_panel(&s.runtime.extensions, &s.runtime.config),
        ),
        Slash::Plugin(None) => app.panel(
            "Plugins",
            extensions::plugin_panel(&s.runtime.extensions, &s.runtime.config),
        ),
        Slash::Plugin(Some(args)) => plugin_command(s, app, &args).await,
        Slash::OutputStyle(None) => {
            app.panel(
                "Output styles",
                extensions::styles_panel(&s.runtime.extensions),
            );
        }
        Slash::OutputStyle(Some(name)) => {
            match extensions::choose_style(&s.runtime.extensions, &s.runtime.project.root, &name) {
                Ok(name) => {
                    s.output_style = Some(name.clone());
                    match &s.thread {
                        Some(thread) => {
                            if let Err(e) = thread
                                .submit(Op::SetOutputStyle { name: name.clone() })
                                .await
                            {
                                app.error(e.message);
                            }
                        }
                        None => app.set_output_style(&name),
                    }
                    app.notice(format!(
                        "output style {name} from the next reply; saved in .manthan/settings.local.json"
                    ));
                }
                Err(e) => app.error(e.to_string()),
            }
        }
        _ => {}
    }
}

async fn plugin_command(s: &Session, app: &mut App, args: &str) {
    let action = match crate::plugins::parse_slash(args) {
        Ok(action) => action,
        Err(message) => return app.error(message),
    };
    let rt = &s.runtime;
    let flags = crate::flags::FlagsCache::load(rt.home.root(), rt.config.server.url.as_ref());
    let ctx = crate::plugins::PluginContext {
        home: &rt.home,
        config: &rt.config,
        flags: &flags,
        project: Some(&rt.project),
        trusted: rt.extensions.trusted,
    };
    match crate::plugins::run(&ctx, action, &rt.project.cwd).await {
        Ok(lines) => app.panel("Plugins", lines),
        Err(e) => app.error(e.to_string()),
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
            let mut modes = modes;
            for m in [PermissionMode::Auto, PermissionMode::Bypass] {
                if let Some(why) = s.runtime.permissions.mode_refusal(m) {
                    modes.push(format!("{m}: not available ({why})"));
                }
            }
            app.panel(
                "Modes (Shift+Tab cycles default, accept-edits, plan and auto when allowed; bypass only with /mode bypass)",
                modes,
            );
        }
        Slash::Mode(Some(name)) => match parse_mode(&name) {
            Some(mode) => set_mode(s, app, mode).await,
            None => app.error(format!(
                "unknown mode {name}; use default, accept-edits, plan, auto or bypass"
            )),
        },
        Slash::Thinking(None) => app.notice(format!(
            "thinking: {}. Set it with /thinking low|medium|high|default; Ctrl+O shows or hides it.",
            app::thinking_name(s.thinking)
        )),
        Slash::Thinking(Some(name)) => match app::parse_thinking(&name) {
            Some(level) => {
                s.thinking = level;
                if let Some(thread) = &s.thread {
                    if let Err(e) = thread.submit(Op::SetThinking { level }).await {
                        app.error(e.message);
                    }
                } else {
                    app.notice(format!("thinking: {}", app::thinking_name(level)));
                }
            }
            None => app.error(format!(
                "unknown level {name}; use low, medium, high or default"
            )),
        },
        Slash::Model(None) => {
            // Listing asks every provider over the network: off the input loop, so a slow or
            // unreachable server never freezes the interface.
            let providers = s.runtime.providers.clone();
            let current = app.model.clone();
            let tx = s.background.clone();
            app.notice("listing models…");
            tokio::spawn(async move {
                let lines = model_lines(&providers, current.as_ref()).await;
                let _ = tx.send(Background::Panel {
                    title: "Models".into(),
                    lines,
                });
            });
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
        Slash::Permissions(arg) => {
            let rt = &s.runtime;
            let audit = rt.audit.as_ref().map(|l| l.path());
            match arg.as_deref() {
                None => app.panel(
                    "Permissions",
                    permissions::lines(&*rt.permissions, &rt.settings, audit),
                ),
                Some(arg) => match permissions::remove(&*rt.permissions, arg) {
                    Ok(done) => app.notice(done),
                    Err(e) => app.error(e),
                },
            }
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
        Slash::Status => status_panel(s, app),
        cmd @ (Slash::Hooks | Slash::Skills | Slash::Plugin(_) | Slash::OutputStyle(_)) => {
            extensions_command(s, app, cmd).await;
        }
        Slash::Tasks(arg) => tasks::command(s.thread.as_ref(), app, &s.runtime.config, arg.as_deref()).await,
        Slash::Agents => app.panel(
            "Agents",
            tasks::agents_panel(&s.runtime.extensions, &s.runtime.config),
        ),
        Slash::Cost => cost_panel(s, app).await,
        Slash::Doctor => doctor_panel(s, app),
        Slash::Config(arg) => config_command(s, app, arg.as_deref()),
        Slash::Export(name) => {
            let text = panels::export_markdown(&app.blocks, app.thread, app.model.as_ref());
            let name = name.unwrap_or_else(|| panels::export_name(app.thread));
            match panels::export_to(&s.runtime.project.cwd, &name, &text) {
                Ok(path) => app.notice(format!("conversation written to {}", path.display())),
                Err(e) => app.error(e),
            }
        }
        Slash::Copy(arg) => {
            let text = match arg.as_deref() {
                Some("all") => Some(panels::export_markdown(
                    &app.blocks,
                    app.thread,
                    app.model.as_ref(),
                )),
                Some(other) => {
                    return app.error(format!("/copy takes nothing or `all`, not {other}"));
                }
                None => panels::last_answer(&app.blocks).map(str::to_owned),
            };
            let Some(text) = text else {
                return app.error("there is no answer to copy yet");
            };
            copy_text(app, text);
        }
        Slash::Diff => match panels::git_diff(&s.runtime.project.root) {
            Ok((diff, untracked)) => {
                if diff.trim().is_empty() && untracked.is_empty() {
                    return app.notice("no uncommitted changes");
                }
                let mut footer = Vec::new();
                if !untracked.is_empty() {
                    footer.push(format!("untracked ({}):", untracked.len()));
                    footer.extend(untracked.into_iter().map(|f| format!("  {f}")));
                }
                let files = diff.lines().filter(|l| l.starts_with("diff --git")).count();
                app.blocks.push(app::Block::Diff {
                    title: format!("Uncommitted changes ({files} files changed)"),
                    diff,
                    footer,
                });
                app.scroll = 0;
            }
            Err(e) => app.error(e),
        },
        Slash::Review(target) => match panels::review_prompt(target.as_deref()) {
            Ok(prompt) => {
                s.submit(
                    app,
                    Op::StartTurn {
                        input: user_input(&prompt),
                    },
                )
                .await;
            }
            Err(e) => app.error(e),
        },
        Slash::Memory => match panels::memory_file(&s.runtime.project.root) {
            Ok(path) => app.edit_file = Some(path),
            Err(e) => app.error(e),
        },
        Slash::Rename(None) => app.error("give the session a name: /rename <title>"),
        Slash::Rename(Some(title)) => rename(s, app, title).await,
        Slash::Rewind(arg) => rewind_command(s, app, arg.as_deref()).await,
        Slash::Login(url) => account(s, app, url, true),
        Slash::Logout => account(s, app, None, false),
        Slash::Version => app.notice(panels::version_line()),
        Slash::ReleaseNotes => app.panel(
            "Release notes",
            panels::release_notes_lines(s.runtime.config.server.url.as_ref()),
        ),
        Slash::TerminalSetup => {
            let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
            app.panel(
                "Terminal setup",
                panels::terminal_setup_lines(
                    env("TERM_PROGRAM").as_deref(),
                    env("TERM").as_deref(),
                    env("WT_SESSION").is_some(),
                    KEYBOARD_MODE_PUSHED.load(std::sync::atomic::Ordering::SeqCst),
                ),
            );
        }
        Slash::Mcp(arg) => session_ops::mcp_command(s, app, arg.as_deref()),
        Slash::Sandbox => session_ops::sandbox_command(s, app),
        Slash::Bug => app.panel(
            "Report a problem",
            panels::bug_lines(app.thread, app.model.as_ref(), &log_file(&s.runtime.home)),
        ),
    }
}

/// Puts `text` on the clipboard through the terminal (OSC 52).
fn copy_text(app: &mut App, text: String) {
    let size = text.len();
    if REAL_TERMINAL.load(std::sync::atomic::Ordering::SeqCst)
        && let Err(e) = clipboard::copy(&text)
    {
        return app.error(format!("could not copy: {e}"));
    }
    let mut note = format!(
        "copied {} lines to the clipboard (through the terminal; some terminals need this allowed)",
        text.lines().count()
    );
    if size > clipboard::LARGE {
        note.push_str("; it is large, and some terminals drop copies this big: try /export");
    }
    app.copied = Some(text);
    app.notice(note);
}

fn status_panel(s: &Session, app: &mut App) {
    let home = s.runtime.home.root();
    let base = match crate::login::status(
        home,
        &s.config_path,
        &s.runtime.config,
        Some(&s.runtime.project),
    ) {
        Ok(lines) => lines,
        Err(e) => return app.error(e.to_string()),
    };
    let state = panels::SessionState {
        session: app.thread,
        model: app.model.clone().or_else(|| s.runtime.model.clone()),
        mode: app.mode,
        cwd: s.runtime.project.cwd.clone(),
        sources: panels::settings_sources(
            home,
            &s.runtime.project.root,
            &s.config_path,
            &s.env,
            &s.sets,
        ),
    };
    app.panel("Status", panels::status_lines(base, &state));
}

async fn cost_panel(s: &Session, app: &mut App) {
    let mut usage = app.session_usage;
    if let Some(id) = app.thread
        && let Ok(Some(meta)) = manthan_store::SessionStore::get(&*s.runtime.sessions, id).await
    {
        // The stored total also covers turns before a resume.
        if meta.usage.input_tokens + meta.usage.output_tokens
            >= usage.input_tokens + usage.output_tokens
        {
            usage = meta.usage;
        }
    }
    let home = s.runtime.home.root().to_path_buf();
    let server = s.runtime.config.server.url.clone();
    let tx = s.background.clone();
    app.notice("reading your plan and today's use from the server…");
    tokio::spawn(async move {
        let account = panels::fetch_account(&home, server.as_ref()).await;
        let _ = tx.send(Background::Panel {
            title: "Usage".into(),
            lines: panels::usage_lines(usage, account.as_ref()),
        });
    });
}

fn doctor_panel(s: &Session, app: &mut App) {
    let model = app.model.clone().or_else(|| s.runtime.model.clone());
    let mut env = s.env.clone();
    env.extend(s.sets.iter().cloned());
    let input = panels::DoctorInput {
        home: s.runtime.home.root().to_path_buf(),
        config_path: s.config_path.clone(),
        env,
        server: s.runtime.config.server.url.clone(),
        provider_problem: model
            .as_ref()
            .and_then(|m| s.runtime.check_model(m).err())
            .map(|e| e.to_string()),
        model,
        providers: s.runtime.providers.clone(),
    };
    let tx = s.background.clone();
    app.notice("checking…");
    tokio::spawn(async move {
        let checks = panels::doctor(input).await;
        let _ = tx.send(Background::Panel {
            title: "Doctor".into(),
            lines: panels::check_lines(&checks),
        });
    });
}

fn config_command(s: &Session, app: &mut App, arg: Option<&str>) {
    let words: Vec<&str> = arg.unwrap_or_default().split_whitespace().collect();
    match words.as_slice() {
        ["set", key, value @ ..] if !value.is_empty() => {
            let value = value.join(" ");
            let parsed = match crate::config::parse_ui_value(key, &value) {
                Ok(v) => v,
                Err(e) => return app.error(e.to_string()),
            };
            if let Err(e) = crate::config::set_ui_value(&s.config_path, key, parsed.clone()) {
                return app.error(e.to_string());
            }
            // Take it into this session too where it applies at once.
            let mut ui = serde_json::to_value(&app.settings).unwrap_or_default();
            if let (Some(map), Some(name)) = (ui.as_object_mut(), key.strip_prefix("ui.")) {
                let json = serde_json::to_value(&parsed).unwrap_or_default();
                map.insert(name.to_owned(), json);
            }
            if let Ok(settings) = serde_json::from_value(ui) {
                app.settings = settings;
            }
            let name = crate::config::env_name(key);
            let shadowed = s.env.iter().chain(&s.sets).any(|(k, _)| *k == name);
            app.notice(format!(
                "{key} = {value} saved to {}{}",
                s.config_path.display(),
                if shadowed {
                    format!("; {name} or --set overrides it in this run")
                } else {
                    String::new()
                }
            ));
        }
        ["set", ..] => app.error("write it as /config set ui.<key> <value>"),
        _ => {
            let rows = crate::config::sources(&s.runtime.config, &s.config_path, &s.env, &s.sets);
            app.panel(
                "Settings",
                panels::config_lines(&rows, words.first().copied()),
            );
        }
    }
}

async fn rename(s: &Session, app: &mut App, title: String) {
    let (Some(id), Some(thread)) = (app.thread, &s.thread) else {
        return app.error("no session yet");
    };
    match manthan_store::SessionStore::get(&*s.runtime.sessions, id).await {
        Ok(Some(meta)) if meta.title.is_none() => {
            // The first message names a session that has no title yet.
            return app.error("send a message first, then /rename the session");
        }
        Ok(Some(_)) => {}
        Ok(None) => return app.error("this session is not saved yet; send a message first"),
        Err(e) => return app.error(e.to_string()),
    }
    // The agent records the title (one line, at most 120 characters) and sends
    // `title_changed`, which updates the session list.
    let shown: String = title
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(120)
        .collect();
    match thread.submit(Op::SetTitle { title }).await {
        Ok(()) => app.notice(format!("session named \"{shown}\"")),
        Err(e) => app.error(e.message),
    }
}

/// `/rewind`: lists the checkpoints, or rewinds to one.
async fn rewind_command(s: &Session, app: &mut App, arg: Option<&str>) {
    let request = match rewind::parse(arg) {
        Ok(r) => r,
        Err(e) => return app.error(e),
    };
    let Some(thread) = &s.thread else {
        return app.error("no session yet");
    };
    let list =
        match manthan_store::SessionStore::checkpoints(&*s.runtime.sessions, thread.id()).await {
            Ok(list) => list,
            Err(e) => return app.error(e.to_string()),
        };
    match request {
        rewind::Request::List => {
            let now = manthan_protocol::time::Clock::now(&manthan_protocol::time::SystemClock);
            for line in rewind::lines(&list, now) {
                app.notice(line);
            }
        }
        rewind::Request::BeforeFirst { scope } => {
            let Some(record) = list.first() else {
                return app.error("no checkpoints yet; /rewind says when they are taken");
            };
            if let Err(e) = thread
                .submit(Op::RewindBefore {
                    checkpoint_id: record.checkpoint.id,
                    scope,
                })
                .await
            {
                app.error(e.message);
            }
        }
        rewind::Request::To { n, scope } => {
            let Some(record) = rewind::pick(&list, n) else {
                return app.error(format!(
                    "no checkpoint {n}; /rewind lists the {} there are",
                    list.len()
                ));
            };
            if let Err(e) = thread
                .submit(Op::Rewind {
                    checkpoint_id: record.checkpoint.id,
                    scope,
                })
                .await
            {
                app.error(e.message);
            }
        }
    }
}

/// A writer that sends every line to the TUI as a notice.
struct LineSender {
    tx: mpsc::UnboundedSender<Background>,
    buffer: String,
}

impl std::io::Write for LineSender {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.buffer.push_str(&String::from_utf8_lossy(buf));
        while let Some(at) = self.buffer.find('\n') {
            let line: String = self.buffer.drain(..=at).collect();
            let _ = self.tx.send(Background::Notice(line.trim_end().to_owned()));
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// `/login [url]` and `/logout`: the same flows as `manthan login` and `manthan logout`, on
/// their own thread so the TUI keeps drawing while the device code waits for approval.
fn account(s: &Session, app: &mut App, url: Option<String>, login: bool) {
    use std::sync::atomic::Ordering;
    let server = match url {
        Some(text) => match url::Url::parse(text.trim()) {
            Ok(u) => u,
            Err(e) => return app.error(format!("server URL {text}: {e}")),
        },
        None => match &s.runtime.config.server.url {
            Some(u) => u.clone(),
            None => {
                return app.error(if login {
                    "no server yet: /login <server-url> (the server's public_url)"
                } else {
                    "no server configured"
                });
            }
        },
    };
    if s.account_busy.swap(true, Ordering::SeqCst) {
        return app.error("a login is already running");
    }
    let busy = Arc::clone(&s.account_busy);
    let tx = s.background.clone();
    let home = s.runtime.home.root().to_path_buf();
    let config = (*s.runtime.config).clone();
    let config_path = s.config_path.clone();
    let resume = app.thread;
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        let mut out = LineSender {
            tx: tx.clone(),
            buffer: String::new(),
        };
        let result = match runtime {
            Err(e) => Err(e.to_string()),
            Ok(rt) if login => {
                let options = crate::login::LoginOptions {
                    server,
                    client_id: crate::server::DEFAULT_CLIENT_ID.to_owned(),
                    provider: "manthan".to_owned(),
                    model: None,
                    config_path,
                    slow_down_step: Duration::from_secs(5),
                    min_interval: Duration::from_secs(1),
                };
                // Without a terminal prompt: keep the model, or take the first; /model
                // switches afterwards.
                let mut choose = |models: &[String]| models.first().cloned();
                rt.block_on(crate::login::login(&home, &options, &config, &mut out, &mut choose))
                    .map(|_| {
                        let _ = tx.send(Background::Notice(match resume {
                            Some(id) => format!(
                                "the agent picks up the new login when it starts: leave and run `manthan resume {id}`"
                            ),
                            None => "the agent picks up the new login when manthan starts again".into(),
                        }));
                    })
                    .map_err(|e| e.to_string())
            }
            Ok(rt) => rt
                .block_on(crate::login::logout(&home, &server, &mut out))
                .map(|_| ())
                .map_err(|e| e.to_string()),
        };
        if let Err(e) = result {
            let _ = tx.send(Background::Error(e));
        }
        busy.store(false, Ordering::SeqCst);
    });
}

/// `/memory`: hands the terminal to `$VISUAL` / `$EDITOR` on `path` and takes it back; with
/// no editor (or no real terminal) it shows where the file is.
fn edit_in_terminal<B: Backend>(terminal: &mut Terminal<B>, app: &mut App, path: &std::path::Path) {
    use std::sync::atomic::Ordering;
    let editor = panels::editor_command(std::env::var("VISUAL").ok(), std::env::var("EDITOR").ok());
    let (Some(editor), true) = (editor, REAL_TERMINAL.load(Ordering::SeqCst)) else {
        return app.panel(
            "Project instructions",
            vec![
                path.display().to_string(),
                String::new(),
                "Set $EDITOR (or $VISUAL) to open it from here, or edit it yourself. The agent \
                 loads it when a session starts."
                    .into(),
            ],
        );
    };
    INPUT_PAUSED.store(true, Ordering::SeqCst);
    // Let the input thread finish its last wait before the editor reads the keys.
    std::thread::sleep(Duration::from_millis(120));
    let keyboard = KEYBOARD_MODE_PUSHED.load(Ordering::SeqCst);
    restore();
    let status = std::process::Command::new(&editor[0])
        .args(&editor[1..])
        .arg(path)
        .status();
    let _ = crossterm::terminal::enable_raw_mode();
    let _ = crossterm::execute!(
        std::io::stdout(),
        crossterm::terminal::EnterAlternateScreen,
        crossterm::event::EnableBracketedPaste
    );
    if keyboard {
        let pushed = crossterm::execute!(
            std::io::stdout(),
            crossterm::event::PushKeyboardEnhancementFlags(
                crossterm::event::KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
            )
        );
        KEYBOARD_MODE_PUSHED.store(pushed.is_ok(), Ordering::SeqCst);
    }
    let _ = terminal.clear();
    INPUT_PAUSED.store(false, Ordering::SeqCst);
    match status {
        Ok(st) if st.success() => app.notice(format!(
            "{} saved; the agent loads it when a session starts",
            path.display()
        )),
        Ok(st) => app.error(format!("{} exited with {st}", editor[0])),
        Err(e) => app.error(format!("could not start {}: {e}", editor[0])),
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
        lang: None,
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
        Background::Panel { title, lines } => app.panel(title, lines),
        Background::Notice(text) => app.notice(text),
        Background::Error(text) => app.error(text),
        done @ (Background::StatusLine(_)
        | Background::Quota(..)
        | Background::ClipboardImage(_)) => session_ops::on_background(app, done),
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
