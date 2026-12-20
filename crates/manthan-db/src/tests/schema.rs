//! Constraints that no repository call can reach, checked with raw SQL on the real tables.

use pretty_assertions::assert_eq;

use super::suite::{T0, new_device, new_invite, new_session, new_usage, user};
use crate::pool::Pool;
use crate::{Database, NewUsageEvent};

async fn raw(db: &Database, sql: &'static str) -> Result<u64, sqlx::Error> {
    match &db.pool {
        Pool::Sqlite(p) => sqlx::query(sql).execute(p).await.map(|r| r.rows_affected()),
        Pool::Postgres(p) => sqlx::query(sql).execute(p).await.map(|r| r.rows_affected()),
    }
}

/// R2-1, R2-2, R2-6, R2-10.
pub async fn schema_rejects_out_of_range_values(db: &Database) {
    let r = db.repos();
    let id = user(&r, "a@x").await;
    r.sessions.create(new_session(id, 1), None).await.unwrap();
    r.invites.create(new_invite(1, 1)).await.unwrap();
    r.device_codes.create(new_device(1)).await.unwrap();
    r.usage.insert_batch(vec![new_usage(id, T0)]).await.unwrap();
    for sql in [
        "UPDATE usage_events SET prompt_tokens = -1",
        "UPDATE usage_events SET completion_tokens = -1",
        "UPDATE usage_events SET prompt_tokens = 4294967296",
        "UPDATE usage_events SET duration_ms = -1",
        "UPDATE sessions SET expires_at = 'never'",
        "UPDATE sessions SET revoked_at = 1",
        "UPDATE sessions SET token_hash = 'short'",
        "UPDATE plans SET rpm = -1",
        "UPDATE users SET email_normalized = 'A@x'",
        "UPDATE users SET email_normalized = ' a@x'",
        "UPDATE invites SET uses_count = 2",
        "UPDATE invites SET role = 'admin'",
        "UPDATE device_codes SET status = 'approved'",
        "UPDATE device_codes SET interval_secs = -5",
    ] {
        assert!(raw(db, sql).await.is_err(), "accepted: {sql}");
    }
    // The statements do reach a row.
    let valid = "UPDATE usage_events SET prompt_tokens = 4294967295";
    assert_eq!(raw(db, valid).await.unwrap(), 1);
}

/// R2-3.
pub async fn user_with_usage_cannot_be_hard_deleted(db: &Database) {
    let r = db.repos();
    let id = user(&r, "a@x").await;
    r.usage.insert_batch(vec![new_usage(id, T0)]).await.unwrap();
    assert!(raw(db, "DELETE FROM users").await.is_err());
    assert!(r.users.get(id).await.is_ok());
    raw(db, "DELETE FROM usage_events").await.unwrap();
    assert_eq!(raw(db, "DELETE FROM users").await.unwrap(), 1);
}

/// The quota counters are re-seeded from here after a restart (T-DATA-05).
pub async fn totals_survive_a_restart(db: &Database) {
    let id = user(&db.repos(), "a@x").await;
    let event = NewUsageEvent {
        prompt_tokens: 5,
        completion_tokens: 7,
        ..new_usage(id, T0)
    };
    db.repos().usage.insert_batch(vec![event]).await.unwrap();
    let url = match &db.pool {
        Pool::Sqlite(p) => format!("sqlite://{}", p.connect_options().get_filename().display()),
        Pool::Postgres(p) => {
            sqlx::ConnectOptions::to_url_lossy(p.connect_options().as_ref()).to_string()
        }
    };
    let config = manthan_config::DatabaseConfig {
        url: manthan_config::Secret::new(url),
        ..manthan_config::DatabaseConfig::default()
    };
    let again = Database::connect(&config).await.unwrap();
    assert_eq!(again.pending_migrations().await.unwrap(), [""; 0]);
    let totals = again.repos().usage.tokens_since(id, T0).await.unwrap();
    assert_eq!(totals.total_tokens, 12);
    again.close().await;
}
