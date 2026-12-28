//! Reading every layer of one session: the managed file, the org policy, the command line, the
//! local, project and user files, and the plugins' settings.

use std::path::{Path, PathBuf};

use manthan_agent_protocol::PermissionMode;

use crate::file::{SettingsFile, parse_settings, read_settings_file};
use crate::merge::Layers;
use crate::org::{OrgFlags, org_layer};
use crate::paths::SettingsPaths;
use crate::{SettingsError, SettingsSource};

/// What the command line says about settings: `--settings <file or JSON>`, `--allow`, `--ask`,
/// `--deny`, `--mode`, `--model`. Options win over the `--settings` text for scalars; rules
/// add up.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CliSettings {
    /// `--settings`: a path to a settings file, or a JSON object (text starting with `{`).
    pub settings: Option<String>,
    /// `--allow RULE`.
    pub allow: Vec<String>,
    /// `--ask RULE`.
    pub ask: Vec<String>,
    /// `--deny RULE`.
    pub deny: Vec<String>,
    /// `--mode MODE`.
    pub mode: Option<PermissionMode>,
    /// `--model PROVIDER/MODEL`.
    pub model: Option<String>,
}

impl CliSettings {
    /// The `cli_flag` layer. Relative `--settings` paths are taken from `cwd`. A missing file,
    /// bad JSON or an unknown key is an error.
    pub fn layer(&self, cwd: &Path) -> Result<SettingsFile, SettingsError> {
        let mut file = match self.settings.as_deref().map(str::trim) {
            None | Some("") => SettingsFile::default(),
            Some(text) if text.starts_with('{') => parse_settings(text, Path::new("--settings"))?,
            Some(path) => {
                let path = cwd.join(path);
                read_settings_file(&path)?.ok_or_else(|| SettingsError::Io {
                    path,
                    source: std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        "the --settings file does not exist",
                    ),
                })?
            }
        };
        let p = &mut file.permissions;
        for (list, add) in [
            (&mut p.allow, &self.allow),
            (&mut p.ask, &self.ask),
            (&mut p.deny, &self.deny),
        ] {
            for rule in add {
                if !list.contains(rule) {
                    list.push(rule.clone());
                }
            }
        }
        if self.mode.is_some() {
            p.default_mode = self.mode;
        }
        if self.model.is_some() {
            file.model.clone_from(&self.model);
        }
        Ok(file)
    }
}

/// A plugin's own settings (its hooks), keyed by `<plugin>@<marketplace>` for messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginSettings {
    /// `<plugin>@<marketplace>`.
    pub name: String,
    /// What the plugin contributes; only `hooks` is honoured.
    pub settings: SettingsFile,
}

/// Everything one session reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadSpec {
    /// Where the files are. `managed: None` skips the managed layer.
    pub paths: SettingsPaths,
    /// The working directory (for a relative `--settings` path).
    pub cwd: PathBuf,
    /// Command-line settings.
    pub cli: CliSettings,
    /// The `agent.*` server flags (cached `GET /v1/flags`).
    pub org_flags: OrgFlags,
    /// The org policy body (cached `GET /v1/agent/policy`), when the server offers one.
    pub org_policy: Option<SettingsFile>,
    /// Enabled plugins' settings.
    pub plugins: Vec<PluginSettings>,
}

impl LoadSpec {
    /// A spec for `paths` with nothing from the command line, the server or plugins.
    #[must_use]
    pub fn new(paths: SettingsPaths, cwd: PathBuf) -> Self {
        Self {
            paths,
            cwd,
            cli: CliSettings::default(),
            org_flags: OrgFlags::default(),
            org_policy: None,
            plugins: Vec::new(),
        }
    }
}

/// Reads every layer. Missing files are skipped; an unreadable or invalid file is an error
/// (a broken managed or org policy must not be silently ignored).
pub fn load_layers(spec: &LoadSpec) -> Result<Layers, SettingsError> {
    let mut layers = Layers::new();
    if let Some(path) = &spec.paths.managed
        && let Some(file) = read_settings_file(path)?
    {
        layers.push(SettingsSource::Managed, file);
    }
    let org = org_layer(&spec.org_flags, spec.org_policy.as_ref());
    if !org.is_empty() {
        layers.push(SettingsSource::Org, org);
    }
    let cli = spec.cli.layer(&spec.cwd)?;
    if !cli.is_empty() {
        layers.push(SettingsSource::CliFlag, cli);
    }
    for (source, path) in [
        (SettingsSource::Local, &spec.paths.local),
        (SettingsSource::Project, &spec.paths.project),
        (SettingsSource::User, &spec.paths.user),
    ] {
        if let Some(file) = read_settings_file(path)? {
            layers.push(source, file);
        }
    }
    for plugin in &spec.plugins {
        layers.push(SettingsSource::Plugin, plugin.settings.clone());
    }
    layers.set_org_flags(spec.org_flags.clone());
    Ok(layers)
}
