//! [`FlagService`]: the evaluator over the registry and its three layers.
//!
//! Every change builds a complete table of all flags and swaps it in, so evaluation is one
//! lock-free load, one lookup and, for targeted flags, a scan of that flag's few rules.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use arc_swap::ArcSwap;
use async_trait::async_trait;
use manthan_config::Loaded;
use manthan_db::{FlagRepo, RepoError, SkippedRow};
use manthan_protocol::manthan::flags::{
    FlagExplanation, FlagLayer, FlagRule, LayerValue, RuleMatch,
};
use serde_json::Value;
use tokio::sync::{broadcast, watch};

use crate::change_feed::{FlagChange, FlagChangeFeed};
use crate::source::{FilePoller, Layer, db_layer, parse_env, parse_file};
use crate::value::{Checker, matches};
use crate::{
    EvalContext, Evaluation, FlagAdmin, FlagDef, FlagError, FlagProblem, FlagSource, Flags,
    LayerSnapshot, ModelFlagDefaults, catalogue,
};

/// How often the file and the database are checked for changes made by other processes.
const DEFAULT_POLL: Duration = Duration::from_secs(2);

/// What [`FlagService::start`] needs besides the database.
#[derive(Clone)]
pub struct FlagServiceOptions {
    /// `manthan.toml`; watched even if it does not exist yet.
    pub file: Option<PathBuf>,
    /// Environment; only `MANTHAN_FLAG_*` is used.
    pub env: BTreeMap<String, String>,
    /// Every registered model, from the `models` table after the config sync.
    pub models: Vec<ModelFlagDefaults>,
    /// Config has `auth.turnstile.site_key` and the secret.
    pub turnstile_configured: bool,
    /// How often to look for changes in the file and the database; zero = never.
    pub poll_interval: Duration,
}

impl FlagServiceOptions {
    /// Options for a loaded configuration.
    pub fn new(
        loaded: &Loaded,
        env: BTreeMap<String, String>,
        models: Vec<ModelFlagDefaults>,
    ) -> Self {
        let turnstile = &loaded.config.auth.turnstile;
        Self {
            file: Some(loaded.file.clone()),
            env,
            models,
            turnstile_configured: !turnstile.site_key.is_empty() && turnstile.secret.is_some(),
            poll_interval: DEFAULT_POLL,
        }
    }
}

/// Why the flags could not be started.
#[derive(Debug, Clone, thiserror::Error)]
pub enum FlagStartError {
    /// Wrong flags in the file or the environment; all of them.
    #[error("invalid flags:{}", one_per_line(.0))]
    Invalid(Vec<FlagProblem>),
    /// Overrides and rules could not be read.
    #[error("cannot read flags from the database: {0}")]
    Database(#[from] RepoError),
}

fn one_per_line(problems: &[FlagProblem]) -> String {
    problems.iter().fold(String::new(), |mut out, p| {
        let _ = write!(out, "\n  {p}");
        out
    })
}

/// One flag with everything needed to evaluate it.
#[derive(Debug, Clone, PartialEq)]
struct Entry {
    def: &'static FlagDef,
    /// Values by layer, lowest first; the default is always there.
    layers: Vec<LayerValue>,
    /// Enabled rules in the order they are tried.
    rules: Vec<FlagRule>,
    pending_restart: bool,
}

impl Entry {
    fn evaluate(&self, key: &str, ctx: &EvalContext) -> Evaluation {
        if let Some(rule) = self.rules.iter().find(|r| matches(key, &r.condition, ctx)) {
            return Evaluation {
                value: rule.value.clone(),
                source: FlagLayer::Rule,
                rule_id: Some(rule.id.clone()),
            };
        }
        let top = self.top();
        Evaluation {
            value: top.value.clone(),
            source: top.source,
            rule_id: None,
        }
    }

    fn top(&self) -> &LayerValue {
        self.layers
            .last()
            .unwrap_or_else(|| unreachable!("every flag has a default"))
    }
}

/// All flags at one moment.
#[derive(Debug, Default)]
struct Table {
    entries: HashMap<String, Entry>,
    version: u64,
}

/// The real [`Flags`] and [`FlagAdmin`]: defaults, file, env, database overrides and rules.
#[derive(Debug)]
pub struct FlagService {
    table: ArcSwap<Table>,
    version: watch::Sender<u64>,
    checker: ArcSwap<Checker>,
    file: Layer,
    env: Layer,
    db: Layer,
    /// Database rows that could not be read.
    skipped: ArcSwap<Vec<SkippedRow>>,
    /// Restart-required flags as they were at start.
    boot: OnceLock<HashMap<String, Entry>>,
    /// Held while a new table is built and swapped in.
    writer: Mutex<()>,
    /// Held from the read to the swap, so an older read never replaces a newer one.
    repo: tokio::sync::Mutex<DynRepo>,
    poller: tokio::sync::Mutex<Option<FilePoller>>,
    recheck_file: AtomicBool,
    /// The other replicas, in a cluster: this replica's origin id and the feed.
    feed: OnceLock<Feed>,
}

struct Feed {
    origin: String,
    feed: Arc<dyn FlagChangeFeed>,
}

impl std::fmt::Debug for Feed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Feed")
            .field("origin", &self.origin)
            .finish_non_exhaustive()
    }
}

struct DynRepo(Arc<dyn FlagRepo>);

impl std::fmt::Debug for DynRepo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FlagRepo")
    }
}

impl FlagService {
    /// Reads every layer and starts watching for changes. Must run inside a Tokio runtime; the
    /// watcher ends when the last `Arc` is dropped.
    ///
    /// # Errors
    /// Unknown keys or wrong values in the file or the environment, or an unreadable database.
    pub async fn start(
        repo: Arc<dyn FlagRepo>,
        options: FlagServiceOptions,
    ) -> Result<Arc<Self>, FlagStartError> {
        let checker = Checker {
            models: by_name(options.models),
            turnstile_configured: options.turnstile_configured,
        };
        let mut problems = Vec::new();
        let env = parse_env(&options.env, &checker).unwrap_or_else(|p| {
            problems.extend(p);
            LayerSnapshot::default()
        });
        let mut poller = options.file.map(FilePoller::new);
        let mut file = LayerSnapshot::default();
        if let Some(poller) = &mut poller {
            match read_changed(poller, &checker).await {
                Ok(snapshot) => file = snapshot.unwrap_or_default(),
                Err(p) => problems.extend(p),
            }
        }
        if !problems.is_empty() {
            return Err(FlagStartError::Invalid(problems));
        }
        let rows = (repo.overrides().await?, repo.rules().await?);
        let (db, skipped) = db_layer(rows.0, rows.1, &LayerSnapshot::default());
        report_skipped(&[], &skipped);
        let service = Arc::new(Self {
            table: ArcSwap::default(),
            version: watch::Sender::new(0),
            checker: ArcSwap::from_pointee(checker),
            file: Layer::new(FlagLayer::File, file),
            env: Layer::new(FlagLayer::Env, env),
            db: Layer::new(FlagLayer::Override, db),
            skipped: ArcSwap::from_pointee(skipped),
            boot: OnceLock::new(),
            writer: Mutex::new(()),
            repo: tokio::sync::Mutex::new(DynRepo(repo)),
            poller: tokio::sync::Mutex::new(poller),
            recheck_file: AtomicBool::new(false),
            feed: OnceLock::new(),
        });
        service.rebuild();
        if !options.poll_interval.is_zero() {
            tokio::spawn(watch_changes(
                Arc::downgrade(&service),
                options.poll_interval,
            ));
        }
        Ok(service)
    }

    /// Connects the replicas of a cluster: every [`FlagAdmin::refresh`] (which admin writes call)
    /// publishes a change, and every change another replica publishes reloads the database layer
    /// here at once. The database poll stays, so a lost message only delays a change. Once, at
    /// startup; the listener ends with the service.
    pub fn connect_feed(self: &Arc<Self>, origin: String, feed: Arc<dyn FlagChangeFeed>) {
        let mut changes = feed.subscribe();
        let connected = Feed {
            origin: origin.clone(),
            feed,
        };
        if self.feed.set(connected).is_err() {
            tracing::warn!("the flag service already has a change feed");
            return;
        }
        let service = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                let reload = match changes.recv().await {
                    Ok(change) => change.origin != origin,
                    Err(broadcast::error::RecvError::Lagged(_)) => true,
                    Err(broadcast::error::RecvError::Closed) => return,
                };
                let Some(service) = service.upgrade() else {
                    return;
                };
                if reload && let Err(error) = service.reload_db().await {
                    tracing::warn!(%error, "flag change from another replica not loaded yet");
                }
            }
        });
    }

    /// Reads the flag file again if it changed. A file with any mistake is refused as a whole and
    /// the values in use stay. The watcher calls this; tests and `SIGHUP` handlers may too.
    ///
    /// # Errors
    /// What is wrong with the changed file; reported once per edit.
    pub async fn reload_file(&self) -> Result<(), Vec<FlagProblem>> {
        let mut guard = self.poller.lock().await;
        let Some(poller) = guard.as_mut() else {
            return Ok(());
        };
        if self.recheck_file.swap(false, Ordering::AcqRel) {
            poller.forget();
        }
        let checker = self.checker.load_full();
        if let Some(snapshot) = read_changed(poller, &checker).await? {
            self.file.replace(snapshot);
            self.rebuild();
        }
        Ok(())
    }

    /// Builds the table from the current layers; swaps it in and tells subscribers if any flag
    /// changed.
    fn rebuild(&self) {
        let _writer = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let checker = self.checker.load();
        let layers = [&self.file, &self.env, &self.db].map(|l| (l.layer(), l.snapshot()));
        let mut entries = build(&checker, &layers);
        let boot = self.boot.get_or_init(|| {
            let fixed = entries.iter().filter(|(_, e)| e.def.restart_required);
            fixed.map(|(k, e)| (k.clone(), e.clone())).collect()
        });
        for (key, running) in boot {
            if let Some(entry) = entries.get_mut(key) {
                let pending_restart = entry.top().value != running.top().value;
                *entry = Entry {
                    pending_restart,
                    ..running.clone()
                };
            }
        }
        let old = self.table.load();
        let version = if old.version == 0 {
            // Starts from the clock: after a restart, a client's old ETag must not look current.
            let now = SystemTime::now().duration_since(UNIX_EPOCH);
            now.ok()
                .and_then(|d| u64::try_from(d.as_millis()).ok())
                .unwrap_or(1)
        } else if old.entries == entries {
            return;
        } else {
            old.version + 1
        };
        self.table.store(Arc::new(Table { entries, version }));
        self.version.send_replace(version);
    }
}

impl FlagService {
    /// Re-reads overrides and rules from the database, without telling anyone.
    async fn reload_db(&self) -> Result<(), RepoError> {
        let repo = self.repo.lock().await;
        let rows = (repo.0.overrides().await?, repo.0.rules().await?);
        let (layer, skipped) = db_layer(rows.0, rows.1, &self.db.snapshot());
        report_skipped(&self.skipped.load(), &skipped);
        self.skipped.store(Arc::new(skipped));
        if self.db.replace(layer) {
            self.rebuild();
        }
        Ok(())
    }
}

/// Parses the file if it changed since the last call.
async fn read_changed(
    poller: &mut FilePoller,
    checker: &Checker,
) -> Result<Option<LayerSnapshot>, Vec<FlagProblem>> {
    match poller.poll().await {
        Ok(Some(text)) => parse_file(poller.path(), &text, checker).map(Some),
        Ok(None) => Ok(None),
        Err(e) => Err(vec![FlagProblem {
            key: String::new(),
            source: manthan_config::Source::File(poller.path().to_owned(), 1),
            message: format!("cannot read the file: {e}"),
        }]),
    }
}

/// Picks up edits of the file, and overrides written by `manthan-server flags set`, which runs in
/// another process.
async fn watch_changes(service: Weak<FlagService>, interval: Duration) {
    let mut ticks = tokio::time::interval(interval);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ticks.tick().await;
    let mut last_error = String::new();
    loop {
        ticks.tick().await;
        let Some(service) = service.upgrade() else {
            return;
        };
        let mut errors = Vec::new();
        if let Err(problems) = service.reload_file().await {
            errors.extend(problems.iter().map(ToString::to_string));
            tracing::error!(
                problems = errors.join("; "),
                "flag file refused; keeping the last good values"
            );
        }
        // An outage lasts many ticks; say so once.
        let error = service
            .reload_db()
            .await
            .map_or_else(|e| e.to_string(), |()| String::new());
        if error != last_error && !error.is_empty() {
            tracing::warn!(error, "cannot refresh flags from the database");
        }
        last_error = error;
    }
}

/// Every refresh finds the same broken rows again; say it once.
fn report_skipped(known: &[SkippedRow], now: &[SkippedRow]) {
    for row in now.iter().filter(|row| !known.contains(row)) {
        tracing::error!(
            table = row.table,
            id = row.id,
            flag = row.flag_key,
            reason = row.reason,
            "stored flag row cannot be read; skipped, or kept as it was if it was read before"
        );
    }
}

fn by_name(models: Vec<ModelFlagDefaults>) -> BTreeMap<String, ModelFlagDefaults> {
    models.into_iter().map(|m| (m.name.clone(), m)).collect()
}

/// Every key with its definition and default.
fn defaults(checker: &Checker) -> impl Iterator<Item = (String, &'static FlagDef, Value)> + '_ {
    let fixed = catalogue::FIXED.iter().map(|def| {
        let value = serde_json::from_str(def.default_json)
            .unwrap_or_else(|_| unreachable!("the registry test parses every default"));
        (def.key.to_owned(), def, value)
    });
    let models = checker.models.values().flat_map(|model| {
        catalogue::MODEL_TEMPLATES.iter().filter_map(|def| {
            let (_, leaf) = def.key.rsplit_once('.')?;
            let key = def.key.replace("<name>", &model.name);
            Some((key, def, model.value(leaf)?))
        })
    });
    fixed.chain(models)
}

fn build(checker: &Checker, layers: &[(FlagLayer, Arc<LayerSnapshot>)]) -> HashMap<String, Entry> {
    let mut entries: HashMap<String, Entry> = defaults(checker)
        .map(|(key, def, value)| {
            let default = LayerValue {
                source: FlagLayer::Default,
                value,
            };
            let entry = Entry {
                def,
                layers: vec![default],
                rules: Vec::new(),
                pending_restart: false,
            };
            (key, entry)
        })
        .collect();
    let mut rules = Vec::new();
    for (layer, snapshot) in layers {
        for (key, value) in &snapshot.values {
            match (checker.stored_value(key, value), entries.get_mut(key)) {
                (Ok(value), Some(entry)) => entry.layers.push(LayerValue {
                    source: *layer,
                    value,
                }),
                (Err(error), _) => {
                    tracing::warn!(flag = key, ?layer, %error, "ignoring a stored flag value");
                }
                (Ok(_), None) => {}
            }
        }
        // Database rules come before file rules of the same priority.
        rules.extend(
            snapshot
                .rules
                .iter()
                .filter(|r| r.enabled)
                .map(|r| (r.priority, *layer != FlagLayer::Override, r)),
        );
    }
    rules.sort_by_key(|(priority, from_file, _)| (*priority, *from_file));
    for (_, _, rule) in rules {
        let value = checker.stored_rule(&rule.flag, &rule.condition, &rule.value);
        match (value, entries.get_mut(&rule.flag)) {
            (Ok(value), Some(entry)) => entry.rules.push(FlagRule {
                value,
                ..rule.clone()
            }),
            (Err(error), _) => {
                tracing::warn!(flag = rule.flag, rule = rule.id, %error, "ignoring a flag rule");
            }
            (Ok(_), None) => {}
        }
    }
    entries
}

impl Flags for FlagService {
    fn evaluate(&self, key: &str, ctx: &EvalContext) -> Result<Evaluation, FlagError> {
        let table = self.table.load();
        let entry = table.entries.get(key);
        entry
            .map(|e| e.evaluate(key, ctx))
            .ok_or_else(|| FlagError::Unknown(key.to_owned()))
    }

    fn explain(&self, key: &str, ctx: &EvalContext) -> Result<FlagExplanation, FlagError> {
        let table = self.table.load();
        let entry = table.entries.get(key);
        let entry = entry.ok_or_else(|| FlagError::Unknown(key.to_owned()))?;
        let Evaluation {
            value,
            source,
            rule_id,
        } = entry.evaluate(key, ctx);
        let mut layers = entry.layers.clone();
        if source == FlagLayer::Rule {
            layers.push(LayerValue {
                source,
                value: value.clone(),
            });
        }
        Ok(FlagExplanation {
            key: key.to_owned(),
            value,
            source,
            rule_id,
            layers,
        })
    }

    fn client_flags(&self, ctx: &EvalContext) -> (BTreeMap<String, Value>, u64) {
        let table = self.table.load();
        let visible = table.entries.iter().filter(|(_, e)| e.def.client_visible);
        let flags = visible
            .map(|(key, e)| (key.clone(), e.evaluate(key, ctx).value))
            .collect();
        (flags, table.version)
    }

    fn subscribe(&self) -> watch::Receiver<u64> {
        self.version.subscribe()
    }
}

#[async_trait]
impl FlagAdmin for FlagService {
    fn definitions(&self) -> Vec<(String, FlagDef)> {
        defaults(&self.checker.load())
            .map(|(key, def, _)| (key, *def))
            .collect()
    }

    fn validate_value(&self, key: &str, value: &Value) -> Result<Value, FlagError> {
        self.checker.load().new_value(key, value)
    }

    fn validate_rule(
        &self,
        key: &str,
        condition: &RuleMatch,
        value: &Value,
    ) -> Result<Value, FlagError> {
        self.checker.load().rule(key, condition, value)
    }

    fn file_rules(&self, key: &str) -> Vec<FlagRule> {
        let file = self.file.snapshot();
        file.rules
            .iter()
            .filter(|r| r.flag == key)
            .cloned()
            .collect()
    }

    fn pending_restart(&self, key: &str) -> bool {
        let table = self.table.load();
        table.entries.get(key).is_some_and(|e| e.pending_restart)
    }

    fn skipped_rows(&self) -> Vec<SkippedRow> {
        self.skipped.load().to_vec()
    }

    async fn refresh(&self) -> Result<(), RepoError> {
        self.reload_db().await?;
        // Called after a write: the other replicas reload too, whether or not this one had
        // already seen the change through its poll.
        if let Some(Feed { origin, feed }) = self.feed.get() {
            let change = FlagChange {
                origin: origin.clone(),
                keys: Vec::new(),
            };
            if let Err(error) = feed.publish(change).await {
                tracing::warn!(%error, "flag change not published; other replicas see it at their next poll");
            }
        }
        Ok(())
    }

    fn set_models(&self, models: Vec<ModelFlagDefaults>) {
        {
            let _writer = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
            let checker = Checker {
                models: by_name(models),
                turnstile_configured: self.checker.load().turnstile_configured,
            };
            self.checker.store(Arc::new(checker));
        }
        self.rebuild();
        // A file refused for naming a model that exists now gets another chance.
        self.recheck_file.store(true, Ordering::Release);
    }
}
