//! Hooks, skills, custom commands, output styles and plugins for a session: the settings
//! layers (managed, user, and the project's files when trusted), the enabled plugins, and
//! what each brings, ready for the engine (`CoreAgent::with_hooks`, `with_skills`) and for
//! the `/hooks`, `/skills`, `/plugin` and `/output-style` panels.

use std::collections::BTreeMap;
use std::sync::Arc;

use manthan_agent_core::{AgentConfig, CoreAgent, SkillSet};
use manthan_extensibility::hooks::{
    HookEnvironment, HookPolicy, HookSet, PluginHooks, SettingsHookRunner,
};
use manthan_extensibility::plugins::{FsPluginStore, MarketplacePolicy, PluginMcp};
use manthan_extensibility::styles::OutputStyle;
use manthan_extensibility::{Places, PluginDir, Source, commands, skills, styles};
use manthan_settings::{
    EffectiveSettings, Layers, SettingsPaths, SettingsSource, read_settings_file,
};
use manthan_store::ManthanHome;

use crate::flags::FlagsCache;
use crate::project::Project;

/// Org flag: only hooks from the managed settings file run.
pub const MANAGED_HOOKS_FLAG: &str = "agent.hooks.managed_only";
/// Org flag: the marketplaces that may be added (names or sources).
pub const ALLOWED_MARKETPLACES_FLAG: &str = "agent.plugins.allowed_marketplaces";

/// Agent files for subagents (only read when subagents are on).
fn agents(
    config: &AgentConfig,
    places: &Places,
    warnings: &mut Vec<String>,
) -> Vec<manthan_extensibility::agents::AgentDefinition> {
    if !config.subagents.enabled {
        return Vec::new();
    }
    let found = manthan_extensibility::agents::discover(places);
    warnings.extend(found.errors.iter().map(ToString::to_string));
    found.items
}

/// What a session's extensions are.
pub struct Extensions {
    /// The merged settings files.
    pub settings: EffectiveSettings,
    /// Every configured hook, with why it is skipped where it is.
    pub hooks: HookSet,
    /// Skills, custom commands and the chosen output style.
    pub skills: SkillSet,
    /// Every output style (built-ins first).
    pub styles: Vec<OutputStyle>,
    /// The enabled plugins that loaded.
    pub plugins: Vec<PluginDir>,
    /// Agents from `.manthan/agents/*.md` (project, user, plugins) for subagents.
    pub agents: Vec<manthan_extensibility::agents::AgentDefinition>,
    /// MCP servers of the enabled plugins, for the MCP client.
    pub plugin_mcp: Vec<PluginMcp>,
    /// Problems found while loading (shown once, and by the panels).
    pub warnings: Vec<String>,
    /// The project's settings files were used.
    pub trusted: bool,
}

/// The marketplace policy from the org flag.
pub fn marketplace_policy(flags: &FlagsCache) -> MarketplacePolicy {
    let allowed = flags
        .flags
        .get(ALLOWED_MARKETPLACES_FLAG)
        .and_then(serde_json::Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    MarketplacePolicy { allowed }
}

/// The plugin store under `home` with the org policy and the settings' extra marketplaces.
pub fn plugin_store(
    home: &ManthanHome,
    config: &AgentConfig,
    flags: &FlagsCache,
    settings: &EffectiveSettings,
) -> FsPluginStore {
    let extra = settings
        .extra_known_marketplaces
        .iter()
        .map(|(name, source)| (name.clone(), source.value.clone()))
        .collect();
    FsPluginStore::new(home.root(), config.plugins.clone())
        .with_policy(marketplace_policy(flags))
        .with_extra_marketplaces(extra)
}

/// The settings layers: managed, user, and (when trusted) project and local.
pub fn settings(
    home: &ManthanHome,
    project: &Project,
    trusted: bool,
    warnings: &mut Vec<String>,
) -> EffectiveSettings {
    let paths = SettingsPaths::new(home.root(), &project.root);
    let mut files = Vec::new();
    if let Some(managed) = &paths.managed {
        files.push((SettingsSource::Managed, managed.clone()));
    }
    files.push((SettingsSource::User, paths.user.clone()));
    if trusted {
        files.push((SettingsSource::Project, paths.project.clone()));
        files.push((SettingsSource::Local, paths.local.clone()));
    }
    let mut layers = Layers::new();
    for (source, path) in files {
        match read_settings_file(&path) {
            Ok(Some(file)) => {
                layers.push(source, file);
            }
            Ok(None) => {}
            Err(e) => warnings.push(format!("{}: {e}", path.display())),
        }
    }
    layers.merge()
}

/// Loads everything for a session in `project`.
pub fn load(
    home: &ManthanHome,
    project: &Project,
    trusted: bool,
    config: &AgentConfig,
    flags: &FlagsCache,
) -> Extensions {
    let mut warnings = Vec::new();
    let settings = settings(home, project, trusted, &mut warnings);
    let mut plugins = Vec::new();
    if config.plugins.enabled {
        let enabled: BTreeMap<String, bool> = settings
            .enabled_plugins
            .iter()
            .map(|(id, on)| (id.clone(), on.value))
            .collect();
        let loaded = plugin_store(home, config, flags, &settings).load_enabled(&enabled);
        warnings.extend(loaded.errors.iter().map(ToString::to_string));
        plugins = loaded.items;
    }
    let places = Places {
        project: Some(project.root.join(".manthan")),
        user: Some(home.root().to_path_buf()),
        plugins: plugins.clone(),
    };

    let mut plugin_hooks = Vec::new();
    let mut plugin_mcp = Vec::new();
    for plugin in &plugins {
        match plugin.hooks() {
            Ok(hooks) => plugin_hooks.push(PluginHooks {
                id: plugin.id.clone(),
                root: plugin.root.clone(),
                hooks,
            }),
            Err(e) => warnings.push(e.to_string()),
        }
        match plugin.mcp_servers() {
            Ok(Some(mcp)) => plugin_mcp.push(mcp),
            Ok(None) => {}
            Err(e) => warnings.push(e.to_string()),
        }
    }
    let managed_only = flags
        .flags
        .get(MANAGED_HOOKS_FLAG)
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let hooks = HookSet::build(
        &settings,
        &plugin_hooks,
        HookPolicy {
            trusted,
            managed_only,
            http: config.hooks.http,
        },
    );

    let mut found_skills = skills::discover(&places);
    let mut found_commands = commands::discover(&places);
    let found_styles = styles::discover(&places);
    for e in found_skills
        .errors
        .iter()
        .chain(&found_commands.errors)
        .chain(&found_styles.errors)
    {
        warnings.push(e.to_string());
    }
    if !trusted {
        drop_project_allowed_tools(&mut found_skills.items, &mut found_commands.items);
    }
    let style = match &settings.output_style {
        Some(name) => {
            let found = styles::find(&found_styles.items, &name.value).cloned();
            if found.is_none() {
                warnings.push(format!(
                    "outputStyle {:?}: no such output style (/output-style lists them)",
                    name.value
                ));
            }
            found
        }
        None => None,
    };
    Extensions {
        hooks,
        skills: SkillSet {
            skills: found_skills.items,
            commands: found_commands.items,
            style,
            styles: found_styles.items.clone(),
        },
        styles: found_styles.items,
        agents: agents(config, &places, &mut warnings),
        plugins,
        plugin_mcp,
        warnings,
        trusted,
        settings,
    }
}

impl Extensions {
    /// Gives `agent` the hooks (a runner in `project`) and the skills.
    pub fn apply(
        &self,
        agent: CoreAgent,
        config: &AgentConfig,
        project: &Project,
        wrapper: Option<manthan_agent_core::sandbox::SessionHookWrapper>,
    ) -> CoreAgent {
        let mut env_remove = config.tools.bash_env_remove.clone();
        for provider in config.providers.values() {
            if let Some(name) = &provider.api_key_env {
                env_remove.push(name.clone());
            }
        }
        let env = self
            .settings
            .env
            .iter()
            .map(|(k, v)| (k.clone(), v.value.clone()))
            .collect();
        let mut runner = SettingsHookRunner::new(
            self.hooks.clone(),
            config.hooks.clone(),
            HookEnvironment {
                project_dir: project.root.clone(),
                env,
                env_remove,
            },
        );
        if let Some(w) = wrapper {
            // Hook commands run in the same sandbox as `bash`.
            runner = runner.with_wrapper(Arc::new(w));
        }
        agent
            .with_hooks(Arc::new(runner))
            .with_skills(self.skills.clone())
            .with_subagents(&self.agents)
    }

    /// The custom commands for the menu: `/name` and what it says about itself.
    pub fn menu_commands(&self, config: &AgentConfig) -> Vec<(String, String, bool)> {
        if !config.commands.enabled {
            return Vec::new();
        }
        self.skills
            .commands
            .iter()
            .map(|c| {
                let hint = c.meta.argument_hint.clone().unwrap_or_default();
                let detail = if hint.is_empty() {
                    c.about()
                } else {
                    format!("{hint}  {}", c.about())
                };
                (format!("/{}", c.qualified_name()), detail, !hint.is_empty())
            })
            .collect()
    }
}

/// An untrusted project's skills and commands may not loosen the rules: their
/// `allowed-tools` are dropped.
fn drop_project_allowed_tools(
    skills: &mut [manthan_extensibility::skills::Skill],
    commands: &mut [manthan_extensibility::commands::SlashCommand],
) {
    for skill in skills {
        if skill.source == Source::Project {
            skill.meta.allowed_tools.clear();
        }
    }
    for cmd in commands {
        if cmd.source == Source::Project {
            cmd.meta.allowed_tools.clear();
        }
    }
}
