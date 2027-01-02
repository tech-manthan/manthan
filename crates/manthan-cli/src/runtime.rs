//! Builds the agent from config: providers (with the device-login token or API keys), the
//! built-in tools, the permission engine (every settings layer: the managed file, the org
//! policy from the cached server flags and policy, `--settings` and the CLI rules, the local,
//! project and user files, with project trust), the audit log, and the stores under the
//! Manthan home.

use std::collections::BTreeMap;
use std::sync::Arc;

use manthan_agent_core::{
    AgentConfig, AgentDeps, CoreAgent, ThreadOptions, builtin_tools, open_stores,
};
use manthan_agent_protocol::{ModelRef, PermissionMode, SystemClock};
use manthan_permissions::{
    ApprovalUi, AuditLog, Audited, CliRules, EnginePolicy, LoadOptions, PermissionEngine,
    RuleEngine,
};
use manthan_providers::{Credentials, ModelProvider, ProviderKind};
use manthan_settings::{
    CliSettings, EffectiveSettings, LoadSpec, MergeOptions, SettingsPaths, load_layers,
};
use manthan_store::{JsonlTranscriptStore, ManthanHome, ProjectKey, SqliteSessionStore};

use crate::CliError;
use crate::approval::LocalAlways;
use crate::config::{model_label, normalize_model, parse_model_ref, server_of};
use crate::credentials::StoredLogin;
use crate::flags::FlagsCache;
use crate::policy::PolicyCache;
use crate::project::Project;

/// What to build.
pub struct RuntimeSpec {
    /// The Manthan home.
    pub home: ManthanHome,
    /// Loaded `config.toml` (env and flags applied).
    pub config: AgentConfig,
    /// Working directory and project root.
    pub project: Project,
    /// `--allow`, `--ask`, `--deny`, `--mode`.
    pub cli_rules: CliRules,
    /// `--settings`: a settings file path or a JSON object.
    pub settings: Option<String>,
    /// `--model`.
    pub model: Option<ModelRef>,
    /// Honour what the project's settings files loosen.
    pub trust_project: bool,
    /// `MANTHAN_CLI_ALLOW_BYPASS=1`.
    pub allow_bypass: bool,
    /// Where approvals are asked.
    pub approvals: Arc<dyn ApprovalUi>,
    /// Providers to use instead of building them from config (tests).
    pub providers: Option<BTreeMap<String, Arc<dyn ModelProvider>>>,
    /// MCP servers an editor sent for this session (ACP): used with `[mcp] enabled`, under the
    /// same allow and deny lists as the user's own, replacing one of the same name.
    pub mcp_servers: Vec<manthan_mcp::ScopedServer>,
}

/// The built agent and what the UI needs next to it.
pub struct Runtime {
    /// The engine.
    pub agent: CoreAgent,
    /// The permission engine the engine uses (for `/permissions`, mode checks).
    pub permissions: Arc<dyn PermissionEngine>,
    /// Session index.
    pub sessions: Arc<SqliteSessionStore>,
    /// Transcripts (to show a resumed session).
    pub transcripts: Arc<JsonlTranscriptStore>,
    /// Providers by name.
    pub providers: BTreeMap<String, Arc<dyn ModelProvider>>,
    /// Effective config.
    pub config: Arc<AgentConfig>,
    /// The model new threads use, if one is chosen.
    pub model: Option<ModelRef>,
    /// The project.
    pub project: Project,
    /// The Manthan home.
    pub home: ManthanHome,
    /// The merged settings of every layer (for `/permissions` and the parts that read them).
    pub settings: Arc<EffectiveSettings>,
    /// The audit log, when `[permissions] audit` is on.
    pub audit: Option<Arc<AuditLog>>,
    /// Problems worth showing (a provider that could not be built, ...).
    pub warnings: Vec<String>,
    /// Hooks, skills, custom commands, output styles and plugins of this session.
    pub extensions: Arc<crate::extensions::Extensions>,
    /// The session's OS sandbox, when one runs (for `/sandbox`).
    pub sandbox: Option<manthan_sandbox::session::SessionSandbox>,
    /// The MCP servers as known before they connect: each configured one (connecting with the
    /// first message) and each skipped one with why (for `/mcp`).
    pub mcp_servers: Vec<manthan_agent_protocol::McpServerStatus>,
    /// The project's own settings are trusted.
    pub trusted: bool,
    provider_errors: BTreeMap<String, String>,
}

impl Runtime {
    /// Builds everything.
    #[allow(clippy::too_many_lines)] // one step after another
    pub async fn build(spec: RuntimeSpec) -> Result<Self, CliError> {
        let RuntimeSpec {
            home,
            mut config,
            project,
            cli_rules,
            settings: cli_settings,
            model,
            trust_project,
            allow_bypass,
            approvals,
            providers,
            mcp_servers: client_mcp,
        } = spec;
        home.ensure()?;
        let flags = FlagsCache::load(home.root(), config.server.url.as_ref());
        flags.apply(&mut config);
        let (org_flags, mut warnings) = flags.org_flags();
        // The organisation's vision model is a default: a local `media.vision_model` wins.
        if config.media.vision_model.is_none() {
            config
                .media
                .vision_model
                .clone_from(&org_flags.media_vision_model);
        }
        let settings = load_settings(
            &home,
            &config,
            &project,
            &cli_rules,
            cli_settings,
            org_flags,
            trust_project,
        )?;

        let mut model = match model {
            Some(m) => Some(m),
            None => match &settings.model {
                Some(text) => Some(parse_model_ref(&text.value).map_err(|e| {
                    CliError::Config(format!("model in {}: {e}", text.source.label()))
                })?),
                None => config.model.clone(),
            },
        };

        if let Some(m) = model.as_mut() {
            let given = model_label(m);
            if normalize_model(m, &config.providers) {
                warnings.push(format!(
                    "model {given} names the provider twice; using {}",
                    model_label(m)
                ));
            }
        }
        let mut provider_errors = BTreeMap::new();
        let providers = if let Some(p) = providers {
            p
        } else {
            let mut built = BTreeMap::new();
            for (name, pc) in &config.providers {
                match build_provider(&home, name, pc) {
                    Ok(p) => {
                        built.insert(name.clone(), p);
                    }
                    Err(e) => {
                        tracing::debug!(provider = %name, "provider not available: {e}");
                        provider_errors.insert(name.clone(), e.to_string());
                    }
                }
            }
            built
        };
        if let Some(m) = &model
            && let Some(e) = provider_errors.get(&m.provider)
        {
            warnings.push(e.clone());
        }

        let (permissions, audit) = build_permissions(
            &home,
            &config,
            &project,
            &settings,
            cli_rules.mode,
            allow_bypass,
            trust_project,
            &mut warnings,
        )?;

        // The settings files' `checkpoints` and `autoMemory` switches win over config.toml.
        if let Some(on) = &settings.checkpoints {
            config.checkpoints.enabled = on.value;
        }
        if let Some(on) = &settings.auto_memory {
            config.memory.auto_memory = on.value;
        }
        let org_memory = settings.org_flags.memory_org_memory.clone();
        let stores = open_stores(&home, &config).await?;
        let mut tools = builtin_tools(&config);
        if let Some(search) = crate::web_search::server_tool(&home, &config, &mut warnings) {
            tools.tools.push(search);
        }
        let config = Arc::new(config);
        let deps = AgentDeps {
            providers: providers.clone(),
            tools: tools.tools,
            permissions: Arc::clone(&permissions),
            approvals,
            sessions: stores.sessions.clone(),
            transcripts: stores.transcripts.clone(),
            memory: stores.memory.clone(),
            clock: Arc::new(SystemClock),
            home: home.clone(),
            config: Arc::clone(&config),
        };
        let extensions = crate::extensions::load(&home, &project, trust_project, &config, &flags);
        warnings.extend(extensions.warnings.iter().cloned());
        let sandbox =
            crate::tui::mcp::prepare_sandbox(&config, &settings, &home, &project, &mut warnings)
                .await;
        if sandbox.is_some() {
            permissions.set_sandbox_available(true);
        }
        let session_sandbox = sandbox.as_ref().map(|(s, _)| s.clone());
        let mut mcp = crate::tui::mcp::session_setup(
            &config,
            &settings,
            &home,
            &project,
            trust_project,
            &extensions.plugin_mcp,
            sandbox.as_ref().map(|(s, _)| s),
            &mut warnings,
        );
        match mcp.as_mut() {
            Some(setup) => {
                crate::tui::mcp::add_client_servers(setup, client_mcp, &settings, trust_project);
            }
            None if !client_mcp.is_empty() => warnings.push(
                "the editor's MCP servers are not used: set `[mcp] enabled = true` in config.toml"
                    .to_owned(),
            ),
            None => {}
        }
        let mcp_servers = mcp
            .as_ref()
            .map(crate::tui::mcp::initial_states)
            .unwrap_or_default();
        let mut agent = CoreAgent::new(deps).with_thread_resources(tools.resources);
        // Org memory from the server flag; the agent uses it when `[memory] org_memory` is on.
        if let Some(text) = org_memory {
            agent = agent.with_org_memory(text);
        }
        if let Some(mcp) = mcp {
            agent = agent.with_mcp(mcp);
        }
        let hook_wrapper = sandbox
            .as_ref()
            .and_then(|(s, _)| manthan_agent_core::sandbox::hook_wrapper(s));
        if let Some((session, session_settings)) = sandbox {
            agent = agent.with_sandbox(session, session_settings);
        }
        let agent = extensions.apply(agent, &config, &project, hook_wrapper);
        Ok(Self {
            agent,
            permissions,
            sessions: stores.sessions,
            transcripts: stores.transcripts,
            providers,
            config,
            model,
            project,
            home,
            settings: Arc::new(settings),
            audit,
            warnings,
            extensions: Arc::new(extensions),
            sandbox: session_sandbox,
            mcp_servers,
            trusted: trust_project,
            provider_errors,
        })
    }

    /// Options for a new or resumed thread, with the current model and mode.
    pub fn thread_options(&self) -> Result<ThreadOptions, CliError> {
        let Some(model) = self.model.clone() else {
            return Err(CliError::Config(
                "no model selected: run `manthan login`, set `model` in config.toml, or pass \
                 --model <provider>/<model>"
                    .into(),
            ));
        };
        self.check_model(&model)?;
        Ok(ThreadOptions {
            cwd: self.project.cwd.clone(),
            project_root: self.project.root.clone(),
            model,
            mode: self.permissions.mode(),
        })
    }

    /// Fails when `model`'s provider is not usable, saying why.
    pub fn check_model(&self, model: &ModelRef) -> Result<(), CliError> {
        if self.providers.contains_key(&model.provider) {
            return Ok(());
        }
        Err(CliError::Config(
            self.provider_errors
                .get(&model.provider)
                .cloned()
                .unwrap_or_else(|| {
                    format!(
                        "model {}: no provider named {} in config.toml",
                        model_label(model),
                        model.provider
                    )
                }),
        ))
    }

    /// The modes that may be selected now (Shift+Tab cycles through all but bypass).
    pub fn modes(&self) -> Vec<PermissionMode> {
        self.permissions.available_modes()
    }
}

/// Reads and merges every settings layer: the managed file, the org policy (cached flags and
/// policy body), `--settings` with the CLI rules, the local, project and user files.
fn load_settings(
    home: &ManthanHome,
    config: &AgentConfig,
    project: &Project,
    cli_rules: &CliRules,
    cli_settings: Option<String>,
    org_flags: manthan_settings::OrgFlags,
    trust_project: bool,
) -> Result<EffectiveSettings, CliError> {
    let org_policy =
        PolicyCache::load(home.root(), config.server.url.as_ref())?.settings(home.root())?;
    let mut spec = LoadSpec::new(
        SettingsPaths::new(home.root(), &project.root),
        project.cwd.clone(),
    );
    spec.cli = CliSettings {
        settings: cli_settings,
        allow: cli_rules.allow.clone(),
        ask: cli_rules.ask.clone(),
        deny: cli_rules.deny.clone(),
        mode: cli_rules.mode,
        model: None,
    };
    spec.org_flags = org_flags;
    spec.org_policy = org_policy;
    Ok(load_layers(&spec)
        .map_err(manthan_permissions::PermissionError::from)?
        .merge_with(MergeOptions {
            project_trusted: trust_project,
        }))
}

/// The engine the agent uses and the audit log it writes to.
type Permissions = (Arc<dyn PermissionEngine>, Option<Arc<AuditLog>>);

/// The permission engine over the merged settings, with "always" approvals written to the
/// local file and, when `[permissions] audit` is on, every decision in the audit log.
#[allow(clippy::too_many_arguments)] // the parts of the runtime it reads
fn build_permissions(
    home: &ManthanHome,
    config: &AgentConfig,
    project: &Project,
    settings: &EffectiveSettings,
    start_mode: Option<PermissionMode>,
    allow_bypass: bool,
    trust_project: bool,
    warnings: &mut Vec<String>,
) -> Result<Permissions, CliError> {
    let options = LoadOptions {
        manthan_home: home.root().to_path_buf(),
        project_root: project.root.clone(),
        user_home: std::env::home_dir(),
        allow_bypass,
        inspect_fs: true,
        trust_project_settings: trust_project,
    };
    let engine = RuleEngine::from_settings(
        options,
        settings,
        EnginePolicy {
            start_mode,
            auto_mode_enabled: config.permissions.auto_mode,
            // The OS sandbox reports itself to the engine once it is running.
            sandbox_available: false,
        },
    )?;
    warnings.extend(engine.notes().iter().cloned());
    let mut permissions: Arc<dyn PermissionEngine> = Arc::new(LocalAlways::new(
        Arc::new(engine),
        home.root(),
        &project.root,
        trust_project,
    ));
    let audit = config.permissions.audit.then(|| {
        let key = ProjectKey::for_root(&project.root);
        Arc::new(AuditLog::new(&home.project_dir(&key).join("audit.jsonl")))
    });
    if let Some(log) = &audit {
        permissions = Arc::new(Audited::new(permissions, Arc::clone(log)));
    }
    Ok((permissions, audit))
}

/// The provider `[providers.<name>]` with its credentials: the API key named by
/// `api_key_env`, else (for `manthan-server`) the stored device login. Its authentication
/// failures say what to do ([`crate::auth_hint`]).
pub fn build_provider(
    home: &ManthanHome,
    name: &str,
    pc: &manthan_providers::ProviderConfig,
) -> Result<Arc<dyn ModelProvider>, CliError> {
    let credentials = if pc.api_key_env.is_some() {
        Credentials::from_env(pc)?
    } else if pc.kind == ProviderKind::ManthanServer {
        let server = server_of(pc).ok_or_else(|| {
            CliError::Config(format!("provider {name}: base_url is not a server URL"))
        })?;
        match StoredLogin::load(home.root(), &server)? {
            Some(login) => Credentials::Token(login),
            None => Credentials::None,
        }
    } else {
        Credentials::None
    };
    let provider = manthan_providers::build(name, pc, &credentials)?;
    Ok(crate::auth_hint::with_auth_hint(
        provider,
        crate::auth_hint::hint_for(name, pc),
    ))
}
