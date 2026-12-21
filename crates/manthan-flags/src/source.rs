//! The three layers above the defaults: `manthan.toml`, `MANTHAN_FLAG_*` and the database.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use arc_swap::ArcSwap;
use manthan_config::{Source, parse_flag_table, parse_toml_value};
use manthan_db::{FlagOverrideRow, FlagRows, FlagRuleRow, SkippedRow};
use manthan_protocol::ids::{RuleId, UserId};
use manthan_protocol::manthan::Role;
use manthan_protocol::manthan::flags::{FlagLayer, FlagRule, RuleMatch, RuleRef};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::watch;
use uuid::Uuid;

use crate::value::Checker;
use crate::{FlagSource, LayerSnapshot, catalogue};

const ENV_PREFIX: &str = "MANTHAN_FLAG_";
/// A file changed this recently is read again even if its metadata looks the same, because a
/// second write can fall into the same timestamp.
const MTIME_DOUBT: Duration = Duration::from_secs(3);

/// A flag in the file or the environment that was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlagProblem {
    /// Flag key, or `rul_file_<n>` for a rule, or empty if the whole file is at fault.
    pub key: String,
    /// `manthan.toml` with the line, or the variable.
    pub source: Source,
    /// What is wrong.
    pub message: String,
}

impl fmt::Display for FlagProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.key.is_empty() {
            write!(f, "{}: {}", self.source, self.message)
        } else {
            write!(f, "{} ({}): {}", self.key, self.source, self.message)
        }
    }
}

/// One layer whose whole content is replaced at once.
#[derive(Debug)]
pub struct Layer {
    kind: FlagLayer,
    snapshot: ArcSwap<LayerSnapshot>,
    version: watch::Sender<u64>,
}

impl Layer {
    pub fn new(kind: FlagLayer, snapshot: LayerSnapshot) -> Self {
        Self {
            kind,
            snapshot: ArcSwap::from_pointee(snapshot),
            version: watch::Sender::new(0),
        }
    }

    /// Installs new content. False if it is the same as before.
    pub fn replace(&self, snapshot: LayerSnapshot) -> bool {
        if **self.snapshot.load() == snapshot {
            return false;
        }
        self.snapshot.store(Arc::new(snapshot));
        self.version.send_modify(|v| *v += 1);
        true
    }
}

impl FlagSource for Layer {
    fn layer(&self) -> FlagLayer {
        self.kind
    }

    fn snapshot(&self) -> Arc<LayerSnapshot> {
        self.snapshot.load_full()
    }

    fn subscribe(&self) -> watch::Receiver<u64> {
        self.version.subscribe()
    }
}

/// `[[flags.rules]]`. Unknown fields are refused: a mistyped condition would widen the rule.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileRule {
    flag: String,
    #[serde(rename = "match")]
    condition: FileMatch,
    value: Value,
    #[serde(default = "default_priority")]
    priority: i32,
    #[serde(default = "default_enabled")]
    enabled: bool,
    #[serde(default)]
    description: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileMatch {
    users: Option<Vec<UserId>>,
    roles: Option<Vec<Role>>,
    plans: Option<Vec<String>>,
    percent: Option<u16>,
}

const fn default_priority() -> i32 {
    100
}

const fn default_enabled() -> bool {
    true
}

/// Reads the `[flags]` section of a file's text. Refuses all of it if any part is wrong.
pub fn parse_file(
    path: &Path,
    text: &str,
    checker: &Checker,
) -> Result<LayerSnapshot, Vec<FlagProblem>> {
    let mut problems = Vec::new();
    let mut problem = |key: &str, line, message: String| {
        problems.push(FlagProblem {
            key: key.to_owned(),
            source: Source::File(path.to_owned(), line),
            message,
        });
    };
    let mut out = LayerSnapshot::default();
    match parse_flag_table(text) {
        Err((line, message)) => problem("", line, message),
        Ok(table) => {
            for (key, (value, line)) in table.values {
                match checker.new_value(&key, &value) {
                    Ok(value) => {
                        out.values.insert(key, value);
                    }
                    // The model may be added later; `set_models` reads the file again then.
                    Err(_) if is_unknown_model(&key, checker) => {
                        tracing::warn!(
                            flag = key,
                            line,
                            "flag of a model that is not registered; ignored for now"
                        );
                    }
                    Err(e) => problem(&key, line, e.to_string()),
                }
            }
            for (index, (rule, line)) in (0_u32..).zip(table.rules) {
                let id = RuleRef::File(index).to_string();
                match file_rule(&id, rule, checker) {
                    Ok(rule) => out.rules.push(rule),
                    Err(message) => problem(&id, line, message),
                }
            }
        }
    }
    if problems.is_empty() {
        Ok(out)
    } else {
        Err(problems)
    }
}

/// `models.<name>.<leaf>` with a real leaf, for a model that is not registered.
fn is_unknown_model(key: &str, checker: &Checker) -> bool {
    let fixed = catalogue::FIXED.iter().any(|d| d.key == key);
    let known =
        crate::split_model_key(key).is_some_and(|(name, _)| checker.models.contains_key(name));
    !fixed && crate::definition(key).is_some() && !known
}

fn file_rule(id: &str, raw: Value, checker: &Checker) -> Result<FlagRule, String> {
    let rule: FileRule = serde_json::from_value(raw).map_err(|e| e.to_string())?;
    let condition = RuleMatch {
        users: rule.condition.users,
        roles: rule.condition.roles,
        plans: rule.condition.plans,
        percent: rule.condition.percent,
    };
    let value = checker
        .rule(&rule.flag, &condition, &rule.value)
        .map_err(|e| e.to_string())?;
    Ok(FlagRule {
        id: id.to_owned(),
        flag: rule.flag,
        priority: rule.priority,
        condition,
        value,
        enabled: rule.enabled,
        description: rule.description,
        source: "file".to_owned(),
        created_by: None,
        created_at: 0,
        updated_at: 0,
    })
}

/// Reads `MANTHAN_FLAG_*`.
pub fn parse_env(
    env: &BTreeMap<String, String>,
    checker: &Checker,
) -> Result<LayerSnapshot, Vec<FlagProblem>> {
    let mut problems = Vec::new();
    let mut out = LayerSnapshot::default();
    for (name, text) in env {
        let Some(rest) = name.strip_prefix(ENV_PREFIX) else {
            continue;
        };
        let key = rest.to_lowercase().replace("__", ".");
        let fixed = catalogue::FIXED.iter().any(|d| d.key == key);
        let result = if !fixed && key.starts_with("models.") {
            Err("per-model flags cannot be set from env".to_owned())
        } else {
            env_value(&key, text, checker)
        };
        match result {
            Ok(value) => {
                out.values.insert(key, value);
            }
            Err(message) => problems.push(FlagProblem {
                key,
                source: Source::Env(name.clone()),
                message,
            }),
        }
    }
    if problems.is_empty() {
        Ok(out)
    } else {
        Err(problems)
    }
}

/// The text as a TOML value, else as plain text (`open`, `7d`).
fn env_value(key: &str, text: &str, checker: &Checker) -> Result<Value, String> {
    let plain = Value::from(text);
    let as_toml = parse_toml_value(text).map(|v| checker.new_value(key, &v));
    let as_text = || checker.new_value(key, &plain);
    match as_toml {
        Some(Ok(value)) => Ok(value),
        Some(Err(e)) => as_text().map_err(|_| e.to_string()),
        None => as_text().map_err(|e| e.to_string()),
    }
}

/// The database rows as a layer, and the rows that could not be read. They were validated when
/// written; what no longer fits (say, a deleted model) is skipped later, flag by flag.
///
/// A row that has become unreadable keeps what it said in `previous`: whether a limit gets tighter
/// or looser without it cannot be known.
pub fn db_layer(
    overrides: FlagRows<FlagOverrideRow>,
    rules: FlagRows<FlagRuleRow>,
    previous: &LayerSnapshot,
) -> (LayerSnapshot, Vec<SkippedRow>) {
    let kept_values = overrides.skipped.iter().filter_map(|s| {
        let value = previous.values.get(&s.flag_key)?;
        Some((s.flag_key.clone(), value.clone()))
    });
    let kept_rules = rules.skipped.iter().filter_map(|s| {
        let id = RuleId::from_uuid(Uuid::parse_str(&s.id).ok()?).to_string();
        previous.rules.iter().find(|r| r.id == id).cloned()
    });
    let mut out = LayerSnapshot {
        values: overrides
            .rows
            .into_iter()
            .map(|o| (o.flag_key, o.value))
            .chain(kept_values)
            .collect(),
        rules: rules
            .rows
            .into_iter()
            .map(|r| FlagRule {
                id: RuleId::from_uuid(r.id).to_string(),
                flag: r.flag_key,
                priority: r.priority,
                condition: r.condition,
                value: r.value,
                enabled: r.enabled,
                description: r.description,
                source: "db".to_owned(),
                created_by: r.created_by.map(UserId::from_uuid),
                created_at: r.created_at.as_secs(),
                updated_at: r.updated_at.as_secs(),
            })
            .chain(kept_rules)
            .collect(),
    };
    // Ids are UUIDv7, so they order rules of the same second.
    out.rules
        .sort_by(|a, b| (a.priority, a.created_at, &a.id).cmp(&(b.priority, b.created_at, &b.id)));
    let mut skipped = overrides.skipped;
    skipped.extend(rules.skipped);
    (out, skipped)
}

/// Notices edits of one file by polling its metadata and content hash. (`notify` has a licence
/// that ADR-0015 does not allow.)
#[derive(Debug)]
pub struct FilePoller {
    path: PathBuf,
    seen: Option<(SystemTime, u64)>,
    /// Of the content last handed out.
    hash: Option<[u8; 32]>,
    /// Of new content seen once: it is handed out when the next poll sees it again.
    pending: Option<[u8; 32]>,
    missing: bool,
}

impl FilePoller {
    pub const fn new(path: PathBuf) -> Self {
        Self {
            path,
            seen: None,
            hash: None,
            pending: None,
            missing: false,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Reads the file again at the next poll even if it did not change.
    pub fn forget(&mut self) {
        self.seen = None;
        self.hash = None;
    }

    /// The text, if it differs from what was last handed out and two polls in a row read it, so a
    /// file caught half-written is never applied. The first read, and the one after
    /// [`Self::forget`], hands it out at once. A missing file is no change: editors delete and
    /// recreate files while saving.
    pub async fn poll(&mut self) -> std::io::Result<Option<String>> {
        let meta = match tokio::fs::metadata(&self.path).await {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if self.hash.is_some() && !self.missing {
                    tracing::warn!(file = %self.path.display(),
                        "config file is gone; keeping the last flag values from it");
                }
                self.missing = true;
                return Ok(None);
            }
            Err(e) => return Err(e),
        };
        self.missing = false;
        let modified = meta.modified()?;
        let stamp = (modified, meta.len());
        let settled = modified.elapsed().is_ok_and(|age| age > MTIME_DOUBT);
        if settled && self.seen == Some(stamp) && self.pending.is_none() {
            return Ok(None);
        }
        let bytes = tokio::fs::read(&self.path).await?;
        self.seen = Some(stamp);
        let hash: [u8; 32] = Sha256::digest(&bytes).into();
        if self.hash == Some(hash) {
            self.pending = None;
            return Ok(None);
        }
        if self.hash.is_some() && self.pending != Some(hash) {
            self.pending = Some(hash);
            return Ok(None);
        }
        self.pending = None;
        self.hash = Some(hash);
        String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| std::io::Error::other("the file is not UTF-8 text"))
    }
}
