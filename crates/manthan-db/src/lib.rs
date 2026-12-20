//! sqlx connection pool, migrations and repositories (SQLite now, Postgres-compatible SQL).
//!
//! [`Database`] owns the pool, applies the embedded migrations and hands out the sqlx repositories
//! as [`Repos`]; [`UsageWriter`] batches usage events. The traits ([`repo`]) and rows ([`rows`])
//! mirror `docs/specs/db-schema.md`; `testing` (feature `test-util`) has the in-memory fakes.
//! No other crate writes SQL.

mod pool;
pub mod repo;
pub mod rows;
mod sql;
#[cfg(any(test, feature = "test-util"))]
pub mod testing;
#[cfg(test)]
mod tests;
mod usage_writer;

pub use pool::{Database, DbError};
pub use repo::*;
pub use rows::*;
pub use usage_writer::{UsageWriter, UsageWriterOptions};
