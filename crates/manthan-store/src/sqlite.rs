//! [`SessionStore`] on SQLite (sqlx, bundled, FTS5), with migrations embedded in the binary.

use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use manthan_agent_protocol::{
    Checkpoint, CheckpointId, ForkPoint, Item, ItemId, ItemKind, ModelRef, PermissionMode, Thread,
    ThreadId, UnixMillis, Usage, UserContent,
};
use sqlx::migrate::Migrator;
use sqlx::sqlite::{
    SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions, SqliteRow,
    SqliteSynchronous,
};
use sqlx::{QueryBuilder, Row as _, Sqlite};

use crate::paths::{ManthanHome, ProjectKey};
use crate::transcript::{JsonlTranscriptStore, TranscriptEntry, TranscriptStore};
use crate::{
    CheckpointRecord, NewSession, SearchHit, SessionFilter, SessionMeta, SessionPatch,
    SessionStore, StoreError,
};

static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

/// How long a writer waits for another process's lock on `sessions.db`.
const BUSY_TIMEOUT: Duration = Duration::from_secs(10);
/// Connections in the pool. Several CLI processes may share the file (WAL mode).
const MAX_CONNECTIONS: u32 = 4;
/// Extra tries when another process creates the database at the same time.
const OPEN_ATTEMPTS: u32 = 5;
/// Tokens of context in a search snippet.
const SNIPPET_TOKENS: i64 = 16;

const COLUMNS: &str = "s.id, s.project, s.project_root, s.cwd, s.title, s.model_provider, \
    s.model_id, s.mode, s.created_at, s.updated_at, s.turn_count, s.input_tokens, \
    s.output_tokens, s.cache_read_tokens, s.cache_write_tokens, s.forked_from_thread, \
    s.forked_from_item";

/// The session index in `~/.manthan/sessions.db`. `fork` copies transcripts through its
/// [`JsonlTranscriptStore`]; share one with the agent through
/// [`SqliteSessionStore::with_transcripts`].
#[derive(Clone)]
pub struct SqliteSessionStore {
    pool: SqlitePool,
    transcripts: JsonlTranscriptStore,
}

fn db_error(e: impl std::fmt::Display) -> StoreError {
    StoreError::Database(e.to_string())
}

fn corrupt(what: &str, e: impl std::fmt::Display) -> StoreError {
    StoreError::Corrupt {
        what: format!("sessions.db {what}"),
        message: e.to_string(),
    }
}

impl SqliteSessionStore {
    /// Opens (creating owner-only) `sessions.db` under `home` and applies pending migrations.
    pub async fn open(home: &ManthanHome) -> Result<Self, StoreError> {
        let path = home.database_file();
        let (file, dir) = (path.clone(), home.clone());
        tokio::task::spawn_blocking(move || {
            dir.ensure()?;
            restrict_files(&file, true)
        })
        .await
        .map_err(db_error)??;
        let options = SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true)
            .foreign_keys(true)
            .busy_timeout(BUSY_TIMEOUT)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal);
        let pool = connect(options).await?;
        // SQLite made `-wal` and `-shm` just now; on Unix they copy the main file's mode, on
        // Windows they inherit the private directory's ACL. Check anyway.
        tokio::task::spawn_blocking(move || restrict_files(&path, false))
            .await
            .map_err(db_error)??;
        Ok(Self {
            pool,
            transcripts: JsonlTranscriptStore::new(home.clone()),
        })
    }

    /// Uses `transcripts` for `fork` (share the agent's store so appends and forks of one
    /// thread are serialised together).
    #[must_use]
    pub fn with_transcripts(mut self, transcripts: JsonlTranscriptStore) -> Self {
        self.transcripts = transcripts;
        self
    }

    /// The transcript store `fork` uses.
    pub fn transcripts(&self) -> &JsonlTranscriptStore {
        &self.transcripts
    }

    /// Waits for running queries and closes the connections.
    pub async fn close(&self) {
        self.pool.close().await;
    }

    async fn insert(&self, meta: &SessionMeta) -> Result<(), StoreError> {
        let mode = mode_text(meta.mode)?;
        sqlx::query(
            "INSERT INTO sessions (id, project, project_root, cwd, title, model_provider, \
             model_id, mode, created_at, updated_at, turn_count, input_tokens, output_tokens, \
             cache_read_tokens, cache_write_tokens, forked_from_thread, forked_from_item) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(meta.id.to_string())
        .bind(&meta.project.0)
        .bind(path_text(&meta.project_root))
        .bind(path_text(&meta.cwd))
        .bind(meta.title.as_deref())
        .bind(&meta.model.provider)
        .bind(&meta.model.model)
        .bind(mode)
        .bind(meta.created_at.0)
        .bind(meta.updated_at.0)
        .bind(int(meta.turn_count))
        .bind(int(meta.usage.input_tokens))
        .bind(int(meta.usage.output_tokens))
        .bind(int(meta.usage.cache_read_tokens))
        .bind(int(meta.usage.cache_write_tokens))
        .bind(meta.forked_from.as_ref().map(|f| f.thread_id.to_string()))
        .bind(
            meta.forked_from
                .as_ref()
                .and_then(|f| f.through_item.map(|i| i.to_string())),
        )
        .execute(&self.pool)
        .await
        .map_err(db_error)?;
        Ok(())
    }
}

/// Connects and applies pending migrations. SQLite migrations take no lock, and switching a
/// new file to WAL needs it alone, so two processes opening a new database at once can fail
/// ("table already exists", "database is locked"); the loser tries again and then finds the
/// work done.
async fn connect(options: SqliteConnectOptions) -> Result<SqlitePool, StoreError> {
    let mut attempt = 0;
    loop {
        let result = async {
            let pool = SqlitePoolOptions::new()
                .max_connections(MAX_CONNECTIONS)
                .connect_with(options.clone())
                .await
                .map_err(db_error)?;
            if let Err(e) = MIGRATOR.run(&pool).await {
                pool.close().await;
                return Err(db_error(format!("sessions.db migration: {e}")));
            }
            Ok(pool)
        }
        .await;
        match result {
            Ok(pool) => return Ok(pool),
            Err(e) if attempt < OPEN_ATTEMPTS => {
                attempt += 1;
                tracing::debug!(error = %e, attempt, "opening sessions.db raced; retrying");
                tokio::time::sleep(Duration::from_millis(20 * u64::from(attempt))).await;
            }
            Err(e) => return Err(e),
        }
    }
}

/// Creates `sessions.db` private before SQLite would create it with the umask, and tightens
/// the file and its `-wal`/`-shm` companions left by an older run (as `manthan-db` does).
fn restrict_files(path: &Path, create: bool) -> Result<(), StoreError> {
    use std::io::ErrorKind;
    let io = |path: &Path| {
        let path = path.to_owned();
        move |source| StoreError::Io { path, source }
    };
    if create && !path.exists() {
        match manthan_os::fs::write_new_private(path, b"") {
            Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(io(path)(e)),
            _ => {}
        }
    }
    for suffix in ["", "-wal", "-shm"] {
        let mut file = path.as_os_str().to_owned();
        file.push(suffix);
        let file = PathBuf::from(file);
        let private = match manthan_os::fs::is_private(&file) {
            Ok(private) => private,
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => return Err(io(&file)(e)),
        };
        if !private {
            manthan_os::fs::restrict_file(&file).map_err(io(&file))?;
        }
    }
    Ok(())
}

fn int(n: u64) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

fn uint(n: i64) -> u64 {
    u64::try_from(n).unwrap_or(0)
}

/// Paths are stored as text; a path that is not UTF-8 is stored lossily (display only: the
/// transcript keeps the real one).
fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn mode_text(mode: PermissionMode) -> Result<String, StoreError> {
    match serde_json::to_value(mode).map_err(db_error)? {
        serde_json::Value::String(s) => Ok(s),
        other => Err(db_error(format!("mode serialised as {other}"))),
    }
}

fn row_to_meta(row: &SqliteRow) -> Result<SessionMeta, StoreError> {
    let text = |col: &str| -> Result<String, StoreError> {
        row.try_get::<String, _>(col).map_err(|e| corrupt(col, e))
    };
    let num = |col: &str| -> Result<i64, StoreError> {
        row.try_get::<i64, _>(col).map_err(|e| corrupt(col, e))
    };
    let opt = |col: &str| -> Result<Option<String>, StoreError> {
        row.try_get::<Option<String>, _>(col)
            .map_err(|e| corrupt(col, e))
    };
    let id: ThreadId = text("id")?.parse().map_err(|e| corrupt("id", e))?;
    let mode: PermissionMode = serde_json::from_value(serde_json::Value::String(text("mode")?))
        .map_err(|e| corrupt("mode", e))?;
    let forked_from = match opt("forked_from_thread")? {
        None => None,
        Some(thread) => Some(ForkPoint {
            thread_id: thread
                .parse()
                .map_err(|e| corrupt("forked_from_thread", e))?,
            through_item: opt("forked_from_item")?
                .map(|i| i.parse::<ItemId>())
                .transpose()
                .map_err(|e| corrupt("forked_from_item", e))?,
        }),
    };
    Ok(SessionMeta {
        id,
        project: ProjectKey(text("project")?),
        project_root: PathBuf::from(text("project_root")?),
        cwd: PathBuf::from(text("cwd")?),
        title: opt("title")?,
        model: ModelRef {
            provider: text("model_provider")?,
            model: text("model_id")?,
        },
        mode,
        created_at: UnixMillis(num("created_at")?),
        updated_at: UnixMillis(num("updated_at")?),
        turn_count: uint(num("turn_count")?),
        usage: Usage {
            input_tokens: uint(num("input_tokens")?),
            output_tokens: uint(num("output_tokens")?),
            cache_read_tokens: uint(num("cache_read_tokens")?),
            cache_write_tokens: uint(num("cache_write_tokens")?),
        },
        forked_from,
    })
}

/// The searchable text of an item: user message text and assistant text; nothing else.
pub(crate) fn searchable_text(item: &Item) -> Option<String> {
    let text = match &item.kind {
        ItemKind::AssistantText { text } => text.clone(),
        ItemKind::UserMessage { content } => content
            .iter()
            .filter_map(|c| match c {
                UserContent::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" "),
        _ => return None,
    };
    (!text.trim().is_empty()).then_some(text)
}

/// Turns free text into an FTS5 query: every whitespace-separated word quoted (so `-`, `:`,
/// `*`, `"` and keywords like `OR` are plain text), all words required. Control characters
/// separate words (FTS5 stops reading a query at a NUL). `None` when there is no word.
pub(crate) fn fts_query(query: &str) -> Option<String> {
    let words: Vec<String> = query
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .map(|w| format!("\"{}\"", w.replace('"', "\"\"")))
        .collect();
    (!words.is_empty()).then(|| words.join(" "))
}

fn push_filter(builder: &mut QueryBuilder<Sqlite>, filter: &SessionFilter) {
    if let Some(project) = &filter.project {
        builder
            .push(" AND s.project = ")
            .push_bind(project.0.clone());
    }
    if let Some(before) = filter.updated_before {
        builder.push(" AND s.updated_at < ").push_bind(before.0);
    }
}

/// `LIMIT` value: 0 means no limit.
fn limit(filter: &SessionFilter) -> i64 {
    if filter.limit == 0 {
        -1
    } else {
        i64::from(filter.limit)
    }
}

#[async_trait]
impl SessionStore for SqliteSessionStore {
    async fn create(&self, new: NewSession) -> Result<SessionMeta, StoreError> {
        let meta = SessionMeta {
            id: new.id,
            project: new.project,
            project_root: new.project_root,
            cwd: new.cwd,
            title: None,
            model: new.model,
            mode: new.mode,
            created_at: new.created_at,
            updated_at: new.created_at,
            turn_count: 0,
            usage: Usage::default(),
            forked_from: None,
        };
        self.insert(&meta).await?;
        Ok(meta)
    }

    async fn get(&self, id: ThreadId) -> Result<Option<SessionMeta>, StoreError> {
        let row = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {COLUMNS} FROM sessions s WHERE s.id = ?"
        )))
        .bind(id.to_string())
        .fetch_optional(&self.pool)
        .await
        .map_err(db_error)?;
        row.as_ref().map(row_to_meta).transpose()
    }

    async fn list(&self, filter: SessionFilter) -> Result<Vec<SessionMeta>, StoreError> {
        let mut builder = QueryBuilder::new(format!("SELECT {COLUMNS} FROM sessions s WHERE 1"));
        push_filter(&mut builder, &filter);
        builder
            .push(" ORDER BY s.updated_at DESC, s.id DESC LIMIT ")
            .push_bind(limit(&filter));
        let rows = builder
            .build()
            .fetch_all(&self.pool)
            .await
            .map_err(db_error)?;
        rows.iter().map(row_to_meta).collect()
    }

    async fn update(&self, id: ThreadId, patch: SessionPatch) -> Result<SessionMeta, StoreError> {
        let usage = patch.add_usage.unwrap_or_default();
        let mode = patch.mode.map(mode_text).transpose()?;
        // Only constant column lists are formatted in; every value is bound.
        let row = sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE sessions SET \
             title = COALESCE(?, title), \
             model_provider = COALESCE(?, model_provider), \
             model_id = COALESCE(?, model_id), \
             mode = COALESCE(?, mode), \
             updated_at = COALESCE(?, updated_at), \
             turn_count = turn_count + ?, \
             input_tokens = input_tokens + ?, \
             output_tokens = output_tokens + ?, \
             cache_read_tokens = cache_read_tokens + ?, \
             cache_write_tokens = cache_write_tokens + ? \
             WHERE id = ? RETURNING {}",
            COLUMNS.replace("s.", "")
        )))
        .bind(patch.title)
        .bind(patch.model.as_ref().map(|m| m.provider.clone()))
        .bind(patch.model.map(|m| m.model))
        .bind(mode)
        .bind(patch.updated_at.map(|t| t.0))
        .bind(int(patch.add_turns))
        .bind(int(usage.input_tokens))
        .bind(int(usage.output_tokens))
        .bind(int(usage.cache_read_tokens))
        .bind(int(usage.cache_write_tokens))
        .bind(id.to_string())
        .fetch_optional(&self.pool)
        .await
        .map_err(db_error)?;
        row.as_ref()
            .map(row_to_meta)
            .transpose()?
            .ok_or(StoreError::NotFound(id))
    }

    async fn fork(
        &self,
        fork: ForkPoint,
        new_id: ThreadId,
        at: UnixMillis,
    ) -> Result<SessionMeta, StoreError> {
        let source = self
            .get(fork.thread_id)
            .await?
            .ok_or(StoreError::NotFound(fork.thread_id))?;
        let entries = match self.transcripts.load(fork.thread_id).await {
            Ok(entries) => entries,
            Err(StoreError::NotFound(_)) => Vec::new(),
            Err(e) => return Err(e),
        };
        let plan = plan_fork(&source, entries, &fork, new_id, at)?;
        // The transcript is the source of truth: write it before the index row.
        self.transcripts.append(new_id, &plan.entries).await?;
        let meta = SessionMeta {
            id: new_id,
            created_at: at,
            updated_at: at,
            turn_count: plan.turns,
            usage: plan.usage,
            forked_from: Some(fork),
            ..source
        };
        self.insert(&meta).await?;
        self.index(new_id, &plan.items).await?;
        Ok(meta)
    }

    async fn search(
        &self,
        query: &str,
        filter: SessionFilter,
    ) -> Result<Vec<SearchHit>, StoreError> {
        let Some(fts) = fts_query(query) else {
            return Ok(Vec::new());
        };
        let mut builder = QueryBuilder::new(format!(
            "SELECT {COLUMNS}, i.item_id AS hit_item, \
             snippet(search_fts, 0, '**', '**', '…', {SNIPPET_TOKENS}) AS hit_snippet \
             FROM search_fts \
             JOIN search_items i ON i.rowid = search_fts.rowid \
             JOIN sessions s ON s.id = i.session_id \
             WHERE search_fts MATCH "
        ));
        builder.push_bind(fts);
        push_filter(&mut builder, &filter);
        builder
            .push(" ORDER BY bm25(search_fts), s.updated_at DESC, i.rowid DESC LIMIT ")
            .push_bind(limit(&filter));
        let rows = builder
            .build()
            .fetch_all(&self.pool)
            .await
            .map_err(db_error)?;
        rows.iter()
            .map(|row| {
                let item: String = row.try_get("hit_item").map_err(|e| corrupt("item_id", e))?;
                Ok(SearchHit {
                    session: row_to_meta(row)?,
                    item_id: item.parse().map_err(|e| corrupt("item_id", e))?,
                    snippet: row
                        .try_get("hit_snippet")
                        .map_err(|e| corrupt("snippet", e))?,
                })
            })
            .collect()
    }

    async fn index(&self, id: ThreadId, items: &[Item]) -> Result<(), StoreError> {
        let rows: Vec<(String, String)> = items
            .iter()
            .filter_map(|item| searchable_text(item).map(|t| (item.id.to_string(), t)))
            .collect();
        let mut tx = self.pool.begin().await.map_err(db_error)?;
        let exists = sqlx::query("SELECT 1 FROM sessions WHERE id = ?")
            .bind(id.to_string())
            .fetch_optional(&mut *tx)
            .await
            .map_err(db_error)?;
        if exists.is_none() {
            return Err(StoreError::NotFound(id));
        }
        for (item, body) in rows {
            sqlx::query(
                "INSERT INTO search_items (session_id, item_id, body) VALUES (?, ?, ?) \
                 ON CONFLICT (session_id, item_id) DO NOTHING",
            )
            .bind(id.to_string())
            .bind(item)
            .bind(body)
            .execute(&mut *tx)
            .await
            .map_err(db_error)?;
        }
        tx.commit().await.map_err(db_error)
    }

    async fn record_checkpoint(
        &self,
        id: ThreadId,
        record: &CheckpointRecord,
    ) -> Result<(), StoreError> {
        let c = &record.checkpoint;
        let files = serde_json::to_string(&c.files).map_err(db_error)?;
        let done = sqlx::query(
            "INSERT INTO checkpoints (id, session_id, turn_id, created_at, through_item, files, \
             commit_id) VALUES (?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT (id) DO UPDATE SET files = excluded.files, \
             commit_id = excluded.commit_id",
        )
        .bind(c.id.to_string())
        .bind(id.to_string())
        .bind(c.turn_id.to_string())
        .bind(c.created_at.0)
        .bind(c.through_item.to_string())
        .bind(files)
        .bind(record.commit.as_deref())
        .execute(&self.pool)
        .await;
        match done {
            Ok(_) => Ok(()),
            // The session row is missing (a foreign key).
            Err(sqlx::Error::Database(e)) if e.is_foreign_key_violation() => {
                Err(StoreError::NotFound(id))
            }
            Err(e) => Err(db_error(e)),
        }
    }

    async fn checkpoints(&self, id: ThreadId) -> Result<Vec<CheckpointRecord>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, turn_id, created_at, through_item, files, commit_id FROM checkpoints \
             WHERE session_id = ? ORDER BY created_at, id",
        )
        .bind(id.to_string())
        .fetch_all(&self.pool)
        .await
        .map_err(db_error)?;
        rows.iter().map(row_to_checkpoint).collect()
    }

    async fn drop_checkpoints(
        &self,
        id: ThreadId,
        checkpoints: &[CheckpointId],
    ) -> Result<(), StoreError> {
        if checkpoints.is_empty() {
            return Ok(());
        }
        let mut builder: QueryBuilder<Sqlite> =
            QueryBuilder::new("DELETE FROM checkpoints WHERE session_id = ");
        builder.push_bind(id.to_string());
        builder.push(" AND id IN (");
        let mut list = builder.separated(", ");
        for c in checkpoints {
            list.push_bind(c.to_string());
        }
        builder.push(")");
        builder
            .build()
            .execute(&self.pool)
            .await
            .map_err(db_error)?;
        Ok(())
    }

    async fn cached_embedding(
        &self,
        model: &str,
        digest: &str,
    ) -> Result<Option<Vec<f32>>, StoreError> {
        let row = sqlx::query(
            "SELECT dims, vector FROM memory_embeddings WHERE model = ? AND digest = ?",
        )
        .bind(model)
        .bind(digest)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_error)?;
        let Some(row) = row else {
            return Ok(None);
        };
        let dims: i64 = row.try_get("dims").map_err(db_error)?;
        let bytes: Vec<u8> = row.try_get("vector").map_err(db_error)?;
        let vector = decode_vector(&bytes);
        if i64::try_from(vector.len()).ok() != Some(dims) {
            return Err(corrupt(
                "memory_embeddings",
                format!("{model} {digest}: {} values, {dims} expected", vector.len()),
            ));
        }
        Ok(Some(vector))
    }

    async fn cache_embedding(
        &self,
        model: &str,
        digest: &str,
        vector: &[f32],
        at: UnixMillis,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO memory_embeddings (model, digest, dims, vector, created_at) \
             VALUES (?, ?, ?, ?, ?) ON CONFLICT (model, digest) DO UPDATE SET \
             dims = excluded.dims, vector = excluded.vector, created_at = excluded.created_at",
        )
        .bind(model)
        .bind(digest)
        .bind(i64::try_from(vector.len()).unwrap_or(i64::MAX))
        .bind(encode_vector(vector))
        .bind(at.0)
        .execute(&self.pool)
        .await
        .map_err(db_error)?;
        Ok(())
    }
}

/// An embedding as little-endian `f32`s.
fn encode_vector(vector: &[f32]) -> Vec<u8> {
    vector.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// The inverse of [`encode_vector`]; a trailing partial value is dropped (and then the length
/// check fails).
fn decode_vector(bytes: &[u8]) -> Vec<f32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect()
}

fn row_to_checkpoint(row: &SqliteRow) -> Result<CheckpointRecord, StoreError> {
    let text = |name: &str| -> Result<String, StoreError> {
        row.try_get::<String, _>(name)
            .map_err(|e| corrupt("checkpoints", e))
    };
    let files: Vec<PathBuf> =
        serde_json::from_str(&text("files")?).map_err(|e| corrupt("checkpoints.files", e))?;
    Ok(CheckpointRecord {
        checkpoint: Checkpoint {
            id: text("id")?
                .parse()
                .map_err(|e| corrupt("checkpoints.id", e))?,
            turn_id: text("turn_id")?
                .parse()
                .map_err(|e| corrupt("checkpoints.turn_id", e))?,
            created_at: UnixMillis(
                row.try_get("created_at")
                    .map_err(|e| corrupt("checkpoints", e))?,
            ),
            through_item: text("through_item")?
                .parse()
                .map_err(|e| corrupt("checkpoints.through_item", e))?,
            files,
        },
        commit: row
            .try_get::<Option<String>, _>("commit_id")
            .map_err(|e| corrupt("checkpoints", e))?,
    })
}

/// What a fork writes.
struct ForkPlan {
    entries: Vec<TranscriptEntry>,
    items: Vec<Item>,
    turns: u64,
    usage: Usage,
}

/// The fork's transcript: a new header, then the source's entries through `through_item`
/// (the whole transcript when `None`). Turns and usage are counted from what was copied.
fn plan_fork(
    source: &SessionMeta,
    entries: Vec<TranscriptEntry>,
    fork: &ForkPoint,
    new_id: ThreadId,
    at: UnixMillis,
) -> Result<ForkPlan, StoreError> {
    let mut entries = entries.into_iter();
    let header = match entries.next() {
        Some(TranscriptEntry::Thread { thread }) => thread,
        Some(_) => {
            return Err(StoreError::Corrupt {
                what: format!("transcript of {}", source.id),
                message: "the first line is not the thread header".into(),
            });
        }
        None => Thread {
            id: source.id,
            created_at: source.created_at,
            updated_at: source.updated_at,
            project_root: source.project_root.clone(),
            cwd: source.cwd.clone(),
            title: source.title.clone(),
            model: source.model.clone(),
            mode: source.mode,
            forked_from: source.forked_from.clone(),
        },
    };
    let mut plan = ForkPlan {
        entries: vec![TranscriptEntry::Thread {
            thread: Thread {
                id: new_id,
                created_at: at,
                updated_at: at,
                title: source.title.clone(),
                model: source.model.clone(),
                mode: source.mode,
                forked_from: Some(fork.clone()),
                ..header
            },
        }],
        items: Vec::new(),
        turns: 0,
        usage: Usage::default(),
    };
    let mut found = fork.through_item.is_none();
    for entry in entries {
        let last = match &entry {
            TranscriptEntry::TurnStarted { .. } => {
                plan.turns += 1;
                false
            }
            TranscriptEntry::TurnCompleted { usage, .. } => {
                plan.usage.input_tokens += usage.input_tokens;
                plan.usage.output_tokens += usage.output_tokens;
                plan.usage.cache_read_tokens += usage.cache_read_tokens;
                plan.usage.cache_write_tokens += usage.cache_write_tokens;
                false
            }
            TranscriptEntry::Item { item } => {
                plan.items.push(item.clone());
                Some(item.id) == fork.through_item
            }
            _ => false,
        };
        plan.entries.push(entry);
        if last {
            found = true;
            break;
        }
    }
    if !found {
        return Err(StoreError::Corrupt {
            what: format!("fork point of {}", fork.thread_id),
            message: format!(
                "item {} is not in the transcript",
                fork.through_item.map(|i| i.to_string()).unwrap_or_default()
            ),
        });
    }
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fts_queries_quote_every_word() {
        for (input, want) in [
            ("failing test", Some(r#""failing" "test""#)),
            ("  ", None),
            ("", None),
            (r#"say "hi""#, Some(r#""say" """hi""""#)),
            ("foo-bar OR x*", Some(r#""foo-bar" "OR" "x*""#)),
            ("a\u{0}b\u{7}", Some(r#""a" "b""#)),
            ("\u{0}", None),
        ] {
            assert_eq!(fts_query(input).as_deref(), want, "{input:?}");
        }
    }
}
