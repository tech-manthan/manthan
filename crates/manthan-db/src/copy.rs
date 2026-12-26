//! Copying a SQLite database into an empty PostgreSQL database (`manthan-server db copy`).
//!
//! The tables, their columns and the order they are copied in come from the source's own
//! schema, so a table added by a later migration is copied with no change here. A column type
//! the copy does not know stops it before anything is written.
//!
//! What it does, in order:
//! 1. Opens the source and takes SQLite's write lock (`BEGIN IMMEDIATE`) for the whole run: if
//!    another program is writing it refuses, and nobody can write while it reads.
//! 2. Refuses unless every embedded migration is applied to the source with the same checksum.
//! 3. Refuses unless the target has no tables, or is migrated by this version and holds only the
//!    rows the migrations themselves add (the seeded plans).
//! 4. Migrates the target, then in one transaction (with the tables locked) replaces those
//!    seeded rows with the source's rows, parents before children, in batches. Rows of a table
//!    that refers to itself go parents first. Values keep their exact type: text (and the JSON in
//!    it), integers, booleans and nulls.
//! 5. Moves any sequence past the copied values, then compares the row count and a SHA-256 of
//!    every row (in primary-key order) of each table on both sides before it commits.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use futures::TryStreamExt as _;
use manthan_config::{DatabaseConfig, Secret};
use sha2::{Digest as _, Sha256};
use sqlx::postgres::{PgConnection, PgRow};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection, SqliteRow};
use sqlx::{AssertSqlSafe, Connection as _, Row as _};

use crate::pool::{Database, DbError, Pool, is_missing_table, pending_of};

/// The migrations' own table: the target gets its own from `migrate`; it is never copied.
const MIGRATIONS_TABLE: &str = "_sqlx_migrations";

/// How to copy.
#[derive(Clone, Copy, Debug)]
pub struct CopyOptions {
    /// Check both databases and count the rows, but write nothing.
    pub dry_run: bool,
    /// Rows sent to PostgreSQL in one statement.
    pub batch_rows: usize,
}

impl Default for CopyOptions {
    fn default() -> Self {
        Self {
            dry_run: false,
            batch_rows: 1000,
        }
    }
}

/// What was copied (or, with `dry_run`, would be).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CopyReport {
    /// Nothing was written.
    pub dry_run: bool,
    /// Migrations applied to the source (all of this version's).
    pub source_migrations: usize,
    /// Migrations applied to the target by the copy (with `dry_run`: that would be).
    pub target_migrations: Vec<String>,
    /// Every table, in the order copied.
    pub tables: Vec<TableCopy>,
    /// Sequences moved past the copied values (none in the current schema).
    pub sequences_reset: usize,
}

impl CopyReport {
    /// Rows in every table together.
    #[must_use]
    pub fn rows(&self) -> u64 {
        self.tables.iter().map(|t| t.rows).sum()
    }
}

/// One table of a [`CopyReport`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableCopy {
    /// The table.
    pub table: String,
    /// Rows in the source.
    pub rows: u64,
    /// The target holds the same count and the same checksum (false with `dry_run`).
    pub verified: bool,
}

/// Why the copy refused or stopped. No message holds a URL, a password or a row's contents.
#[derive(thiserror::Error, Debug)]
pub enum CopyError {
    /// `--from` is not SQLite.
    #[error("the source must be a SQLite database: a `sqlite:` URL or a file path")]
    SourceNotSqlite,
    /// `--to` is not PostgreSQL.
    #[error("the target must be a PostgreSQL database: a `postgres:` or `postgresql:` URL")]
    TargetNotPostgres,
    /// No such file.
    #[error("the source database {0} does not exist")]
    SourceMissing(String),
    /// Another program holds SQLite's write lock.
    #[error(
        "another program is writing to the source database: stop the server (every process using \
         the file) and try again"
    )]
    SourceBusy,
    /// The source is behind this version.
    #[error(
        "the source database is not up to date: {count} migrations are not applied (first \
         {first}); run `manthan-server migrate` on it with this version first"
    )]
    SourcePending {
        /// How many.
        count: usize,
        /// The oldest one.
        first: String,
    },
    /// The target holds data.
    #[error("the target database is not empty (table {table} has rows); use a new, empty database")]
    TargetNotEmpty {
        /// The first table found with rows.
        table: String,
    },
    /// The target has a table this version does not make.
    #[error(
        "the target database has a table this version does not make ({0}); use a new, empty \
         database"
    )]
    TargetUnknownTable(String),
    /// The target was migrated, but not to this version.
    #[error(
        "the target database was migrated by another version ({0} migrations missing); use a \
         new, empty database"
    )]
    TargetPartlyMigrated(usize),
    /// The schema has something the copy cannot handle.
    #[error("schema: {0}")]
    Schema(String),
    /// A value could not be read or written.
    #[error("table {table}: {problem}")]
    Data {
        /// The table.
        table: String,
        /// What went wrong, without the value.
        problem: String,
    },
    /// The check after copying failed; nothing was committed.
    #[error(
        "table {table}: the {what} differ between the source and the target; nothing was committed"
    )]
    Mismatch {
        /// The table.
        table: String,
        /// `row counts` or `contents`.
        what: &'static str,
    },
    /// Opening, migrating or querying a database failed.
    #[error(transparent)]
    Db(#[from] DbError),
}

impl From<sqlx::Error> for CopyError {
    fn from(error: sqlx::Error) -> Self {
        Self::Db(DbError::Sqlx(error))
    }
}

/// How SQLite declares a column (the portable migrations use only these).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Text,
    Int,
    Bool,
}

/// The PostgreSQL type of a column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PgKind {
    Text,
    Int2,
    Int4,
    Int8,
    Bool,
}

impl PgKind {
    fn array(self) -> &'static str {
        match self {
            Self::Text => "text[]",
            Self::Int2 => "int2[]",
            Self::Int4 => "int4[]",
            Self::Int8 => "int8[]",
            Self::Bool => "bool[]",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Column {
    pub(crate) name: String,
    kind: Kind,
    pg: Option<PgKind>,
}

/// One table of the source schema.
#[derive(Clone, Debug)]
pub(crate) struct Table {
    pub(crate) name: String,
    pub(crate) columns: Vec<Column>,
    /// Indexes into `columns` of the primary key, in key order.
    key: Vec<usize>,
    /// Tables it refers to (not itself).
    pub(crate) parents: BTreeSet<String>,
    /// Its reference to itself: (column, referenced column) pairs.
    pub(crate) self_ref: Option<Vec<(String, String)>>,
}

/// A value as both engines read it.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Value {
    Null,
    Text(String),
    Int(i64),
    Bool(bool),
}

/// A foreign key as SQLite lists it: the parent table and (column, parent column) pairs; a
/// missing parent column means the parent's primary key.
type Reference = (String, Vec<(String, Option<String>)>);

/// Row count and SHA-256 of a table's rows in key order.
type Sum = (u64, [u8; 32]);

#[derive(Default)]
struct Summer {
    hash: Sha256,
    rows: u64,
}

impl Summer {
    fn add(&mut self, row: &[Value]) {
        for value in row {
            match value {
                Value::Null => self.hash.update([0]),
                Value::Text(s) => {
                    self.hash.update([1]);
                    self.hash.update((s.len() as u64).to_le_bytes());
                    self.hash.update(s.as_bytes());
                }
                Value::Int(i) => {
                    self.hash.update([2]);
                    self.hash.update(i.to_le_bytes());
                }
                Value::Bool(b) => self.hash.update([3, u8::from(*b)]),
            }
        }
        self.rows += 1;
    }

    fn finish(self) -> Sum {
        (self.rows, self.hash.finalize().into())
    }
}

/// Copies every row of the SQLite database `from` (a `sqlite:` URL or a file path) into the
/// PostgreSQL database `to` (a URL), as the module documentation says.
///
/// # Errors
/// [`CopyError`]: a refusal before anything was written, or a failure that rolled the copy back
/// (the target may be left migrated but without rows).
pub async fn copy_sqlite_to_postgres(
    from: &str,
    to: &str,
    options: CopyOptions,
) -> Result<CopyReport, CopyError> {
    if !(to.starts_with("postgres:") || to.starts_with("postgresql:")) {
        return Err(CopyError::TargetNotPostgres);
    }
    let config = DatabaseConfig {
        url: Secret::new(to.to_owned()),
        max_connections: 2,
        acquire_timeout: Duration::from_secs(15),
        ..DatabaseConfig::default()
    };
    let mut source = open_source(from).await?;
    let result = run(&mut source, &config, options).await;
    // Releases the write lock; the source was only read.
    let _ = sqlx::raw_sql("ROLLBACK").execute(&mut source).await;
    let _ = source.close().await;
    result
}

async fn run(
    source: &mut SqliteConnection,
    config: &DatabaseConfig,
    options: CopyOptions,
) -> Result<CopyReport, CopyError> {
    let source_migrations = check_source(source).await?;
    let mut tables = read_schema(source).await?;
    let seed = seed_sums(&tables).await?;
    let target = Database::connect(config).await?;
    let result = copy_into(source, &target, &mut tables, &seed, options).await;
    target.close().await;
    result.map(|mut report| {
        report.source_migrations = source_migrations;
        report
    })
}

/// Opens the source and takes the write lock.
async fn open_source(from: &str) -> Result<SqliteConnection, CopyError> {
    let options = if from.starts_with("sqlite:") {
        from.parse::<SqliteConnectOptions>()
            .map_err(|_| CopyError::SourceNotSqlite)?
    } else if from.contains("://") {
        return Err(CopyError::SourceNotSqlite);
    } else {
        SqliteConnectOptions::new().filename(from)
    };
    let options = options
        .create_if_missing(false)
        .read_only(false)
        .busy_timeout(Duration::from_secs(1));
    let path = options.get_filename();
    if !path.is_file() {
        return Err(CopyError::SourceMissing(path.display().to_string()));
    }
    let mut conn = SqliteConnection::connect_with(&options).await?;
    if let Err(e) = sqlx::raw_sql("BEGIN IMMEDIATE").execute(&mut conn).await {
        let _ = conn.close().await;
        return Err(if is_busy(&e) {
            CopyError::SourceBusy
        } else {
            e.into()
        });
    }
    Ok(conn)
}

fn is_busy(error: &sqlx::Error) -> bool {
    error.as_database_error().is_some_and(|e| {
        matches!(e.code().as_deref(), Some("5" | "6" | "517"))
            || e.message().contains("database is locked")
    })
}

/// The number of applied migrations; refuses unless they are all of this version's.
async fn check_source(source: &mut SqliteConnection) -> Result<usize, CopyError> {
    let applied: Result<Vec<(i64, Vec<u8>, bool)>, _> =
        sqlx::query_as("SELECT version, checksum, success FROM _sqlx_migrations")
            .fetch_all(&mut *source)
            .await;
    let applied = match applied {
        Err(e) if is_missing_table(&e) => Vec::new(),
        other => other?,
    };
    let pending = pending_of(&applied)?;
    if let Some(first) = pending.first() {
        return Err(CopyError::SourcePending {
            count: pending.len(),
            first: first.clone(),
        });
    }
    Ok(applied.len())
}

fn kind_of(declared: &str) -> Option<Kind> {
    match declared.to_ascii_uppercase().as_str() {
        "TEXT" => Some(Kind::Text),
        "BIGINT" | "INTEGER" => Some(Kind::Int),
        "BOOLEAN" => Some(Kind::Bool),
        _ => None,
    }
}

/// The source's tables, parents before children.
pub(crate) async fn read_schema(source: &mut SqliteConnection) -> Result<Vec<Table>, CopyError> {
    let names: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' \
         AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' AND name <> ?1 ORDER BY name",
    )
    .bind(MIGRATIONS_TABLE)
    .fetch_all(&mut *source)
    .await?;
    let mut tables = BTreeMap::new();
    let mut references = BTreeMap::new();
    for name in &names {
        let info: Vec<(String, String, i64)> =
            sqlx::query_as("SELECT name, type, pk FROM pragma_table_info(?1) ORDER BY cid")
                .bind(name)
                .fetch_all(&mut *source)
                .await?;
        let mut columns = Vec::new();
        let mut key = Vec::new();
        for (i, (column, declared, pk)) in info.into_iter().enumerate() {
            let kind = kind_of(&declared).ok_or_else(|| {
                CopyError::Schema(format!(
                    "column {name}.{column} has the type {declared:?}, which the copy does not know"
                ))
            })?;
            if pk > 0 {
                key.push((pk, i));
            }
            columns.push(Column {
                name: column,
                kind,
                pg: None,
            });
        }
        key.sort_unstable();
        if key.is_empty() {
            return Err(CopyError::Schema(format!(
                "table {name} has no primary key"
            )));
        }
        let fks: Vec<(i64, String, String, Option<String>)> = sqlx::query_as(
            "SELECT id, \"table\", \"from\", \"to\" FROM pragma_foreign_key_list(?1) \
             ORDER BY id, seq",
        )
        .bind(name)
        .fetch_all(&mut *source)
        .await?;
        let mut groups: BTreeMap<i64, Reference> = BTreeMap::new();
        for (id, parent, from, to) in fks {
            groups
                .entry(id)
                .or_insert_with(|| (parent, Vec::new()))
                .1
                .push((from, to));
        }
        references.insert(name.clone(), groups.into_values().collect::<Vec<_>>());
        tables.insert(
            name.clone(),
            Table {
                name: name.clone(),
                columns,
                key: key.into_iter().map(|(_, i)| i).collect(),
                parents: BTreeSet::new(),
                self_ref: None,
            },
        );
    }
    resolve(&mut tables, references)?;
    order(tables)
}

/// Records each foreign key as a parent of its table, or as the table's reference to itself.
fn resolve(
    tables: &mut BTreeMap<String, Table>,
    references: BTreeMap<String, Vec<Reference>>,
) -> Result<(), CopyError> {
    for (name, groups) in references {
        for (parent, pairs) in groups {
            let Some(parent_table) = tables.get(&parent) else {
                return Err(CopyError::Schema(format!(
                    "table {name} refers to {parent}, which does not exist"
                )));
            };
            // A reference without columns names the parent's primary key.
            let parent_key: Vec<String> = parent_table
                .key
                .iter()
                .map(|&i| parent_table.columns[i].name.clone())
                .collect();
            let pairs: Vec<(String, String)> = pairs
                .into_iter()
                .enumerate()
                .map(|(i, (from, to))| {
                    let to = to
                        .or_else(|| parent_key.get(i).cloned())
                        .unwrap_or_default();
                    (from, to)
                })
                .collect();
            let table = tables.get_mut(&name).expect("listed above");
            if parent == name {
                if table.self_ref.is_some() {
                    return Err(CopyError::Schema(format!(
                        "table {name} refers to itself more than once"
                    )));
                }
                table.self_ref = Some(pairs);
            } else {
                table.parents.insert(parent);
            }
        }
    }
    Ok(())
}

/// Parents first; among the tables that are ready, by name.
fn order(mut left: BTreeMap<String, Table>) -> Result<Vec<Table>, CopyError> {
    let mut done = BTreeSet::new();
    let mut out = Vec::with_capacity(left.len());
    while !left.is_empty() {
        let next = left
            .values()
            .find(|t| t.parents.iter().all(|p| done.contains(p)))
            .map(|t| t.name.clone());
        let Some(name) = next else {
            let names: Vec<_> = left.keys().cloned().collect();
            return Err(CopyError::Schema(format!(
                "the references between {} form a cycle",
                names.join(", ")
            )));
        };
        let table = left.remove(&name).expect("found above");
        done.insert(name);
        out.push(table);
    }
    Ok(out)
}

fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn column_list(table: &Table, prefix: &str) -> String {
    let columns: Vec<_> = table
        .columns
        .iter()
        .map(|c| format!("{prefix}{}", quote(&c.name)))
        .collect();
    columns.join(", ")
}

/// `ORDER BY` of the primary key. Text compares by bytes on both engines (`COLLATE "C"` on
/// PostgreSQL, SQLite's default), so both list the rows in the same order.
fn key_order(table: &Table, prefix: &str, postgres: bool) -> String {
    let keys: Vec<_> = table
        .key
        .iter()
        .map(|&i| {
            let c = &table.columns[i];
            let collate = if postgres && c.kind == Kind::Text {
                " COLLATE \"C\""
            } else {
                ""
            };
            format!("{prefix}{}{collate}", quote(&c.name))
        })
        .collect();
    keys.join(", ")
}

fn data(table: &Table, problem: String) -> CopyError {
    CopyError::Data {
        table: table.name.clone(),
        problem,
    }
}

fn sqlite_values(table: &Table, row: &SqliteRow) -> Result<Vec<Value>, CopyError> {
    let mut out = Vec::with_capacity(table.columns.len());
    for (i, c) in table.columns.iter().enumerate() {
        let value = match c.kind {
            Kind::Text => row
                .try_get::<Option<String>, _>(i)
                .map(|v| v.map_or(Value::Null, Value::Text)),
            Kind::Int => row
                .try_get::<Option<i64>, _>(i)
                .map(|v| v.map_or(Value::Null, Value::Int)),
            Kind::Bool => row
                .try_get::<Option<bool>, _>(i)
                .map(|v| v.map_or(Value::Null, Value::Bool)),
        };
        out.push(value.map_err(|e| data(table, format!("column {}: {e}", c.name)))?);
    }
    Ok(out)
}

fn pg_values(table: &Table, row: &PgRow) -> Result<Vec<Value>, CopyError> {
    let mut out = Vec::with_capacity(table.columns.len());
    for (i, c) in table.columns.iter().enumerate() {
        let kind =
            c.pg.ok_or_else(|| data(table, format!("column {}: no type", c.name)))?;
        let value = match kind {
            PgKind::Text => row
                .try_get::<Option<String>, _>(i)
                .map(|v| v.map_or(Value::Null, Value::Text)),
            PgKind::Int2 => row
                .try_get::<Option<i16>, _>(i)
                .map(|v| v.map_or(Value::Null, |v| Value::Int(v.into()))),
            PgKind::Int4 => row
                .try_get::<Option<i32>, _>(i)
                .map(|v| v.map_or(Value::Null, |v| Value::Int(v.into()))),
            PgKind::Int8 => row
                .try_get::<Option<i64>, _>(i)
                .map(|v| v.map_or(Value::Null, Value::Int)),
            PgKind::Bool => row
                .try_get::<Option<bool>, _>(i)
                .map(|v| v.map_or(Value::Null, Value::Bool)),
        };
        out.push(value.map_err(|e| data(table, format!("column {}: {e}", c.name)))?);
    }
    Ok(out)
}

/// Count and checksum of a SQLite table.
pub(crate) async fn sqlite_sum(
    conn: &mut SqliteConnection,
    table: &Table,
) -> Result<Sum, CopyError> {
    let sql = format!(
        "SELECT {} FROM {} ORDER BY {}",
        column_list(table, ""),
        quote(&table.name),
        key_order(table, "", false)
    );
    let mut rows = sqlx::query(AssertSqlSafe(sql)).fetch(&mut *conn);
    let mut sum = Summer::default();
    while let Some(row) = rows.try_next().await? {
        sum.add(&sqlite_values(table, &row)?);
    }
    Ok(sum.finish())
}

/// Count and checksum of a PostgreSQL table (its column types read first).
async fn pg_sum(conn: &mut PgConnection, table: &Table) -> Result<Sum, CopyError> {
    let sql = format!(
        "SELECT {} FROM {} ORDER BY {}",
        column_list(table, ""),
        quote(&table.name),
        key_order(table, "", true)
    );
    let mut rows = sqlx::query(AssertSqlSafe(sql)).fetch(&mut *conn);
    let mut sum = Summer::default();
    while let Some(row) = rows.try_next().await? {
        sum.add(&pg_values(table, &row)?);
    }
    Ok(sum.finish())
}

/// What a database holds right after the migrations: the rows they seed, per table.
async fn seed_sums(tables: &[Table]) -> Result<BTreeMap<String, Sum>, CopyError> {
    let config = DatabaseConfig {
        url: Secret::new("sqlite::memory:".to_owned()),
        ..DatabaseConfig::default()
    };
    let db = Database::connect(&config).await?;
    db.migrate().await?;
    let Pool::Sqlite(pool) = &db.pool else {
        return Err(CopyError::SourceNotSqlite);
    };
    let mut conn = pool.acquire().await?;
    let mut out = BTreeMap::new();
    for table in tables {
        out.insert(table.name.clone(), sqlite_sum(&mut conn, table).await?);
    }
    drop(conn);
    db.close().await;
    Ok(out)
}

async fn pg_tables(conn: &mut PgConnection) -> Result<Vec<String>, CopyError> {
    Ok(sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.tables \
         WHERE table_schema = current_schema() AND table_type = 'BASE TABLE' ORDER BY 1",
    )
    .fetch_all(conn)
    .await?)
}

/// Reads the target's column types into `tables`; refuses when the columns differ.
async fn pg_columns(conn: &mut PgConnection, tables: &mut [Table]) -> Result<(), CopyError> {
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT table_name::text, column_name::text, data_type::text \
         FROM information_schema.columns WHERE table_schema = current_schema()",
    )
    .fetch_all(conn)
    .await?;
    let mut types: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for (table, column, data_type) in rows {
        types.entry(table).or_default().insert(column, data_type);
    }
    for table in tables {
        let target = types.remove(&table.name).unwrap_or_default();
        let source: BTreeSet<_> = table.columns.iter().map(|c| c.name.as_str()).collect();
        if !target.keys().map(String::as_str).eq(source.iter().copied()) {
            return Err(CopyError::Schema(format!(
                "table {}: the columns differ between the source and the target",
                table.name
            )));
        }
        for c in &mut table.columns {
            let pg = match (c.kind, target[&c.name].as_str()) {
                (Kind::Text, "text") => PgKind::Text,
                (Kind::Int, "smallint") => PgKind::Int2,
                (Kind::Int, "integer") => PgKind::Int4,
                (Kind::Int, "bigint") => PgKind::Int8,
                (Kind::Bool, "boolean") => PgKind::Bool,
                (_, other) => {
                    return Err(CopyError::Schema(format!(
                        "column {}.{} is {other} on the target, which does not match the source",
                        table.name, c.name
                    )));
                }
            };
            c.pg = Some(pg);
        }
    }
    Ok(())
}

/// Every table holds exactly what the migrations seed.
async fn check_seeded(
    conn: &mut PgConnection,
    tables: &[Table],
    seed: &BTreeMap<String, Sum>,
) -> Result<(), CopyError> {
    for table in tables {
        if seed.get(&table.name) != Some(&pg_sum(conn, table).await?) {
            return Err(CopyError::TargetNotEmpty {
                table: table.name.clone(),
            });
        }
    }
    Ok(())
}

async fn copy_into(
    source: &mut SqliteConnection,
    target: &Database,
    tables: &mut [Table],
    seed: &BTreeMap<String, Sum>,
    options: CopyOptions,
) -> Result<CopyReport, CopyError> {
    let Pool::Postgres(pool) = &target.pool else {
        return Err(CopyError::TargetNotPostgres);
    };
    let mut conn = pool.acquire().await?;
    let existing = pg_tables(&mut conn).await?;
    let fresh = existing.is_empty();
    if !fresh {
        if !existing.iter().any(|t| t == MIGRATIONS_TABLE) {
            return Err(CopyError::TargetUnknownTable(existing[0].clone()));
        }
        let pending = target.pending_migrations().await?;
        if !pending.is_empty() {
            return Err(CopyError::TargetPartlyMigrated(pending.len()));
        }
        if let Some(unknown) = existing
            .iter()
            .find(|e| *e != MIGRATIONS_TABLE && tables.iter().all(|t| &t.name != *e))
        {
            return Err(CopyError::TargetUnknownTable(unknown.clone()));
        }
        pg_columns(&mut conn, tables).await?;
        check_seeded(&mut conn, tables, seed).await?;
    }
    drop(conn);
    let target_migrations = if fresh {
        target.pending_migrations().await?
    } else {
        Vec::new()
    };
    let mut report = CopyReport {
        dry_run: options.dry_run,
        source_migrations: 0,
        target_migrations,
        tables: Vec::new(),
        sequences_reset: 0,
    };
    if options.dry_run {
        for table in tables.iter() {
            let (rows, _) = sqlite_sum(source, table).await?;
            report.tables.push(TableCopy {
                table: table.name.clone(),
                rows,
                verified: false,
            });
        }
        return Ok(report);
    }
    if fresh {
        target.migrate().await?;
    }
    let mut tx = pool.begin().await?;
    pg_columns(&mut tx, tables).await?;
    // Nothing else may read or write the tables until the copy is committed.
    sqlx::raw_sql("SET LOCAL lock_timeout = '10s'")
        .execute(&mut *tx)
        .await?;
    let names: Vec<_> = tables.iter().map(|t| quote(&t.name)).collect();
    let lock = format!("LOCK TABLE {} IN ACCESS EXCLUSIVE MODE", names.join(", "));
    sqlx::raw_sql(AssertSqlSafe(lock)).execute(&mut *tx).await?;
    check_seeded(&mut tx, tables, seed).await?;
    for table in tables.iter().rev() {
        let delete = format!("DELETE FROM {}", quote(&table.name));
        sqlx::raw_sql(AssertSqlSafe(delete))
            .execute(&mut *tx)
            .await?;
    }
    let batch_rows = options.batch_rows.max(1);
    for table in tables.iter() {
        copy_table(source, &mut tx, table, batch_rows).await?;
    }
    report.sequences_reset = reset_sequences(&mut tx).await?;
    for table in tables.iter() {
        let (rows, source_sum) = sqlite_sum(source, table).await?;
        let (target_rows, target_sum) = pg_sum(&mut tx, table).await?;
        let mismatch = |what| CopyError::Mismatch {
            table: table.name.clone(),
            what,
        };
        if rows != target_rows {
            return Err(mismatch("row counts"));
        }
        if source_sum != target_sum {
            return Err(mismatch("contents"));
        }
        report.tables.push(TableCopy {
            table: table.name.clone(),
            rows,
            verified: true,
        });
    }
    tx.commit().await?;
    Ok(report)
}

/// The queries that read a table for copying: rows in key order; for a table that refers to
/// itself, parents before children (by depth from the rows that refer to nothing), and then
/// any rows in a reference cycle, which must go in one statement.
fn copy_queries(table: &Table) -> (String, Option<String>) {
    let name = quote(&table.name);
    let columns = column_list(table, "t.");
    let order = key_order(table, "t.", false);
    let Some(pairs) = &table.self_ref else {
        return (
            format!("SELECT {columns} FROM {name} AS t ORDER BY {order}"),
            None,
        );
    };
    let keys: Vec<String> = table
        .key
        .iter()
        .map(|&i| quote(&table.columns[i].name))
        .collect();
    let list = |prefix: &str| -> String {
        let k: Vec<_> = keys.iter().map(|k| format!("{prefix}{k}")).collect();
        k.join(", ")
    };
    let join = |left: &str, right: &str| -> String {
        let k: Vec<_> = keys
            .iter()
            .map(|k| format!("{left}.{k} = {right}.{k}"))
            .collect();
        k.join(" AND ")
    };
    // Like the engines, a reference with any null column refers to nothing.
    let roots: Vec<_> = pairs
        .iter()
        .map(|(from, _)| format!("{} IS NULL", quote(from)))
        .collect();
    let link: Vec<_> = pairs
        .iter()
        .map(|(from, to)| format!("c.{} = p.{}", quote(from), quote(to)))
        .collect();
    let tree = format!(
        "WITH RECURSIVE tree({keys}, depth) AS (SELECT {keys}, 0 FROM {name} WHERE {roots} \
         UNION ALL SELECT {child}, tree.depth + 1 FROM {name} AS c JOIN {name} AS p ON {link} \
         JOIN tree ON {up})",
        keys = list(""),
        roots = roots.join(" OR "),
        child = list("c."),
        link = link.join(" AND "),
        up = join("p", "tree"),
    );
    let on = join("t", "tree");
    (
        format!(
            "{tree} SELECT {columns} FROM {name} AS t JOIN tree ON {on} ORDER BY tree.depth, {order}"
        ),
        Some(format!(
            "{tree} SELECT {columns} FROM {name} AS t WHERE NOT EXISTS \
             (SELECT 1 FROM tree WHERE {on}) ORDER BY {order}"
        )),
    )
}

async fn copy_table(
    source: &mut SqliteConnection,
    tx: &mut PgConnection,
    table: &Table,
    batch_rows: usize,
) -> Result<(), CopyError> {
    let (ordered, cycles) = copy_queries(table);
    let mut rows = sqlx::query(AssertSqlSafe(ordered)).fetch(&mut *source);
    let mut batch = Vec::with_capacity(batch_rows.min(10_000));
    while let Some(row) = rows.try_next().await? {
        batch.push(sqlite_values(table, &row)?);
        if batch.len() >= batch_rows {
            insert(tx, table, &batch).await?;
            batch.clear();
        }
    }
    drop(rows);
    if !batch.is_empty() {
        insert(tx, table, &batch).await?;
    }
    if let Some(cycles) = cycles {
        let rows = sqlx::query(AssertSqlSafe(cycles))
            .fetch_all(&mut *source)
            .await?;
        let rows = rows
            .iter()
            .map(|row| sqlite_values(table, row))
            .collect::<Result<Vec<_>, _>>()?;
        if !rows.is_empty() {
            insert(tx, table, &rows).await?;
        }
    }
    Ok(())
}

/// One column of a batch, converted to the target's type.
fn column<T>(
    table: &Table,
    rows: &[Vec<Value>],
    i: usize,
    convert: impl Fn(&Value) -> Option<T>,
) -> Result<Vec<Option<T>>, CopyError> {
    rows.iter()
        .map(|row| match &row[i] {
            Value::Null => Ok(None),
            value => convert(value).map(Some).ok_or_else(|| {
                let name = &table.columns[i].name;
                data(
                    table,
                    format!("column {name}: a value does not fit the target column"),
                )
            }),
        })
        .collect()
}

/// One `INSERT … SELECT FROM UNNEST(…)`: one array parameter per column, whatever the row count.
async fn insert(
    tx: &mut PgConnection,
    table: &Table,
    rows: &[Vec<Value>],
) -> Result<(), CopyError> {
    let mut arrays = Vec::with_capacity(table.columns.len());
    for (i, c) in table.columns.iter().enumerate() {
        let kind =
            c.pg.ok_or_else(|| data(table, format!("column {}: no type", c.name)))?;
        arrays.push(format!("${}::{}", i + 1, kind.array()));
    }
    let sql = format!(
        "INSERT INTO {} ({}) SELECT * FROM UNNEST({})",
        quote(&table.name),
        column_list(table, ""),
        arrays.join(", ")
    );
    let mut query = sqlx::query(AssertSqlSafe(sql));
    for (i, c) in table.columns.iter().enumerate() {
        query = match c.pg.unwrap_or(PgKind::Text) {
            PgKind::Text => query.bind(column(table, rows, i, |v| match v {
                Value::Text(s) => Some(s.clone()),
                _ => None,
            })?),
            PgKind::Int2 => query.bind(column(table, rows, i, |v| match v {
                Value::Int(n) => i16::try_from(*n).ok(),
                _ => None,
            })?),
            PgKind::Int4 => query.bind(column(table, rows, i, |v| match v {
                Value::Int(n) => i32::try_from(*n).ok(),
                _ => None,
            })?),
            PgKind::Int8 => query.bind(column(table, rows, i, |v| match v {
                Value::Int(n) => Some(*n),
                _ => None,
            })?),
            PgKind::Bool => query.bind(column(table, rows, i, |v| match v {
                Value::Bool(b) => Some(*b),
                _ => None,
            })?),
        };
    }
    query
        .execute(&mut *tx)
        .await
        .map_err(|e| data(table, e.to_string()))?;
    Ok(())
}

/// Moves every sequence owned by a column (serial or identity) past the largest copied value.
async fn reset_sequences(tx: &mut PgConnection) -> Result<usize, CopyError> {
    let sequences: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT table_name::text, column_name::text, \
         pg_get_serial_sequence(quote_ident(table_name::text), column_name::text) \
         FROM information_schema.columns WHERE table_schema = current_schema() \
         AND pg_get_serial_sequence(quote_ident(table_name::text), column_name::text) IS NOT NULL",
    )
    .fetch_all(&mut *tx)
    .await?;
    for (table, column, sequence) in &sequences {
        let sql = format!(
            "SELECT setval($1::regclass, COALESCE((SELECT MAX({}) FROM {}), 0) + 1, false)",
            quote(column),
            quote(table)
        );
        sqlx::query(AssertSqlSafe(sql))
            .bind(sequence)
            .execute(&mut *tx)
            .await?;
    }
    Ok(sequences.len())
}
