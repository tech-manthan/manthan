//! `~/.manthan/config.toml` ([`AgentConfig`]): built-in defaults → the file → `MANTHAN_CLI_*`
//! environment variables → command-line flags (later wins; unknown keys are errors).
//!
//! Environment keys map onto the file's keys, `__` separating levels:
//! `MANTHAN_CLI_CONTEXT__COMPACT_PERCENT=70` is `[context] compact_percent = 70`.
//! `MANTHAN_CLI_MODEL=<provider>/<model>` sets `model`. A few names are not config keys and
//! are skipped ([`RESERVED_ENV`]).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use figment::Figment;
use figment::providers::{Format as _, Serialized, Toml};
use manthan_agent_core::AgentConfig;
use manthan_agent_protocol::ModelRef;
use manthan_providers::{ProviderConfig, ProviderKind};
use url::Url;

use crate::CliError;

/// Prefix of the CLI's environment variables.
pub const ENV_PREFIX: &str = "MANTHAN_CLI_";

/// `MANTHAN_CLI_*` names that are not config keys: the home directory, the bypass switch,
/// the config path, the model (parsed from `<provider>/<model>`), and the managed settings
/// file.
pub const RESERVED_ENV: &[&str] = &[
    "HOME",
    "ALLOW_BYPASS",
    "CONFIG",
    "MODEL",
    "MANAGED_SETTINGS",
];

/// The environment variable that points at another `config.toml`.
pub const CONFIG_ENV: &str = "MANTHAN_CLI_CONFIG";

/// Parses `<provider>/<model>` (the model id may itself contain `/`).
pub fn parse_model_ref(text: &str) -> Result<ModelRef, CliError> {
    match text.trim().split_once('/') {
        Some((provider, model)) if !provider.is_empty() && !model.is_empty() => Ok(ModelRef {
            provider: provider.to_owned(),
            model: model.to_owned(),
        }),
        _ => Err(CliError::Config(format!(
            "model {text:?} must be written <provider>/<model>, e.g. manthan/<model id>"
        ))),
    }
}

/// The model id `manthan login --model` selects on the login's `provider`. The flag is
/// `<provider>/<model>` as everywhere else; a bare model id is accepted too. A different
/// provider is an error, since login only writes `provider`.
pub fn login_model(text: &str, provider: &str) -> Result<String, CliError> {
    let text = text.trim();
    if !text.contains('/') {
        return if text.is_empty() {
            Err(CliError::Config("--model is empty".into()))
        } else {
            Ok(text.to_owned())
        };
    }
    let model = parse_model_ref(text)?;
    if model.provider == provider {
        return Ok(model.model);
    }
    Err(CliError::Config(format!(
        "--model {text} names provider {:?}, but login sets up provider {provider:?}: pass \
         --model {provider}/{} or --provider {}",
        model.provider, model.model, model.provider
    )))
}

/// Drops a repeated provider name from `model.model` (`manthan/manthan/m` → `manthan/m`)
/// when the provider is a Manthan Server, whose model names never contain `/`. Returns
/// whether it changed anything. Other providers are left alone: their ids may contain `/`.
pub fn normalize_model(model: &mut ModelRef, providers: &BTreeMap<String, ProviderConfig>) -> bool {
    let manthan = providers
        .get(&model.provider)
        .is_some_and(|p| p.kind == ProviderKind::ManthanServer);
    let prefix = format!("{}/", model.provider);
    match model.model.strip_prefix(&prefix) {
        Some(rest) if manthan && !rest.is_empty() => {
            model.model = rest.to_owned();
            true
        }
        _ => false,
    }
}

/// Formats a model as `<provider>/<model>`.
pub fn model_label(model: &ModelRef) -> String {
    format!("{}/{}", model.provider, model.model)
}

/// Loads the config from `path` (missing file: defaults) and the given environment.
pub fn load(
    path: &Path,
    env: impl IntoIterator<Item = (String, String)>,
) -> Result<AgentConfig, CliError> {
    let mut figment = Figment::new();
    if path.exists() {
        figment = figment.merge(Toml::file_exact(path));
    }
    let mut model = None;
    for (key, value) in env {
        let Some(rest) = key.strip_prefix(ENV_PREFIX) else {
            continue;
        };
        if rest == "MODEL" {
            model = Some(parse_model_ref(&value)?);
            continue;
        }
        if rest.is_empty() || RESERVED_ENV.contains(&rest) {
            continue;
        }
        let path_key = rest.to_ascii_lowercase().replace("__", ".");
        let parsed: figment::value::Value = value
            .parse()
            .unwrap_or_else(|_| figment::value::Value::from(value.clone()));
        figment = figment.merge(Serialized::default(&path_key, parsed));
    }
    let mut config: AgentConfig = figment.extract().map_err(|e| {
        CliError::Config(format!(
            "{} (or a {ENV_PREFIX}* variable): {e}",
            path.display()
        ))
    })?;
    if model.is_some() {
        config.model = model;
    }
    if let Some(m) = config.model.as_mut() {
        normalize_model(m, &config.providers);
    }
    if config.server.flags_refresh_secs == 0 {
        config.server.flags_refresh_secs = DEFAULT_FLAGS_REFRESH_SECS;
    }
    Ok(config)
}

/// `--set key=value` options as the `MANTHAN_CLI_*` variables they stand for, to be applied
/// after the real environment (so they win): `ui.suggestions=false` is
/// `MANTHAN_CLI_UI__SUGGESTIONS=false`.
pub fn set_overrides(sets: &[String]) -> Result<Vec<(String, String)>, CliError> {
    sets.iter()
        .map(|set| {
            let (key, value) = set
                .split_once('=')
                .filter(|(k, _)| !k.trim().is_empty())
                .ok_or_else(|| CliError::Config(format!("--set {set}: write it as key=value")))?;
            let key = key.trim().to_ascii_uppercase().replace('.', "__");
            Ok((format!("{ENV_PREFIX}{key}"), value.trim().to_owned()))
        })
        .collect()
}

/// `server.flags_refresh_secs` when the file leaves it out.
pub const DEFAULT_FLAGS_REFRESH_SECS: u64 = 300;

/// The config file to use: `--config`, else `MANTHAN_CLI_CONFIG`, else `<home>/config.toml`.
pub fn config_path(flag: Option<&Path>, env: Option<PathBuf>, home: &Path) -> PathBuf {
    flag.map(Path::to_path_buf)
        .or(env)
        .unwrap_or_else(|| home.join("config.toml"))
}

/// The `MANTHAN_CLI_*` variables of this process.
pub fn process_env() -> Vec<(String, String)> {
    std::env::vars()
        .filter(|(k, _)| k.starts_with(ENV_PREFIX))
        .collect()
}

/// The server URL a `manthan-server` provider belongs to: its `base_url` without a trailing
/// `/v1`.
pub fn server_of(provider: &ProviderConfig) -> Option<Url> {
    if provider.kind != ProviderKind::ManthanServer {
        return None;
    }
    let text = provider.base_url.as_str().trim_end_matches('/');
    let text = text.strip_suffix("/v1").unwrap_or(text);
    Url::parse(text).ok()
}

/// What `manthan login` writes into `config.toml`.
#[derive(Debug, Clone)]
pub struct LoginUpdate {
    /// The server's URL (`[server] url`).
    pub server: Url,
    /// Provider name for it (`[providers.<name>]`, kind `manthan-server`).
    pub provider: String,
    /// Model to select, if the file has none yet or the user asked for it.
    pub model: Option<String>,
    /// Replace an existing `model`.
    pub replace_model: bool,
}

/// Applies a login to the config file (other keys are kept; comments are not, since the file
/// is rewritten from its parsed form).
pub fn apply_login(path: &Path, update: &LoginUpdate) -> Result<(), CliError> {
    let mut table = read_table(path)?;
    let server = update.server.as_str().trim_end_matches('/').to_owned();
    let server_table = table
        .entry("server")
        .or_insert_with(|| toml::Value::Table(toml::Table::new()));
    let toml::Value::Table(server_table) = server_table else {
        return Err(CliError::Config(format!(
            "{}: [server] is not a table",
            path.display()
        )));
    };
    server_table.insert("url".into(), toml::Value::String(server.clone()));

    let providers = table
        .entry("providers")
        .or_insert_with(|| toml::Value::Table(toml::Table::new()));
    let toml::Value::Table(providers) = providers else {
        return Err(CliError::Config(format!(
            "{}: [providers] is not a table",
            path.display()
        )));
    };
    let entry = providers
        .entry(update.provider.clone())
        .or_insert_with(|| toml::Value::Table(toml::Table::new()));
    let toml::Value::Table(entry) = entry else {
        return Err(CliError::Config(format!(
            "{}: [providers.{}] is not a table",
            path.display(),
            update.provider
        )));
    };
    entry.insert("kind".into(), toml::Value::String("manthan-server".into()));
    entry.insert(
        "base_url".into(),
        toml::Value::String(format!("{server}/v1")),
    );

    // An earlier login may have written `<provider>/<model>` as the model id.
    if let Some(toml::Value::Table(m)) = table.get_mut("model")
        && m.get("provider").and_then(toml::Value::as_str) == Some(update.provider.as_str())
        && let Some(toml::Value::String(id)) = m.get_mut("model")
        && let Some(rest) = id.strip_prefix(&format!("{}/", update.provider))
        && !rest.is_empty()
    {
        *id = rest.to_owned();
    }
    if let Some(model) = &update.model
        && (update.replace_model || !table.contains_key("model"))
    {
        let mut m = toml::Table::new();
        m.insert(
            "provider".into(),
            toml::Value::String(update.provider.clone()),
        );
        m.insert("model".into(), toml::Value::String(model.clone()));
        table.insert("model".into(), toml::Value::Table(m));
    }
    write_table(path, &table)
}

/// Adds or replaces `[providers.<name>]` (and optionally `model`), for `manthan config init`.
pub fn apply_provider(
    path: &Path,
    name: &str,
    provider: &ProviderConfig,
    model: Option<&str>,
) -> Result<(), CliError> {
    let mut table = read_table(path)?;
    let value = toml::Value::try_from(provider)
        .map_err(|e| CliError::Config(format!("provider {name}: {e}")))?;
    let providers = table
        .entry("providers")
        .or_insert_with(|| toml::Value::Table(toml::Table::new()));
    let toml::Value::Table(providers) = providers else {
        return Err(CliError::Config(format!(
            "{}: [providers] is not a table",
            path.display()
        )));
    };
    providers.insert(name.to_owned(), value);
    if let Some(model) = model {
        let mut m = toml::Table::new();
        m.insert("provider".into(), toml::Value::String(name.to_owned()));
        m.insert("model".into(), toml::Value::String(model.to_owned()));
        table.insert("model".into(), toml::Value::Table(m));
    }
    write_table(path, &table)
}

/// Every leaf of `config` as `(dotted key, value as text)`, in key order. Values whose key
/// looks like it holds a secret are replaced by `(hidden)`.
pub fn flatten(config: &AgentConfig) -> Vec<(String, String)> {
    fn walk(prefix: &str, value: &serde_json::Value, out: &mut Vec<(String, String)>) {
        match value {
            serde_json::Value::Object(map) if !map.is_empty() => {
                for (k, v) in map {
                    let key = if prefix.is_empty() {
                        k.clone()
                    } else {
                        format!("{prefix}.{k}")
                    };
                    walk(&key, v, out);
                }
            }
            other => {
                let text = match other {
                    serde_json::Value::Null => "(none)".to_owned(),
                    serde_json::Value::String(s) => s.clone(),
                    serde_json::Value::Object(_) => "{}".to_owned(),
                    v => v.to_string(),
                };
                let text = if looks_secret(prefix) {
                    "(hidden)".to_owned()
                } else {
                    text
                };
                out.push((prefix.to_owned(), text));
            }
        }
    }
    let mut out = Vec::new();
    if let Ok(value) = serde_json::to_value(config) {
        walk("", &value, &mut out);
    }
    out
}

/// A key whose value may be a secret (the name of an environment variable is not one).
fn looks_secret(key: &str) -> bool {
    let last = key.rsplit('.').next().unwrap_or(key).to_ascii_lowercase();
    !last.ends_with("_env")
        && ["key", "token", "secret", "password"]
            .iter()
            .any(|w| last.contains(w))
}

/// Where one setting's value comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Built in.
    Default,
    /// The config file.
    File,
    /// A `MANTHAN_CLI_*` variable.
    Env,
    /// `--set` on the command line.
    Set,
    /// The server's flags (they can only tighten).
    Server,
}

impl Source {
    /// How `/config` names it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::File => "config file",
            Self::Env => "environment",
            Self::Set => "--set",
            Self::Server => "server policy",
        }
    }
}

/// The `MANTHAN_CLI_*` name of a dotted key (`ui.suggestions` → `MANTHAN_CLI_UI__SUGGESTIONS`).
pub fn env_name(key: &str) -> String {
    format!(
        "{ENV_PREFIX}{}",
        key.to_ascii_uppercase().replace('.', "__")
    )
}

/// Every effective setting with where it came from: `--set` (`sets`), else the environment
/// (`env`), else the file at `path`, else the server's flags when `effective` differs from
/// what the local layers give, else the default.
pub fn sources(
    effective: &AgentConfig,
    path: &Path,
    env: &[(String, String)],
    sets: &[(String, String)],
) -> Vec<(String, String, Source)> {
    let file = read_table(path).unwrap_or_default();
    let mut all_env = env.to_vec();
    all_env.extend(sets.iter().cloned());
    let local: BTreeMap<String, String> = load(path, all_env)
        .map(|c| flatten(&c).into_iter().collect())
        .unwrap_or_default();
    flatten(effective)
        .into_iter()
        .map(|(key, value)| {
            let name = env_name(&key);
            let in_file = file_has(&file, &key);
            let source = if sets.iter().any(|(k, _)| *k == name) {
                Source::Set
            } else if env.iter().any(|(k, _)| *k == name) {
                Source::Env
            } else if local.get(&key).is_some_and(|v| *v != value) {
                Source::Server
            } else if in_file {
                Source::File
            } else {
                Source::Default
            };
            (key, value, source)
        })
        .collect()
}

fn file_has(table: &toml::Table, key: &str) -> bool {
    let mut current = table;
    let parts: Vec<&str> = key.split('.').collect();
    for (i, part) in parts.iter().enumerate() {
        match current.get(*part) {
            Some(toml::Value::Table(next)) if i + 1 < parts.len() => current = next,
            Some(_) => return i + 1 == parts.len(),
            None => return false,
        }
    }
    false
}

/// The `[ui]` keys `/config set` may change, with their defaults.
pub fn ui_keys() -> Vec<(String, serde_json::Value)> {
    match serde_json::to_value(manthan_agent_core::UiConfig::default()) {
        Ok(serde_json::Value::Object(map)) => map
            .into_iter()
            .map(|(k, v)| (format!("ui.{k}"), v))
            .collect(),
        _ => Vec::new(),
    }
}

/// Parses `text` as a value for the `[ui]` key `key` (`ui.<name>`), typed like its default.
pub fn parse_ui_value(key: &str, text: &str) -> Result<toml::Value, CliError> {
    let keys = ui_keys();
    let Some((_, default)) = keys.iter().find(|(k, _)| k == key) else {
        let names: Vec<&str> = keys.iter().map(|(k, _)| k.as_str()).collect();
        return Err(CliError::Config(format!(
            "{key} cannot be set here; these can: {}",
            names.join(", ")
        )));
    };
    let text = text.trim();
    match default {
        serde_json::Value::Bool(_) => match text.to_ascii_lowercase().as_str() {
            "true" | "on" | "yes" | "1" => Ok(toml::Value::Boolean(true)),
            "false" | "off" | "no" | "0" => Ok(toml::Value::Boolean(false)),
            _ => Err(CliError::Config(format!(
                "{key} is true or false, not {text}"
            ))),
        },
        serde_json::Value::Number(_) => text
            .parse::<u32>()
            .map(|n| toml::Value::Integer(i64::from(n)))
            .map_err(|_| CliError::Config(format!("{key} is a whole number, not {text}"))),
        _ => Ok(toml::Value::String(text.to_owned())),
    }
}

/// Writes `[ui] <name> = value` into the config file at `path` (other keys are kept).
pub fn set_ui_value(path: &Path, key: &str, value: toml::Value) -> Result<(), CliError> {
    let name = key
        .strip_prefix("ui.")
        .ok_or_else(|| CliError::Config(format!("{key} is not a [ui] key")))?;
    let mut table = read_table(path)?;
    let ui = table
        .entry("ui")
        .or_insert_with(|| toml::Value::Table(toml::Table::new()));
    let toml::Value::Table(ui) = ui else {
        return Err(CliError::Config(format!(
            "{}: [ui] is not a table",
            path.display()
        )));
    };
    ui.insert(name.to_owned(), value);
    write_table(path, &table)
}

fn read_table(path: &Path) -> Result<toml::Table, CliError> {
    match std::fs::read_to_string(path) {
        Ok(text) => text
            .parse::<toml::Table>()
            .map_err(|e| CliError::Config(format!("{}: {e}", path.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(toml::Table::new()),
        Err(e) => Err(CliError::Io {
            path: path.to_path_buf(),
            source: e,
        }),
    }
}

fn write_table(path: &Path, table: &toml::Table) -> Result<(), CliError> {
    let text = toml::to_string_pretty(table)
        .map_err(|e| CliError::Config(format!("{}: {e}", path.display())))?;
    // Check the result still loads before replacing the file.
    let _: AgentConfig =
        toml::from_str(&text).map_err(|e| CliError::Config(format!("{}: {e}", path.display())))?;
    crate::files::write_atomic(path, text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "manthan-cli-config-{name}-{}",
            crate::files::now_ms()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn env(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn missing_file_gives_defaults() {
        let dir = temp("missing");
        let config = load(&dir.join("config.toml"), env(&[])).unwrap();
        assert_eq!(config.model, None);
        assert_eq!(config.context.compact_percent, 85);
        assert_eq!(config.server.flags_refresh_secs, DEFAULT_FLAGS_REFRESH_SECS);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The terminal settings layer like every key: file, then environment, then `--set`.
    #[test]
    fn ui_settings_layer_file_env_and_set() {
        let dir = temp("ui");
        let path = dir.join("config.toml");
        std::fs::write(&path, "[ui]\nsuggestions = false\nhistory_size = 5\n").unwrap();
        let config = load(&path, env(&[])).unwrap();
        assert!(!config.ui.suggestions);
        assert_eq!(config.ui.history_size, 5);
        assert!(config.ui.shell_mode);

        let mut vars = env(&[("MANTHAN_CLI_UI__SHELL_MODE", "false")]);
        vars.extend(
            set_overrides(&["ui.suggestions=true".into(), "ui.history_size = 9".into()]).unwrap(),
        );
        let config = load(&path, vars).unwrap();
        assert!(config.ui.suggestions);
        assert!(!config.ui.shell_mode);
        assert_eq!(config.ui.history_size, 9);
        assert!(set_overrides(&["nothing".into()]).is_err());
        assert!(load(&path, set_overrides(&["ui.nope=1".into()]).unwrap()).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn file_then_env_later_wins() {
        let dir = temp("layers");
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            r#"
model = { provider = "local", model = "file-model" }
[server]
url = "http://127.0.0.1:9/"
flags_refresh_secs = 60
[context]
compact_percent = 80
keep_recent_turns = 3
[providers.local]
kind = "openai-compatible"
base_url = "http://127.0.0.1:9/v1"
"#,
        )
        .unwrap();
        let config = load(
            &path,
            env(&[
                ("MANTHAN_CLI_CONTEXT__COMPACT_PERCENT", "70"),
                ("MANTHAN_CLI_MODEL", "local/org/env-model"),
                ("MANTHAN_CLI_HOME", "/ignored"),
                ("MANTHAN_CLI_ALLOW_BYPASS", "1"),
                ("MANTHAN_CLI_UI__COLOR", "false"),
                ("OTHER", "x"),
            ]),
        )
        .unwrap();
        assert_eq!(config.context.compact_percent, 70);
        assert_eq!(config.context.keep_recent_turns, 3);
        assert_eq!(config.server.flags_refresh_secs, 60);
        assert!(!config.ui.color);
        assert_eq!(
            config.model,
            Some(ModelRef {
                provider: "local".into(),
                model: "org/env-model".into()
            })
        );
        assert!(config.providers.contains_key("local"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn unknown_keys_fail_from_file_and_env() {
        let dir = temp("unknown");
        let path = dir.join("config.toml");
        std::fs::write(&path, "[context]\nbogus = 1\n").unwrap();
        let err = load(&path, env(&[])).unwrap_err().to_string();
        assert!(err.contains("bogus"), "{err}");
        std::fs::remove_file(&path).unwrap();
        let err = load(&path, env(&[("MANTHAN_CLI_NOPE", "1")])).unwrap_err();
        assert!(err.to_string().contains("nope"), "{err}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn model_refs_parse() {
        for (text, ok) in [
            ("manthan/m", true),
            ("p/org/model", true),
            ("nomodel", false),
            ("/m", false),
            ("p/", false),
        ] {
            assert_eq!(parse_model_ref(text).is_ok(), ok, "{text}");
        }
    }

    #[test]
    fn login_update_keeps_other_keys_and_loads() {
        let dir = temp("login");
        let path = dir.join("config.toml");
        std::fs::write(&path, "[context]\ncompact_percent = 75\n").unwrap();
        let update = LoginUpdate {
            server: Url::parse("http://127.0.0.1:9/").unwrap(),
            provider: "manthan".into(),
            model: Some("tiny".into()),
            replace_model: false,
        };
        apply_login(&path, &update).unwrap();
        let config = load(&path, env(&[])).unwrap();
        assert_eq!(config.context.compact_percent, 75);
        assert_eq!(
            config.server.url.as_ref().map(Url::as_str),
            Some("http://127.0.0.1:9/")
        );
        let provider = &config.providers["manthan"];
        assert_eq!(provider.kind, ProviderKind::ManthanServer);
        assert_eq!(provider.base_url.as_str(), "http://127.0.0.1:9/v1");
        assert_eq!(server_of(provider).unwrap().as_str(), "http://127.0.0.1:9/");
        assert_eq!(config.model.as_ref().unwrap().model, "tiny");

        // An existing model stays unless replacing was asked for.
        let again = LoginUpdate {
            model: Some("other".into()),
            ..update.clone()
        };
        apply_login(&path, &again).unwrap();
        assert_eq!(load(&path, env(&[])).unwrap().model.unwrap().model, "tiny");
        apply_login(
            &path,
            &LoginUpdate {
                replace_model: true,
                ..again
            },
        )
        .unwrap();
        assert_eq!(load(&path, env(&[])).unwrap().model.unwrap().model, "other");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// `manthan login --model manthan/m` selects model `m` on provider `manthan`, as the
    /// documented `<provider>/<model>` form says; a bare id is the model itself.
    #[test]
    fn login_model_splits_the_provider_off() {
        assert_eq!(
            login_model("manthan/qwen3-4b", "manthan").unwrap(),
            "qwen3-4b"
        );
        assert_eq!(login_model("qwen3-4b", "manthan").unwrap(), "qwen3-4b");
        let err = login_model("other/qwen3-4b", "manthan")
            .unwrap_err()
            .to_string();
        assert!(err.contains("--model manthan/qwen3-4b"), "{err}");
        assert!(err.contains("--provider other"), "{err}");
        assert!(login_model("manthan/", "manthan").is_err());
        assert!(login_model("", "manthan").is_err());
    }

    /// A config written by the old login (`model = "manthan/m"` on provider `manthan`)
    /// resolves to `manthan/m`, not `manthan/manthan/m`. Ids of other provider kinds may
    /// contain `/` and are kept.
    #[test]
    fn a_doubled_provider_prefix_is_dropped_for_manthan_servers() {
        let dir = temp("doubled");
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            r#"
model = { provider = "manthan", model = "manthan/qwen3-4b" }
[providers.manthan]
kind = "manthan-server"
base_url = "http://127.0.0.1:9/v1"
[providers.router]
kind = "openai-compatible"
base_url = "http://127.0.0.1:9/v1"
"#,
        )
        .unwrap();
        let config = load(&path, env(&[])).unwrap();
        assert_eq!(
            model_label(config.model.as_ref().unwrap()),
            "manthan/qwen3-4b"
        );
        let config = load(&path, env(&[("MANTHAN_CLI_MODEL", "router/router/auto")])).unwrap();
        assert_eq!(
            model_label(config.model.as_ref().unwrap()),
            "router/router/auto"
        );
        let mut m = parse_model_ref("manthan/manthan/m").unwrap();
        assert!(normalize_model(&mut m, &config.providers));
        assert_eq!(m.model, "m");
        assert!(!normalize_model(&mut m, &config.providers));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The next login repairs a model id that an earlier login wrote with the prefix.
    #[test]
    fn login_repairs_a_doubled_model_id() {
        let dir = temp("login-repair");
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "model = { provider = \"manthan\", model = \"manthan/qwen3-4b\" }\n",
        )
        .unwrap();
        let update = LoginUpdate {
            server: Url::parse("http://127.0.0.1:9/").unwrap(),
            provider: "manthan".into(),
            model: None,
            replace_model: false,
        };
        apply_login(&path, &update).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("model = \"qwen3-4b\""), "{text}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
