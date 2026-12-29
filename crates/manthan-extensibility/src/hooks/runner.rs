//! The hook runner over the merged settings and the enabled plugins' hooks.
//!
//! [`HookSet::build`] lists every configured hook with where it came from and, for hooks that
//! will not run, why (`/hooks` shows the list). [`SettingsHookRunner`] runs the active hooks
//! of an event: those whose matcher selects the call, all at once, then combines their answers
//! in config order ([`super::combine::combine`]).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use manthan_agent_protocol::HookEventName;
use manthan_settings::{EffectiveSettings, HookHandler, HooksSettings, SettingsSource};
use serde::Serialize;

use super::exec::{self, CommandWrapper, HookCommand, Raw};
use super::matcher::Matcher;
use super::{HookInput, HookOutcome, HookRunner};
use crate::HooksConfig;

/// Where a hook was configured.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HookOrigin {
    /// A settings layer.
    Settings {
        /// The layer.
        source: SettingsSource,
    },
    /// An enabled plugin's `hooks/hooks.json` (or its manifest's `hooks`).
    Plugin {
        /// `<plugin>@<marketplace>`.
        id: String,
        /// The plugin's folder (`MANTHAN_PLUGIN_ROOT`).
        root: PathBuf,
    },
}

impl HookOrigin {
    /// Short label for `/hooks`.
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::Settings { source } => match source {
                SettingsSource::Managed => "managed settings".to_owned(),
                SettingsSource::Org => "server policy".to_owned(),
                SettingsSource::CliFlag => "command line".to_owned(),
                SettingsSource::Local => ".manthan/settings.local.json".to_owned(),
                SettingsSource::Project => ".manthan/settings.json".to_owned(),
                SettingsSource::User => "~/.manthan/settings.json".to_owned(),
                SettingsSource::Plugin => "plugin".to_owned(),
            },
            Self::Plugin { id, .. } => format!("plugin {id}"),
        }
    }
}

/// Why a configured hook does not run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Skipped {
    /// From the project's own files, and the project is not trusted.
    NotTrusted,
    /// Only managed and org hooks run (`allowManagedHooksOnly`, `agent.hooks.managed_only`).
    ManagedOnly,
    /// An HTTP hook while `hooks.http` is off.
    HttpOff,
    /// The matcher is not a valid regular expression.
    BadMatcher {
        /// Why.
        message: String,
    },
}

impl Skipped {
    /// Short text for `/hooks`.
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::NotTrusted => "not trusted".to_owned(),
            Self::ManagedOnly => "only managed hooks run".to_owned(),
            Self::HttpOff => "HTTP hooks are off (hooks.http)".to_owned(),
            Self::BadMatcher { message } => message.clone(),
        }
    }
}

/// One configured hook.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ConfiguredHook {
    /// Its event.
    pub event: HookEventName,
    /// The matcher as written (`None`: every call).
    pub matcher: Option<String>,
    /// What runs.
    pub handler: HookHandler,
    /// Where it was configured.
    pub origin: HookOrigin,
    /// Why it does not run (`None`: it runs).
    pub skipped: Option<Skipped>,
    #[serde(skip)]
    compiled: Option<Matcher>,
}

impl ConfiguredHook {
    /// The name shown for its runs: the command line or URL, shortened.
    #[must_use]
    pub fn name(&self) -> String {
        let full = match &self.handler {
            HookHandler::Command { command, .. } => command.clone(),
            HookHandler::Http { url, .. } => url.clone(),
            _ => "hook".to_owned(),
        };
        let one_line = full.lines().next().unwrap_or("").trim().to_owned();
        if one_line.chars().count() > 80 {
            let mut s: String = one_line.chars().take(79).collect();
            s.push('…');
            s
        } else {
            one_line
        }
    }

    /// Whether it runs for a call with this match key.
    fn selects(&self, key: Option<&str>) -> bool {
        self.skipped.is_none() && self.compiled.as_ref().is_some_and(|m| m.matches(key))
    }
}

/// Hooks an enabled plugin brings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginHooks {
    /// `<plugin>@<marketplace>`.
    pub id: String,
    /// The plugin's folder.
    pub root: PathBuf,
    /// Its hooks.
    pub hooks: HooksSettings,
}

/// Which hooks may run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HookPolicy {
    /// The project folder is trusted (its own settings files may add hooks).
    pub trusted: bool,
    /// Only managed and org hooks run.
    pub managed_only: bool,
    /// HTTP hooks may run (`hooks.http`).
    pub http: bool,
}

/// Every configured hook, in config order: settings layers highest first, then plugins.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HookSet {
    hooks: Vec<ConfiguredHook>,
}

impl HookSet {
    /// Lists the hooks of `settings` and `plugins` under `policy`. Hooks a `disableAllHooks`
    /// turned off are not listed (the merge dropped them); plugins sit below every layer, so
    /// any `disableAllHooks` turns theirs off too.
    #[must_use]
    pub fn build(
        settings: &EffectiveSettings,
        plugins: &[PluginHooks],
        policy: HookPolicy,
    ) -> Self {
        let mut hooks = Vec::new();
        for (event, matchers) in &settings.hooks {
            for m in matchers {
                let origin = HookOrigin::Settings { source: m.source };
                for handler in &m.value.hooks {
                    hooks.push(configure(
                        *event,
                        m.value.matcher.clone(),
                        handler,
                        origin.clone(),
                        policy,
                    ));
                }
            }
        }
        if settings.hooks_disabled_by.is_none() {
            for plugin in plugins {
                let origin = HookOrigin::Plugin {
                    id: plugin.id.clone(),
                    root: plugin.root.clone(),
                };
                for (event, matchers) in &plugin.hooks {
                    for m in matchers {
                        for handler in &m.hooks {
                            hooks.push(configure(
                                *event,
                                m.matcher.clone(),
                                handler,
                                origin.clone(),
                                policy,
                            ));
                        }
                    }
                }
            }
        }
        // Stable sort by event keeps config order within each event.
        hooks.sort_by_key(|h| h.event);
        Self { hooks }
    }

    /// Every hook, by event, in config order.
    #[must_use]
    pub fn hooks(&self) -> &[ConfiguredHook] {
        &self.hooks
    }

    /// `true` when no hook is configured.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.hooks.is_empty()
    }

    /// The hooks that run for `event` with match key `key`.
    pub fn selected(
        &self,
        event: HookEventName,
        key: Option<&str>,
    ) -> impl Iterator<Item = &ConfiguredHook> {
        self.hooks
            .iter()
            .filter(move |h| h.event == event && h.selects(key))
    }
}

fn configure(
    event: HookEventName,
    matcher: Option<String>,
    handler: &HookHandler,
    origin: HookOrigin,
    policy: HookPolicy,
) -> ConfiguredHook {
    let compiled = Matcher::new(matcher.as_deref());
    let source = match &origin {
        HookOrigin::Settings { source } => Some(*source),
        HookOrigin::Plugin { .. } => None,
    };
    let skipped = if let Err(message) = &compiled {
        Some(Skipped::BadMatcher {
            message: message.clone(),
        })
    } else if policy.managed_only
        && !matches!(source, Some(SettingsSource::Managed | SettingsSource::Org))
    {
        Some(Skipped::ManagedOnly)
    } else if !policy.trusted && source.is_some_and(SettingsSource::is_project) {
        Some(Skipped::NotTrusted)
    } else if !policy.http && matches!(handler, HookHandler::Http { .. }) {
        Some(Skipped::HttpOff)
    } else {
        None
    };
    ConfiguredHook {
        event,
        matcher,
        handler: handler.clone(),
        origin,
        skipped,
        compiled: compiled.ok(),
    }
}

/// What every command hook's environment gets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HookEnvironment {
    /// The project root: working directory and `MANTHAN_PROJECT_DIR`.
    pub project_dir: PathBuf,
    /// The settings `env`.
    pub env: BTreeMap<String, String>,
    /// Inherited variables removed (provider keys, `tools.bash_env_remove`).
    pub env_remove: Vec<String>,
}

/// The real runner.
pub struct SettingsHookRunner {
    set: HookSet,
    config: HooksConfig,
    environment: HookEnvironment,
    wrapper: Option<Arc<dyn CommandWrapper>>,
    client: Option<reqwest::Client>,
}

impl std::fmt::Debug for SettingsHookRunner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SettingsHookRunner")
            .field("hooks", &self.set.hooks.len())
            .finish_non_exhaustive()
    }
}

impl SettingsHookRunner {
    /// A runner for `set`. HTTP hooks use the guarded client (`net::client`).
    #[must_use]
    pub fn new(set: HookSet, config: HooksConfig, environment: HookEnvironment) -> Self {
        let client = crate::net::client(Duration::from_secs(10))
            .map_err(|e| tracing::warn!("HTTP hooks are not available: {e}"))
            .ok();
        Self {
            set,
            config,
            environment,
            wrapper: None,
            client,
        }
    }

    /// Commands start through `wrapper` (the sandbox).
    #[must_use]
    pub fn with_wrapper(mut self, wrapper: Arc<dyn CommandWrapper>) -> Self {
        self.wrapper = Some(wrapper);
        self
    }

    /// HTTP hooks use `client` (tests: one that may reach a local fake server by name).
    #[must_use]
    pub fn with_http_client(mut self, client: reqwest::Client) -> Self {
        self.client = Some(client);
        self
    }

    /// The configured hooks.
    #[must_use]
    pub fn set(&self) -> &HookSet {
        &self.set
    }

    async fn run_one(&self, hook: &ConfiguredHook, payload: &[u8]) -> Raw {
        let default = self.config.default_timeout_secs;
        match &hook.handler {
            HookHandler::Command { command, timeout } => {
                let timeout = Duration::from_secs(timeout.unwrap_or(default).max(1));
                let mut cmd_text = command.clone();
                let mut cmd = HookCommand::shell("", self.environment.project_dir.clone());
                cmd.env = self.environment.env.clone();
                cmd.env_remove = self.environment.env_remove.clone();
                cmd.env.insert(
                    "MANTHAN_PROJECT_DIR".to_owned(),
                    self.environment.project_dir.display().to_string(),
                );
                if let HookOrigin::Plugin { root, .. } = &hook.origin {
                    let root = root.display().to_string();
                    cmd_text = cmd_text.replace("${MANTHAN_PLUGIN_ROOT}", &root);
                    cmd.env.insert("MANTHAN_PLUGIN_ROOT".to_owned(), root);
                }
                if let Some(last) = cmd.args.last_mut() {
                    *last = cmd_text;
                }
                let cmd = match &self.wrapper {
                    Some(w) => match w.wrap(cmd) {
                        Ok(cmd) => cmd,
                        Err(e) => return Raw::Failed(format!("the sandbox refused the hook: {e}")),
                    },
                    None => cmd,
                };
                exec::run_command(cmd, payload.to_vec(), timeout, self.config.max_output_bytes)
                    .await
            }
            HookHandler::Http {
                url,
                headers,
                timeout,
            } => {
                let Some(client) = &self.client else {
                    return Raw::Failed("HTTP hooks are not available".to_owned());
                };
                let timeout = Duration::from_secs(timeout.unwrap_or(default).max(1));
                exec::run_http(
                    client,
                    url,
                    headers,
                    payload.to_vec(),
                    timeout,
                    self.config.max_output_bytes,
                )
                .await
            }
            _ => Raw::Failed("this kind of hook is not supported".to_owned()),
        }
    }
}

#[async_trait]
impl HookRunner for SettingsHookRunner {
    fn wants(&self, event: HookEventName) -> bool {
        self.config.enabled
            && self
                .set
                .hooks
                .iter()
                .any(|h| h.event == event && h.skipped.is_none())
    }

    async fn run(&self, input: HookInput) -> HookOutcome {
        let event = input.event.name();
        if !self.config.enabled {
            return HookOutcome::default();
        }
        let key = input.event.match_key().map(str::to_owned);
        let selected: Vec<&ConfiguredHook> = self.set.selected(event, key.as_deref()).collect();
        if selected.is_empty() {
            return HookOutcome::default();
        }
        let payload = match serde_json::to_vec(&input) {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!("cannot encode the hook input: {e}");
                return HookOutcome::default();
            }
        };
        let runs = selected.iter().map(|hook| {
            let payload = &payload;
            async move {
                let started = Instant::now();
                let raw = self.run_one(hook, payload).await;
                let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                super::combine::interpret(event, &hook.name(), raw, ms)
            }
        });
        let runs = futures::future::join_all(runs).await;
        super::combine::combine(event, runs)
    }
}
