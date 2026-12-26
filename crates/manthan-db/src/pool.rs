//! The connection pool, SQLite file permissions and the embedded migrations.

use std::path::{Path, PathBuf};
use std::time::Duration;

use manthan_config::DatabaseConfig;
use sqlx::migrate::{MigrateError, Migrator};
use sqlx::postgres::{PgConnectOptions, PgPool, PgPoolOptions};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions};

static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

/// Why the database could not be opened or migrated.
#[derive(thiserror::Error, Debug)]
pub enum DbError {
    /// `database.url` is neither `sqlite:` nor `postgres:`. The URL may hold a password, so it is
    /// not repeated here.
    #[error("database.url must start with `sqlite:`, `postgres:` or `postgresql:`")]
    UnsupportedUrl,
    /// Creating the SQLite file or restricting its permissions failed.
    #[error("database file {path}: {source}")]
    File {
        /// The file or directory.
        path: PathBuf,
        /// The system error.
        source: std::io::Error,
    },
    /// Connecting or querying failed.
    #[error("database: {0}")]
    Sqlx(#[from] sqlx::Error),
    /// A migration failed, or the database was migrated by a different build.
    #[error("migrations: {0}")]
    Migrate(#[from] MigrateError),
}

#[derive(Clone, Debug)]
pub(crate) enum Pool {
    Sqlite(SqlitePool),
    Postgres(PgPool),
}

/// An open database: SQLite or Postgres, chosen by `database.url`. Clones share one pool.
#[derive(Clone, Debug)]
pub struct Database {
    pub(crate) pool: Pool,
}

impl Database {
    /// Opens the pool for `config.url` (the caller has already resolved `url_file`). Does not
    /// migrate: see [`Self::pending_migrations`] and [`Self::migrate`].
    ///
    /// A SQLite file is created if the URL says `mode=rwc`, in a 0700 directory if that is missing
    /// too. The file and its `-wal`/`-shm` are 0600 whatever the umask.
    pub async fn connect(config: &DatabaseConfig) -> Result<Self, DbError> {
        let url = config.url.expose().as_str();
        let pool = if url.starts_with("sqlite:") {
            Pool::Sqlite(connect_sqlite(url, config).await?)
        } else if url.starts_with("postgres:") || url.starts_with("postgresql:") {
            let options: PgConnectOptions = url.parse()?;
            let pool = PgPoolOptions::new()
                .max_connections(config.max_connections)
                .min_connections(config.min_connections.min(config.max_connections))
                .acquire_timeout(config.acquire_timeout)
                .idle_timeout(nonzero(config.idle_timeout))
                .max_lifetime(nonzero(config.max_lifetime))
                // A connection that died with a database failover is noticed before it is used.
                .test_before_acquire(true);
            Pool::Postgres(pool.connect_with(options).await?)
        } else {
            return Err(DbError::UnsupportedUrl);
        };
        Ok(Self { pool })
    }

    /// Names of the embedded migrations that are not applied yet, oldest first. Empty = up to date.
    ///
    /// Read-only, so `serve` can call it before deciding to refuse. Fails if the database has a
    /// changed, half-applied or unknown (newer) migration.
    pub async fn pending_migrations(&self) -> Result<Vec<String>, DbError> {
        const APPLIED: &str = "SELECT version, checksum, success FROM _sqlx_migrations";
        let applied: Result<Vec<(i64, Vec<u8>, bool)>, _> = match &self.pool {
            Pool::Sqlite(p) => sqlx::query_as(APPLIED).fetch_all(p).await,
            Pool::Postgres(p) => sqlx::query_as(APPLIED).fetch_all(p).await,
        };
        let applied = match applied {
            Err(e) if is_missing_table(&e) => Vec::new(),
            other => other?,
        };
        pending_of(&applied)
    }

    /// Applies every pending migration and returns their names. Does nothing when up to date.
    pub async fn migrate(&self) -> Result<Vec<String>, DbError> {
        let pending = self.pending_migrations().await?;
        match &self.pool {
            Pool::Sqlite(p) => MIGRATOR.run(p).await?,
            Pool::Postgres(p) => MIGRATOR.run(p).await?,
        }
        Ok(pending)
    }

    /// Waits for running queries and closes every connection. Call it last on shutdown.
    pub async fn close(&self) {
        match &self.pool {
            Pool::Sqlite(p) => p.close().await,
            Pool::Postgres(p) => p.close().await,
        }
    }
}

/// `0s` in the config means "never".
fn nonzero(d: Duration) -> Option<Duration> {
    (!d.is_zero()).then_some(d)
}

/// The embedded migrations missing from `applied` (rows of `_sqlx_migrations`: version,
/// checksum, success), oldest first. Fails on a changed, half-applied or unknown migration.
pub(crate) fn pending_of(applied: &[(i64, Vec<u8>, bool)]) -> Result<Vec<String>, DbError> {
    for (version, checksum, success) in applied {
        let known = MIGRATOR.iter().find(|m| m.version == *version);
        let known = known.ok_or(MigrateError::VersionMissing(*version))?;
        if !success {
            return Err(MigrateError::Dirty(*version).into());
        }
        if *known.checksum != **checksum {
            return Err(MigrateError::VersionMismatch(*version).into());
        }
    }
    let pending = MIGRATOR
        .iter()
        .filter(|m| applied.iter().all(|(version, ..)| *version != m.version))
        .map(|m| format!("{:04}_{}", m.version, m.description.replace(' ', "_")));
    Ok(pending.collect())
}

pub(crate) fn is_missing_table(error: &sqlx::Error) -> bool {
    error.as_database_error().is_some_and(|e| {
        e.code().as_deref() == Some("42P01") || e.message().starts_with("no such table")
    })
}

async fn connect_sqlite(url: &str, config: &DatabaseConfig) -> Result<SqlitePool, DbError> {
    let options = url
        .parse::<SqliteConnectOptions>()?
        .foreign_keys(true)
        .busy_timeout(config.sqlite_busy_timeout);
    // sqlx keeps the mode private.
    let (name, query) = url.split_once('?').unwrap_or((url, ""));
    let mut modes = query.split('&').filter_map(|q| q.strip_prefix("mode="));
    let mode = if name.ends_with(":memory:") {
        "memory"
    } else {
        modes.next_back().unwrap_or("rw")
    };
    let pool = SqlitePoolOptions::new().acquire_timeout(config.acquire_timeout);
    if mode == "memory" {
        // Each connection to `:memory:` is a separate database, so keep exactly one, forever.
        let pool = pool
            .max_connections(1)
            .idle_timeout(None::<Duration>)
            .max_lifetime(None::<Duration>);
        return Ok(pool.connect_with(options).await?);
    }
    if mode == "ro" {
        let pool = pool.max_connections(config.max_connections);
        return Ok(pool.connect_with(options).await?);
    }
    let path = options.get_filename().to_owned();
    restrict_files(&path, mode == "rwc")
        .map_err(|(path, source)| DbError::File { path, source })?;
    let options = options.journal_mode(SqliteJournalMode::Wal);
    let pool = pool
        .max_connections(config.max_connections)
        .idle_timeout(nonzero(config.idle_timeout))
        .max_lifetime(nonzero(config.max_lifetime));
    Ok(pool.connect_with(options).await?)
}

/// Creates the file private (0600, or an owner-only ACL on Windows) before SQLite would create it
/// with the umask, and tightens files left by an older run. SQLite gives new `-wal` and `-shm`
/// files the mode of the main file on Unix; on Windows they inherit the private directory's ACL.
fn restrict_files(path: &Path, create: bool) -> Result<(), (PathBuf, std::io::Error)> {
    use std::io::ErrorKind;

    if create && !path.exists() {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            manthan_os::fs::create_private_dir_all(dir).map_err(|e| (dir.to_owned(), e))?;
        }
        match manthan_os::fs::write_new_private(path, b"") {
            Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err((path.to_owned(), e)),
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
            Err(e) => return Err((file, e)),
        };
        if !private || !exact_mode(&file) {
            manthan_os::fs::restrict_file(&file).map_err(|e| (file, e))?;
        }
    }
    Ok(())
}

/// Unix: exactly 0600 (a 0400 file would make SQLite fail later). Elsewhere private is enough.
fn exact_mode(file: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::metadata(file).is_ok_and(|m| m.permissions().mode() & 0o777 == 0o600)
    }
    #[cfg(not(unix))]
    {
        let _ = file;
        true
    }
}

#[cfg(test)]
#[path = "pool_tests.rs"]
mod tests;
