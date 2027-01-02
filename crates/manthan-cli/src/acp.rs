//! `manthan acp`: the agent for editors that speak the Agent Client Protocol (Zed, JetBrains
//! IDEs, Neovim and Emacs plugins), on stdio (`docs/specs/acp.md`).
//!
//! Each ACP session gets an agent built the way `manthan` builds one for that folder: its
//! project settings, trust, permission engine, sandbox and MCP servers, plus the servers the
//! client sends. stdout carries ACP messages only; logs and warnings go to stderr. End of input,
//! Ctrl-C and SIGTERM close every session and exit 0.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use manthan_acp::wire::Implementation;
use manthan_acp::{AcpDeps, AcpServer, Engine, EngineRequest, Engines, SlashCommand};
use manthan_agent_core::{Agent, AgentConfig, ThreadHandle, ThreadOptions, open_stores};
use manthan_agent_protocol::{AgentError, ForkPoint, ModelRef, ThreadId};
use manthan_app_server::ClientApprovals;
use manthan_app_server::transport::LineConnection;
use manthan_permissions::CliRules;
use manthan_providers::ModelProvider;
use manthan_store::ManthanHome;
use tokio_util::sync::CancellationToken;

use crate::CliError;
use crate::project::Project;
use crate::runtime::{Runtime, RuntimeSpec};

/// How long listing one provider's models may take when a session opens.
const MODEL_LIST_TIMEOUT: Duration = Duration::from_secs(5);

/// What every session's agent is built from: the command line and `config.toml`.
#[derive(Clone)]
pub struct AcpSpec {
    /// The Manthan home.
    pub home: ManthanHome,
    /// Loaded `config.toml`.
    pub config: AgentConfig,
    /// `--allow`, `--ask`, `--deny`, `--mode`.
    pub cli_rules: CliRules,
    /// `--settings`.
    pub settings: Option<String>,
    /// `--model`.
    pub model: Option<ModelRef>,
    /// `--trust-project`.
    pub trust_project: bool,
    /// `MANTHAN_CLI_ALLOW_BYPASS=1`.
    pub allow_bypass: bool,
    /// Providers to use instead of building them from config (tests).
    pub providers: Option<BTreeMap<String, Arc<dyn ModelProvider>>>,
}

/// Builds an agent per session with [`Runtime::build`].
pub struct CliEngines {
    spec: AcpSpec,
    /// The providers' models, listed once when the first session opens.
    models: tokio::sync::OnceCell<Vec<ModelRef>>,
}

impl CliEngines {
    /// Engines over `spec`.
    #[must_use]
    pub fn new(spec: AcpSpec) -> Self {
        Self {
            spec,
            models: tokio::sync::OnceCell::new(),
        }
    }
}

/// The runtime a session's agent came from, kept alive as long as the agent.
struct HeldAgent {
    runtime: Runtime,
}

#[async_trait]
impl Agent for HeldAgent {
    async fn start_thread(
        &self,
        options: ThreadOptions,
    ) -> Result<Arc<dyn ThreadHandle>, AgentError> {
        self.runtime.agent.start_thread(options).await
    }

    async fn resume_thread(
        &self,
        id: ThreadId,
        options: ThreadOptions,
    ) -> Result<Arc<dyn ThreadHandle>, AgentError> {
        self.runtime.agent.resume_thread(id, options).await
    }

    async fn fork_thread(
        &self,
        fork: ForkPoint,
        options: ThreadOptions,
    ) -> Result<Arc<dyn ThreadHandle>, AgentError> {
        self.runtime.agent.fork_thread(fork, options).await
    }
}

/// Every model the providers list (each within [`MODEL_LIST_TIMEOUT`]); failures are skipped.
async fn list_models(providers: &BTreeMap<String, Arc<dyn ModelProvider>>) -> Vec<ModelRef> {
    let mut out = Vec::new();
    for (name, provider) in providers {
        match tokio::time::timeout(MODEL_LIST_TIMEOUT, provider.list_models()).await {
            Ok(Ok(models)) => out.extend(models.into_iter().map(|m| ModelRef {
                provider: name.clone(),
                model: m.id,
            })),
            Ok(Err(e)) => tracing::debug!(provider = %name, "listing models failed: {e}"),
            Err(_) => tracing::debug!(provider = %name, "listing models timed out"),
        }
    }
    out
}

#[async_trait]
impl Engines for CliEngines {
    async fn engine(&self, request: EngineRequest) -> Result<Engine, String> {
        let spec = self.spec.clone();
        let project = Project::detect(&request.cwd).map_err(|e| e.to_string())?;
        let trusted = spec.trust_project
            || crate::trust::state(spec.home.root(), &project.root)
                .map_err(|e| e.to_string())?
                .trusted();
        let runtime = Runtime::build(RuntimeSpec {
            home: spec.home,
            config: spec.config,
            project,
            cli_rules: spec.cli_rules,
            settings: spec.settings,
            model: spec.model,
            trust_project: trusted,
            allow_bypass: spec.allow_bypass,
            approvals: Arc::new(ClientApprovals),
            providers: spec.providers,
            mcp_servers: request.mcp_servers,
        })
        .await
        .map_err(|e| e.to_string())?;
        let mut models = self
            .models
            .get_or_init(|| list_models(&runtime.providers))
            .await
            .clone();
        if let Some(current) = &runtime.model
            && !models.contains(current)
        {
            models.insert(0, current.clone());
        }
        let commands = if runtime.config.commands.enabled {
            runtime
                .extensions
                .skills
                .commands
                .iter()
                .map(|c| SlashCommand {
                    name: c.qualified_name(),
                    description: c.about(),
                    hint: c.meta.argument_hint.clone().filter(|h| !h.is_empty()),
                })
                .collect()
        } else {
            Vec::new()
        };
        Ok(Engine {
            model: runtime.model.clone(),
            models,
            mode: runtime.permissions.mode(),
            modes: runtime.modes(),
            commands,
            warnings: runtime.warnings.clone(),
            agent: Arc::new(HeldAgent { runtime }),
        })
    }
}

/// Serves ACP on stdio until stdin ends or a stop signal arrives. Returns the exit code.
pub async fn run(spec: AcpSpec) -> Result<i32, CliError> {
    spec.home.ensure()?;
    let stores = open_stores(&spec.home, &spec.config).await?;
    let server = AcpServer::new(AcpDeps {
        engines: Arc::new(CliEngines::new(spec)),
        sessions: stores.sessions,
        transcripts: stores.transcripts,
        agent_info: Implementation {
            name: "manthan".to_owned(),
            title: Some("Manthan".to_owned()),
            version: env!("CARGO_PKG_VERSION").to_owned(),
        },
    });
    let stop = CancellationToken::new();
    let signals = tokio::spawn(crate::app_server::stop_on_signal(stop.clone()));
    server.serve_until(LineConnection::stdio(), stop).await;
    signals.abort();
    Ok(0)
}
