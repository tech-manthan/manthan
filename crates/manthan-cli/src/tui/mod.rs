//! The interactive TUI (ratatui + crossterm).
//!
//! Startup draws the first frame before anything slow happens (opening `sessions.db`,
//! building HTTP clients): config is read, the terminal is set up, a frame is drawn, and only
//! then is the agent built. `manthan --exit-after-first-frame` prints the time to that frame.

pub mod app;
pub mod format;
pub mod markdown;
pub mod render;
pub mod theme;
pub mod wrap;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::{Event as TermEvent, KeyCode, KeyEventKind};
use futures::StreamExt;
use futures::stream::BoxStream;
use manthan_agent_core::{Agent, ThreadHandle};
use manthan_agent_protocol::{
    ApprovalDecision, EventEnvelope, Op, PermissionMode, ThreadId, UnixMillis, UserContent,
    UserInput,
};
use manthan_permissions::{CliRules, PermissionRequest, RuleEffect, RuleSource};
use manthan_providers::ModelProvider;
use manthan_store::{ManthanHome, ProjectKey, TranscriptEntry, TranscriptStore};
use ratatui::Terminal;
use ratatui::backend::Backend;
use tokio::sync::mpsc;

use self::app::{Action, App, Slash};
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
    // ratatui's panic hook leaves raw mode and the alternate screen; bracketed paste must
    // go too, or the shell gets `^[[200~` around every paste after a panic.
    let restore_terminal = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = crossterm::execute!(std::io::stdout(), crossterm::event::DisableBracketedPaste);
        restore_terminal(info);
    }));
    let mut app = App::new(
        options.project.root.display().to_string(),
        options.config.ui.show_reasoning,
        options.color,
    );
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

fn restore() {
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
    let mut content = vec![UserContent::Text {
        text: text.to_owned(),
    }];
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
    let mut trusted = options.trust_project;
    if !trusted {
        match trust::state(&home_root, &root)? {
            trust::TrustState::Unknown => {
                app.trust_prompt = Some(root.clone());
                draw(terminal, app)?;
                trusted = loop {
                    match input.recv().await {
                        Some(TermEvent::Key(k)) if k.kind != KeyEventKind::Release => {
                            match k.code {
                                KeyCode::Char('y' | 'Y') => break true,
                                KeyCode::Char('n' | 'N') | KeyCode::Esc => break false,
                                _ => {}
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

    let (ui, mut asks) = ChannelApprovalUi::new();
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
        approvals: Arc::new(ui),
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
            Some(Session {
                runtime,
                thread: None,
                events: None,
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
            _ = tick.tick() => app.tick(),
        }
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
            s.submit(
                app,
                Op::StartTurn {
                    input: user_input(&text),
                },
            )
            .await;
        }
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
                "Modes (Shift+Tab cycles; bypass needs MANTHAN_CLI_ALLOW_BYPASS=1)",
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

/// Where the TUI writes logs when `RUST_LOG` is set (stderr would garble the screen).
pub fn log_file(home: &ManthanHome) -> PathBuf {
    home.root().join("manthan.log")
}
