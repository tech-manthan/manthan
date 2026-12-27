//! The loader: defaults → `manthan.toml` → `MANTHAN_*` → CLI flags (ADR-0009).
//!
//! Every value is checked on its own first, so one mistake does not hide the next, and then the
//! good ones are merged with figment. Error messages never repeat a value: it may be a misplaced
//! secret, and the key and its source are enough to find it.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use figment::value::{Dict, Map, Value as FigmentValue};
use figment::{Figment, Metadata, Profile, Provider};
use serde_json::{Value, json};

use crate::toml_tree::{self, Item, Node};
use crate::{Config, ModelConfig, PublicUrls, Secret, validate};

/// Prefix of config variables.
const ENV_PREFIX: &str = "MANTHAN_";
/// Prefix of feature-flag variables; never config.
const FLAG_PREFIX: &str = "MANTHAN_FLAG_";
/// Names the config file; not a key.
const PATH_VAR: &str = "MANTHAN_CONFIG";
/// Prefixes reserved for tools such as `doctor`; never config.
const TOOL_PREFIXES: [&str; 2] = ["MANTHAN_DOCTOR_", "MANTHAN_CLI_"];
/// Names that the client libraries and the docs' examples read (where the server is, and a key to
/// call it with); never config, so a shell set up for a client can still start the server.
const CLIENT_VARS: [&str; 3] = ["MANTHAN_BASE_URL", "MANTHAN_API_KEY", "MANTHAN_URL"];
const DEFAULT_PATH: &str = "manthan.toml";

/// Keys whose value is always a secret: never in the TOML file, never shown.
const SECRET_KEYS: [&str; 9] = [
    "auth.turnstile.secret",
    "catalog.hf.token",
    "cluster.valkey_url",
    "cluster.workers.engine_key",
    "cluster.workers.tokens",
    "email.smtp.password",
    "files.s3.secret_access_key",
    "secrets.sealing_key",
    "telemetry.metrics.token",
];
/// Secret fields of every `[auth.identity_providers.<slug>]` table.
const PROVIDER_SECRETS: [&str; 2] = ["client_secret", "bind_password"];

fn is_secret_key(key: &str) -> bool {
    if SECRET_KEYS.contains(&key) {
        return true;
    }
    let Some(rest) = key.strip_prefix("auth.identity_providers.") else {
        return false;
    };
    rest.split_once('.')
        .is_some_and(|(_, field)| PROVIDER_SECRETS.contains(&field))
}
/// Secret only when it holds a password.
const DATABASE_URL: &str = "database.url";
const REDACTED: &str = "<redacted>";

/// Values given on the command line, the highest layer.
#[derive(Debug, Clone, Default)]
#[allow(missing_docs)]
pub struct CliOverrides {
    pub bind: Option<String>,
    pub public_url: Option<String>,
    pub database_url: Option<Secret<String>>,
    pub log_format: Option<String>,
}

/// Inputs of [`load`]. The environment is passed in, so tests need no process-wide state.
#[derive(Clone, Default)]
pub struct LoadOptions {
    /// `--config`.
    pub path: Option<PathBuf>,
    /// Environment variables; everything outside `MANTHAN_*` is ignored.
    pub env: BTreeMap<String, String>,
    /// Command-line values.
    pub cli: CliOverrides,
}

impl LoadOptions {
    /// Options with the environment of this process.
    pub fn from_process(path: Option<PathBuf>, cli: CliOverrides) -> Self {
        let env = std::env::vars_os()
            .filter_map(|(k, v)| Some((k.into_string().ok()?, v.to_string_lossy().into_owned())))
            .collect();
        Self { path, env, cli }
    }

    /// The config file: `--config`, else `MANTHAN_CONFIG`, else `./manthan.toml`.
    pub fn file(&self) -> PathBuf {
        self.path
            .clone()
            .or_else(|| {
                let named = self.env.get(PATH_VAR).filter(|p| !p.is_empty())?;
                Some(PathBuf::from(named))
            })
            .unwrap_or_else(|| PathBuf::from(DEFAULT_PATH))
    }
}

/// Where a value came from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Source {
    /// Built in.
    #[default]
    Default,
    /// The config file, with the line.
    File(PathBuf, usize),
    /// An environment variable.
    Env(String),
    /// A command-line flag.
    Cli(&'static str),
    /// Read from the file that a `*_file` key names.
    SecretFile(PathBuf),
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Default => f.write_str("default"),
            Self::File(path, line) => write!(f, "{}:{line}", path.display()),
            Self::Env(name) => f.write_str(name),
            Self::Cli(flag) => f.write_str(flag),
            Self::SecretFile(path) => write!(f, "file {}", path.display()),
        }
    }
}

/// One problem, naming the key and where its value came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigProblem {
    /// Dotted key; empty when the whole file is at fault.
    pub key: String,
    /// Where the value came from.
    pub source: Source,
    /// What is wrong.
    pub message: String,
}

impl fmt::Display for ConfigProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.key.is_empty() {
            write!(f, "{}: {}", self.source, self.message)
        } else {
            write!(f, "{} ({}): {}", self.key, self.source, self.message)
        }
    }
}

/// Every problem found in one load.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub struct ConfigErrors(pub Vec<ConfigProblem>);

impl fmt::Display for ConfigErrors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid configuration ({} problems)", self.0.len())?;
        self.0.iter().try_for_each(|p| write!(f, "\n  {p}"))
    }
}

/// One line of `manthan-server config show`.
#[derive(Debug, Clone, PartialEq)]
pub struct ConfigEntry {
    /// Dotted key, `models[<n>].<field>` for models.
    pub key: String,
    /// Effective value; `"<redacted>"` for secrets, `null` when unset.
    pub value: Value,
    /// Where it came from.
    pub source: Source,
}

/// A loaded, validated configuration.
#[derive(Debug, Clone)]
pub struct Loaded {
    /// The merged values, with `*_file` secrets already read into their keys.
    pub config: Config,
    /// URLs derived from `exposure.public_url`.
    pub urls: PublicUrls,
    /// Content of `server.proxy_secret_file`.
    pub proxy_secret: Option<Secret<String>>,
    /// The config file path, even if it does not exist (yet). The flag file source watches it.
    pub file: PathBuf,
    /// Things to log at start that do not stop it.
    pub warnings: Vec<ConfigProblem>,
    sources: BTreeMap<String, Source>,
}

impl Loaded {
    /// Where a key's value came from.
    pub fn source(&self, key: &str) -> Source {
        source_of(&self.sources, key)
    }

    /// Every key with its value and source, secrets redacted.
    pub fn show(&self) -> Vec<ConfigEntry> {
        let mut out = Vec::new();
        let tree = serde_json::to_value(&self.config).unwrap_or_default();
        flatten("", tree, &mut |key, value| {
            out.push(ConfigEntry {
                source: self.source(&key),
                key,
                value,
            });
        });
        let url = self.config.database.url.expose();
        if let Some(entry) = out.iter_mut().find(|e| e.key == DATABASE_URL)
            && !validate::holds_password(url)
        {
            entry.value = json!(url);
        }
        out
    }
}

/// Loads, merges and validates the configuration.
///
/// # Errors
/// Every problem found, not just the first.
pub fn load(options: &LoadOptions) -> Result<Loaded, ConfigErrors> {
    let mut loader = Loader::default();
    let file = options.file();
    loader.read_file(&file);
    loader.read_env(&options.env);
    loader.read_cli(&options.cli);
    loader.finish(file, &options.env)
}

#[derive(Default)]
struct Loader {
    figment: Figment,
    sources: BTreeMap<String, Source>,
    problems: Vec<ConfigProblem>,
    warnings: Vec<ConfigProblem>,
}

impl Loader {
    fn problem(&mut self, key: &str, source: Source, message: impl Into<String>) {
        self.problems.push(ConfigProblem {
            key: key.to_owned(),
            source,
            message: message.into(),
        });
    }

    /// Adds one checked value on top of the layers so far.
    fn merge(&mut self, key: &str, value: &Value, source: Source) {
        let figment = std::mem::take(&mut self.figment);
        self.figment = figment.merge(Entry {
            key: key.to_owned(),
            value: value.clone(),
            source: source.to_string(),
        });
        self.sources.insert(key.to_owned(), source);
    }

    fn read_file(&mut self, path: &Path) {
        let whole = |line| Source::File(path.to_owned(), line);
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if path != Path::new(DEFAULT_PATH) {
                    self.warnings.push(ConfigProblem {
                        key: String::new(),
                        source: whole(1),
                        message: "config file not found; using defaults and environment".into(),
                    });
                }
                return;
            }
            Err(e) => return self.problem("", whole(1), format!("cannot read config file: {e}")),
        };
        let mut tree = match toml_tree::parse(&text) {
            Ok(tree) => tree,
            Err(e) => return self.problem("", whole(e.line), e.message),
        };
        // `manthan-flags` checks the content of `[flags]`; here it is only carried along.
        if let Some(flags) = tree.remove("flags") {
            self.leaf("flags", &flags.to_json(), whole(flags.line));
        }
        if let Some(models) = tree.remove("models") {
            self.models(path, &models);
        }
        for (key, item) in &tree {
            self.file_item(path, key, item);
        }
    }

    fn file_item(&mut self, path: &Path, key: &str, item: &Item) {
        let source = Source::File(path.to_owned(), item.line);
        match &item.node {
            Node::Table(table) if !table.is_empty() => {
                for (name, child) in table {
                    self.file_item(path, &format!("{key}.{name}"), child);
                }
            }
            Node::Leaf(Value::String(url)) if key == DATABASE_URL => {
                if validate::holds_password(url) {
                    self.secret_in_toml(key, source);
                } else {
                    self.leaf(key, &item.to_json(), source);
                }
            }
            _ if is_secret_key(key) => self.secret_in_toml(key, source),
            _ => self.leaf(key, &item.to_json(), source),
        }
    }

    fn secret_in_toml(&mut self, key: &str, source: Source) {
        self.problem(
            key,
            source,
            format!("secret `{key}` must come from env or a file"),
        );
    }

    /// Checks one value against the schema on its own, then merges it.
    fn leaf(&mut self, key: &str, value: &Value, source: Source) {
        match check_leaf(key, value) {
            Ok(()) => self.merge(key, value, source),
            Err(message) => self.problem(key, source, message),
        }
    }

    /// Checks `[[models]]` field by field, so each error names its line.
    fn models(&mut self, path: &Path, models: &Item) {
        let at = |line| Source::File(path.to_owned(), line);
        let Node::Array(entries) = &models.node else {
            return self.problem("models", at(models.line), "must be an array: [[models]]");
        };
        let mut good = true;
        for (index, entry) in entries.iter().enumerate() {
            let prefix = format!("models[{index}]");
            let Node::Table(fields) = &entry.node else {
                self.problem(&prefix, at(entry.line), "must be a table");
                good = false;
                continue;
            };
            // Headers of array tables carry no useful offset; the first field's line does.
            let line = fields.values().map(|f| f.line).min().unwrap_or(entry.line);
            self.sources.insert(prefix.clone(), at(line));
            for required in ["name", "backend"] {
                if !fields.contains_key(required) {
                    self.problem(&format!("{prefix}.{required}"), at(line), "is required");
                    good = false;
                }
            }
            for (name, item) in fields {
                let key = format!("{prefix}.{name}");
                let mut probe = json!({"name": "probe", "backend": "mock"});
                probe[name.as_str()] = item.to_json();
                match serde_json::from_value::<ModelConfig>(probe) {
                    Ok(_) => {
                        self.sources.insert(key, at(item.line));
                    }
                    Err(e) => {
                        self.problem(&key, at(item.line), what_is_wrong(&e));
                        good = false;
                    }
                }
            }
        }
        if good {
            self.merge("models", &models.to_json(), at(models.line));
        }
    }

    fn read_env(&mut self, env: &BTreeMap<String, String>) {
        for (name, text) in env {
            let Some(rest) = name.strip_prefix(ENV_PREFIX) else {
                continue;
            };
            let reserved = TOOL_PREFIXES.iter().any(|p| name.starts_with(p))
                || CLIENT_VARS.contains(&name.as_str());
            if name == PATH_VAR || name.starts_with(FLAG_PREFIX) || reserved {
                continue;
            }
            let key = rest.to_lowercase().replace("__", ".");
            let source = Source::Env(name.clone());
            match key.split('.').next() {
                Some("models") => self.problem(&key, source, "models cannot be set from env"),
                Some("flags") => {
                    self.problem(&key, source, "flags are set with MANTHAN_FLAG_<KEY>");
                }
                _ => self.text(&key, text, source),
            }
        }
    }

    fn read_cli(&mut self, cli: &CliOverrides) {
        let database_url = cli.database_url.as_ref().map(Secret::expose);
        for (key, flag, text) in [
            ("server.bind", "--bind", cli.bind.as_ref()),
            (
                "exposure.public_url",
                "--public-url",
                cli.public_url.as_ref(),
            ),
            (DATABASE_URL, "--database-url", database_url),
            (
                "telemetry.log_format",
                "--log-format",
                cli.log_format.as_ref(),
            ),
        ] {
            if let Some(text) = text {
                self.text(key, text, Source::Cli(flag));
            }
        }
    }

    /// A value given as text. Where the schema wants text it is taken as it is, so a password
    /// like `1234` or `true` stays text; everything else is read as a TOML value.
    fn text(&mut self, key: &str, text: &str, source: Source) {
        let raw = Value::String(text.to_owned());
        let raw_error = match check_leaf(key, &raw) {
            Ok(()) => return self.merge(key, &raw, source),
            Err(e) => e,
        };
        match parse_toml_value(text) {
            Some(Value::String(_) | Value::Object(_)) | None => {
                self.problem(key, source, raw_error);
            }
            Some(value) => self.leaf(key, &value, source),
        }
    }

    fn finish(
        mut self,
        file: PathBuf,
        env: &BTreeMap<String, String>,
    ) -> Result<Loaded, ConfigErrors> {
        let mut config: Config = match self.figment.extract() {
            Ok(config) => config,
            Err(e) => {
                // Not reached: every value was checked alone. Figment's own text repeats the value.
                let key = e.path.join(".");
                self.problem(&key, Source::Default, "does not fit the other values");
                return Err(ConfigErrors(self.problems));
            }
        };
        clear_empty_paths(&mut config);
        let proxy_secret = self.read_secret_files(&mut config);
        let mut found = validate::Findings::default();
        validate::check(&config, env, &mut found);
        let urls = PublicUrls::derive(&config)
            .map_err(|problems| {
                for (key, message) in problems {
                    found.error(key, message);
                }
            })
            .ok();
        for (key, message) in found.errors {
            let source = source_of(&self.sources, &key);
            self.problem(&key, source, message);
        }
        for (key, message) in found.warnings {
            let source = source_of(&self.sources, &key);
            self.warnings.push(ConfigProblem {
                key,
                source,
                message,
            });
        }
        match urls {
            Some(urls) if self.problems.is_empty() => Ok(Loaded {
                config,
                urls,
                proxy_secret,
                file,
                warnings: self.warnings,
                sources: self.sources,
            }),
            _ => Err(ConfigErrors(self.problems)),
        }
    }

    /// Reads every `*_file` secret. A file wins over the value itself (config.md § Secrets).
    #[allow(clippy::too_many_lines)] // one table row per secret field
    fn read_secret_files(&mut self, config: &mut Config) -> Option<Secret<String>> {
        let mut read = |file: Option<&PathBuf>, file_key: &str, key: &str| {
            let path = file?;
            let problem = match std::fs::read_to_string(path) {
                Ok(text) => {
                    let secret = text.trim_end_matches(['\r', '\n']);
                    if !secret.is_empty() {
                        self.sources
                            .insert(key.to_owned(), Source::SecretFile(path.clone()));
                        return Some(Secret::new(secret.to_owned()));
                    }
                    format!("secret file {} is empty", path.display())
                }
                Err(e) => format!("cannot read secret file {}: {e}", path.display()),
            };
            let source = source_of(&self.sources, file_key);
            self.problem(file_key, source, problem);
            None
        };
        let c = config;
        if let Some(url) = read(
            c.database.url_file.as_ref(),
            "database.url_file",
            DATABASE_URL,
        ) {
            c.database.url = url;
        }
        let turnstile = &mut c.auth.turnstile;
        for (file, file_key, key, slot) in [
            (
                &turnstile.secret_file,
                "auth.turnstile.secret_file",
                "auth.turnstile.secret",
                &mut turnstile.secret,
            ),
            (
                &c.email.smtp.password_file,
                "email.smtp.password_file",
                "email.smtp.password",
                &mut c.email.smtp.password,
            ),
            (
                &c.telemetry.metrics.token_file,
                "telemetry.metrics.token_file",
                "telemetry.metrics.token",
                &mut c.telemetry.metrics.token,
            ),
            (
                &c.catalog.hf.token_file,
                "catalog.hf.token_file",
                "catalog.hf.token",
                &mut c.catalog.hf.token,
            ),
            (
                &c.secrets.sealing_key_file,
                "secrets.sealing_key_file",
                "secrets.sealing_key",
                &mut c.secrets.sealing_key,
            ),
            (
                &c.cluster.valkey_url_file,
                "cluster.valkey_url_file",
                "cluster.valkey_url",
                &mut c.cluster.valkey_url,
            ),
            (
                &c.files.s3.secret_access_key_file,
                "files.s3.secret_access_key_file",
                "files.s3.secret_access_key",
                &mut c.files.s3.secret_access_key,
            ),
            (
                &c.cluster.workers.tokens_file,
                "cluster.workers.tokens_file",
                "cluster.workers.tokens",
                &mut c.cluster.workers.tokens,
            ),
            (
                &c.cluster.workers.engine_key_file,
                "cluster.workers.engine_key_file",
                "cluster.workers.engine_key",
                &mut c.cluster.workers.engine_key,
            ),
        ] {
            if let Some(secret) = read(file.as_ref(), file_key, key) {
                *slot = Some(secret);
            }
        }
        for (slug, p) in &mut c.auth.identity_providers {
            let base = format!("auth.identity_providers.{slug}");
            for (file, field, slot) in [
                (&p.client_secret_file, "client_secret", &mut p.client_secret),
                (&p.bind_password_file, "bind_password", &mut p.bind_password),
            ] {
                let file_key = format!("{base}.{field}_file");
                if let Some(secret) = read(file.as_ref(), &file_key, &format!("{base}.{field}")) {
                    *slot = Some(secret);
                }
            }
        }
        let key = "server.proxy_secret_file";
        // The path stays the shown value, so its source must stay too.
        let file = c.server.proxy_secret_file.as_ref();
        read(file, key, "server.proxy_secret")
    }
}

/// `""` means "not set" for paths and secrets.
fn clear_empty_paths(c: &mut Config) {
    for path in [
        &mut c.server.proxy_secret_file,
        &mut c.database.url_file,
        &mut c.auth.jwt.key_file,
        &mut c.auth.turnstile.secret_file,
        &mut c.email.smtp.password_file,
        &mut c.telemetry.metrics.token_file,
        &mut c.catalog.hf.token_file,
        &mut c.secrets.sealing_key_file,
        &mut c.cluster.valkey_url_file,
        &mut c.files.s3.secret_access_key_file,
        &mut c.cluster.workers.tokens_file,
        &mut c.cluster.workers.engine_key_file,
    ] {
        path.take_if(|p| p.as_os_str().is_empty());
    }
    for secret in [
        &mut c.auth.turnstile.secret,
        &mut c.email.smtp.password,
        &mut c.telemetry.metrics.token,
        &mut c.catalog.hf.token,
        &mut c.secrets.sealing_key,
        &mut c.cluster.valkey_url,
        &mut c.files.s3.secret_access_key,
        &mut c.cluster.workers.tokens,
        &mut c.cluster.workers.engine_key,
    ] {
        secret.take_if(|s| s.expose().is_empty());
    }
    for p in c.auth.identity_providers.values_mut() {
        p.client_secret_file.take_if(|p| p.as_os_str().is_empty());
        p.bind_password_file.take_if(|p| p.as_os_str().is_empty());
        p.client_secret.take_if(|s| s.expose().is_empty());
        p.bind_password.take_if(|s| s.expose().is_empty());
    }
}

/// Checks that `key` exists and accepts `value`, with everything else at its default.
fn check_leaf(key: &str, value: &Value) -> Result<(), String> {
    // Serde would also fill a struct from an array, field by field.
    if !value.is_object() && is_section(key) {
        return Err("is a section, not a value".into());
    }
    let nested = key
        .rsplit('.')
        .fold(value.clone(), |inner, part| json!({ part: inner }));
    let secret = is_secret_key(key) || key == DATABASE_URL;
    match serde_json::from_value::<Config>(nested) {
        Ok(_) => Ok(()),
        Err(_) if secret => Err("must be text".into()),
        Err(e) => Err(what_is_wrong(&e)),
    }
}

fn is_section(key: &str) -> bool {
    let defaults = serde_json::to_value(Config::default()).unwrap_or_default();
    defaults
        .pointer(&format!("/{}", key.replace('.', "/")))
        .and_then(Value::as_object)
        .is_some_and(|fields| !fields.is_empty())
}

/// A serde message without the refused value, which serde puts first.
fn what_is_wrong(error: &serde_json::Error) -> String {
    const VALUE_FIRST: [&str; 4] = [
        "invalid type: ",
        "invalid value: ",
        "invalid length ",
        "unknown variant `",
    ];
    let text = error.to_string();
    // `must be`: the types of this crate, which do not repeat the value either.
    if text.starts_with("unknown field `") || text.starts_with("must be ") {
        return text;
    }
    let expected = text
        .rsplit_once(", expected ")
        .filter(|_| VALUE_FIRST.iter().any(|start| text.starts_with(start)));
    match expected {
        Some((_, what)) => format!("expected {what}"),
        None => "is not valid".into(),
    }
}

/// Reads text as one TOML value; `None` if it is not one.
pub fn parse_toml_value(text: &str) -> Option<Value> {
    // A line break would let the text add keys of its own.
    if text.contains(['\n', '\r']) {
        return None;
    }
    let mut table = toml_tree::parse(&format!("value = {text}")).ok()?;
    Some(table.remove("value")?.to_json())
}

/// A key's source, else that of the closest parent that has one.
fn source_of(sources: &BTreeMap<String, Source>, key: &str) -> Source {
    let mut key = key;
    loop {
        if let Some(source) = sources.get(key) {
            return source.clone();
        }
        match key.rfind('.') {
            Some(dot) if key.starts_with("flags.") => key = &key[..dot],
            _ => return Source::Default,
        }
    }
}

fn flatten(prefix: &str, value: Value, emit: &mut impl FnMut(String, Value)) {
    let join = |name: &str| match prefix {
        "" => name.to_owned(),
        _ => format!("{prefix}.{name}"),
    };
    match value {
        Value::Object(fields) if !fields.is_empty() => {
            for (name, child) in fields {
                flatten(&join(&name), child, emit);
            }
        }
        Value::Array(models) if prefix == "models" && !models.is_empty() => {
            for (index, model) in models.into_iter().enumerate() {
                flatten(&format!("models[{index}]"), model, emit);
            }
        }
        // Secrets serialize redacted already (`Secret`).
        other => emit(prefix.to_owned(), other),
    }
}

/// One key as a figment provider, so figment's own errors also name the source.
struct Entry {
    key: String,
    value: Value,
    source: String,
}

impl Provider for Entry {
    fn metadata(&self) -> Metadata {
        Metadata::named(self.source.clone())
    }

    fn data(&self) -> Result<Map<Profile, Dict>, figment::Error> {
        let nested = figment::util::nest(&self.key, FigmentValue::serialize(&self.value)?);
        let dict = nested.into_dict().unwrap_or_default();
        Ok(Map::from([(Profile::Default, dict)]))
    }
}

impl ConfigEntry {
    /// The value is a redacted secret.
    pub fn is_redacted(&self) -> bool {
        self.value == REDACTED
    }
}
