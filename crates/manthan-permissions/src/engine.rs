//! The rule engine: [`RuleEngine`], [`load`], [`CliRules`], [`OrgPolicy`].

use std::cell::Cell;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use manthan_settings::{EffectiveSettings, Layers, MergeOptions, SettingsSource};

use manthan_agent_protocol::{
    ApprovalDecision, PathAccess, PermissionMode, PermissionTarget, ToolKind,
};
use serde::{Deserialize, Serialize};

use crate::commands::{self, SubCommand};
use crate::paths::{self, PathPattern};
use crate::rule::{self, CompileCtx, CompiledRule, Match, Spec, ToolSel};
use crate::settings::{SettingsFile, SettingsLayer};
use crate::shell::{self, CwdSet, ShellEnv, Word};
use crate::{
    AskPrompt, CheckContext, DenyReason, HookPermission, HookVerdict, PermissionDecision,
    PermissionEngine, PermissionError, PermissionRequest, Rule, RuleEffect, RuleSource,
};

/// Where "always allow in this project" writes its rule. ARCHITECTURE-PLAN §11.2 and the
/// contract name the shared `<project>/.manthan/settings.json`; an open decision
/// proposes the git-ignored `settings.local.json`. Changing this one line switches.
pub const ALWAYS_ALLOW_LAYER: SettingsLayer = SettingsLayer::Project;

/// The environment variable that permits `bypass` mode.
pub const ALLOW_BYPASS_ENV: &str = "MANTHAN_CLI_ALLOW_BYPASS";

/// The environment variable that moves the Manthan home (default `~/.manthan`).
pub const HOME_ENV: &str = "MANTHAN_CLI_HOME";

/// Rules and mode from the command line (`--allow`, `--deny`, `--mode`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CliRules {
    /// `--allow RULE`.
    pub allow: Vec<String>,
    /// `--ask RULE`.
    pub ask: Vec<String>,
    /// `--deny RULE`.
    pub deny: Vec<String>,
    /// `--mode MODE`.
    pub mode: Option<PermissionMode>,
}

/// Org policy pushed by Manthan Server (client-visible flags, ARCHITECTURE-PLAN §12.3; the
/// flags themselves are not on the server yet). Wins over everything else.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OrgPolicy {
    /// Deny rules no allow rule overrides.
    pub deny: Vec<String>,
    /// Ask rules.
    pub ask: Vec<String>,
    /// `agent.default_permission_mode`.
    pub default_mode: Option<PermissionMode>,
    /// `agent.bypass_mode_allowed` (`None`: the server did not say, treated as allowed).
    pub bypass_mode_allowed: Option<bool>,
}

/// Everything [`RuleEngine::load`] needs besides rules. [`load`] fills it from the process
/// environment; tests build it by hand so they never touch the real home directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadOptions {
    /// The Manthan home (`MANTHAN_CLI_HOME`, else `~/.manthan`); holds the user
    /// `settings.json`.
    pub manthan_home: PathBuf,
    /// Project root (absolute).
    pub project_root: PathBuf,
    /// The user's home directory, for `~` in rules and commands and the built-in denies.
    pub user_home: Option<PathBuf>,
    /// `MANTHAN_CLI_ALLOW_BYPASS=1` is set.
    pub allow_bypass: bool,
    /// Look at the file system when checking (resolve symlinks, expand shell globs; reads
    /// metadata and directory listings only, never file contents). Default on.
    pub inspect_fs: bool,
    /// Honour what the project's own files (`.manthan/settings.json` and
    /// `.manthan/settings.local.json`, both of which a cloned repository can contain) loosen:
    /// allow rules, `additionalDirectories` and a `defaultMode` other than `plan`/`default`.
    /// When `false`, those files can only tighten (deny and ask rules, plan mode). Default on
    /// (ARCHITECTURE-PLAN §11.5); a client that asks the user to trust a folder first sets it
    /// from the answer.
    pub trust_project_settings: bool,
}

impl LoadOptions {
    /// Options from the process environment.
    pub fn from_env(manthan_home: &Path, project_root: &Path) -> Self {
        Self {
            manthan_home: manthan_home.to_path_buf(),
            project_root: project_root.to_path_buf(),
            user_home: std::env::home_dir(),
            allow_bypass: std::env::var(ALLOW_BYPASS_ENV).is_ok_and(|v| v == "1"),
            inspect_fs: true,
            trust_project_settings: true,
        }
    }
}

/// The Manthan home: `MANTHAN_CLI_HOME` if set, else `~/.manthan`.
pub fn default_manthan_home() -> Option<PathBuf> {
    match std::env::var_os(HOME_ENV) {
        Some(h) if !h.is_empty() => Some(PathBuf::from(h)),
        _ => std::env::home_dir().map(|h| h.join(".manthan")),
    }
}

/// Builds the engine from the settings files under `home` (the Manthan home) and
/// `project_root`, plus command-line rules and org policy. Reads `MANTHAN_CLI_ALLOW_BYPASS`
/// and the user's home directory from the environment.
pub fn load(
    home: &Path,
    project_root: &Path,
    cli: CliRules,
    policy: OrgPolicy,
) -> Result<Arc<dyn PermissionEngine>, PermissionError> {
    let engine = RuleEngine::load(LoadOptions::from_env(home, project_root), cli, policy)?;
    Ok(Arc::new(engine))
}

/// The settings file of a layer.
pub fn settings_path(layer: SettingsLayer, manthan_home: &Path, project_root: &Path) -> PathBuf {
    match layer {
        SettingsLayer::User => manthan_home.join("settings.json"),
        SettingsLayer::Project => project_root.join(".manthan").join("settings.json"),
        SettingsLayer::Local => project_root.join(".manthan").join("settings.local.json"),
    }
}

fn layer_source(layer: SettingsLayer) -> RuleSource {
    RuleSource::from(layer.source())
}

fn source_layer(source: RuleSource) -> Option<SettingsLayer> {
    match source {
        RuleSource::User => Some(SettingsLayer::User),
        RuleSource::Project => Some(SettingsLayer::Project),
        RuleSource::Local => Some(SettingsLayer::Local),
        _ => None,
    }
}

fn source_label(source: RuleSource) -> &'static str {
    source.label()
}

/// Reads a settings file; a missing file is empty.
pub fn read_settings(path: &Path) -> Result<SettingsFile, PermissionError> {
    manthan_settings::read_settings_file(path)
        .map(Option::unwrap_or_default)
        .map_err(PermissionError::from)
}

/// What the engine needs besides the merged settings: the start mode chosen on the command
/// line, and whether auto mode and the sandbox can be used.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnginePolicy {
    /// `--mode`: the mode to start in, over the settings' `defaultMode`.
    pub start_mode: Option<PermissionMode>,
    /// `[permissions] auto_mode` in `config.toml`. Off: `auto` cannot be chosen.
    pub auto_mode_enabled: bool,
    /// The OS sandbox is switched on (`[sandbox] enabled` and `sandbox.enabled`) and available
    /// on this machine. Can change later with [`RuleEngine::set_sandbox_available`].
    pub sandbox_available: bool,
}

/// The permission engine (ARCHITECTURE-PLAN §11).
pub struct RuleEngine {
    opts: LoadOptions,
    roots: Vec<PathBuf>,
    /// Project root and additional directories, every form.
    inside: Vec<PathBuf>,
    /// The per-user temporary directories (writable in the sandbox), every form.
    temp: Vec<PathBuf>,
    /// `bypass` is refused by a settings layer (`disableBypassMode`, the server flag).
    bypass_disabled: Option<RuleSource>,
    /// Only policy rules apply and approvals last for one call (`allowManagedPermissionRulesOnly`).
    rules_locked: bool,
    /// `[permissions] auto_mode` and the server flag `agent.auto_mode_allowed`.
    auto_allowed: bool,
    /// Why `auto` is not allowed, for the error.
    auto_blocked_by: Option<&'static str>,
    /// `sandbox.autoAllowBashIfSandboxed`.
    auto_allow_bash: bool,
    /// `sandbox.excludedCommands`: commands that run outside the sandbox.
    excluded: Vec<rule::CommandPattern>,
    sandbox_available: AtomicBool,
    notes: Vec<String>,
    state: Mutex<State>,
}

struct State {
    mode: PermissionMode,
    rules: Vec<CompiledRule>,
    /// MCP tools the user approved once this session (asked once per tool per session).
    mcp_seen: BTreeSet<String>,
}

/// Why a verdict asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AskKind {
    /// An ask rule matched: neither a bare allow rule nor a hook's `allow` turns it into an
    /// allow.
    Rule,
    /// A deny rule could not be checked (the command or URL could not be read, a program or a
    /// path is only known when it runs): like `Rule`.
    Safety,
    /// The mode's default: a bare allow rule or a hook's `allow` skips it.
    Mode,
}

/// One sub-command's verdict.
enum Verdict {
    Allow(Option<Rule>),
    Ask {
        reason: String,
        suggestion: Option<String>,
        /// Why it asks.
        kind: AskKind,
    },
    Deny(DenyReason),
}

/// An org policy as a settings layer (deny and ask rules, the default mode, bypass).
fn policy_layer(policy: &OrgPolicy) -> SettingsFile {
    let mut f = SettingsFile::default();
    f.permissions.deny.clone_from(&policy.deny);
    f.permissions.ask.clone_from(&policy.ask);
    f.permissions.default_mode = policy.default_mode;
    if policy.bypass_mode_allowed == Some(false) {
        f.permissions.disable_bypass_mode = Some(true);
    }
    f
}

impl RuleEngine {
    /// Builds the engine from the user, project and local settings files, command-line rules
    /// and org policy (the Phase 2 entry point; the managed file is not read, so tests never
    /// see the machine's). Every rule is compiled (an invalid rule is an error); the start mode
    /// is `--mode`, else the settings' `defaultMode`, else `default`.
    #[allow(clippy::needless_pass_by_value)] // owned, like the contract's `load`
    pub fn load(
        opts: LoadOptions,
        cli: CliRules,
        policy: OrgPolicy,
    ) -> Result<Self, PermissionError> {
        let root = paths::normalize(&opts.project_root);
        let mut layers = Layers::new();
        for layer in [
            SettingsLayer::User,
            SettingsLayer::Project,
            SettingsLayer::Local,
        ] {
            let path = settings_path(layer, &opts.manthan_home, &root);
            if let Some(file) = manthan_settings::read_settings_file(&path)? {
                layers.push(layer.source(), file);
            }
        }
        let org = policy_layer(&policy);
        if !org.is_empty() {
            layers.push(SettingsSource::Org, org);
        }
        let mut cli_file = SettingsFile::default();
        cli_file.permissions.allow.clone_from(&cli.allow);
        cli_file.permissions.ask.clone_from(&cli.ask);
        cli_file.permissions.deny.clone_from(&cli.deny);
        if !cli_file.is_empty() {
            layers.push(SettingsSource::CliFlag, cli_file);
        }
        let settings = layers.merge_with(MergeOptions {
            project_trusted: opts.trust_project_settings,
        });
        Self::from_settings(
            opts,
            &settings,
            EnginePolicy {
                start_mode: cli.mode,
                ..EnginePolicy::default()
            },
        )
    }

    /// Builds the engine from merged settings ([`manthan_settings::Layers::merge_with`], trust
    /// already applied). Every rule is compiled; an invalid rule is an error naming its file.
    /// The start mode is `policy.start_mode`, else the settings' `defaultMode`, else `default`.
    /// `bypass` there fails with [`PermissionError::ModeNotAllowed`]; `auto` that is not
    /// allowed falls back to `default` with a note ([`RuleEngine::notes`]).
    #[allow(clippy::too_many_lines, clippy::needless_pass_by_value)] // one step after another
    pub fn from_settings(
        opts: LoadOptions,
        settings: &EffectiveSettings,
        policy: EnginePolicy,
    ) -> Result<Self, PermissionError> {
        let root = paths::normalize(&opts.project_root);
        let roots = paths::forms(&root, opts.inspect_fs);
        let home = opts.user_home.clone();
        let mut inside = roots.clone();
        for d in &settings.additional_directories {
            let s = d.value.to_string_lossy();
            if let Some(p) = paths::resolve(&root, &s, home.as_deref()) {
                for form in paths::forms(&p, opts.inspect_fs) {
                    if !inside.contains(&form) {
                        inside.push(form);
                    }
                }
            }
        }
        let mut temp = Vec::new();
        for dir in [std::env::temp_dir(), PathBuf::from("/tmp")] {
            for form in paths::forms(&paths::normalize(&dir), opts.inspect_fs) {
                if !temp.contains(&form) {
                    temp.push(form);
                }
            }
        }
        let sandbox = settings.effective_sandbox();
        let mut excluded = Vec::new();
        for e in &sandbox.excluded_commands {
            let spec = e.value.trim();
            if spec == "*" {
                return Err(PermissionError::InvalidRule {
                    pattern: e.value.clone(),
                    message: format!(
                        "in sandbox.excludedCommands of {}: name the commands that run outside \
                         the sandbox",
                        e.source.label()
                    ),
                });
            }
            excluded.push(rule::CommandPattern::parse(spec).map_err(|message| {
                PermissionError::InvalidRule {
                    pattern: e.value.clone(),
                    message: format!(
                        "in sandbox.excludedCommands of {}: {message}",
                        e.source.label()
                    ),
                }
            })?);
        }
        let org_auto = settings.org_flags.auto_mode_allowed != Some(false);
        let auto_blocked_by = if !policy.auto_mode_enabled {
            Some("auto mode is off in config.toml ([permissions] auto_mode)")
        } else if !org_auto {
            Some("the server policy does not allow auto mode (agent.auto_mode_allowed)")
        } else {
            None
        };
        let mut engine = Self {
            bypass_disabled: settings.bypass_disabled_by().map(RuleSource::from),
            rules_locked: settings.rules_locked,
            auto_allowed: auto_blocked_by.is_none(),
            auto_blocked_by,
            auto_allow_bash: sandbox
                .auto_allow_bash_if_sandboxed
                .as_ref()
                .is_some_and(|s| s.value),
            excluded,
            sandbox_available: AtomicBool::new(policy.sandbox_available),
            notes: Vec::new(),
            opts,
            roots,
            inside,
            temp,
            state: Mutex::new(State {
                mode: PermissionMode::Default,
                rules: Vec::new(),
                mcp_seen: BTreeSet::new(),
            }),
        };
        let mut rules = Vec::new();
        let mut add = |pattern: &str, effect, source| -> Result<(), PermissionError> {
            let rule = Rule {
                pattern: pattern.to_owned(),
                effect,
                source,
            };
            rules.push(engine.compile(rule)?);
            Ok(())
        };
        for (list, effect) in [
            (&settings.deny, RuleEffect::Deny),
            (&settings.ask, RuleEffect::Ask),
        ] {
            for r in list
                .iter()
                .filter(|r| manthan_settings::is_policy(r.source))
            {
                add(&r.value, effect, RuleSource::from(r.source))?;
            }
        }
        for p in crate::sensitive::patterns(home.as_deref(), &engine.opts.manthan_home) {
            add(&p, RuleEffect::Deny, RuleSource::Builtin)?;
        }
        for (list, effect) in [
            (&settings.deny, RuleEffect::Deny),
            (&settings.ask, RuleEffect::Ask),
            (&settings.allow, RuleEffect::Allow),
        ] {
            for r in list {
                if effect != RuleEffect::Allow && manthan_settings::is_policy(r.source) {
                    continue;
                }
                add(&r.value, effect, RuleSource::from(r.source)).map_err(|e| match e {
                    PermissionError::InvalidRule { pattern, message } => {
                        PermissionError::InvalidRule {
                            pattern,
                            message: format!("{message} (in {})", r.source.label()),
                        }
                    }
                    other => other,
                })?;
            }
        }
        let mode = policy
            .start_mode
            .or(settings.default_mode.as_ref().map(|m| m.value))
            .unwrap_or_default();
        let mode = if mode == PermissionMode::Auto && !engine.auto_ok() {
            engine.notes.push(format!(
                "starting in default mode: {}",
                engine.auto_refusal()
            ));
            PermissionMode::Default
        } else {
            mode
        };
        if mode == PermissionMode::Bypass && !engine.bypass_allowed() {
            return Err(PermissionError::ModeNotAllowed(mode));
        }
        engine.state = Mutex::new(State {
            mode,
            rules,
            mcp_seen: BTreeSet::new(),
        });
        Ok(engine)
    }

    /// Things worth telling the user about how the engine started (auto mode not available,
    /// ...).
    #[must_use]
    pub fn notes(&self) -> &[String] {
        &self.notes
    }

    /// Tells the engine whether the OS sandbox can run commands now. Auto mode and
    /// `sandbox.autoAllowBashIfSandboxed` allow commands only while it can.
    pub fn set_sandbox_available(&self, available: bool) {
        self.sandbox_available.store(available, Ordering::SeqCst);
    }

    fn sandbox_ok(&self) -> bool {
        self.sandbox_available.load(Ordering::SeqCst)
    }

    fn auto_ok(&self) -> bool {
        self.auto_allowed && self.sandbox_ok()
    }

    fn auto_refusal(&self) -> String {
        match self.auto_blocked_by {
            Some(why) => why.to_owned(),
            None => "auto mode needs the OS sandbox, which is off or not available here".to_owned(),
        }
    }

    fn compile(&self, rule: Rule) -> Result<CompiledRule, PermissionError> {
        CompiledRule::compile(
            rule,
            &CompileCtx {
                roots: &self.roots,
                home: self.opts.user_home.as_deref(),
                follow: self.opts.inspect_fs,
            },
        )
    }

    fn bypass_allowed(&self) -> bool {
        self.opts.allow_bypass && self.bypass_disabled.is_none()
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn settings_path(&self, layer: SettingsLayer) -> PathBuf {
        settings_path(
            layer,
            &self.opts.manthan_home,
            &paths::normalize(&self.opts.project_root),
        )
    }

    fn shell_env(&self) -> ShellEnv {
        ShellEnv {
            home: self.opts.user_home.clone(),
        }
    }

    fn is_inside(&self, forms: &[PathBuf]) -> bool {
        forms
            .iter()
            .all(|f| self.inside.iter().any(|d| paths::is_within(f, d)))
    }

    /// Inside the project (or an additional directory) but in a directory whose files make
    /// tools run commands or change settings (`.git/hooks`, `.git/config`, `.manthan/`, editor
    /// task files), or in the Manthan home. Accept-edits mode asks before writing there, so an
    /// edit cannot grant the agent more rights or plant code that runs later.
    fn is_protected(&self, forms: &[PathBuf]) -> bool {
        let manthan = paths::forms(
            &paths::normalize(&self.opts.manthan_home),
            self.opts.inspect_fs,
        );
        forms.iter().any(|f| {
            manthan.iter().any(|m| paths::is_within(f, m))
                || self.inside.iter().any(|d| {
                    f.strip_prefix(d).is_ok_and(|rel| {
                        rel.components().any(|c| {
                            let name = c.as_os_str().to_string_lossy().to_ascii_lowercase();
                            PROTECTED_DIRS.contains(&name.as_str())
                        })
                    })
                })
        })
    }

    fn relative_for_rule(&self, path: &Path) -> String {
        for root in &self.roots {
            if let Ok(rel) = path.strip_prefix(root) {
                let rel = paths::escape_glob(&paths::slash_string(rel));
                return if rel.is_empty() {
                    "./".to_owned()
                } else if rel.contains('/') {
                    rel
                } else {
                    format!("./{rel}")
                };
            }
        }
        format!("/{}", paths::escape_glob(&paths::slash_string(path)))
    }

    // ---- shared rule lookups ----

    fn bare<'r>(
        rules: &'r [CompiledRule],
        tool: &str,
        effect: RuleEffect,
    ) -> Option<&'r CompiledRule> {
        rules.iter().find(|r| {
            r.rule.effect == effect && matches!(r.spec, Spec::Any) && r.tool.covers_tool(tool)
        })
    }

    /// A deny or ask path rule matching any form (case folded). Built-in rules are skipped
    /// when an allow rule names exactly every form they match.
    fn path_hit<'r>(
        rules: &'r [CompiledRule],
        tool: &str,
        forms: &[PathBuf],
        write: bool,
        effect: RuleEffect,
    ) -> Option<&'r CompiledRule> {
        rules.iter().find(|r| {
            if r.rule.effect != effect {
                return false;
            }
            let Some(p) = Self::path_spec(r, tool, write, true) else {
                return false;
            };
            let hit: Vec<&PathBuf> = forms.iter().filter(|f| p.matches_folded(f)).collect();
            if hit.is_empty() {
                return false;
            }
            !(r.rule.source == RuleSource::Builtin
                && Self::exactly_allowed(rules, tool, &hit, write))
        })
    }

    fn path_spec<'r>(
        r: &'r CompiledRule,
        tool: &str,
        write: bool,
        deny_side: bool,
    ) -> Option<&'r PathPattern> {
        if let Some(p) = r.path_pattern_for(write, deny_side) {
            return Some(p);
        }
        match (&r.tool, &r.spec) {
            (ToolSel::Glob | ToolSel::Grep, Spec::Path(p)) if r.tool.covers_tool(tool) => Some(p),
            _ => None,
        }
    }

    /// Every form a built-in deny matched is named exactly by an allow rule the user wrote or
    /// approved (user settings, command line, session). Rules from the project's own files do
    /// not count: a cloned repository must not unlock the user's secrets. Naming a symlink
    /// does not name the secret it points to.
    fn exactly_allowed(rules: &[CompiledRule], tool: &str, hit: &[&PathBuf], write: bool) -> bool {
        hit.iter().all(|f| {
            rules.iter().any(|r| {
                r.rule.effect == RuleEffect::Allow
                    && matches!(
                        r.rule.source,
                        RuleSource::User | RuleSource::CliFlag | RuleSource::Session
                    )
                    && Self::path_spec(r, tool, write, false).is_some_and(|p| p.names_exactly(f))
            })
        })
    }

    fn path_allow<'r>(
        rules: &'r [CompiledRule],
        tool: &str,
        forms: &[PathBuf],
        write: bool,
    ) -> Option<&'r CompiledRule> {
        rules.iter().find(|r| {
            r.rule.effect == RuleEffect::Allow
                && Self::path_spec(r, tool, write, false)
                    .is_some_and(|p| forms.iter().all(|f| p.matches(f)))
        })
    }

    fn glob_hit<'r>(
        rules: &'r [CompiledRule],
        abs_glob: &str,
        write: bool,
        effect: RuleEffect,
    ) -> Option<&'r CompiledRule> {
        rules.iter().find(|r| {
            r.rule.effect == effect
                && r.path_pattern_for(write, true)
                    .is_some_and(|p| p.may_overlap(abs_glob))
        })
    }

    fn domain_hit<'r>(
        rules: &'r [CompiledRule],
        tool: &str,
        host: &str,
        effect: RuleEffect,
    ) -> Option<&'r CompiledRule> {
        rules.iter().find(|r| {
            r.rule.effect == effect
                && r.tool.covers_url_tool(tool)
                && match &r.spec {
                    // Deny and ask rules also cover subdomains; allow rules only when
                    // written `*.host`.
                    Spec::Domain {
                        host: h,
                        subdomains,
                    } => {
                        host == h
                            || ((*subdomains || effect != RuleEffect::Allow)
                                && host.ends_with(&format!(".{h}")))
                    }
                    _ => false,
                }
        })
    }

    fn deny(rule: &CompiledRule, what: &str) -> Verdict {
        Verdict::Deny(DenyReason {
            message: format!(
                "Denied by rule {} in {}: {what}",
                rule.rule.pattern,
                source_label(rule.rule.source)
            ),
            rule: Some(rule.rule.clone()),
        })
    }

    fn ask_rule(rule: &CompiledRule, what: &str, suggestion: Option<String>) -> Verdict {
        Verdict::Ask {
            reason: format!(
                "{what} matches the ask rule {} in {}",
                rule.rule.pattern,
                source_label(rule.rule.source)
            ),
            suggestion,
            kind: AskKind::Rule,
        }
    }

    // ---- targets ----

    fn check_paths(
        &self,
        rules: &[CompiledRule],
        mode: PermissionMode,
        req: &PermissionRequest,
        list: &[PathBuf],
        access: PathAccess,
    ) -> Vec<Verdict> {
        let write = access == PathAccess::Write;
        let mut out = Vec::new();
        for path in list {
            let abs = if path.is_absolute() {
                paths::normalize(path)
            } else {
                paths::normalize(&req.project_root.join(path))
            };
            let forms = paths::forms(&abs, self.opts.inspect_fs);
            let shown = abs.display().to_string();
            if let Some(r) = Self::path_hit(rules, &req.tool, &forms, write, RuleEffect::Deny) {
                out.push(Self::deny(r, &shown));
                continue;
            }
            let kind = if write { "Edit" } else { "Read" };
            let suggestion = Some(format!("{kind}({})", self.relative_for_rule(&abs)));
            if let Some(r) = Self::path_hit(rules, &req.tool, &forms, write, RuleEffect::Ask) {
                out.push(Self::ask_rule(r, &shown, suggestion));
                continue;
            }
            if let Some(r) = Self::path_allow(rules, &req.tool, &forms, write) {
                out.push(Verdict::Allow(Some(r.rule.clone())));
                continue;
            }
            let inside = self.is_inside(&forms);
            let edits_run = matches!(mode, PermissionMode::AcceptEdits | PermissionMode::Auto);
            if edits_run && write && inside && self.is_protected(&forms) {
                out.push(Verdict::Ask {
                    reason: format!(
                        "{} changes {shown}, which can change settings or run code later",
                        req.tool
                    ),
                    suggestion,
                    kind: AskKind::Mode,
                });
                continue;
            }
            out.push(match (mode, write, inside) {
                (_, false, true)
                | (PermissionMode::AcceptEdits | PermissionMode::Auto, true, true)
                | (PermissionMode::Bypass, _, _) => Verdict::Allow(None),
                (PermissionMode::Plan, true, _) => Verdict::Deny(DenyReason {
                    message: format!("Plan mode is read-only: {} would change {shown}", req.tool),
                    rule: None,
                }),
                (_, false, false) => Verdict::Ask {
                    reason: format!("{shown} is outside the project"),
                    suggestion,
                    kind: AskKind::Mode,
                },
                (_, true, inside) => Verdict::Ask {
                    reason: if inside {
                        format!("{} changes {shown}", req.tool)
                    } else {
                        format!("{} changes {shown}, outside the project", req.tool)
                    },
                    suggestion,
                    kind: AskKind::Mode,
                },
            });
        }
        out
    }

    fn check_url(rules: &[CompiledRule], mode: PermissionMode, tool: &str, url: &str) -> Verdict {
        let parsed = url::Url::parse(url);
        let host = match &parsed {
            Ok(u) if matches!(u.scheme(), "http" | "https") => u
                .host_str()
                .map(|h| h.trim_end_matches('.').to_ascii_lowercase()),
            _ => None,
        };
        let Some(host) = host else {
            return match mode {
                PermissionMode::Plan => Verdict::Deny(DenyReason {
                    message: format!("Plan mode does not fetch {url}"),
                    rule: None,
                }),
                _ => Verdict::Ask {
                    reason: format!("{url} is not an http(s) URL with a host"),
                    suggestion: None,
                    kind: AskKind::Safety,
                },
            };
        };
        if let Some(r) = Self::domain_hit(rules, tool, &host, RuleEffect::Deny) {
            return Self::deny(r, url);
        }
        let suggestion = Some(format!("{}(domain:{host})", rule::url_rule_name(tool)));
        if let Some(r) = Self::domain_hit(rules, tool, &host, RuleEffect::Ask) {
            return Self::ask_rule(r, url, suggestion);
        }
        if let Some(r) = Self::domain_hit(rules, tool, &host, RuleEffect::Allow) {
            return Verdict::Allow(Some(r.rule.clone()));
        }
        match mode {
            PermissionMode::Bypass => Verdict::Allow(None),
            PermissionMode::Plan => Verdict::Deny(DenyReason {
                message: format!("Plan mode does not reach the network ({host})"),
                rule: None,
            }),
            _ => Verdict::Ask {
                reason: format!("fetches {host}"),
                suggestion,
                kind: AskKind::Mode,
            },
        }
    }

    fn check_command(
        &self,
        rules: &[CompiledRule],
        mode: PermissionMode,
        command: &str,
        cwd: &Path,
    ) -> Vec<Verdict> {
        let env = self.shell_env();
        let parsed = shell::parse(command, &CwdSet::single(cwd), &env);
        let (subs, nested_error) = commands::analyze(&parsed.commands, &env, 0);
        let mut out = Vec::new();
        let budget = Budget::default();
        // Deny rules are checked on whatever could be read even when parsing failed.
        for sc in &subs {
            let v = self.check_sub(rules, mode, sc, &budget);
            if matches!(v, Verdict::Deny(_)) || (parsed.error.is_none() && nested_error.is_none()) {
                out.push(v);
            }
        }
        if let Some(e) = parsed.error.or(nested_error) {
            out.push(match mode {
                PermissionMode::Plan => Verdict::Deny(DenyReason {
                    message: format!("Plan mode runs only commands it can read: {e}"),
                    rule: None,
                }),
                _ => Verdict::Ask {
                    reason: format!("the command could not be fully understood ({e})"),
                    suggestion: None,
                    kind: AskKind::Safety,
                },
            });
        }
        out
    }

    #[allow(clippy::too_many_lines)]
    fn check_sub(
        &self,
        rules: &[CompiledRule],
        mode: PermissionMode,
        sc: &SubCommand,
        budget: &Budget,
    ) -> Verdict {
        let mut maybe_deny: Option<&CompiledRule> = None;
        // 1. Deny: command rules on every form.
        for r in rules.iter().filter(|r| r.rule.effect == RuleEffect::Deny) {
            let Spec::Command(p) = &r.spec else { continue };
            for form in &sc.deny_forms {
                match p.denies(form) {
                    Match::Yes => return Self::deny(r, &sc.text),
                    Match::Maybe => {
                        maybe_deny.get_or_insert(r);
                    }
                    Match::No => {}
                }
            }
        }
        // 1b. Deny: paths and URLs.
        let paths = self.sub_paths(sc, budget);
        for (forms, write) in &paths.concrete {
            if let Some(r) = Self::path_hit(rules, "bash", forms, *write, RuleEffect::Deny) {
                return Self::deny(r, &sc.text);
            }
        }
        for (g, write) in &paths.globs {
            if let Some(r) = Self::glob_hit(rules, g, *write, RuleEffect::Deny) {
                return Self::deny(r, &sc.text);
            }
        }
        for u in &sc.urls {
            if let Verdict::Deny(d) = Self::check_url(rules, PermissionMode::Bypass, "bash", u) {
                return Verdict::Deny(d);
            }
        }
        if let Some(r) = maybe_deny {
            return Verdict::Ask {
                reason: format!(
                    "`{}` might match the deny rule {} once it runs (it uses variables, substitutions or globs)",
                    sc.text, r.rule.pattern
                ),
                suggestion: None,
                kind: AskKind::Safety,
            };
        }
        let suggestion = suggest(sc);
        // 2. Ask rules.
        if let Some(r) = Self::bare(rules, "bash", RuleEffect::Ask) {
            return Self::ask_rule(r, &sc.text, suggestion);
        }
        for r in rules.iter().filter(|r| r.rule.effect == RuleEffect::Ask) {
            let hit = match &r.spec {
                Spec::Command(p) => sc.deny_forms.iter().any(|f| p.denies(f) != Match::No),
                Spec::Path(_) => {
                    paths.concrete.iter().any(|(f, w)| {
                        r.path_pattern_for(*w, true)
                            .is_some_and(|p| f.iter().any(|x| p.matches_folded(x)))
                    }) || paths.globs.iter().any(|(g, w)| {
                        r.path_pattern_for(*w, true)
                            .is_some_and(|p| p.may_overlap(g))
                    })
                }
                Spec::Domain { .. } => sc.urls.iter().any(|u| {
                    url::Url::parse(u)
                        .ok()
                        .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
                        .is_some_and(|h| {
                            Self::domain_hit(
                                std::slice::from_ref(r),
                                "bash",
                                h.trim_end_matches('.'),
                                RuleEffect::Ask,
                            )
                            .is_some()
                        })
                }),
                Spec::Any => false,
            };
            if hit {
                return Self::ask_rule(r, &sc.text, suggestion);
            }
        }
        // 3. Allow rules (strict). Never for env injection, unknown arguments, paths that
        // are only known at run time (sensitive-path denies could not be checked), or
        // redirections to files outside the project.
        if sc.env_risky.is_none()
            && !sc.dyn_args
            && paths.unverifiable.is_empty()
            && self.redirects_inside(sc)
        {
            if let Some(r) = Self::bare(rules, "bash", RuleEffect::Allow)
                && sc.opaque.is_none()
            {
                return Verdict::Allow(Some(r.rule.clone()));
            }
            for r in rules.iter().filter(|r| r.rule.effect == RuleEffect::Allow) {
                // A command whose program or script is not known needs an exact rule.
                if let Spec::Command(p) = &r.spec
                    && (sc.opaque.is_none() || !p.prefix)
                    && p.allows(&sc.allow_form)
                {
                    return Verdict::Allow(Some(r.rule.clone()));
                }
            }
        }
        // 4. Mode default.
        let ask = |reason: String| Verdict::Ask {
            reason,
            suggestion: suggestion.clone(),
            kind: AskKind::Mode,
        };
        if let Some(why) = &sc.opaque {
            return match mode {
                PermissionMode::Plan => Verdict::Deny(DenyReason {
                    message: format!(
                        "Plan mode runs only commands it can read: `{}` {why}",
                        sc.text
                    ),
                    rule: None,
                }),
                _ => Verdict::Ask {
                    reason: format!("`{}`: {why}", sc.text),
                    suggestion: suggestion.clone(),
                    kind: AskKind::Safety,
                },
            };
        }
        let cd_outside = self.cd_outside(sc);
        let problem: Option<String> = if !sc.read_only {
            Some(format!("runs `{}`", sc.text))
        } else if let Some(r) = sc.env_risky.as_ref().or(sc.risky.as_ref()) {
            Some(format!("`{}` {r}", sc.text))
        } else if sc.dyn_args {
            Some(format!(
                "`{}` has arguments that are only known when it runs",
                sc.text
            ))
        } else if !paths.unverifiable.is_empty() {
            Some(format!(
                "`{}` uses paths that are only known when it runs",
                sc.text
            ))
        } else if let Some(d) = &cd_outside {
            Some(format!("`{}` changes to {d}, outside the project", sc.text))
        } else {
            paths
                .outside
                .as_ref()
                .map(|p| format!("`{}` reads {p}, outside the project", sc.text))
        };
        let Some(problem) = problem else {
            return Verdict::Allow(None);
        };
        if self.sandboxed_without_asking(mode) {
            return self.sandboxed(sc, &paths, cd_outside.as_deref(), suggestion.as_ref());
        }
        match mode {
            // Bypass still keeps sensitive paths safe: a file it cannot name now is asked.
            PermissionMode::Bypass if !paths.unverifiable.is_empty() => Verdict::Ask {
                reason: format!(
                    "{problem}; sensitive-path rules cannot be checked, so even bypass mode asks"
                ),
                suggestion: suggestion.clone(),
                kind: AskKind::Safety,
            },
            PermissionMode::Bypass => Verdict::Allow(None),
            PermissionMode::Plan
                if !sc.read_only || sc.risky.is_some() || sc.env_risky.is_some() =>
            {
                Verdict::Deny(DenyReason {
                    message: format!("Plan mode is read-only: {problem}"),
                    rule: None,
                })
            }
            _ => ask(problem),
        }
    }

    /// Commands run in the OS sandbox without asking: auto mode, or
    /// `sandbox.autoAllowBashIfSandboxed` in `default` and `accept-edits`, while the sandbox is
    /// available.
    fn sandboxed_without_asking(&self, mode: PermissionMode) -> bool {
        match mode {
            PermissionMode::Auto => self.auto_ok(),
            PermissionMode::Default | PermissionMode::AcceptEdits => {
                self.auto_allow_bash && self.sandbox_ok()
            }
            PermissionMode::Plan | PermissionMode::Bypass => false,
        }
    }

    /// The mode default for a command that would ask, when it runs in the sandbox without
    /// asking: it still asks when it is on the always-ask list, runs outside the sandbox
    /// (`sandbox.excludedCommands`), reaches outside the project (or a temporary directory for
    /// writes), or uses paths only known when it runs.
    fn sandboxed(
        &self,
        sc: &SubCommand,
        paths: &SubPaths,
        cd_outside: Option<&str>,
        suggestion: Option<&String>,
    ) -> Verdict {
        let ask = |reason: String| Verdict::Ask {
            reason,
            suggestion: suggestion.cloned(),
            kind: AskKind::Mode,
        };
        for form in &sc.deny_forms {
            if let Some(why) = crate::auto::always_ask(form) {
                return ask(format!("`{}`: {why}", sc.text));
            }
        }
        if let Some(why) = &sc.env_risky {
            return ask(format!("`{}` {why}", sc.text));
        }
        if self
            .excluded
            .iter()
            .any(|p| sc.deny_forms.iter().any(|f| p.denies(f) != Match::No))
        {
            return ask(format!(
                "`{}` runs outside the sandbox (sandbox.excludedCommands)",
                sc.text
            ));
        }
        if !paths.unverifiable.is_empty() {
            return ask(format!(
                "`{}` uses paths that are only known when it runs",
                sc.text
            ));
        }
        if let Some(d) = cd_outside {
            return ask(format!("`{}` changes to {d}, outside the project", sc.text));
        }
        if let Some(p) = &paths.outside {
            return ask(format!("`{}` reads {p}, outside the project", sc.text));
        }
        let writable = |forms: &[PathBuf]| {
            (self.is_inside(forms) && !self.is_protected(forms)) || self.is_temp(forms)
        };
        if let Some((forms, _)) = paths
            .concrete
            .iter()
            .find(|(forms, write)| *write && !writable(forms))
        {
            let shown = forms
                .first()
                .map(|f| f.display().to_string())
                .unwrap_or_default();
            return ask(format!("`{}` writes {shown}, outside the project", sc.text));
        }
        if !self.redirects_writable(sc) {
            return ask(format!(
                "`{}` writes to a file outside the project",
                sc.text
            ));
        }
        if let Some(targets) = crate::auto::recursive_rm_targets(&sc.allow_form) {
            let all_temp = !sc.cwd.unknown
                && !targets.is_empty()
                && targets.iter().all(|t| {
                    t.lit().is_some_and(|t| {
                        sc.cwd.dirs.iter().all(|d| {
                            paths::resolve(d, t, self.opts.user_home.as_deref()).is_some_and(|p| {
                                let forms = paths::forms(&p, self.opts.inspect_fs);
                                self.is_temp(&forms) && !self.is_inside(&forms)
                            })
                        })
                    })
                });
            if !all_temp {
                return ask(format!(
                    "`{}` deletes a directory tree, so auto mode asks",
                    sc.text
                ));
            }
        }
        Verdict::Allow(None)
    }

    fn is_temp(&self, forms: &[PathBuf]) -> bool {
        forms
            .iter()
            .all(|f| self.temp.iter().any(|t| paths::is_within(f, t) && f != t))
    }

    fn redirects_writable(&self, sc: &SubCommand) -> bool {
        let home = self.opts.user_home.as_deref();
        sc.redirect_writes.iter().all(|w| {
            let Some(t) = w.lit() else { return false };
            if t == "/dev/null" {
                return true;
            }
            !sc.cwd.unknown
                && sc.cwd.dirs.iter().all(|d| {
                    paths::resolve(d, t, home).is_some_and(|p| {
                        let forms = paths::forms(&p, self.opts.inspect_fs);
                        (self.is_inside(&forms) && !self.is_protected(&forms))
                            || self.is_temp(&forms)
                    })
                })
        })
    }

    fn redirects_inside(&self, sc: &SubCommand) -> bool {
        let home = self.opts.user_home.as_deref();
        sc.redirect_writes.iter().all(|w| {
            let Some(t) = w.lit() else { return false };
            !sc.cwd.unknown
                && sc.cwd.dirs.iter().all(|d| {
                    paths::resolve(d, t, home).is_some_and(|p| {
                        let forms = paths::forms(&p, self.opts.inspect_fs);
                        self.is_inside(&forms) && !self.is_protected(&forms)
                    })
                })
        })
    }

    fn cd_outside(&self, sc: &SubCommand) -> Option<String> {
        let target = sc.cd.as_ref()?;
        let Some(t) = target.lit() else {
            return Some(target.display().to_owned());
        };
        let home = self.opts.user_home.as_deref();
        if sc.cwd.unknown && !Path::new(t).is_absolute() && !t.starts_with('~') {
            return Some(t.to_owned());
        }
        for d in &sc.cwd.dirs {
            let p = paths::resolve(d, t, home)?;
            if !self.is_inside(&paths::forms(&p, self.opts.inspect_fs)) {
                return Some(p.display().to_string());
            }
        }
        None
    }

    /// Resolves a sub-command's path words.
    fn sub_paths(&self, sc: &SubCommand, budget: &Budget) -> SubPaths {
        let home = self.opts.user_home.as_deref();
        let mut out = SubPaths::default();
        let placeholder = PathBuf::from("/<unknown directory>");
        let mut bases: Vec<&Path> = sc.cwd.dirs.iter().map(PathBuf::as_path).collect();
        if sc.cwd.unknown {
            bases.push(&placeholder);
        }
        let groups: [(&[Word], bool, bool); 3] = [
            (&sc.reads, false, true),
            (&sc.writes, true, true),
            (&sc.maybe_paths, false, false),
        ];
        for (words, write, primary) in groups {
            for w in words {
                // Past the budget a path is not looked at, so it cannot be checked now.
                if budget.paths.get() == 0 {
                    out.unverifiable.push(w.display().to_owned());
                    continue;
                }
                budget.paths.set(budget.paths.get() - 1);
                match w {
                    Word::Lit(s) => {
                        for (i, v) in variants(s).iter().enumerate() {
                            let absolute = Path::new(v).is_absolute() || v.starts_with('~');
                            if !absolute && sc.cwd.unknown && primary && i == 0 {
                                out.unverifiable.push(s.clone());
                            }
                            for base in &bases {
                                let Some(p) = paths::resolve(base, v, home) else {
                                    if primary && i == 0 {
                                        out.unverifiable.push(s.clone());
                                    }
                                    continue;
                                };
                                let forms = paths::forms(&p, self.opts.inspect_fs);
                                if primary
                                    && i == 0
                                    && !write
                                    && *base != placeholder
                                    && !self.is_inside(&forms)
                                {
                                    out.outside.get_or_insert_with(|| p.display().to_string());
                                }
                                out.concrete.push((forms, write));
                                if absolute {
                                    break;
                                }
                            }
                        }
                    }
                    Word::Glob { pattern, text } => {
                        let (dir, rest) = paths::split_glob(pattern);
                        let dir = if dir.is_empty() { ".".to_owned() } else { dir };
                        for base in &bases {
                            let Some(d) = paths::resolve(base, &dir, home) else {
                                out.unverifiable.push(text.clone());
                                continue;
                            };
                            let forms = paths::forms(&d, self.opts.inspect_fs);
                            if primary && !write && !self.is_inside(&forms) {
                                out.outside.get_or_insert_with(|| d.display().to_string());
                            }
                            let on_disk = self.opts.inspect_fs && *base != placeholder;
                            for f in &forms {
                                let escaped = paths::escape_glob(&paths::slash_string(f));
                                let sep = if escaped.ends_with('/') { "" } else { "/" };
                                let abs = format!("{escaped}{sep}{rest}");
                                // Expand on disk when possible (what bash would see); otherwise
                                // compare the pattern with the rules.
                                match on_disk
                                    .then(|| paths::expand_glob(&abs, &budget.glob_entries))
                                    .flatten()
                                {
                                    Some(found) => {
                                        for p in found {
                                            let pf = paths::forms(&p, true);
                                            if primary && !write && !self.is_inside(&pf) {
                                                out.outside
                                                    .get_or_insert_with(|| p.display().to_string());
                                            }
                                            out.concrete.push((pf, write));
                                        }
                                    }
                                    None => out.globs.push((abs, write)),
                                }
                            }
                            out.concrete.push((forms, write));
                        }
                    }
                    Word::Dyn(s) => {
                        if primary {
                            out.unverifiable.push(s.clone());
                        }
                    }
                }
            }
        }
        out
    }
}

/// Most path words one check resolves; later ones are only known at run time (so the call
/// asks). Together with the glob budget this bounds the file-system work of one check.
const MAX_PATHS_PER_CHECK: usize = 1000;
/// Most directory entries the shell globs of one check may list in total.
const MAX_GLOB_ENTRIES_PER_CHECK: usize = 20_000;

/// File-system work left for one check.
struct Budget {
    paths: Cell<usize>,
    glob_entries: Cell<usize>,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            paths: Cell::new(MAX_PATHS_PER_CHECK),
            glob_entries: Cell::new(MAX_GLOB_ENTRIES_PER_CHECK),
        }
    }
}

#[derive(Default)]
struct SubPaths {
    /// Every resolved path (all forms) and whether it is written.
    concrete: Vec<(Vec<PathBuf>, bool)>,
    /// Absolute shell globs.
    globs: Vec<(String, bool)>,
    /// Paths that cannot be resolved now.
    unverifiable: Vec<String>,
    /// The first path read outside the project.
    outside: Option<String>,
}

/// The ways a word may name a file: as written, after `=` (`--file=x`, `of=x`), after the
/// last `:` (`HEAD:.env`), without a leading `@` (`curl -d @file`).
fn variants(s: &str) -> Vec<String> {
    let mut out = vec![s.to_owned()];
    let mut push = |v: &str| {
        if !v.is_empty() && !out.iter().any(|o| o == v) {
            out.push(v.to_owned());
        }
    };
    if let Some((_, v)) = s.split_once('=') {
        push(v);
        if let Some(v) = v.strip_prefix('@').or_else(|| v.strip_prefix('<')) {
            push(v);
        }
    }
    if !s.contains("://")
        && let Some((_, v)) = s.rsplit_once(':')
    {
        push(v);
    }
    if let Some(v) = s.strip_prefix('@') {
        push(v);
    }
    out
}

/// Directories (inside the project) whose files make tools run code or change settings.
const PROTECTED_DIRS: &[&str] = &[".git", ".manthan", ".claude", ".vscode", ".idea"];

/// Tools whose second word picks the action (`git push`, `npm test`).
const MULTI_LEVEL: &[&str] = &[
    "git",
    "npm",
    "pnpm",
    "yarn",
    "bun",
    "cargo",
    "go",
    "docker",
    "podman",
    "kubectl",
    "pip",
    "pip3",
    "uv",
    "poetry",
    "make",
    "just",
    "gh",
    "brew",
    "apt",
    "apt-get",
    "dotnet",
    "mvn",
    "gradle",
    "./gradlew",
    "rustup",
    "deno",
    "npx",
    "mix",
    "composer",
    "bundle",
    "rake",
    "swift",
    "terraform",
    "helm",
    "nix",
    "conda",
];

/// Commands an approval should cover only exactly as written.
const EXACT_ONLY: &[&str] = &[
    "rm", "rmdir", "mv", "dd", "chmod", "chown", "chgrp", "sudo", "doas", "su", "curl", "wget",
    "ssh", "scp", "rsync", "kill", "pkill", "killall", "python", "python3", "node", "ruby", "perl",
    "bash", "sh", "zsh", "eval", "env", "xargs", "find", "sed", "awk", "tee", "truncate", "shred",
    "mkfs", "shutdown", "reboot",
];

/// The rule "allow for session" / "always allow" would add for this sub-command.
fn suggest(sc: &SubCommand) -> Option<String> {
    if sc.env_risky.is_some() || sc.dyn_args || sc.opaque.is_some() {
        return None;
    }
    let words: Option<Vec<&str>> = sc.allow_form.iter().map(Word::lit).collect();
    let words = words?;
    let name = *words.first()?;
    let prog = commands::program_name(name);
    let quoted: Vec<String> = words.iter().map(|w| rule::quote_word(w)).collect();
    let exact = || Some(format!("Bash({})", quoted.join(" ")));
    if EXACT_ONLY.contains(&prog.as_str()) || words.len() == 1 {
        return exact();
    }
    if MULTI_LEVEL.contains(&name) {
        return match words.get(1) {
            Some(sub) if !sub.starts_with('-') => match (name, *sub) {
                ("git", "push" | "reset" | "clean" | "rebase" | "filter-branch" | "gc") => exact(),
                _ => Some(format!("Bash({} {}:*)", quoted[0], quoted[1])),
            },
            _ => exact(),
        };
    }
    Some(format!("Bash({}:*)", quoted[0]))
}

impl RuleEngine {
    /// Every verdict of one call, before a hook's answer and the combination.
    fn verdicts(&self, st: &State, request: &PermissionRequest) -> Vec<Verdict> {
        let rules = st.rules.as_slice();
        let mode = st.mode;
        let tool = request.tool.as_str();
        if let Some(r) = Self::bare(rules, tool, RuleEffect::Deny) {
            return vec![Self::deny(r, tool)];
        }
        if rule::is_mcp_tool(tool) {
            return self.check_mcp(st, request);
        }
        match &request.target {
            PermissionTarget::Paths { paths, access } => {
                if let Some(r) = Self::bare(rules, tool, RuleEffect::Ask) {
                    // Deny rules on the paths still win.
                    let v = self.check_paths(rules, mode, request, paths, *access);
                    if v.iter().any(|x| matches!(x, Verdict::Deny(_))) {
                        v
                    } else {
                        vec![Self::ask_rule(r, tool, None)]
                    }
                } else {
                    let mut v = self.check_paths(rules, mode, request, paths, *access);
                    if let Some(r) = Self::bare(rules, tool, RuleEffect::Allow) {
                        for x in &mut v {
                            if matches!(
                                x,
                                Verdict::Ask {
                                    kind: AskKind::Mode,
                                    ..
                                }
                            ) {
                                *x = Verdict::Allow(Some(r.rule.clone()));
                            }
                        }
                    }
                    if paths.is_empty() {
                        v.push(self.by_kind(rules, mode, request));
                    }
                    v
                }
            }
            PermissionTarget::Command { command, cwd } => {
                let cwd = if cwd.is_absolute() {
                    cwd.clone()
                } else {
                    request.project_root.join(cwd)
                };
                self.check_command(rules, mode, command, &cwd)
            }
            PermissionTarget::Url { url } => {
                let v = Self::check_url(rules, mode, tool, url);
                match (
                    &v,
                    Self::bare(rules, tool, RuleEffect::Ask),
                    Self::bare(rules, tool, RuleEffect::Allow),
                ) {
                    (Verdict::Deny(_), _, _) => vec![v],
                    (_, Some(r), _) => vec![Self::ask_rule(r, url, None)],
                    (
                        Verdict::Ask {
                            kind: AskKind::Mode,
                            ..
                        },
                        None,
                        Some(r),
                    ) => {
                        vec![Verdict::Allow(Some(r.rule.clone()))]
                    }
                    _ => vec![v],
                }
            }
            PermissionTarget::None => vec![self.by_kind(rules, mode, request)],
        }
    }

    /// An MCP tool (`mcp__<server>__<tool>`): deny and ask rules on the tool or its server, deny
    /// rules on its target, then allow rules; by default it asks once per tool per session.
    /// Plan mode runs only tools whose server marked them read-only **and** that an allow rule
    /// names; the read-only hint alone never allows.
    fn check_mcp(&self, st: &State, request: &PermissionRequest) -> Vec<Verdict> {
        let rules = st.rules.as_slice();
        let tool = request.tool.as_str();
        let mut out = match &request.target {
            PermissionTarget::Paths { paths, access } => {
                self.check_paths(rules, PermissionMode::Bypass, request, paths, *access)
            }
            PermissionTarget::Url { url } => {
                vec![Self::check_url(rules, PermissionMode::Bypass, tool, url)]
            }
            _ => Vec::new(),
        };
        out.retain(|v| matches!(v, Verdict::Deny(_)));
        if !out.is_empty() {
            return out;
        }
        if let Some(r) = Self::bare(rules, tool, RuleEffect::Ask) {
            return vec![Self::ask_rule(r, tool, None)];
        }
        let allow = Self::bare(rules, tool, RuleEffect::Allow);
        let read_only = request.kind == ToolKind::Read;
        vec![match (st.mode, allow) {
            (PermissionMode::Plan, Some(r)) if read_only => Verdict::Allow(Some(r.rule.clone())),
            (PermissionMode::Plan, _) => Verdict::Deny(DenyReason {
                message: format!(
                    "Plan mode runs only MCP tools its server marks read-only and an allow rule \
                     names: {tool} is not run"
                ),
                rule: None,
            }),
            (_, Some(r)) => Verdict::Allow(Some(r.rule.clone())),
            (PermissionMode::Bypass, None) => Verdict::Allow(None),
            (_, None) if st.mcp_seen.contains(tool) => Verdict::Allow(None),
            (_, None) => Verdict::Ask {
                reason: format!("{tool} is an MCP tool not approved in this session"),
                suggestion: Some(tool.to_owned()),
                kind: AskKind::Mode,
            },
        }]
    }

    /// The decision with a `PreToolUse` hook's answer placed in the check order: a hook `deny`
    /// denies; a hook `ask` asks unless something denies; a hook `allow` skips what the mode
    /// would ask, never a deny or ask rule, a check that could not be made, or a mode that
    /// refuses (plan mode stays read-only).
    fn decide(
        &self,
        request: &PermissionRequest,
        hook: Option<&HookVerdict>,
    ) -> PermissionDecision {
        if let Some(h) = hook
            && h.permission == HookPermission::Deny
        {
            return PermissionDecision::Deny(hook_deny(h));
        }
        let st = self.state();
        let mut verdicts = self.verdicts(&st, request);
        drop(st);
        let mut decision = match hook {
            Some(h) if h.permission == HookPermission::Allow => {
                for v in &mut verdicts {
                    if matches!(
                        v,
                        Verdict::Ask {
                            kind: AskKind::Mode,
                            ..
                        }
                    ) {
                        *v = Verdict::Allow(None);
                    }
                }
                combine(verdicts)
            }
            Some(h) => match combine(verdicts) {
                PermissionDecision::Deny(d) => PermissionDecision::Deny(d),
                PermissionDecision::Ask(mut ask) => {
                    ask.reason = format!("{}; {}", hook_ask(h), ask.reason);
                    PermissionDecision::Ask(ask)
                }
                PermissionDecision::Allow { .. } => PermissionDecision::Ask(AskPrompt {
                    reason: hook_ask(h),
                    suggested_rules: Vec::new(),
                }),
            },
            None => combine(verdicts),
        };
        if self.rules_locked
            && let PermissionDecision::Ask(ask) = &mut decision
        {
            // Approvals cannot become rules while the managed settings lock them.
            ask.suggested_rules.clear();
        }
        decision
    }
}

fn hook_names(h: &HookVerdict) -> String {
    if h.hooks.is_empty() {
        "a PreToolUse hook".to_owned()
    } else {
        format!("the PreToolUse hook {}", h.hooks.join(", "))
    }
}

fn hook_deny(h: &HookVerdict) -> DenyReason {
    DenyReason {
        message: match &h.reason {
            Some(r) => format!("Denied by {}: {r}", hook_names(h)),
            None => format!("Denied by {}", hook_names(h)),
        },
        rule: None,
    }
}

fn hook_ask(h: &HookVerdict) -> String {
    match &h.reason {
        Some(r) => format!("{} asks: {r}", hook_names(h)),
        None => format!("{} asks for approval", hook_names(h)),
    }
}

impl PermissionEngine for RuleEngine {
    fn check(&self, request: &PermissionRequest) -> PermissionDecision {
        self.decide(request, None)
    }

    fn check_with(&self, request: &PermissionRequest, ctx: &CheckContext) -> PermissionDecision {
        self.decide(request, ctx.hook.as_ref())
    }

    fn record(
        &self,
        request: &PermissionRequest,
        decision: &ApprovalDecision,
    ) -> Result<(), PermissionError> {
        let approved = !matches!(decision, ApprovalDecision::Deny { .. });
        if approved && rule::is_mcp_tool(&request.tool) {
            self.state().mcp_seen.insert(request.tool.clone());
        }
        if self.rules_locked {
            // Every approval lasts for this one call.
            return Ok(());
        }
        match decision {
            ApprovalDecision::AllowSession { rule } => {
                let compiled = self.compile(Rule {
                    pattern: rule.clone(),
                    effect: RuleEffect::Allow,
                    source: RuleSource::Session,
                })?;
                let mut st = self.state();
                if !st.rules.iter().any(|r| r.rule == compiled.rule) {
                    st.rules.push(compiled);
                }
                Ok(())
            }
            ApprovalDecision::AllowAlways { rule } => {
                let source = layer_source(ALWAYS_ALLOW_LAYER);
                let compiled = self.compile(Rule {
                    pattern: rule.clone(),
                    effect: RuleEffect::Allow,
                    source,
                })?;
                let mut st = self.state();
                let path = self.settings_path(ALWAYS_ALLOW_LAYER);
                manthan_settings::update_settings_file(&path, |file| {
                    if file.permissions.allow.contains(rule) {
                        return false;
                    }
                    file.permissions.allow.push(rule.clone());
                    true
                })?;
                if !st.rules.iter().any(|r| r.rule == compiled.rule) {
                    st.rules.push(compiled);
                }
                Ok(())
            }
            ApprovalDecision::AllowOnce
            | ApprovalDecision::EditThenAllow { .. }
            | ApprovalDecision::Deny { .. } => Ok(()),
        }
    }

    fn mode(&self) -> PermissionMode {
        self.state().mode
    }

    fn set_mode(&self, mode: PermissionMode) -> Result<(), PermissionError> {
        let refused = match mode {
            PermissionMode::Bypass => !self.bypass_allowed(),
            PermissionMode::Auto => !self.auto_ok(),
            _ => false,
        };
        if refused {
            return Err(PermissionError::ModeNotAllowed(mode));
        }
        self.state().mode = mode;
        Ok(())
    }

    fn available_modes(&self) -> Vec<PermissionMode> {
        PermissionMode::ALL
            .into_iter()
            .filter(|m| match m {
                PermissionMode::Bypass => self.bypass_allowed(),
                PermissionMode::Auto => self.auto_ok(),
                _ => true,
            })
            .collect()
    }

    fn mode_refusal(&self, mode: PermissionMode) -> Option<String> {
        match mode {
            PermissionMode::Bypass if !self.bypass_allowed() => Some(match self.bypass_disabled {
                Some(source) => format!("bypass mode is disabled by {}", source.label()),
                None => format!("bypass mode needs {ALLOW_BYPASS_ENV}=1"),
            }),
            PermissionMode::Auto if !self.auto_ok() => Some(self.auto_refusal()),
            _ => None,
        }
    }

    fn rules_locked(&self) -> bool {
        self.rules_locked
    }

    fn rules(&self) -> Vec<Rule> {
        let st = self.state();
        let mut out = Vec::new();
        for effect in [RuleEffect::Deny, RuleEffect::Ask, RuleEffect::Allow] {
            out.extend(
                st.rules
                    .iter()
                    .filter(|r| r.rule.effect == effect)
                    .map(|r| r.rule.clone()),
            );
        }
        out
    }

    fn remove_rule(&self, rule: &Rule) -> Result<(), PermissionError> {
        if !rule.source.removable() {
            return Err(PermissionError::InvalidRule {
                pattern: rule.pattern.clone(),
                message: format!("rules from {} cannot be removed", source_label(rule.source)),
            });
        }
        let mut st = self.state();
        if !st.rules.iter().any(|r| r.rule == *rule) {
            return Err(PermissionError::InvalidRule {
                pattern: rule.pattern.clone(),
                message: "no such rule is active".to_owned(),
            });
        }
        if let Some(layer) = source_layer(rule.source) {
            let path = self.settings_path(layer);
            manthan_settings::update_settings_file(&path, |file| {
                let list = match rule.effect {
                    RuleEffect::Allow => &mut file.permissions.allow,
                    RuleEffect::Ask => &mut file.permissions.ask,
                    RuleEffect::Deny => &mut file.permissions.deny,
                };
                let before = list.len();
                list.retain(|p| *p != rule.pattern);
                list.len() != before
            })?;
        }
        st.rules.retain(|r| r.rule != *rule);
        Ok(())
    }
}

impl RuleEngine {
    /// Calls without a path, command or URL: bare tool rules, then the kind's default.
    fn by_kind(
        &self,
        rules: &[CompiledRule],
        mode: PermissionMode,
        req: &PermissionRequest,
    ) -> Verdict {
        let tool = req.tool.as_str();
        if let Some(r) = Self::bare(rules, tool, RuleEffect::Ask) {
            return Self::ask_rule(r, tool, None);
        }
        if let Some(r) = Self::bare(rules, tool, RuleEffect::Allow) {
            return Verdict::Allow(Some(r.rule.clone()));
        }
        let _ = self;
        match (req.kind, mode) {
            (ToolKind::Internal | ToolKind::Read, _) | (_, PermissionMode::Bypass) => {
                Verdict::Allow(None)
            }
            (_, PermissionMode::Plan) => Verdict::Deny(DenyReason {
                message: format!("Plan mode is read-only: {tool} is not run"),
                rule: None,
            }),
            _ => Verdict::Ask {
                reason: format!("{tool} needs approval"),
                suggestion: Some(tool.to_owned()),
                kind: AskKind::Mode,
            },
        }
    }
}

/// Every verdict must allow; any deny denies; otherwise ask with one suggestion per asking part.
fn combine(verdicts: Vec<Verdict>) -> PermissionDecision {
    let mut reasons = Vec::new();
    let mut suggested = Vec::new();
    let mut allow_rule = None;
    let mut asked = false;
    for v in verdicts {
        match v {
            Verdict::Deny(d) => return PermissionDecision::Deny(d),
            Verdict::Ask {
                reason, suggestion, ..
            } => {
                asked = true;
                if !reasons.contains(&reason) {
                    reasons.push(reason);
                }
                if let Some(s) = suggestion
                    && !suggested.contains(&s)
                {
                    suggested.push(s);
                }
            }
            Verdict::Allow(r) => {
                if allow_rule.is_none() {
                    allow_rule = r;
                }
            }
        }
    }
    if asked {
        PermissionDecision::Ask(AskPrompt {
            reason: reasons.join("; "),
            suggested_rules: suggested,
        })
    } else {
        PermissionDecision::Allow { rule: allow_rule }
    }
}
