//! sqlx connection pool, migrations and repositories (SQLite now, Postgres-compatible SQL).
//!
//! [`Database`] owns the pool, applies the embedded migrations and hands out the sqlx repositories
//! as [`Repos`]; [`UsageWriter`] batches usage events. The traits ([`repo`]) and rows ([`rows`])
//! mirror `docs/specs/db-schema.md`; `testing` (feature `test-util`) has the in-memory fakes.
//!
//! [`tenancy`], [`identity`], [`chat`], [`files`], [`cluster`] and [`reports`] hold the traits of
//! organisations, sign-in methods, web chat, uploads, cluster state and abuse reports
//! (`docs/specs/server-v1.md`). They have in-memory fakes in `testing` and SQL implementations
//! in [`Repos`] (for example [`Repos::orgs`] and [`Repos::reports`]).
//! [`copy`] moves a SQLite database into PostgreSQL (`manthan-server db copy`).
//! No other crate writes SQL.

#[macro_use]
pub mod rows;
pub mod chat;
pub mod cluster;
pub mod connectors;
pub mod copy;
pub mod files;
mod files_local;
pub mod identity;
mod pool;
pub mod repo;
pub mod reports;
mod sql;
pub mod tenancy;
#[cfg(any(test, feature = "test-util"))]
pub mod testing;
#[cfg(test)]
mod tests;
mod usage_writer;

pub use pool::{Database, DbError};
pub use repo::*;
pub use rows::*;

pub use chat::*;
pub use cluster::*;
pub use connectors::*;
pub use copy::{CopyError, CopyOptions, CopyReport, TableCopy, copy_sqlite_to_postgres};
pub use files::*;
pub use files_local::LocalFileStore;
pub use identity::*;
pub use reports::*;
pub use sql::SqlLeader;
pub use tenancy::*;
pub use usage_writer::{UsageWriter, UsageWriterOptions};
