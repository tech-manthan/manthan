//! Builds the agent from config: providers (with the device-login token or API keys), the
//! built-in tools, the permission engine (settings layers, CLI rules, org policy from the
//! cached server flags, project trust), and the stores under the Manthan home.

use std::collections::BTreeMap;
use std::sync::Arc;

use manthan_agent_core::{
    AgentConfig, AgentDeps, CoreAgent, ThreadOptions, builtin_tools, open_stores,
};
use manthan_agent_protocol::{ModelRef, PermissionMode, SystemClock};
use manthan_permissions::{
    ApprovalUi, CliRules, LoadOptions, PermissionEngine, RuleEngine, SettingsLayer, read_settings,
    settings_path,
};
use manthan_providers::{Credentials, ModelProvider, ProviderKind};
use manthan_store::{JsonlTranscriptStore, ManthanHome, SqliteSessionStore};

use crate::CliError;
use crate::approval::LocalAlways;
use crate::config::{model_label, normalize_model, parse_model_ref, server_of};
use crate::credentials::StoredLogin;
use crate::flags::FlagsCache;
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
    /// `bypass` may be selected.
    pub bypass_allowed: bool,
    /// Problems worth showing (a provider that could not be built, ...).
    pub warnings: Vec<String>,
    /// Hooks, skills, custom commands, output styles and plugins of this session.
    pub extensions: Arc<crate::extensions::Extensions>,
    provider_errors: BTreeMap<String, String>,
}

impl Runtime {
    /// Builds everything.
    #[allow(clippy::too_many_lines)] // one step after the other
    pub async fn build(spec: RuntimeSpec) -> Result<Self, CliError> {
        let RuntimeSpec {
            home,
            mut config,
            project,
            cli_rules,
            model,
            trust_project,
            allow_bypass,
            approvals,
            providers,
        } = spec;
        home.ensure()?;
        let flags = FlagsCache::load(home.root(), config.server.url.as_ref());
        flags.apply(&mut config);
        let policy = flags.policy();
        let bypass_allowed = allow_bypass && policy.bypass_mode_allowed != Some(false);

        let mut model = match model {
            Some(m) => Some(m),
            None => settings_model(&home, &project, trust_project)?.or(config.model.clone()),
        };

        let mut warnings = Vec::new();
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

        let options = LoadOptions {
            manthan_home: home.root().to_path_buf(),
            project_root: project.root.clone(),
            user_home: std::env::home_dir(),
            allow_bypass,
            inspect_fs: true,
            trust_project_settings: trust_project,
        };
        let engine = RuleEngine::load(options, cli_rules, policy)?;
        let permissions: Arc<dyn PermissionEngine> = Arc::new(LocalAlways::new(
            Arc::new(engine),
            home.root(),
            &project.root,
            trust_project,
        ));

        let stores = open_stores(&home, &config).await?;
        let tools = builtin_tools(&config);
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
        let agent = extensions.apply(
            CoreAgent::new(deps).with_thread_resources(tools.resources),
            &config,
            &project,
        );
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
            bypass_allowed,
            warnings,
            extensions: Arc::new(extensions),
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

    /// The modes that may be selected (Shift+Tab cycles through all but bypass).
    pub fn modes(&self) -> Vec<PermissionMode> {
        let mut modes = vec![
            PermissionMode::Default,
            PermissionMode::AcceptEdits,
            PermissionMode::Plan,
        ];
        if self.bypass_allowed {
            modes.push(PermissionMode::Bypass);
        }
        modes
    }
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

/// `model` from the settings files, later layer first (local, project, user); the project's
/// own files only when trusted.
fn settings_model(
    home: &ManthanHome,
    project: &Project,
    trusted: bool,
) -> Result<Option<ModelRef>, CliError> {
    for layer in [
        SettingsLayer::Local,
        SettingsLayer::Project,
        SettingsLayer::User,
    ] {
        if layer != SettingsLayer::User && !trusted {
            continue;
        }
        let path = settings_path(layer, home.root(), &project.root);
        if let Some(text) = read_settings(&path)?.model {
            return parse_model_ref(&text)
                .map(Some)
                .map_err(|e| CliError::Config(format!("{}: {e}", path.display())));
        }
    }
    Ok(None)
}
