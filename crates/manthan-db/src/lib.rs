//! sqlx connection pool, migrations and repositories (SQLite now, Postgres-compatible SQL).
//!
//! Phase 1.0 fixes the repository traits ([`repo`]) and rows ([`rows`]), which mirror
//! `docs/specs/db-schema.md`, plus in-memory repositories for tests (`testing`, feature
//! `test-util`). The sqlx implementations are workstream 1.B. No other crate writes SQL.

pub mod repo;
pub mod rows;
#[cfg(feature = "test-util")]
pub mod testing;

pub use repo::*;
pub use rows::*;
