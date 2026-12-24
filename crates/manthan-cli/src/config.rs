//! `~/.manthan/config.toml` ([`AgentConfig`]): built-in defaults → the file → `MANTHAN_CLI_*`
//! environment variables → command-line flags (later wins; unknown keys are errors).
//!
//! Environment keys map onto the file's keys, `__` separating levels:
//! `MANTHAN_CLI_CONTEXT__COMPACT_PERCENT=70` is `[context] compact_percent = 70`.
//! `MANTHAN_CLI_MODEL=<provider>/<model>` sets `model`. A few names are not config keys and
//! are skipped ([`RESERVED_ENV`]).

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
/// the config path, and the model (parsed from `<provider>/<model>`).
pub const RESERVED_ENV: &[&str] = &["HOME", "ALLOW_BYPASS", "CONFIG", "MODEL"];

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
    if config.server.flags_refresh_secs == 0 {
        config.server.flags_refresh_secs = DEFAULT_FLAGS_REFRESH_SECS;
    }
    Ok(config)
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
}
