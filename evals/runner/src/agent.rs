//! Driving the agent on one task, built the way `manthan exec` builds it
//! (`manthan_cli::runtime::Runtime`): real built-in tools, real permission engine, real stores,
//! settings, MCP servers, hooks and skills from a throwaway home, and the provider under test.
//! A task's session is its first prompt plus any later messages and rewinds.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use futures::StreamExt;
use manthan_agent_core::setup::effective_tools_config;
use manthan_agent_core::{Agent, AgentConfig, ThreadHandle, ThreadOptions};
use manthan_agent_protocol::{
    ApprovalDecision, ApprovalRequest, CheckpointId, Event, EventEnvelope, ItemKind, ModelRef, Op,
    PermissionMode, RewindScope, TurnId, TurnStatus, Usage, UserContent, UserInput,
};
use manthan_cli::project::Project;
use manthan_cli::runtime::{Runtime, RuntimeSpec};
use manthan_permissions::{ApprovalUi, CliRules};
use manthan_providers::{Credentials, ModelOverrides, ProviderConfig, ProviderKind};
use manthan_store::ManthanHome;
use serde::{Deserialize, Serialize};

use crate::check::SCRUBBED_ENV;
use crate::setup::{Placeholders, apply_config, copy_home};
use crate::task::{Step, Task};
use crate::workdir::TempDir;

/// The provider config name the runner registers the endpoint under.
pub const PROVIDER_NAME: &str = "eval";

/// How to reach the model under test. Everything comes from flags or the environment.
#[derive(Debug, Clone)]
pub struct ProviderSettings {
    /// Wire protocol.
    pub kind: ProviderKind,
    /// API base URL (e.g. `<server>/v1`).
    pub base_url: url::Url,
    /// Model id as the endpoint names it.
    pub model: String,
    /// Name of the environment variable holding the API key (never the key itself).
    pub api_key_env: Option<String>,
    /// Context window, for endpoints that do not report one.
    pub context_window: Option<u64>,
    /// Output-token cap per model call.
    pub max_output_tokens: Option<u64>,
    /// Agent settings laid over the defaults for every task (`--agent-config`).
    pub agent_config: Option<toml::Table>,
}

impl ProviderSettings {
    /// The `[providers.eval]` table these settings stand for.
    ///
    /// # Panics
    /// Never: a kind and a URL always make a valid table.
    pub fn provider_config(&self) -> ProviderConfig {
        let mut models = BTreeMap::new();
        if self.context_window.is_some() || self.max_output_tokens.is_some() {
            models.insert(
                self.model.clone(),
                ModelOverrides {
                    context_window: self.context_window,
                    max_output_tokens: self.max_output_tokens,
                    vision: None,
                    tool_calling: None,
                },
            );
        }
        // Start from the documented defaults of `ProviderConfig` and set what the flags say.
        let mut config: ProviderConfig = serde_json::from_value(serde_json::json!({
            "kind": self.kind,
            "base_url": self.base_url,
        }))
        .expect("kind and base_url make a valid provider config");
        config.api_key_env.clone_from(&self.api_key_env);
        config.models = models;
        config
    }
}

/// Limits for one agent run.
#[derive(Debug, Clone, Copy)]
pub struct RunLimits {
    /// Wall-clock limit for the whole session.
    pub timeout: Duration,
    /// Most model calls per turn.
    pub max_steps: u32,
}

/// What one task's session is: its steps and what it adds to the setup.
#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    /// Messages and rewinds, in order.
    pub steps: Vec<Step>,
    /// The task's `[config]` table (placeholders not yet filled).
    pub config: Option<toml::Table>,
    /// The task's `home/` directory.
    pub home: Option<PathBuf>,
    /// A smaller context window for this task.
    pub context_window: Option<u64>,
    /// The task directory, for `{{task_dir}}`.
    pub task_dir: PathBuf,
    /// The suite directory, for `{{tasks_dir}}`.
    pub tasks_dir: PathBuf,
}

impl Session {
    /// The session of `task`.
    pub fn of(task: &Task) -> Self {
        Self {
            steps: task.spec.steps(),
            config: task.spec.config.clone(),
            home: task.home(),
            context_window: task.spec.context_window,
            task_dir: task.dir.clone(),
            tasks_dir: task.suite_dir(),
        }
    }
}

/// What happened while the agent worked on a task. Also what a checker reads as `EVAL_RUN`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentRun {
    /// How the last turn ended (`completed`, `interrupted`, `failed`), or `timeout`, or
    /// `error` when the agent could not start.
    pub status: String,
    /// The turn's error message, if any.
    pub error: Option<String>,
    /// The agent's text replies in the last message turn, joined (the "answer" explain tasks
    /// are checked on).
    pub answer: String,
    /// The replies of every message turn, in order.
    pub answers: Vec<String>,
    /// Message turns that ended.
    pub turns: u64,
    /// Wall time of the agent run, in milliseconds.
    pub duration_ms: u64,
    /// Summed token use.
    pub usage: Usage,
    /// Model calls.
    pub model_calls: u64,
    /// Tool calls made.
    pub tool_calls: u64,
    /// Tool calls whose result was an error (bad input, failed edit, denied, ...).
    pub tool_errors: u64,
    /// Calls per tool name.
    pub tools_used: BTreeMap<String, u64>,
    /// Approval prompts the runner answered with "deny" (the run is non-interactive).
    pub approvals_denied: u64,
    /// Times the context was compacted.
    pub compactions: u64,
    /// Checkpoints taken.
    pub checkpoints: u64,
    /// Rewinds done.
    pub rewinds: u64,
    /// Hook runs, by event name (`PreToolUse`, ...).
    pub hooks: BTreeMap<String, u64>,
    /// Warnings the agent emitted (retries, step limit, ...).
    pub warnings: Vec<String>,
}

/// Answers every approval prompt with a deny, counting them: eval runs are non-interactive,
/// like `manthan exec` without `--allow` rules.
#[derive(Default)]
struct DenyApprovals(AtomicU64);

#[async_trait]
impl ApprovalUi for DenyApprovals {
    async fn ask(&self, _request: ApprovalRequest) -> ApprovalDecision {
        self.0.fetch_add(1, Ordering::Relaxed);
        ApprovalDecision::Deny {
            note: Some(
                "This is a non-interactive run: nothing can be approved. Stay inside the \
                 project directory and do not use the network."
                    .to_owned(),
            ),
        }
    }
}

/// The agent config for eval runs: the defaults, plus the provider, the step limit, and
/// build-directory variables kept away from commands so builds stay inside the repo copy.
pub fn eval_config(settings: &ProviderSettings, max_steps: u32) -> AgentConfig {
    let mut config = AgentConfig::default();
    config
        .providers
        .insert(PROVIDER_NAME.to_owned(), settings.provider_config());
    config.model = Some(model_ref(settings));
    config.agent.max_steps = max_steps;
    config.store.sync_transcripts = false;
    config.tools = effective_tools_config(&config);
    for name in SCRUBBED_ENV {
        if !config.tools.bash_env_remove.iter().any(|n| n == name) {
            config.tools.bash_env_remove.push((*name).to_owned());
        }
    }
    config
}

/// The config of one task: [`eval_config`] with the task's context window and its
/// `[config]` table (placeholders filled) laid over it.
pub fn session_config(
    settings: &ProviderSettings,
    max_steps: u32,
    session: &Session,
    fill: &Placeholders,
) -> Result<AgentConfig, String> {
    let mut settings = settings.clone();
    if let Some(window) = session.context_window {
        settings.context_window = Some(settings.context_window.map_or(window, |w| w.min(window)));
    }
    let mut config = eval_config(&settings, max_steps);
    if let Some(table) = &settings.agent_config {
        config = apply_config(&config, table)?;
    }
    match &session.config {
        Some(table) => apply_config(&config, &fill.fill_table(table)?),
        None => Ok(config),
    }
}

fn model_ref(settings: &ProviderSettings) -> ModelRef {
    ModelRef {
        provider: PROVIDER_NAME.to_owned(),
        model: settings.model.clone(),
    }
}

/// The permission rules of an eval run: edits inside the project run (`accept-edits`),
/// commands run, the network is denied; anything else asks and is denied.
pub fn eval_rules() -> CliRules {
    CliRules {
        allow: vec!["Bash".to_owned()],
        ask: Vec::new(),
        deny: vec!["WebFetch".to_owned()],
        mode: Some(PermissionMode::AcceptEdits),
    }
}

/// Runs the session on `work` (the repo copy) and records what the agent did. When
/// `events_log` is given, every event is written there as one JSON line.
pub async fn run_agent(
    settings: &ProviderSettings,
    credentials: &Credentials,
    work: &Path,
    session: &Session,
    limits: RunLimits,
    events_log: Option<PathBuf>,
) -> AgentRun {
    let started = Instant::now();
    let mut run = match drive(settings, credentials, work, session, limits, events_log).await {
        Ok(run) => run,
        Err(message) => AgentRun {
            status: "error".to_owned(),
            error: Some(message),
            ..AgentRun::default()
        },
    };
    run.duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    run
}

type EventLog = Mutex<Option<std::io::BufWriter<std::fs::File>>>;

/// Builds the agent as `manthan exec` does (`manthan_cli::runtime::Runtime`): the eval
/// config, the throwaway home with the task's files, the eval permission rules, and the
/// provider under test.
async fn build(
    settings: &ProviderSettings,
    credentials: &Credentials,
    work: &Path,
    session: &Session,
    limits: RunLimits,
    home_dir: &TempDir,
    approvals: Arc<DenyApprovals>,
) -> Result<Runtime, String> {
    let fill = Placeholders {
        task_dir: session.task_dir.clone(),
        tasks_dir: session.tasks_dir.clone(),
        work: work.to_path_buf(),
        home: home_dir.path().to_path_buf(),
    };
    let config = session_config(settings, limits.max_steps, session, &fill)?;
    if let Some(files) = &session.home {
        copy_home(files, home_dir.path(), &fill)?;
    }
    let provider =
        manthan_providers::build(PROVIDER_NAME, &config.providers[PROVIDER_NAME], credentials)
            .map_err(|e| e.to_string())?;
    Runtime::build(RuntimeSpec {
        home: ManthanHome::new(home_dir.path()),
        config,
        project: Project {
            cwd: work.to_path_buf(),
            root: work.to_path_buf(),
        },
        cli_rules: eval_rules(),
        settings: None,
        model: Some(model_ref(settings)),
        trust_project: false,
        allow_bypass: false,
        approvals,
        providers: Some(BTreeMap::from([(PROVIDER_NAME.to_owned(), provider)])),
        mcp_servers: Vec::new(),
    })
    .await
    .map_err(|e| e.to_string())
}

/// Rewinds to the checkpoint of message turn `turn` (1-based), or notes why it could not.
async fn rewind(
    thread: &dyn ThreadHandle,
    (turn, scope, before): (u32, RewindScope, bool),
    events: &mut (impl futures::Stream<Item = EventEnvelope> + Unpin),
    tally: &mut Tally,
    log: &EventLog,
) {
    let Some(checkpoint_id) = checkpoint_of(turn, events, tally, log).await else {
        tally
            .warnings
            .push(format!("rewind: no checkpoint for message turn {turn}"));
        return;
    };
    let op = if before {
        Op::RewindBefore {
            checkpoint_id,
            scope,
        }
    } else {
        Op::Rewind {
            checkpoint_id,
            scope,
        }
    };
    if let Err(e) = thread.submit(op).await {
        tally.warnings.push(format!("rewind: {}", e.message));
    }
}

async fn drive(
    settings: &ProviderSettings,
    credentials: &Credentials,
    work: &Path,
    session: &Session,
    limits: RunLimits,
    events_log: Option<PathBuf>,
) -> Result<AgentRun, String> {
    let home_dir = TempDir::new("home").map_err(|e| format!("temp home: {e}"))?;
    let approvals = Arc::new(DenyApprovals::default());
    let runtime = build(
        settings,
        credentials,
        work,
        session,
        limits,
        &home_dir,
        approvals.clone(),
    )
    .await?;
    let thread = runtime
        .agent
        .start_thread(ThreadOptions {
            cwd: work.to_path_buf(),
            project_root: work.to_path_buf(),
            model: model_ref(settings),
            mode: PermissionMode::AcceptEdits,
        })
        .await
        .map_err(|e| e.message.clone())?;
    let mut events = thread.subscribe();
    let log: EventLog = Mutex::new(
        events_log
            .and_then(|p| std::fs::File::create(p).ok())
            .map(std::io::BufWriter::new),
    );
    let mut tally = Tally {
        warnings: runtime.warnings.clone(),
        ..Tally::default()
    };
    let deadline = tokio::time::Instant::now() + limits.timeout;
    let mut timed_out = false;
    for step in &session.steps {
        match step {
            Step::Prompt(text) => {
                tally.start_turn();
                thread
                    .submit(Op::StartTurn {
                        input: UserInput {
                            content: vec![UserContent::Text { text: text.clone() }],
                        },
                    })
                    .await
                    .map_err(|e| e.message.clone())?;
                timed_out = wait_turn(&*thread, &mut events, &mut tally, &log, deadline).await;
            }
            Step::Rewind {
                turn,
                scope,
                before,
            } => {
                rewind(
                    &*thread,
                    (*turn, *scope, *before),
                    &mut events,
                    &mut tally,
                    &log,
                )
                .await;
            }
        }
        if timed_out || tally.status.as_deref() == Some("error") {
            break;
        }
    }
    // Events that came right after the last step (a checkpoint, a rewind).
    while let Ok(Some(envelope)) =
        tokio::time::timeout(Duration::from_millis(200), events.next()).await
    {
        write_event(&log, &envelope);
        tally.add(&envelope.event);
    }
    if let Some(w) = log.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
        let _ = w.flush();
    }
    let _ = thread.shutdown().await;
    runtime.sessions.close().await;

    let mut run = tally.finish();
    if timed_out {
        "timeout".clone_into(&mut run.status);
        run.error = Some(format!(
            "no result within {}s; interrupted",
            limits.timeout.as_secs()
        ));
    }
    run.approvals_denied = approvals.0.load(Ordering::Relaxed);
    Ok(run)
}

/// Reads events until the running turn ends. At the deadline the turn is interrupted and
/// given a short grace to close; returns `true` then.
async fn wait_turn(
    thread: &dyn ThreadHandle,
    events: &mut (impl futures::Stream<Item = EventEnvelope> + Unpin),
    tally: &mut Tally,
    log: &EventLog,
    deadline: tokio::time::Instant,
) -> bool {
    let mut timed_out = false;
    loop {
        let next = if timed_out {
            tokio::time::timeout(Duration::from_secs(15), events.next()).await
        } else {
            tokio::time::timeout_at(deadline, events.next()).await
        };
        match next {
            Ok(Some(envelope)) => {
                write_event(log, &envelope);
                if tally.add(&envelope.event) {
                    return timed_out;
                }
            }
            Ok(None) => {
                tally.status = Some("error".to_owned());
                tally
                    .error
                    .get_or_insert_with(|| "event stream ended".to_owned());
                return timed_out;
            }
            Err(_) if timed_out => return true,
            Err(_) => {
                timed_out = true;
                let _ = thread.submit(Op::Interrupt).await;
            }
        }
    }
}

/// The checkpoint taken after message turn `turn` (1-based), waiting a moment for its event
/// when it has not come yet.
async fn checkpoint_of(
    turn: u32,
    events: &mut (impl futures::Stream<Item = EventEnvelope> + Unpin),
    tally: &mut Tally,
    log: &EventLog,
) -> Option<CheckpointId> {
    let index = usize::try_from(turn).ok()?.checked_sub(1)?;
    let wait = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let found = tally
            .turn_ids
            .get(index)
            .and_then(|t| tally.checkpoints.get(t))
            .copied();
        if found.is_some() {
            return found;
        }
        match tokio::time::timeout_at(wait, events.next()).await {
            Ok(Some(envelope)) => {
                write_event(log, &envelope);
                tally.add(&envelope.event);
            }
            _ => return None,
        }
    }
}

fn write_event(log: &EventLog, event: &EventEnvelope) {
    if let Some(w) = log.lock().unwrap_or_else(PoisonError::into_inner).as_mut()
        && let Ok(line) = serde_json::to_string(event)
    {
        let _ = writeln!(w, "{line}");
    }
}

/// Counts what the events show.
#[derive(Default)]
struct Tally {
    status: Option<String>,
    error: Option<String>,
    /// Replies per message turn.
    texts: Vec<Vec<String>>,
    turns: u64,
    usage: Usage,
    model_calls: u64,
    tool_calls: u64,
    tool_errors: u64,
    tools_used: BTreeMap<String, u64>,
    compactions: u64,
    rewinds: u64,
    hooks: BTreeMap<String, u64>,
    /// Message turns by start order.
    turn_ids: Vec<TurnId>,
    /// Checkpoint of each turn.
    checkpoints: BTreeMap<TurnId, CheckpointId>,
    warnings: Vec<String>,
}

impl Tally {
    fn start_turn(&mut self) {
        self.texts.push(Vec::new());
    }

    /// Adds one event; `true` once a turn is over.
    fn add(&mut self, event: &Event) -> bool {
        match event {
            Event::TurnStarted { turn_id, .. } => self.turn_ids.push(*turn_id),
            Event::ItemCompleted { item } => match &item.kind {
                ItemKind::AssistantText { text } if !text.trim().is_empty() => {
                    if self.texts.is_empty() {
                        self.start_turn();
                    }
                    if let Some(last) = self.texts.last_mut() {
                        last.push(text.clone());
                    }
                }
                ItemKind::ToolCall(call) => {
                    self.tool_calls += 1;
                    *self.tools_used.entry(call.tool.clone()).or_default() += 1;
                }
                ItemKind::ToolResult(result) if result.output.is_error => self.tool_errors += 1,
                _ => {}
            },
            Event::TokenUsage { .. } => self.model_calls += 1,
            Event::Warning { message } => self.warnings.push(message.clone()),
            Event::Compacted { .. } => self.compactions += 1,
            Event::CheckpointCreated { checkpoint } => {
                self.checkpoints.insert(checkpoint.turn_id, checkpoint.id);
            }
            Event::Rewound { .. } => self.rewinds += 1,
            Event::HookCompleted { event, .. } => {
                let name = serde_json::to_value(event)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_else(|| format!("{event:?}"));
                *self.hooks.entry(name).or_default() += 1;
            }
            Event::TurnCompleted {
                status,
                usage,
                error,
                ..
            } => {
                self.status = Some(
                    match status {
                        TurnStatus::Completed => "completed",
                        TurnStatus::Interrupted => "interrupted",
                        TurnStatus::Failed => "failed",
                        TurnStatus::InProgress => "in_progress",
                    }
                    .to_owned(),
                );
                self.turns += 1;
                self.usage.input_tokens += usage.input_tokens;
                self.usage.output_tokens += usage.output_tokens;
                self.usage.cache_read_tokens += usage.cache_read_tokens;
                self.usage.cache_write_tokens += usage.cache_write_tokens;
                self.error = error.as_ref().map(|e| e.message.clone());
                return true;
            }
            _ => {}
        }
        false
    }

    fn finish(self) -> AgentRun {
        let answers: Vec<String> = self.texts.iter().map(|t| t.join("\n\n")).collect();
        AgentRun {
            status: self.status.unwrap_or_else(|| "error".to_owned()),
            error: self.error,
            answer: answers.last().cloned().unwrap_or_default(),
            answers,
            turns: self.turns,
            duration_ms: 0,
            usage: self.usage,
            model_calls: self.model_calls,
            tool_calls: self.tool_calls,
            tool_errors: self.tool_errors,
            tools_used: self.tools_used,
            approvals_denied: 0,
            compactions: self.compactions,
            checkpoints: u64::try_from(self.checkpoints.len()).unwrap_or(u64::MAX),
            rewinds: self.rewinds,
            hooks: self.hooks,
            warnings: self.warnings,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> ProviderSettings {
        ProviderSettings {
            kind: ProviderKind::OpenaiCompatible,
            base_url: "http://127.0.0.1:9/v1".parse().unwrap(),
            model: "some-model".to_owned(),
            api_key_env: Some("SOME_KEY_VAR".to_owned()),
            context_window: Some(8192),
            max_output_tokens: None,
            agent_config: None,
        }
    }

    #[test]
    fn config_carries_the_flags_and_scrubs_secrets_and_build_dirs() {
        let config = eval_config(&settings(), 7);
        let provider = &config.providers[PROVIDER_NAME];
        assert_eq!(provider.kind, ProviderKind::OpenaiCompatible);
        assert_eq!(provider.api_key_env.as_deref(), Some("SOME_KEY_VAR"));
        assert_eq!(
            provider.models["some-model"].context_window,
            Some(8192),
            "context window override"
        );
        assert_eq!(config.agent.max_steps, 7);
        for name in ["SOME_KEY_VAR", "CARGO_TARGET_DIR"] {
            assert!(
                config.tools.bash_env_remove.iter().any(|n| n == name),
                "{name}"
            );
        }
    }

    #[test]
    fn a_task_can_shrink_the_window_and_switch_features_on() {
        let fill = Placeholders {
            task_dir: "/suite/t".into(),
            tasks_dir: "/suite".into(),
            work: "/w".into(),
            home: "/h".into(),
        };
        let session = Session {
            steps: vec![Step::Prompt("x".into())],
            config: Some(
                toml::from_str("[mcp]\nenabled = true\n[media]\nwhisper = \"{{task_dir}}/w\"\n")
                    .unwrap(),
            ),
            home: None,
            context_window: Some(4096),
            task_dir: "/suite/t".into(),
            tasks_dir: "/suite".into(),
        };
        let config = session_config(&settings(), 5, &session, &fill).unwrap();
        assert_eq!(
            config.providers[PROVIDER_NAME].models["some-model"].context_window,
            Some(4096)
        );
        assert!(config.mcp.enabled);
        assert_eq!(
            config.media.whisper.as_deref(),
            Some(Path::new("/suite/t/w"))
        );
        assert_eq!(config.agent.max_steps, 5);

        // A larger task window never grows the run's.
        let wide = Session {
            context_window: Some(1_000_000),
            config: None,
            ..session
        };
        let config = session_config(&settings(), 5, &wide, &fill).unwrap();
        assert_eq!(
            config.providers[PROVIDER_NAME].models["some-model"].context_window,
            Some(8192)
        );
    }

    #[test]
    fn the_run_config_goes_under_the_tasks_own() {
        let fill = Placeholders {
            task_dir: "/suite/t".into(),
            tasks_dir: "/suite".into(),
            work: "/w".into(),
            home: "/h".into(),
        };
        let mut session = Session {
            steps: vec![Step::Prompt("x".into())],
            config: None,
            home: None,
            context_window: None,
            task_dir: "/suite/t".into(),
            tasks_dir: "/suite".into(),
        };
        let mut run = settings();
        run.agent_config = Some(
            toml::from_str("[context]\nreasoning_last_step_only = true\ncompact_percent = 70\n")
                .unwrap(),
        );
        let config = session_config(&run, 5, &session, &fill).unwrap();
        assert!(config.context.reasoning_last_step_only);
        assert_eq!(config.context.compact_percent, 70);

        session.config = Some(toml::from_str("[context]\ncompact_percent = 50\n").unwrap());
        let config = session_config(&run, 5, &session, &fill).unwrap();
        assert!(config.context.reasoning_last_step_only);
        assert_eq!(config.context.compact_percent, 50);
    }

    #[test]
    fn the_tally_counts_turns_answers_and_checkpoints() {
        use manthan_agent_protocol::{Checkpoint, ModelRef};
        let mut t = Tally::default();
        let turn = TurnId::new_v7();
        let model = ModelRef {
            provider: "p".into(),
            model: "m".into(),
        };
        t.start_turn();
        assert!(!t.add(&Event::TurnStarted {
            turn_id: turn,
            model,
        }));
        assert!(!t.add(&Event::Compacted {
            tokens_before: 10,
            tokens_after: 5,
        }));
        let checkpoint = Checkpoint {
            id: CheckpointId::new_v7(),
            turn_id: turn,
            created_at: manthan_protocol::time::UnixMillis(0),
            through_item: manthan_agent_protocol::ItemId::new_v7(),
            files: Vec::new(),
        };
        let id = checkpoint.id;
        assert!(!t.add(&Event::CheckpointCreated { checkpoint }));
        assert!(t.add(&Event::TurnCompleted {
            turn_id: turn,
            status: TurnStatus::Completed,
            usage: Usage {
                input_tokens: 7,
                ..Usage::default()
            },
            error: None,
        }));
        assert_eq!(t.checkpoints.get(&t.turn_ids[0]), Some(&id));
        let run = t.finish();
        assert_eq!((run.turns, run.compactions, run.checkpoints), (1, 1, 1));
        assert_eq!(run.usage.input_tokens, 7);
        assert_eq!(run.status, "completed");
    }

    #[test]
    fn no_overrides_without_flags() {
        let mut s = settings();
        s.context_window = None;
        assert!(s.provider_config().models.is_empty());
    }
}
