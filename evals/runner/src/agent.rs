//! Driving the agent (`manthan-agent-core`, the same engine `manthan exec` runs) on one task:
//! real built-in tools, real permission engine, real stores in a throwaway home, and the
//! provider under test.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use futures::StreamExt;
use manthan_agent_core::setup::effective_tools_config;
use manthan_agent_core::{
    Agent, AgentConfig, AgentDeps, CoreAgent, ThreadOptions, builtin_tools, open_stores,
};
use manthan_agent_protocol::{
    ApprovalDecision, ApprovalRequest, Event, EventEnvelope, ItemKind, ModelRef, Op,
    PermissionMode, SystemClock, TurnStatus, Usage, UserContent, UserInput,
};
use manthan_permissions::{ApprovalUi, CliRules, LoadOptions, OrgPolicy, RuleEngine};
use manthan_providers::{Credentials, ModelOverrides, ProviderConfig, ProviderKind};
use manthan_store::ManthanHome;
use serde::{Deserialize, Serialize};

use crate::check::SCRUBBED_ENV;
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
    /// Wall-clock limit.
    pub timeout: Duration,
    /// Most model calls.
    pub max_steps: u32,
}

/// What happened while the agent worked on a task.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentRun {
    /// How the turn ended (`completed`, `interrupted`, `failed`), or `timeout`, or `error`
    /// when the agent could not start.
    pub status: String,
    /// The turn's error message, if any.
    pub error: Option<String>,
    /// The agent's text replies, joined (the "answer" explain tasks are checked on).
    pub answer: String,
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

/// Runs the agent on `prompt` in `work` (the repo copy) and records what it did. When
/// `events_log` is given, every event is written there as one JSON line.
pub async fn run_agent(
    settings: &ProviderSettings,
    credentials: &Credentials,
    work: &Path,
    prompt: &str,
    limits: RunLimits,
    events_log: Option<PathBuf>,
) -> AgentRun {
    let started = Instant::now();
    let mut run = match drive(settings, credentials, work, prompt, limits, events_log).await {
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

#[allow(clippy::too_many_lines)] // one linear sequence: set up, run, tear down
async fn drive(
    settings: &ProviderSettings,
    credentials: &Credentials,
    work: &Path,
    prompt: &str,
    limits: RunLimits,
    events_log: Option<PathBuf>,
) -> Result<AgentRun, String> {
    let home_dir = TempDir::new("home").map_err(|e| format!("temp home: {e}"))?;
    let home = ManthanHome::new(home_dir.path());
    let config = eval_config(settings, limits.max_steps);
    let provider =
        manthan_providers::build(PROVIDER_NAME, &config.providers[PROVIDER_NAME], credentials)
            .map_err(|e| e.to_string())?;
    let permissions = RuleEngine::load(
        LoadOptions {
            manthan_home: home_dir.path().to_path_buf(),
            project_root: work.to_path_buf(),
            // The real home, so the built-in denies cover the real `~/.ssh`, keychains, ...;
            // settings come from the throwaway Manthan home only.
            user_home: std::env::home_dir(),
            allow_bypass: false,
            inspect_fs: true,
            trust_project_settings: false,
        },
        eval_rules(),
        OrgPolicy::default(),
    )
    .map_err(|e| format!("permissions: {e}"))?;
    let stores = open_stores(&home, &config)
        .await
        .map_err(|e| e.message.clone())?;
    let tools = builtin_tools(&config);
    let approvals = Arc::new(DenyApprovals::default());
    let deps = AgentDeps {
        providers: BTreeMap::from([(PROVIDER_NAME.to_owned(), provider)]),
        tools: tools.tools,
        permissions: Arc::new(permissions),
        approvals: approvals.clone(),
        sessions: stores.sessions.clone(),
        transcripts: stores.transcripts.clone(),
        memory: stores.memory.clone(),
        clock: Arc::new(SystemClock),
        home,
        config: Arc::new(config),
    };
    let agent = CoreAgent::new(deps).with_thread_resources(tools.resources);
    let thread = agent
        .start_thread(ThreadOptions {
            cwd: work.to_path_buf(),
            project_root: work.to_path_buf(),
            model: model_ref(settings),
            mode: PermissionMode::AcceptEdits,
        })
        .await
        .map_err(|e| e.message.clone())?;
    let mut events = thread.subscribe();
    thread
        .submit(Op::StartTurn {
            input: UserInput {
                content: vec![UserContent::Text {
                    text: prompt.to_owned(),
                }],
            },
        })
        .await
        .map_err(|e| e.message.clone())?;

    let log = events_log.and_then(|p| std::fs::File::create(p).ok());
    let log = Mutex::new(log.map(std::io::BufWriter::new));
    let mut tally = Tally::default();
    let deadline = tokio::time::Instant::now() + limits.timeout;
    let mut timed_out = false;
    loop {
        let next = if timed_out {
            // After the interrupt: a short grace for the turn to close.
            tokio::time::timeout(Duration::from_secs(15), events.next()).await
        } else {
            tokio::time::timeout_at(deadline, events.next()).await
        };
        match next {
            Ok(Some(envelope)) => {
                write_event(&log, &envelope);
                if tally.add(&envelope.event) {
                    break;
                }
            }
            Ok(None) => {
                tally.status.get_or_insert_with(|| "error".to_owned());
                tally
                    .error
                    .get_or_insert_with(|| "event stream ended".to_owned());
                break;
            }
            Err(_) if timed_out => break,
            Err(_) => {
                timed_out = true;
                let _ = thread.submit(Op::Interrupt).await;
            }
        }
    }
    if let Some(w) = log.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
        let _ = w.flush();
    }
    let _ = thread.shutdown().await;
    stores.sessions.close().await;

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

fn write_event(log: &Mutex<Option<std::io::BufWriter<std::fs::File>>>, event: &EventEnvelope) {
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
    texts: Vec<String>,
    usage: Usage,
    model_calls: u64,
    tool_calls: u64,
    tool_errors: u64,
    tools_used: BTreeMap<String, u64>,
    warnings: Vec<String>,
}

impl Tally {
    /// Adds one event; `true` once the turn is over.
    fn add(&mut self, event: &Event) -> bool {
        match event {
            Event::ItemCompleted { item } => match &item.kind {
                ItemKind::AssistantText { text } if !text.trim().is_empty() => {
                    self.texts.push(text.clone());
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
                self.usage = *usage;
                self.error = error.as_ref().map(|e| e.message.clone());
                return true;
            }
            _ => {}
        }
        false
    }

    fn finish(self) -> AgentRun {
        AgentRun {
            status: self.status.unwrap_or_else(|| "error".to_owned()),
            error: self.error,
            answer: self.texts.join("\n\n"),
            duration_ms: 0,
            usage: self.usage,
            model_calls: self.model_calls,
            tool_calls: self.tool_calls,
            tool_errors: self.tool_errors,
            tools_used: self.tools_used,
            approvals_denied: 0,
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
    fn no_overrides_without_flags() {
        let mut s = settings();
        s.context_window = None;
        assert!(s.provider_config().models.is_empty());
    }
}
