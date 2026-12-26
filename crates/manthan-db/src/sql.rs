//! The sqlx repositories, one query text for both engines.
//!
//! Why not `sqlx::Any`: its SQLite driver refuses `BOOLEAN` columns (`plans.builtin`,
//! `models.enabled`, ...), it loses the typed connect options that set WAL and the busy timeout, and
//! it hides constraint names. Why not one text per engine: ADR-0005 already limits us to SQL that
//! both accept, and sqlx-sqlite also understands Postgres' `$1` placeholders, so two copies could
//! only drift apart. Instead this module is a thin dispatcher over the two native drivers
//! ([`Arg`], [`Row`], [`Tx`]), and the repositories in the submodules are written once on top of it.
//!
//! Rules for the queries:
//! - The text is `&'static str`; every value is an [`Arg`], so there is nothing to inject into.
//! - Columns are read by name. An optional filter is `($1 IS NULL OR col = $1)`.
//! - Anything that reads before it writes runs in a [`Tx`]. On SQLite that is `BEGIN IMMEDIATE`,
//!   because a deferred transaction that upgrades to a write fails with "database is locked" without
//!   waiting for the busy timeout. On Postgres it is READ COMMITTED, so check-then-write needs a
//!   conditional statement or one of the row locks ([`Tx::lock_user`], [`Tx::lock_model_names`]).

use std::sync::Arc;

use manthan_protocol::time::UnixMillis;
use serde::Serialize;
use serde::de::DeserializeOwned;
use sqlx::postgres::PgRow;
use sqlx::sqlite::{SqliteError, SqliteRow};
use sqlx::{Postgres, Row as _, Sqlite, Transaction};
use uuid::Uuid;

use crate::pool::{Database, Pool};
use crate::repo::{RepoError, Repos};
use crate::rows::{Page, PageReq};

pub use leases::SqlLeader;

mod access;
mod admin;
mod chat;
mod connectors;
mod downloads;
mod files;
mod identity;
mod leases;
mod models;
mod reports;
mod tenancy;
mod usage;
mod users;
mod work;
mod workers;

type Result<T> = std::result::Result<T, RepoError>;

/// Implements every repository trait. Private, so callers only see [`Repos`].
struct SqlRepos(Database);

impl Database {
    /// Every repository, backed by this pool.
    pub fn repos(&self) -> Repos {
        let db = Arc::new(SqlRepos(self.clone()));
        Repos {
            users: db.clone(),
            credentials: db.clone(),
            sessions: db.clone(),
            api_keys: db.clone(),
            invites: db.clone(),
            waitlist: db.clone(),
            plans: db.clone(),
            models: db.clone(),
            flags: db.clone(),
            usage: db.clone(),
            audit: db.clone(),
            email_tokens: db.clone(),
            device_codes: db.clone(),
            health: db.clone(),
            downloads: db.clone(),
            identity: db.clone(),
            orgs: db.clone(),
            files: db.clone(),
            chat: db.clone(),
            workers: db.clone(),
            responses: db.clone(),
            reports: db.clone(),
            connectors: db.clone(),
            atomic: db,
        }
    }
}

// --- arguments -----------------------------------------------------------------------------------

/// A bound parameter. NULLs stay typed, because Postgres needs the type.
enum Arg {
    Text(Option<String>),
    Int(Option<i64>),
    Bool(Option<bool>),
}

macro_rules! arg_from {
    ($($ty:ty => $variant:ident, |$v:ident| $conv:expr;)+) => {$(
        impl From<$ty> for Arg {
            fn from($v: $ty) -> Self {
                Self::$variant(Some($conv))
            }
        }
        impl From<Option<$ty>> for Arg {
            fn from(value: Option<$ty>) -> Self {
                Self::$variant(value.map(|$v| $conv))
            }
        }
    )+};
}

arg_from! {
    &str => Text, |v| v.to_owned();
    String => Text, |v| v;
    Uuid => Text, |v| v.to_string();
    UnixMillis => Int, |v| v.0;
    i32 => Int, |v| i64::from(v);
    i64 => Int, |v| v;
    u32 => Int, |v| i64::from(v);
    // Too large for the column's CHECK either way.
    u64 => Int, |v| i64::try_from(v).unwrap_or(i64::MAX);
    bool => Bool, |v| v;
}

macro_rules! args {
    ($($value:expr),* $(,)?) => { vec![$($crate::sql::Arg::from($value)),*] };
}
use args;

/// Runs `$call` on a new [`Tx`] named `$tx` and commits it: the repository method for a write
/// that a [`crate::UnitOfWork`] can also run.
macro_rules! in_tx {
    ($self:ident, $tx:ident => $call:expr) => {{
        let mut $tx = $self.begin().await?;
        let out = $call.await?;
        $tx.commit().await?;
        Ok(out)
    }};
}
use in_tx;

/// The stored spelling of an enum column: its serde name.
fn text<T: Serialize>(value: &T) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(s)) => s,
        // Not reached for the fieldless enums this is used with; a CHECK would refuse the text.
        other => format!("{other:?}"),
    }
}

/// A JSON column.
fn json<T: Serialize>(value: &T) -> Result<String> {
    serde_json::to_string(value).map_err(|e| RepoError::Database(format!("encode json: {e}")))
}

/// `LIKE` pattern (with `ESCAPE '\'`) for a literal substring.
fn contains(needle: &str) -> String {
    let mut pattern = String::from("%");
    for c in needle.chars() {
        if matches!(c, '%' | '_' | '\\') {
            pattern.push('\\');
        }
        pattern.push(c);
    }
    pattern.push('%');
    pattern
}

// --- rows ----------------------------------------------------------------------------------------

enum Row {
    Sqlite(SqliteRow),
    Postgres(PgRow),
}

/// A column type.
trait Column: Sized {
    fn read(row: &Row, name: &str) -> Result<Self>;
}

/// A whole row.
trait FromRow: Sized {
    fn from_row(row: &Row) -> Result<Self>;
}

impl Row {
    fn get<T: Column>(&self, name: &str) -> Result<T> {
        T::read(self, name)
    }

    /// An enum column.
    fn parse<T: DeserializeOwned>(&self, name: &str) -> Result<T> {
        let text: String = self.get(name)?;
        serde_json::from_value(text.into()).map_err(|_| bad_column(name, &"unknown value"))
    }

    /// An enum column that may be NULL.
    fn parse_opt<T: DeserializeOwned>(&self, name: &str) -> Result<Option<T>> {
        let text: Option<String> = self.get(name)?;
        text.map(|t| {
            serde_json::from_value(t.into()).map_err(|_| bad_column(name, &"unknown value"))
        })
        .transpose()
    }

    /// A JSON column.
    fn json<T: DeserializeOwned>(&self, name: &str) -> Result<T> {
        let text: String = self.get(name)?;
        serde_json::from_str(&text).map_err(|e| {
            let reason = if e.is_data() {
                "JSON of another shape"
            } else {
                "not valid JSON"
            };
            bad_column(name, &reason)
        })
    }
}

/// The reason must not repeat the stored value: the text ends up in logs.
fn bad_column(name: &str, error: &dyn std::fmt::Display) -> RepoError {
    RepoError::Database(format!("column {name}: {error}"))
}

impl Column for Option<String> {
    fn read(row: &Row, name: &str) -> Result<Self> {
        match row {
            Row::Sqlite(r) => r.try_get(name),
            Row::Postgres(r) => r.try_get(name),
        }
        .map_err(db_error)
    }
}

impl Column for Option<i64> {
    fn read(row: &Row, name: &str) -> Result<Self> {
        match row {
            Row::Sqlite(r) => r.try_get(name),
            // Postgres has INTEGER (i32) columns too, and sqlx does not widen.
            Row::Postgres(r) => r
                .try_get(name)
                .or_else(|_| r.try_get::<Option<i32>, _>(name).map(|v| v.map(i64::from))),
        }
        .map_err(db_error)
    }
}

impl Column for bool {
    fn read(row: &Row, name: &str) -> Result<Self> {
        match row {
            Row::Sqlite(r) => r.try_get(name),
            Row::Postgres(r) => r.try_get(name),
        }
        .map_err(db_error)
    }
}

macro_rules! column_via {
    ($($ty:ty: $base:ty, |$v:ident| $conv:expr;)+) => {$(
        impl Column for Option<$ty> {
            fn read(row: &Row, name: &str) -> Result<Self> {
                let value: Option<$base> = row.get(name)?;
                value.map(|$v| $conv.map_err(|e| bad_column(name, &e))).transpose()
            }
        }
        column_via!(@required $ty);
    )+};
    (@required $ty:ty) => {
        impl Column for $ty {
            fn read(row: &Row, name: &str) -> Result<Self> {
                let value: Option<$ty> = row.get(name)?;
                value.ok_or_else(|| bad_column(name, &"unexpected NULL"))
            }
        }
    };
}

column_via! {
    Uuid: String, |v| Uuid::parse_str(&v);
    UnixMillis: i64, |v| Ok::<_, std::convert::Infallible>(UnixMillis(v));
    i32: i64, |v| i32::try_from(v);
    u32: i64, |v| u32::try_from(v);
    u64: i64, |v| u64::try_from(v);
}
column_via!(@required String);

/// The rows of a query that asked for one more than `req.limit`.
fn page<T>(mut items: Vec<T>, req: PageReq) -> Page<T> {
    let limit = usize::try_from(req.limit).unwrap_or(usize::MAX);
    let has_more = items.len() > limit;
    items.truncate(limit);
    Page { items, has_more }
}

/// The `LIMIT` that lets [`page`] see whether there is more.
fn limit(req: PageReq) -> i64 {
    i64::from(req.limit) + 1
}

// --- running queries -----------------------------------------------------------------------------

macro_rules! bind {
    ($sql:expr, $args:expr) => {{
        let mut query = sqlx::query($sql);
        for arg in $args {
            query = match arg {
                Arg::Text(v) => query.bind(v),
                Arg::Int(v) => query.bind(v),
                Arg::Bool(v) => query.bind(v),
            };
        }
        query
    }};
}

/// Helpers over `rows`, the same for the pool and a transaction.
macro_rules! typed_queries {
    ($self:ty) => {
        async fn all<T: FromRow>(self: $self, sql: &'static str, args: Vec<Arg>) -> Result<Vec<T>> {
            self.rows(sql, args)
                .await?
                .iter()
                .map(T::from_row)
                .collect()
        }

        /// The first row, if any.
        async fn opt<T: FromRow>(
            self: $self,
            sql: &'static str,
            args: Vec<Arg>,
        ) -> Result<Option<T>> {
            self.rows(sql, args)
                .await?
                .first()
                .map(T::from_row)
                .transpose()
        }

        /// The first row, else `NotFound`.
        async fn one<T: FromRow>(self: $self, sql: &'static str, args: Vec<Arg>) -> Result<T> {
            self.opt(sql, args).await?.ok_or(RepoError::NotFound)
        }

        /// Column `n` of the only row, e.g. `SELECT COUNT(*) AS n`.
        async fn number(self: $self, sql: &'static str, args: Vec<Arg>) -> Result<u64> {
            let rows = self.rows(sql, args).await?;
            rows.first().ok_or(RepoError::NotFound)?.get("n")
        }
    };
}

/// Each call is its own transaction.
impl SqlRepos {
    async fn rows(&self, sql: &'static str, args: Vec<Arg>) -> Result<Vec<Row>> {
        match &self.0.pool {
            Pool::Sqlite(p) => bind!(sql, args).fetch_all(p).await.map(wrap(Row::Sqlite)),
            Pool::Postgres(p) => bind!(sql, args).fetch_all(p).await.map(wrap(Row::Postgres)),
        }
        .map_err(db_error)
    }

    /// Runs a write; returns how many rows it changed.
    async fn execute(&self, sql: &'static str, args: Vec<Arg>) -> Result<u64> {
        match &self.0.pool {
            Pool::Sqlite(p) => bind!(sql, args).execute(p).await.map(|r| r.rows_affected()),
            Pool::Postgres(p) => bind!(sql, args).execute(p).await.map(|r| r.rows_affected()),
        }
        .map_err(db_error)
    }

    async fn begin(&self) -> Result<Tx> {
        match &self.0.pool {
            Pool::Sqlite(p) => p.begin_with("BEGIN IMMEDIATE").await.map(Tx::Sqlite),
            Pool::Postgres(p) => p.begin().await.map(Tx::Postgres),
        }
        .map_err(db_error)
    }

    typed_queries!(&Self);
}

/// A write transaction, rolled back if dropped.
enum Tx {
    Sqlite(Transaction<'static, Sqlite>),
    Postgres(Transaction<'static, Postgres>),
}

impl Tx {
    async fn rows(&mut self, sql: &'static str, args: Vec<Arg>) -> Result<Vec<Row>> {
        match self {
            Self::Sqlite(t) => bind!(sql, args)
                .fetch_all(&mut **t)
                .await
                .map(wrap(Row::Sqlite)),
            Self::Postgres(t) => bind!(sql, args)
                .fetch_all(&mut **t)
                .await
                .map(wrap(Row::Postgres)),
        }
        .map_err(db_error)
    }

    /// Runs a write; returns how many rows it changed.
    async fn execute(&mut self, sql: &'static str, args: Vec<Arg>) -> Result<u64> {
        match self {
            Self::Sqlite(t) => bind!(sql, args)
                .execute(&mut **t)
                .await
                .map(|r| r.rows_affected()),
            Self::Postgres(t) => bind!(sql, args)
                .execute(&mut **t)
                .await
                .map(|r| r.rows_affected()),
        }
        .map_err(db_error)
    }

    async fn commit(self) -> Result<()> {
        match self {
            Self::Sqlite(t) => t.commit().await,
            Self::Postgres(t) => t.commit().await,
        }
        .map_err(db_error)
    }

    /// Serialises changes to one user's credentials until commit. Without it, on Postgres, a
    /// "revoke all sessions" that runs while a refresh is inserting the next token would not see
    /// that row, and it would survive a password change. The no-op `UPDATE` is the portable form of
    /// `SELECT ... FOR UPDATE`. SQLite has one writer, so there is nothing to lock.
    async fn lock_user(&mut self, id: Uuid) -> Result<()> {
        const LOCK: &str = "UPDATE users SET updated_at = updated_at WHERE id = $1";
        if matches!(self, Self::Postgres(_)) {
            self.execute(LOCK, args![id]).await?;
        }
        Ok(())
    }

    /// [`Self::lock_user`] for a user who exists and is not deleted, else `NotFound`.
    async fn lock_live_user(&mut self, id: Uuid) -> Result<()> {
        let sql = "UPDATE users SET updated_at = updated_at WHERE id = $1 AND deleted_at IS NULL";
        match self.execute(sql, args![id]).await? {
            0 => Err(RepoError::NotFound),
            _ => Ok(()),
        }
    }

    /// [`Self::lock_user`] for a user who may use credentials, else `NotFound`.
    async fn lock_active_user(&mut self, id: Uuid) -> Result<()> {
        let sql = "UPDATE users SET updated_at = updated_at
            WHERE id = $1 AND deleted_at IS NULL AND status = 'active'";
        match self.execute(sql, args![id]).await? {
            0 => Err(RepoError::NotFound),
            _ => Ok(()),
        }
    }

    /// Call it before any write that takes the active admin role away from `id`: refuses if nobody
    /// else has it. The removals must see each other, so they queue on one row (the built-in
    /// `admin` plan, as in [`Self::lock_model_names`]) until commit, and then lock the user.
    async fn keep_an_admin_without(&mut self, id: Uuid) -> Result<()> {
        const LOCK: &str = "UPDATE plans SET updated_at = updated_at WHERE id = '01a28b99-2800-7000-8000-000000000003'";
        if matches!(self, Self::Postgres(_)) {
            self.execute(LOCK, args![]).await?;
        }
        self.lock_user(id).await?;
        let sql = "SELECT COUNT(*) AS n FROM users WHERE id = $1 AND role = 'admin'
            AND status = 'active' AND deleted_at IS NULL
            AND NOT EXISTS (SELECT 1 FROM users o WHERE o.id <> $1 AND o.role = 'admin'
                            AND o.status = 'active' AND o.deleted_at IS NULL)";
        match self.number(sql, args![id]).await? {
            0 => Ok(()),
            _ => Err(RepoError::Conflict("last_admin")),
        }
    }

    /// Serialises changes to the namespace shared by model names and aliases, which no index can
    /// cover. Locks the built-in `free` plan's row as a mutex, because it always exists and
    /// foreign-key checks do not wait for it.
    async fn lock_model_names(&mut self) -> Result<()> {
        const LOCK: &str = "UPDATE plans SET updated_at = updated_at WHERE id = '01a28b99-2800-7000-8000-000000000001'";
        if matches!(self, Self::Postgres(_)) {
            self.execute(LOCK, args![]).await?;
        }
        Ok(())
    }

    typed_queries!(&mut Self);
}

fn wrap<R>(variant: fn(R) -> Row) -> impl Fn(Vec<R>) -> Vec<Row> {
    move |rows| rows.into_iter().map(variant).collect()
}

/// Unique violations a caller can act on, by Postgres index name and by the column SQLite reports.
const CONFLICTS: &[(&str, &str, &str)] = &[
    ("users_email_uq", "users.email_normalized", "email"),
    (
        "sessions_token_hash_uq",
        "sessions.token_hash",
        "token_hash",
    ),
    ("sessions_parent_uq", "sessions.parent_id", "reused"),
    ("api_keys_prefix_uq", "api_keys.prefix", "prefix"),
    ("api_keys_hash_uq", "api_keys.key_hash", "key_hash"),
    ("invites_code_hash_uq", "invites.code_hash", "code_hash"),
    ("plans_name_uq", "plans.name", "name"),
    ("files_storage_key_uq", "files.storage_key", "storage_key"),
    ("models_name_uq", "models.name", "name"),
    ("model_aliases_alias_uq", "model_aliases.alias", "alias"),
    (
        "model_downloads_live_name",
        "model_downloads.model_name",
        "model_name",
    ),
    (
        "email_tokens_hash_uq",
        "email_tokens.token_hash",
        "token_hash",
    ),
    (
        "device_codes_hash_uq",
        "device_codes.device_code_hash",
        "device_code_hash",
    ),
    (
        "device_codes_user_code_pending_uq",
        "device_codes.user_code",
        "user_code",
    ),
    (
        "auth_challenges_hash_uq",
        "auth_challenges.token_hash",
        "token_hash",
    ),
    (
        "passkeys_credential_uq",
        "passkeys.credential_id",
        "credential",
    ),
    (
        "identity_providers_slug_uq",
        "identity_providers.slug",
        "slug",
    ),
    ("organizations_slug_uq", "organizations.slug", "slug"),
    (
        "org_memberships_org_id_user_id_key",
        "org_memberships.org_id, org_memberships.user_id",
        "member",
    ),
    (
        "org_memberships_external_uq",
        "org_memberships.org_id, org_memberships.external_id",
        "external_id",
    ),
    ("teams_slug_uq", "teams.org_id, teams.slug", "slug"),
    ("scim_tokens_prefix_uq", "scim_tokens.prefix", "token"),
    ("scim_tokens_hash_uq", "scim_tokens.token_hash", "token"),
    (
        "share_links_hash_uq",
        "share_links.token_hash",
        "token_hash",
    ),
    (
        "artifacts_version_uq",
        "artifacts.conversation_id, artifacts.artifact_key, artifacts.version",
        "version",
    ),
    ("workers_token_uq", "workers.token_hash", "token"),
    (
        "mcp_connectors_name_uq",
        "mcp_connectors.name",
        "connector_name",
    ),
];

#[allow(clippy::needless_pass_by_value)] // for `map_err`
fn db_error(error: sqlx::Error) -> RepoError {
    let text = error.to_string();
    let Some(e) = error.as_database_error() else {
        return RepoError::Database(text);
    };
    if e.is_foreign_key_violation() {
        return RepoError::ForeignKey(text);
    }
    if e.is_unique_violation() {
        let columns = e.message().strip_prefix("UNIQUE constraint failed: ");
        let hit = CONFLICTS
            .iter()
            .find(|(index, column, _)| e.constraint() == Some(index) || columns == Some(column));
        if let Some((.., what)) = hit {
            return RepoError::Conflict(what);
        }
    }
    let code = e.code().unwrap_or_default();
    let refused = if e.try_downcast_ref::<SqliteError>().is_some() {
        // The low byte of an extended code is its class: TOOBIG, CONSTRAINT, MISMATCH.
        code.parse::<u32>()
            .is_ok_and(|c| matches!(c & 0xff, 18..=20))
    } else {
        // Data exception, integrity constraint violation.
        code.starts_with("22") || code.starts_with("23")
    };
    if refused {
        RepoError::Constraint(text)
    } else {
        RepoError::Database(text)
    }
}
