//! The SQLite-to-PostgreSQL copy: a SQLite file with rows in every table, the plan derived from
//! its schema, the refusals before the target is touched, and (feature `pg-tests`) the copy
//! itself, checked with the normal repositories on the target.

use pretty_assertions::assert_eq;
use sqlx::{AssertSqlSafe, Connection as _};

use super::Target;
use crate::copy::{CopyError, CopyOptions, read_schema, sqlite_sum};
use crate::pool::Pool;

/// The users, sessions, conversations and messages the fixture makes, by its `U(n)` numbers.
fn id(n: u32) -> uuid::Uuid {
    uuid::Uuid::parse_str(&format!("00000000-0000-7000-8000-{n:012}")).unwrap()
}

fn fixture_sql() -> String {
    let mut sql = include_str!("copy_fixture.sql").replace("$T", "1800000000000");
    for n in (0..100).rev() {
        sql = sql.replace(&format!("U({n})"), &format!("'{}'", id(n)));
        sql = sql.replace(&format!("H({n})"), &format!("'{n:064x}'"));
    }
    sql
}

/// A migrated SQLite file with the fixture's rows, closed. Returns its folder and URL.
async fn source() -> (tempfile::TempDir, String) {
    let mut target = Target::sqlite_file().await;
    let Pool::Sqlite(pool) = &target.db.pool else {
        unreachable!("a SQLite file")
    };
    sqlx::raw_sql(AssertSqlSafe(fixture_sql()))
        .execute(pool)
        .await
        .unwrap();
    let url = format!(
        "sqlite://{}",
        pool.connect_options().get_filename().display()
    );
    target.db.close().await;
    (target.dir.take().unwrap(), url)
}

async fn open(url: &str) -> sqlx::SqliteConnection {
    let options: sqlx::sqlite::SqliteConnectOptions = url.parse().unwrap();
    sqlx::SqliteConnection::connect_with(&options)
        .await
        .unwrap()
}

/// A migration that adds a table must add its rows here too, or this fails: so the copy tests
/// always cover every table.
#[tokio::test]
async fn the_fixture_fills_every_table_and_the_plan_puts_parents_first() {
    let (_dir, url) = source().await;
    let mut conn = open(&url).await;
    let tables = read_schema(&mut conn).await.unwrap();
    let all: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite%' \
         AND name <> '_sqlx_migrations' ORDER BY name",
    )
    .fetch_all(&mut conn)
    .await
    .unwrap();
    let mut planned: Vec<String> = tables.iter().map(|t| t.name.clone()).collect();
    planned.sort();
    assert_eq!(planned, all);
    let mut empty = Vec::new();
    for (i, table) in tables.iter().enumerate() {
        for parent in &table.parents {
            let at = tables.iter().position(|t| &t.name == parent).unwrap();
            assert!(
                at < i,
                "{} is copied before its parent {parent}",
                table.name
            );
        }
        if sqlite_sum(&mut conn, table).await.unwrap().0 == 0 {
            empty.push(table.name.clone());
        }
    }
    assert_eq!(
        empty, [""; 0],
        "the copy fixture has no rows in these tables"
    );
    let mut own: Vec<_> = tables
        .iter()
        .filter(|t| t.self_ref.is_some())
        .map(|t| t.name.as_str())
        .collect();
    own.sort_unstable();
    assert_eq!(own, ["messages", "sessions", "stored_responses", "users"]);
    conn.close().await.unwrap();
}

/// Nothing reaches the target unless the source is SQLite, exists, is up to date and is not
/// being written.
#[tokio::test]
async fn the_source_is_checked_before_the_target() {
    let (dir, url) = source().await;
    // Nothing listens here: each refusal below comes before the target is opened.
    let nowhere = "postgres://manthan@127.0.0.1:1/none";
    let copy = |from: String, to: &'static str| async move {
        crate::copy_sqlite_to_postgres(&from, to, CopyOptions::default()).await
    };
    let got = copy("postgres://a@b/c".to_owned(), nowhere).await;
    assert!(matches!(got, Err(CopyError::SourceNotSqlite)), "{got:?}");
    let got = copy(url.clone(), "sqlite://x.db").await;
    assert!(matches!(got, Err(CopyError::TargetNotPostgres)), "{got:?}");
    let missing = dir.path().join("missing.db").display().to_string();
    let got = copy(missing.clone(), nowhere).await;
    assert!(
        matches!(got, Err(CopyError::SourceMissing(ref p)) if *p == missing),
        "{got:?}"
    );
    assert!(!dir.path().join("missing.db").exists());

    // A writer holds the lock.
    let mut writer = open(&url).await;
    sqlx::raw_sql("BEGIN IMMEDIATE")
        .execute(&mut writer)
        .await
        .unwrap();
    let got = copy(url.clone(), nowhere).await;
    assert!(matches!(got, Err(CopyError::SourceBusy)), "{got:?}");
    sqlx::raw_sql("ROLLBACK")
        .execute(&mut writer)
        .await
        .unwrap();

    // Past the checks, a plain path works the same as the URL: it fails only at the target.
    let path = url.trim_start_matches("sqlite://").to_owned();
    let got = copy(path, nowhere).await;
    assert!(matches!(got, Err(CopyError::Db(_))), "{got:?}");

    // One migration missing.
    sqlx::raw_sql(
        "DELETE FROM _sqlx_migrations WHERE version = (SELECT MAX(version) FROM _sqlx_migrations)",
    )
    .execute(&mut writer)
    .await
    .unwrap();
    let got = copy(url.clone(), nowhere).await;
    assert!(
        matches!(got, Err(CopyError::SourcePending { count: 1, .. })),
        "{got:?}"
    );
    writer.close().await.unwrap();
}

#[cfg(feature = "pg-tests")]
mod postgres {
    use manthan_config::{DatabaseConfig, Secret};
    use pretty_assertions::{assert_eq, assert_ne};

    use super::{id, source};
    use crate::chat::{ConversationFilter, Reader};
    use crate::copy::{CopyError, CopyOptions};
    use crate::tests::pg_admin;
    use crate::tests::suite::FIRST;
    use crate::{Database, copy_sqlite_to_postgres};

    /// A new, empty database on the test server; dropped by [`Empty::drop_it`].
    struct Empty {
        server: sqlx::postgres::PgConnectOptions,
        name: String,
        url: String,
    }

    impl Empty {
        async fn new() -> Self {
            let url = std::env::var("MANTHAN_TEST_POSTGRES_URL")
                .expect("feature pg-tests needs MANTHAN_TEST_POSTGRES_URL");
            let server: sqlx::postgres::PgConnectOptions = url.parse().unwrap();
            let name = format!("manthan_copy_{}", uuid::Uuid::now_v7().simple());
            pg_admin(&server, format!("CREATE DATABASE {name}")).await;
            let url = sqlx::ConnectOptions::to_url_lossy(&server.clone().database(&name));
            Self {
                server,
                name,
                url: url.to_string(),
            }
        }

        async fn db(&self) -> Database {
            let config = DatabaseConfig {
                url: Secret::new(self.url.clone()),
                ..DatabaseConfig::default()
            };
            Database::connect(&config).await.unwrap()
        }

        async fn drop_it(self) {
            pg_admin(
                &self.server,
                format!("DROP DATABASE {} WITH (FORCE)", self.name),
            )
            .await;
        }
    }

    async fn source_counts(url: &str) -> Vec<(String, u64)> {
        let mut conn = super::open(url).await;
        let tables = crate::copy::read_schema(&mut conn).await.unwrap();
        let mut out = Vec::new();
        for table in &tables {
            let (rows, _) = crate::copy::sqlite_sum(&mut conn, table).await.unwrap();
            out.push((table.name.clone(), rows));
        }
        out
    }

    /// One row per batch, so every reference to a parent crosses a statement, then the normal
    /// repositories read the copy: sign-in facts, keys, flags, chats, plans.
    #[tokio::test]
    async fn every_row_is_copied_and_the_repositories_read_it() {
        let (_dir, url) = source().await;
        let target = Empty::new().await;
        let options = CopyOptions {
            dry_run: false,
            batch_rows: 1,
        };
        let report = copy_sqlite_to_postgres(&url, &target.url, options)
            .await
            .unwrap();
        let counts: Vec<_> = report
            .tables
            .iter()
            .map(|t| (t.table.clone(), t.rows))
            .collect();
        assert_eq!(counts, source_counts(&url).await);
        assert!(report.tables.iter().all(|t| t.verified));
        assert!(!report.dry_run);
        assert_eq!(report.target_migrations.len(), report.source_migrations);
        assert_eq!(report.sequences_reset, 0);
        let users = report.tables.iter().find(|t| t.table == "users").unwrap();
        assert_eq!(users.rows, 6);

        let db = target.db().await;
        assert_eq!(db.pending_migrations().await.unwrap(), [""; 0]);
        let r = db.repos();
        let boss = r.users.get_by_email("boss@example.test").await.unwrap();
        assert_eq!(boss.id, id(9));
        assert_eq!(boss.display_name, "Bößé \"the boss\" O'Neil 🙂");
        let grandkid = r.users.get(id(1)).await.unwrap();
        assert_eq!(grandkid.display_name, "tab\tand\nnewline");
        assert_eq!(grandkid.invited_by, Some(id(2)));
        let hash = r.credentials.get_password_hash(id(9)).await.unwrap();
        assert!(hash.unwrap().starts_with("$argon2id$"));
        let key = r.api_keys.find_by_prefix("mk_abcdefghi").await.unwrap();
        assert_eq!((key.user_id, key.name.as_str()), (id(9), "key 'one'"));
        let overrides = r.flags.overrides().await.unwrap();
        assert_eq!(overrides.skipped, []);
        let values: Vec<_> = overrides
            .rows
            .iter()
            .map(|o| (o.flag_key.as_str(), o.value.clone()))
            .collect();
        assert_eq!(values, [("features.web_chat_ui", serde_json::json!(true))]);
        let rules = r.flags.rules().await.unwrap();
        assert_eq!((rules.rows.len(), rules.rows[0].priority), (1, i32::MIN));
        let chats = r
            .chat
            .list(Reader::Owner(id(9)), ConversationFilter::default(), FIRST)
            .await
            .unwrap();
        let titles: Vec<_> = chats.items.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(titles, ["Title 🙂"]);
        let free = r.plans.get_by_name("free").await.unwrap();
        assert_eq!(free.description, "changed \nby the admin");
        assert!(r.plans.get_by_name("team").await.is_ok());
        db.close().await;

        // A second copy into the same database is refused, and changes nothing.
        let again = copy_sqlite_to_postgres(&url, &target.url, CopyOptions::default()).await;
        assert!(
            matches!(again, Err(CopyError::TargetNotEmpty { .. })),
            "{again:?}"
        );
        target.drop_it().await;
    }

    /// `--dry-run` creates nothing; a database already migrated by `manthan-server migrate`
    /// (holding only the seeded plans) is a fine target; a foreign table is not.
    #[tokio::test]
    async fn a_dry_run_writes_nothing_and_a_migrated_target_is_accepted() {
        let (_dir, url) = source().await;
        let target = Empty::new().await;
        let dry = CopyOptions {
            dry_run: true,
            ..CopyOptions::default()
        };
        let report = copy_sqlite_to_postgres(&url, &target.url, dry)
            .await
            .unwrap();
        assert!(report.dry_run);
        assert!(report.tables.iter().all(|t| !t.verified));
        let counts: Vec<_> = report
            .tables
            .iter()
            .map(|t| (t.table.clone(), t.rows))
            .collect();
        assert_eq!(counts, source_counts(&url).await);
        assert_ne!(report.target_migrations, [""; 0]);
        let db = target.db().await;
        let pending = db.pending_migrations().await.unwrap();
        assert_eq!(pending, report.target_migrations, "the dry run migrated");

        db.migrate().await.unwrap();
        db.close().await;
        let report = copy_sqlite_to_postgres(&url, &target.url, CopyOptions::default())
            .await
            .unwrap();
        assert_eq!(report.target_migrations, [""; 0]);
        assert!(report.tables.iter().all(|t| t.verified));
        target.drop_it().await;

        let other = Empty::new().await;
        let db = other.db().await;
        crate::testing::execute_sql(&db, "CREATE TABLE notes (id TEXT PRIMARY KEY)")
            .await
            .unwrap();
        db.close().await;
        let got = copy_sqlite_to_postgres(&url, &other.url, CopyOptions::default()).await;
        assert!(
            matches!(got, Err(CopyError::TargetUnknownTable(ref t)) if t == "notes"),
            "{got:?}"
        );
        other.drop_it().await;
    }
}
