//! Moving a server from SQLite to PostgreSQL with `db copy`, end to end: a server on SQLite gets
//! an account, an API key, a flag override and a chat; after the copy the same server on
//! PostgreSQL signs the account in with the same password, accepts the same key and shows the
//! same flag and chat.
//!
//! Needs the feature `pg-tests` and a Postgres server in `MANTHAN_TEST_POSTGRES_URL` (a role
//! that may create databases; a new database is made and dropped). `just test-pg` runs it.

#[path = "server/common.rs"]
mod common;

use common::*;
use manthan_protocol::manthan::Role;
use reqwest::Method;
use serde_json::json;
use sqlx::Connection as _;

async fn pg_admin(server: &sqlx::postgres::PgConnectOptions, sql: String) {
    let mut admin = sqlx::PgConnection::connect_with(server).await.unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
        .execute(&mut admin)
        .await
        .unwrap();
    admin.close().await.unwrap();
}

/// Replaces the SQLite `database.url` line of the config with `url_file`.
fn use_url_file(config: &std::path::Path, url_file: &std::path::Path) {
    let toml = std::fs::read_to_string(config).unwrap();
    let start_at = toml.find("url = \"sqlite:").unwrap();
    let end_at = start_at + toml[start_at..].find('\n').unwrap();
    let path = url_file.display().to_string().replace('\\', "/");
    let toml = format!(
        "{}url_file = \"{path}\"{}",
        &toml[..start_at],
        &toml[end_at..]
    );
    std::fs::write(config, toml).unwrap();
}

#[tokio::test]
async fn a_server_moved_to_postgres_keeps_its_accounts_keys_flags_and_chats() {
    let (tmp, loaded) = config("");
    let file = tmp.path().join("manthan.toml");
    let running = start(loaded).await;
    user(&running, "boss@example.test", Role::Admin).await;
    let token = login(&running, "boss@example.test").await;
    let (status, created) = call(
        &running,
        Method::POST,
        "/v1/me/api-keys",
        &token,
        Some(json!({"name": "cli"})),
    )
    .await;
    assert_eq!(status, 201, "{created}");
    let key = created["key"].as_str().unwrap().to_owned();
    let path = "/admin/flags/features.web_chat_ui/override";
    let body = json!({"value": true, "note": "before the move"});
    let (status, answer) = call(&running, Method::PUT, path, &token, Some(body)).await;
    assert_eq!(status, 200, "{answer}");
    let body = json!({"title": "before the move"});
    let (status, chat) = call(
        &running,
        Method::POST,
        "/v1/conversations",
        &token,
        Some(body),
    )
    .await;
    assert!(status == 200 || status == 201, "{status} {chat}");
    let chat_id = chat["id"].as_str().unwrap().to_owned();
    running.shutdown().await;

    // A new database, its URL in a private file.
    let server_url = std::env::var("MANTHAN_TEST_POSTGRES_URL")
        .expect("feature pg-tests needs MANTHAN_TEST_POSTGRES_URL");
    let server: sqlx::postgres::PgConnectOptions = server_url.parse().unwrap();
    let name = format!("manthan_move_{}", uuid::Uuid::now_v7().simple());
    pg_admin(&server, format!("CREATE DATABASE {name}")).await;
    let url = sqlx::ConnectOptions::to_url_lossy(&server.clone().database(&name)).to_string();
    let url_file = tmp.path().join("database-url");
    std::fs::write(&url_file, format!("{url}\n")).unwrap();

    // The source is the configured database.
    let configured = reload(&file).config.database.url;
    let args = |dry_run| manthan_server::cli::DbCopyArgs {
        from: None,
        from_file: None,
        to: None,
        to_file: Some(url_file.clone()),
        dry_run,
        batch_rows: 2,
    };
    let mut out = Vec::new();
    manthan_server::commands::db_copy(&args(true), Some(configured.clone()), &mut out)
        .await
        .unwrap();
    let dry = String::from_utf8(out).unwrap();
    assert!(dry.contains("nothing was written"), "{dry}");
    let mut out = Vec::new();
    manthan_server::commands::db_copy(&args(false), Some(configured), &mut out)
        .await
        .unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(
        text.contains("every row count and checksum matches"),
        "{text}"
    );
    assert!(!text.contains(&url) && !text.contains(&name), "{text}");
    let users = text.lines().find(|l| l.starts_with("users ")).unwrap();
    assert!(users.ends_with(" same"), "{users}");

    // The same config, now on PostgreSQL.
    use_url_file(&file, &url_file);
    let loaded = reload(&file);
    assert!(loaded.config.database.url.expose().starts_with("postgres"));
    let running = start(loaded).await;
    let token = login(&running, "boss@example.test").await;
    let (status, _) = call(&running, Method::GET, "/v1/models", &key, None).await;
    assert_eq!(status, 200);
    let (status, flag) = call(
        &running,
        Method::GET,
        "/admin/flags/features.web_chat_ui",
        &token,
        None,
    )
    .await;
    assert_eq!(status, 200, "{flag}");
    assert_eq!(flag["value"], json!(true), "{flag}");
    let (status, chats) = call(&running, Method::GET, "/v1/conversations", &token, None).await;
    assert_eq!(status, 200, "{chats}");
    assert_eq!(
        chats["data"][0]["id"].as_str(),
        Some(chat_id.as_str()),
        "{chats}"
    );
    running.shutdown().await;
    pg_admin(&server, format!("DROP DATABASE {name} WITH (FORCE)")).await;
}
