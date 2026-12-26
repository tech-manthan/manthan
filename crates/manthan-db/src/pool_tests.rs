use std::path::Path;

use manthan_config::{DatabaseConfig, Secret};
use pretty_assertions::assert_eq;

use super::*;

fn config(url: String) -> DatabaseConfig {
    DatabaseConfig {
        url: Secret::new(url),
        ..DatabaseConfig::default()
    }
}

fn file_config(path: &Path) -> DatabaseConfig {
    config(format!("sqlite://{}?mode=rwc", path.display()))
}

#[tokio::test]
async fn migrations_are_pending_once_and_the_check_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::connect(&file_config(&dir.path().join("m.db")))
        .await
        .unwrap();
    let all = [
        "0001_init",
        "0002_device_approving_family",
        "0003_model_downloads",
        "0004_orgs_identity_chat",
        "0005_usage_events_endpoints",
        "0007_org_membership_external_id",
        "0008_files_expiry_index",
        "0009_web_chat",
        "0010_leader_lease_terms",
        "0011_account_theme",
        "0012_usage_rejections",
        "0013_abuse_report_actions",
        "0014_mcp_connectors",
    ];
    assert_eq!(db.pending_migrations().await.unwrap(), all);
    assert_eq!(db.pending_migrations().await.unwrap(), all);
    assert_eq!(db.migrate().await.unwrap(), all);
    assert_eq!(db.pending_migrations().await.unwrap(), [""; 0]);
    assert_eq!(db.migrate().await.unwrap(), [""; 0]);

    let Pool::Sqlite(pool) = &db.pool else {
        unreachable!()
    };
    let change = |sql: &'static str| sqlx::query(sql).execute(pool);
    change("UPDATE _sqlx_migrations SET checksum = x'00'")
        .await
        .unwrap();
    let changed = db.pending_migrations().await.unwrap_err();
    assert!(matches!(
        changed,
        DbError::Migrate(MigrateError::VersionMismatch(1))
    ));
    change("DELETE FROM _sqlx_migrations WHERE version > 1")
        .await
        .unwrap();
    change("UPDATE _sqlx_migrations SET version = 9999")
        .await
        .unwrap();
    let newer = db.pending_migrations().await.unwrap_err();
    assert!(matches!(
        newer,
        DbError::Migrate(MigrateError::VersionMissing(9999))
    ));
}

#[tokio::test]
async fn sqlite_connections_use_wal_foreign_keys_and_the_busy_timeout() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::connect(&file_config(&dir.path().join("m.db")))
        .await
        .unwrap();
    let Pool::Sqlite(pool) = &db.pool else {
        unreachable!()
    };
    let wal: String = sqlx::query_scalar("PRAGMA journal_mode")
        .fetch_one(pool)
        .await
        .unwrap();
    let fk: i64 = sqlx::query_scalar("PRAGMA foreign_keys")
        .fetch_one(pool)
        .await
        .unwrap();
    let busy: i64 = sqlx::query_scalar("PRAGMA busy_timeout")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!((wal.as_str(), fk, busy), ("wal", 1, 5000));
}

#[tokio::test]
async fn unknown_scheme_is_refused_without_repeating_the_url() {
    let refused = Database::connect(&config("mysql://u:hunter2@h/db".to_owned())).await;
    let text = refused.unwrap_err().to_string();
    assert!(!text.contains("hunter2"), "{text}");
    let missing = Database::connect(&config("sqlite:///nonexistent/x.db?mode=rw".to_owned())).await;
    assert!(missing.is_err());
}

#[cfg(unix)]
mod permissions {
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    use pretty_assertions::assert_eq;

    use super::*;

    const CHILD_DIR: &str = "MANTHAN_DB_TEST_UMASK_DIR";

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn files(db: &Path) -> [PathBuf; 3] {
        ["", "-wal", "-shm"].map(|s| PathBuf::from(format!("{}{s}", db.display())))
    }

    /// T-DATA-01. The umask is per process and changing it needs unsafe code, so the test runs
    /// itself again under a shell that sets it.
    #[test]
    fn data_dir_and_db_files_are_owner_only() {
        for umask in ["000", "022", "777"] {
            let dir = tempfile::tempdir().unwrap();
            let status = std::process::Command::new("sh")
                .args(["-c", "umask $1; shift; exec \"$@\"", "sh", umask])
                .arg(std::env::current_exe().unwrap())
                .args([
                    "--ignored",
                    "--exact",
                    "pool::tests::permissions::umask_child",
                ])
                .env(CHILD_DIR, dir.path())
                .stdout(std::process::Stdio::null())
                .status()
                .unwrap();
            assert!(status.success(), "umask {umask}");
        }
    }

    #[tokio::test]
    #[ignore = "run by data_dir_and_db_files_are_owner_only"]
    async fn umask_child() {
        let Some(dir) = std::env::var_os(CHILD_DIR) else {
            return;
        };
        let dir = PathBuf::from(dir).join("data");
        let umask_hides_dir = std::fs::create_dir(dir.with_file_name("probe")).is_ok()
            && mode(&dir.with_file_name("probe")) == 0;
        if umask_hides_dir {
            // umask 777 would make our own directory unusable; only the file modes matter there.
            std::fs::create_dir(&dir).unwrap();
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let path = dir.join("m.db");
        let db = Database::connect(&file_config(&path)).await.unwrap();
        db.migrate().await.unwrap();
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(files(&path).map(|f| mode(&f)), [0o600; 3]);
    }
}

/// T-DATA-01 on every OS: owner-only ACLs on Windows, modes on Unix.
#[tokio::test]
async fn db_files_are_private_and_loose_ones_from_an_older_run_are_tightened() {
    use std::path::PathBuf;
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let path = data.join("m.db");
    let first = Database::connect(&file_config(&path)).await.unwrap();
    first.migrate().await.unwrap();
    let files = ["", "-wal", "-shm"].map(|s| PathBuf::from(format!("{}{s}", path.display())));
    assert!(
        manthan_os::fs::is_private(&data).unwrap(),
        "{:?}",
        manthan_os::fs::access(&data)
    );
    for file in &files {
        assert!(
            manthan_os::fs::is_private(file).unwrap(),
            "{}",
            file.display()
        );
        manthan_os::fs::testing::loosen(file).unwrap();
        assert!(!manthan_os::fs::is_private(file).unwrap());
    }
    let _second = Database::connect(&file_config(&path)).await.unwrap();
    for file in &files {
        assert!(
            manthan_os::fs::is_private(file).unwrap(),
            "{}",
            file.display()
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(files.each_ref().map(|f| mode(f)), [0o600; 3]);
    }
}
