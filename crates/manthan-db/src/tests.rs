//! One suite, run on every implementation: the in-memory fakes, SQLite in memory, SQLite in a file
//! and (feature `pg-tests`) Postgres.

use manthan_config::{DatabaseConfig, Secret};

use crate::testing::MemoryDb;
use crate::{Database, Repos};

mod suite;

/// A migrated database and what has to be kept or removed with it.
struct Target {
    db: Database,
    dir: Option<tempfile::TempDir>,
}

impl Target {
    async fn open(url: String, dir: Option<tempfile::TempDir>) -> Self {
        let config = DatabaseConfig {
            url: Secret::new(url),
            ..DatabaseConfig::default()
        };
        let db = Database::connect(&config).await.unwrap();
        db.migrate().await.unwrap();
        Self { db, dir }
    }

    async fn sqlite_memory() -> Self {
        Self::open("sqlite::memory:".to_owned(), None).await
    }

    async fn sqlite_file() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let url = format!("sqlite://{}?mode=rwc", dir.path().join("t.db").display());
        Self::open(url, Some(dir)).await
    }

    /// A new database on the server in `MANTHAN_TEST_POSTGRES_URL`.
    #[cfg(feature = "pg-tests")]
    async fn postgres() -> Self {
        use sqlx::{Connection, postgres::PgConnectOptions};
        let url = std::env::var("MANTHAN_TEST_POSTGRES_URL")
            .expect("feature pg-tests needs MANTHAN_TEST_POSTGRES_URL");
        let server: PgConnectOptions = url.parse().unwrap();
        let name = format!("manthan_test_{}", uuid::Uuid::now_v7().simple());
        let mut admin = sqlx::PgConnection::connect_with(&server).await.unwrap();
        let create = sqlx::AssertSqlSafe(format!("CREATE DATABASE {name}"));
        sqlx::raw_sql(create).execute(&mut admin).await.unwrap();
        admin.close().await.unwrap();
        let url = sqlx::ConnectOptions::to_url_lossy(&server.database(&name));
        Self::open(url.to_string(), None).await
    }

    async fn close(self) {
        self.db.close().await;
        drop(self.dir);
    }
}

/// Runs `$module::$name(Repos)` on every target.
macro_rules! suite {
    ($flavor:literal, $($module:ident::$name:ident),+ $(,)?) => {
        mod memory {
            $(#[tokio::test(flavor = $flavor)]
            async fn $name() {
                super::$module::$name(super::MemoryDb::repos()).await;
            })+
        }
        suite!(@sql sqlite_memory, $flavor, $($module::$name),+);
        suite!(@sql sqlite_file, $flavor, $($module::$name),+);
        #[cfg(feature = "pg-tests")]
        suite!(@sql postgres, $flavor, $($module::$name),+);
    };
    (@sql $target:ident, $flavor:literal, $($module:ident::$name:ident),+) => {
        mod $target {
            $(#[tokio::test(flavor = $flavor)]
            async fn $name() {
                let target = super::Target::$target().await;
                let repos: super::Repos = target.db.repos();
                super::$module::$name(repos).await;
                target.close().await;
            })+
        }
    };
}

suite!(
    "current_thread",
    suite::user_create_redeems_the_invite_or_changes_nothing,
    suite::email_is_unique_until_the_user_is_deleted,
    suite::credentials_of_deleted_or_disabled_user_do_not_resolve,
    suite::rotate_allows_one_child_and_copies_the_family_facts,
    suite::change_password_keeps_one_family,
    suite::anonymise_user_keeps_usage_history,
    suite::waitlist_decides_once_and_inserts_the_invite,
    suite::email_tokens_are_single_use_and_superseded,
    suite::device_codes_move_through_their_states,
    suite::models_and_aliases_share_one_namespace,
    suite::sync_config_upserts_by_name_and_drops_missing_models,
    suite::plans_are_seeded_and_protected,
    suite::pages_are_newest_first_and_prefixes_unique,
    suite::usage_aggregates_by_utc_day,
    suite::flag_overrides_return_the_previous_value,
);
