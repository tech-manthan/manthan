//! Dispatching the parsed command line.

use std::io::{BufRead as _, IsTerminal as _, Write as _};
use std::path::PathBuf;
use std::time::Instant;

use manthan_agent_protocol::{ThreadId, UnixMillis};
use manthan_permissions::CliRules;
use manthan_store::{ManthanHome, ProjectKey};
use url::Url;

use crate::cli::{Cli, Command, ConfigAction, Global, SessionsAction};
use crate::config::{self, CONFIG_ENV, parse_model_ref};
use crate::project::Project;
use crate::runtime::{Runtime, RuntimeSpec};
use crate::{CliError, approval, exec, login, sessions, trust, tui};

/// Runs the command; returns the process exit code.
pub async fn main(cli: Cli, started: Instant) -> i32 {
    // Boxed: the command futures are large, and only one runs.
    match Box::pin(dispatch(cli, started)).await {
        Ok(code) => code,
        // The reader went away (`manthan exec ... | head`): stop quietly, as a program killed
        // by SIGPIPE would (and with its exit code).
        Err(CliError::Io { source, .. }) if source.kind() == std::io::ErrorKind::BrokenPipe => {
            BROKEN_PIPE_EXIT
        }
        Err(e) => {
            eprintln!("manthan: {e}");
            e.exit_code()
        }
    }
}

/// The exit code after the output's reader went away (128 + SIGPIPE).
pub const BROKEN_PIPE_EXIT: i32 = 141;

/// What `manthan` without a command says when it has no terminal to draw in.
pub const NO_TERMINAL: &str = "the interactive interface needs a terminal; for scripts and \
pipes use `manthan exec \"<task>\"` (or `manthan exec -` to read the task from standard input)";

struct Context {
    home: ManthanHome,
    config_path: PathBuf,
    config: manthan_agent_core::AgentConfig,
    global: Global,
    /// The `MANTHAN_CLI_*` variables of the process.
    env: Vec<(String, String)>,
    /// `--set` values as the variables they stand for.
    sets: Vec<(String, String)>,
}

impl Context {
    fn load(global: Global) -> Result<Self, CliError> {
        let home = ManthanHome::from_env()
            .ok_or_else(|| CliError::Config("no home directory: set MANTHAN_CLI_HOME".into()))?;
        let config_path = config::config_path(
            global.config.as_deref(),
            std::env::var_os(CONFIG_ENV)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from),
            home.root(),
        );
        let process = config::process_env();
        let sets = config::set_overrides(&global.set)?;
        let mut env = process.clone();
        env.extend(sets.iter().cloned());
        let config = config::load(&config_path, env)?;
        Ok(Self {
            home,
            config_path,
            config,
            global,
            env: process,
            sets,
        })
    }

    fn cli_rules(&self) -> CliRules {
        CliRules {
            allow: self.global.allow.clone(),
            ask: self.global.ask.clone(),
            deny: self.global.deny.clone(),
            mode: self.global.mode,
        }
    }

    fn model(&self) -> Result<Option<manthan_agent_protocol::ModelRef>, CliError> {
        self.global
            .model
            .as_deref()
            .map(parse_model_ref)
            .transpose()
    }

    fn color(&self) -> bool {
        self.config.ui.color && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
    }

    fn server(&self, arg: Option<&str>) -> Result<Url, CliError> {
        match arg {
            Some(text) => {
                Url::parse(text).map_err(|e| CliError::Config(format!("server URL {text}: {e}")))
            }
            None => self.config.server.url.clone().ok_or_else(|| {
                CliError::Config(
                    "no server: run `manthan login <server-url>` (the server's public_url)".into(),
                )
            }),
        }
    }
}

fn allow_bypass() -> bool {
    std::env::var(manthan_permissions::ALLOW_BYPASS_ENV).is_ok_and(|v| v == "1")
}

fn init_logging(home: &ManthanHome, tui: bool) {
    if std::env::var_os("RUST_LOG").is_none() {
        return;
    }
    let filter = tracing_subscriber::EnvFilter::from_default_env();
    if tui {
        let _ = home.ensure();
        if let Ok(file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(tui::log_file(home))
        {
            let _ = tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_ansi(false)
                .with_writer(std::sync::Mutex::new(file))
                .try_init();
        }
    } else {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_writer(std::io::stderr)
            .try_init();
    }
}

async fn dispatch(cli: Cli, started: Instant) -> Result<i32, CliError> {
    let ctx = Context::load(cli.global)?;
    init_logging(
        &ctx.home,
        matches!(cli.command, None | Some(Command::Resume { .. })),
    );
    if (cli.continue_session || cli.resume.is_some()) && cli.command.is_some() {
        return Err(CliError::Config(
            "--continue and --resume open the interactive interface; use them without a command \
             (`manthan exec --resume <id>` continues a session from a script)"
                .into(),
        ));
    }
    let start = match (cli.continue_session, cli.resume.as_deref().map(str::trim)) {
        (true, _) => tui::Resume::Latest,
        (false, Some("")) => tui::Resume::Pick,
        (false, Some(id)) => tui::Resume::Id(parse_thread(id)?),
        (false, None) => tui::Resume::New,
    };
    match cli.command {
        None => Box::pin(run_tui(ctx, start, started)).await,
        Some(Command::Resume { thread }) => {
            let resume = match thread {
                Some(id) => tui::Resume::Id(parse_thread(&id)?),
                None => tui::Resume::Latest,
            };
            Box::pin(run_tui(ctx, resume, started)).await
        }
        Some(Command::Exec {
            task,
            output,
            resume,
        }) => run_exec(ctx, task, output, resume).await,
        Some(Command::Login {
            url,
            client_id,
            provider,
        }) => {
            let server = ctx.server(url.as_deref())?;
            let model = ctx
                .global
                .model
                .as_deref()
                .map(|m| config::login_model(m, &provider))
                .transpose()?;
            let options = login::LoginOptions {
                server,
                client_id,
                provider,
                model,
                config_path: ctx.config_path.clone(),
                slow_down_step: std::time::Duration::from_secs(5),
                min_interval: std::time::Duration::from_secs(1),
            };
            ctx.home.ensure()?;
            let mut out = std::io::stdout();
            login::login(
                ctx.home.root(),
                &options,
                &ctx.config,
                &mut out,
                &mut choose_model,
            )
            .await?;
            Ok(0)
        }
        Some(Command::Logout { url }) => {
            let server = ctx.server(url.as_deref())?;
            login::logout(ctx.home.root(), &server, &mut std::io::stdout()).await?;
            Ok(0)
        }
        Some(Command::Status) => {
            let project = Project::current().ok();
            for line in login::status(
                ctx.home.root(),
                &ctx.config_path,
                &ctx.config,
                project.as_ref(),
            )? {
                println!("{line}");
            }
            Ok(0)
        }
        Some(Command::Sessions { action }) => run_sessions(ctx, action).await,
        Some(Command::Config { action }) => run_config(&ctx, action),
        Some(Command::AppServer { listen }) => run_app_server(ctx, &listen).await,
        Some(Command::Acp) => run_acp(ctx).await,
        Some(Command::Plugin { action }) => run_plugin(&ctx, action).await,
        Some(Command::Mcp {
            action: crate::tui::mcp::McpAction::Serve,
        }) => run_mcp_serve(ctx).await,
        Some(Command::Mcp { action }) => run_mcp(&ctx, action).await,
    }
}

async fn run_plugin(ctx: &Context, action: crate::plugins::PluginAction) -> Result<i32, CliError> {
    let cwd = std::env::current_dir().map_err(CliError::io("."))?;
    let project = Project::detect(&cwd).ok();
    let flags = crate::flags::FlagsCache::load(ctx.home.root(), ctx.config.server.url.as_ref());
    let trusted = match &project {
        Some(p) => ctx.global.trust_project || trust::state(ctx.home.root(), &p.root)?.trusted(),
        None => false,
    };
    let plugin_ctx = crate::plugins::PluginContext {
        home: &ctx.home,
        config: &ctx.config,
        flags: &flags,
        project: project.as_ref(),
        trusted,
    };
    for line in crate::plugins::run(&plugin_ctx, action, &cwd).await? {
        println!("{line}");
    }
    Ok(0)
}

async fn run_mcp(ctx: &Context, action: crate::tui::mcp::McpAction) -> Result<i32, CliError> {
    let cwd = std::env::current_dir().map_err(CliError::io("."))?;
    let project = Project::detect(&cwd).ok();
    let flags = crate::flags::FlagsCache::load(ctx.home.root(), ctx.config.server.url.as_ref());
    let trusted = match &project {
        Some(p) => ctx.global.trust_project || trust::state(ctx.home.root(), &p.root)?.trusted(),
        None => false,
    };
    let (settings, plugins) = match &project {
        Some(p) => {
            let ext = crate::extensions::load(&ctx.home, p, trusted, &ctx.config, &flags);
            (ext.settings.clone(), ext.plugin_mcp.clone())
        }
        None => (manthan_settings::EffectiveSettings::default(), Vec::new()),
    };
    let lines = crate::tui::mcp::run(
        &ctx.home,
        project.as_ref(),
        &settings,
        trusted,
        &plugins,
        action,
    )
    .await?;
    for line in lines {
        println!("{line}");
    }
    Ok(0)
}

fn parse_thread(text: &str) -> Result<ThreadId, CliError> {
    text.trim()
        .parse()
        .map_err(|_| CliError::Config(format!("{text} is not a thread id (thr_…)")))
}

async fn run_tui(ctx: Context, resume: tui::Resume, started: Instant) -> Result<i32, CliError> {
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return Err(CliError::Config(NO_TERMINAL.into()));
    }
    let project = Project::current()?;
    let options = tui::TuiOptions {
        cli_rules: ctx.cli_rules(),
        settings: ctx.global.settings.clone(),
        model: ctx.model()?,
        color: ctx.color(),
        allow_bypass: allow_bypass(),
        trust_project: ctx.global.trust_project,
        home: ctx.home,
        config: ctx.config,
        project,
        resume,
        providers: None,
        config_path: ctx.config_path,
        env: ctx.env,
        sets: ctx.sets,
    };
    let exit = tui::run(options, started, ctx.global.exit_after_first_frame).await?;
    if let Some(id) = exit.thread {
        println!("Resume this session with: manthan resume {id}");
    }
    Ok(0)
}

async fn run_exec(
    ctx: Context,
    task: String,
    output: exec::OutputFormat,
    resume: Option<String>,
) -> Result<i32, CliError> {
    let task = if task == "-" {
        let mut text = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)
            .map_err(CliError::io("stdin"))?;
        text
    } else {
        task
    };
    if task.trim().is_empty() {
        return Err(CliError::Config("the task is empty".into()));
    }
    let resume = resume.as_deref().map(parse_thread).transpose()?;
    let project = Project::current()?;
    let trusted =
        ctx.global.trust_project || trust::state(ctx.home.root(), &project.root)?.trusted();
    let runtime = Runtime::build(RuntimeSpec {
        cli_rules: ctx.cli_rules(),
        settings: ctx.global.settings.clone(),
        model: ctx.model()?,
        trust_project: trusted,
        allow_bypass: allow_bypass(),
        approvals: std::sync::Arc::new(approval::ExecApprovalUi),
        providers: None,
        mcp_servers: Vec::new(),
        home: ctx.home,
        config: ctx.config,
        project,
    })
    .await?;
    let mut out = std::io::stdout().lock();
    let mut err = std::io::stderr();
    let interrupt = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    exec::run(
        &runtime, &task, resume, output, &mut out, &mut err, interrupt,
    )
    .await
}

/// `manthan mcp serve`: stdout carries the protocol, so warnings go to stderr.
async fn run_mcp_serve(ctx: Context) -> Result<i32, CliError> {
    let project = Project::current()?;
    let trusted =
        ctx.global.trust_project || trust::state(ctx.home.root(), &project.root)?.trusted();
    let runtime = Runtime::build(RuntimeSpec {
        cli_rules: ctx.cli_rules(),
        settings: ctx.global.settings.clone(),
        model: ctx.model()?,
        trust_project: trusted,
        allow_bypass: allow_bypass(),
        approvals: std::sync::Arc::new(approval::ExecApprovalUi),
        providers: None,
        mcp_servers: Vec::new(),
        home: ctx.home,
        config: ctx.config,
        project,
    })
    .await?;
    for warning in &runtime.warnings {
        eprintln!("warning: {warning}");
    }
    let backend = std::sync::Arc::new(crate::mcp_serve::CliBackend::new(runtime));
    manthan_mcp::serve::serve_stdio(backend)
        .await
        .map_err(|e| CliError::Agent(e.to_string()))?;
    Ok(0)
}

async fn run_app_server(ctx: Context, listen: &str) -> Result<i32, CliError> {
    let project = Project::current()?;
    let trusted =
        ctx.global.trust_project || trust::state(ctx.home.root(), &project.root)?.trusted();
    let spec = RuntimeSpec {
        cli_rules: ctx.cli_rules(),
        settings: ctx.global.settings.clone(),
        model: ctx.model()?,
        trust_project: trusted,
        allow_bypass: allow_bypass(),
        // Replaced by the app-server's own: approvals go to the connected client.
        approvals: std::sync::Arc::new(approval::ExecApprovalUi),
        providers: None,
        mcp_servers: Vec::new(),
        home: ctx.home,
        config: ctx.config,
        project,
    };
    crate::app_server::run(spec, listen).await
}

/// `manthan acp`: each session builds its own agent for the folder the editor names.
async fn run_acp(ctx: Context) -> Result<i32, CliError> {
    let spec = crate::acp::AcpSpec {
        cli_rules: ctx.cli_rules(),
        settings: ctx.global.settings.clone(),
        model: ctx.model()?,
        trust_project: ctx.global.trust_project,
        allow_bypass: allow_bypass(),
        providers: None,
        home: ctx.home,
        config: ctx.config,
    };
    crate::acp::run(spec).await
}

async fn run_sessions(ctx: Context, action: SessionsAction) -> Result<i32, CliError> {
    ctx.home.ensure()?;
    let store = manthan_store::SqliteSessionStore::open(&ctx.home).await?;
    let project = |all: bool| -> Result<Option<ProjectKey>, CliError> {
        if all {
            Ok(None)
        } else {
            Ok(Some(ProjectKey::for_root(&Project::current()?.root)))
        }
    };
    let now = UnixMillis(crate::files::now_ms());
    match action {
        SessionsAction::List { all, limit } => {
            let list = sessions::list(&store, project(all)?, limit).await?;
            if list.is_empty() {
                println!("No sessions.");
            }
            for meta in &list {
                println!("{}", sessions::line(meta, now));
            }
        }
        SessionsAction::Search { query, all } => {
            let lines = sessions::search(&store, &query, project(all)?, now).await?;
            if lines.is_empty() {
                println!("Nothing found.");
            }
            for line in lines {
                println!("{line}");
            }
        }
    }
    store.close().await;
    Ok(0)
}

fn prompt(question: &str) -> Result<String, CliError> {
    if !std::io::stdin().is_terminal() {
        return Err(CliError::Config(format!(
            "{question}: give it as a flag (stdin is not a terminal)"
        )));
    }
    print!("{question}: ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut line)
        .map_err(CliError::io("stdin"))?;
    Ok(line.trim().to_owned())
}

fn run_config(ctx: &Context, action: ConfigAction) -> Result<i32, CliError> {
    match action {
        ConfigAction::Path => {
            println!("{}", ctx.config_path.display());
            Ok(0)
        }
        ConfigAction::Init {
            provider,
            kind,
            base_url,
            api_key_env,
            default_model,
        } => {
            let kind = match kind {
                Some(k) => k,
                None => prompt("kind (anthropic, openai, openai-compatible, manthan-server)")?,
            };
            let base_url = match base_url {
                Some(u) => u,
                None => prompt("API base URL")?,
            };
            let needs_key = matches!(kind.as_str(), "anthropic" | "openai");
            let api_key_env = match api_key_env {
                Some(v) => Some(v),
                None if needs_key => Some(prompt("environment variable holding the API key")?),
                None => None,
            };
            let provider_config: manthan_providers::ProviderConfig =
                serde_json::from_value(serde_json::json!({
                    "kind": kind,
                    "base_url": base_url,
                    "api_key_env": api_key_env,
                }))
                .map_err(|e| CliError::Config(format!("provider {provider}: {e}")))?;
            ctx.home.ensure()?;
            config::apply_provider(
                &ctx.config_path,
                &provider,
                &provider_config,
                default_model.as_deref(),
            )?;
            println!(
                "Added [providers.{provider}] to {}.",
                ctx.config_path.display()
            );
            Ok(0)
        }
    }
}

fn choose_model(models: &[String]) -> Option<String> {
    if !std::io::stdin().is_terminal() {
        let first = models.first().cloned();
        if let Some(m) = &first {
            println!("Selected model {m} (change it with --model or /model).");
        }
        return first;
    }
    println!("Models on this server:");
    for (i, m) in models.iter().enumerate() {
        println!("  {}. {m}", i + 1);
    }
    let answer = prompt("Pick a model by number (Enter: 1)").ok()?;
    let index = if answer.is_empty() {
        0
    } else {
        answer.parse::<usize>().ok()?.checked_sub(1)?
    };
    models.get(index).cloned()
}
