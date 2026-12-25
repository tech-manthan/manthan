//! Constraints that no repository call can reach, checked with raw SQL on the real tables.

use manthan_protocol::manthan::flags::RuleMatch;
use pretty_assertions::assert_eq;

use super::suite::{T0, new_device, new_invite, new_session, new_usage, user};
use crate::pool::Pool;
use crate::testing::execute_sql as raw;
use crate::{Database, FlagRulePatch, NewFlagRule, NewUsageEvent, RepoError};

/// CHECK constraints refuse out-of-range values: negative counters, text in number and
/// bool columns, expiry before creation and the other gaps the schema closes.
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

/// Usage and invite history are kept: a user with usage cannot be hard-deleted (erasure
/// anonymises instead).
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

/// A hand edit or a newer version can leave JSON this version does not read.
pub async fn unreadable_flag_rows_are_reported_and_can_be_repaired(db: &Database) {
    let flags = db.repos().flags;
    for key in ["a", "b", "c"] {
        let value = serde_json::json!(1);
        flags.set_override(key, &value, "", None, T0).await.unwrap();
    }
    let mut rules = Vec::new();
    for priority in 1..=3 {
        let new = NewFlagRule {
            id: uuid::Uuid::now_v7(),
            flag_key: "a".to_owned(),
            priority,
            condition: RuleMatch {
                percent: Some(1),
                ..RuleMatch::default()
            },
            value: serde_json::json!(priority),
            enabled: true,
            description: String::new(),
            created_by: None,
            created_at: T0,
        };
        rules.push(flags.create_rule(new).await.unwrap().id);
    }
    for sql in [
        "UPDATE flag_overrides SET value_json = '{hunter2' WHERE flag_key <> 'c'",
        "UPDATE flag_rules SET match_json = '{\"percent\":\"hunter2\"}' WHERE priority = 1",
        "UPDATE flag_rules SET value_json = 'hunter2' WHERE priority = 2",
    ] {
        assert!(raw(db, sql).await.unwrap() > 0);
    }
    let overrides = flags.overrides().await.unwrap();
    assert_eq!(overrides.rows.len(), 1);
    let keys: Vec<_> = overrides.skipped.iter().map(|s| &*s.flag_key).collect();
    assert_eq!(keys, ["a", "b"]);
    let found = flags.rules().await.unwrap();
    assert_eq!((found.rows.len(), found.rows[0].id), (1, rules[2]));
    let skipped: Vec<_> = found.skipped.iter().map(|s| (s.table, &*s.id)).collect();
    let ids = [rules[0].to_string(), rules[1].to_string()];
    assert_eq!(
        skipped,
        [("flag_rules", &*ids[0]), ("flag_rules", &*ids[1])]
    );
    let text = format!("{overrides:?} {found:?}");
    assert!(!text.contains("hunter2"), "{text}");
    assert!(text.contains("column match_json"), "{text}");

    // The old value cannot be shown, but it can be replaced and removed.
    let value = serde_json::json!(2);
    let old = flags.set_override("a", &value, "", None, T0).await.unwrap();
    assert_eq!(old, Some(serde_json::Value::Null));
    let old = flags.clear_override("b").await.unwrap();
    assert_eq!(old, Some(serde_json::Value::Null));
    let unrelated = flags
        .update_rule(rules[0], FlagRulePatch::default(), T0)
        .await;
    assert!(matches!(unrelated, Err(RepoError::Database(_))));
    let repair = FlagRulePatch {
        condition: Some(RuleMatch::default()),
        ..FlagRulePatch::default()
    };
    flags.update_rule(rules[0], repair, T0).await.unwrap();
    let old = flags.delete_rule(rules[1]).await.unwrap();
    assert_eq!((old.priority, old.value), (2, serde_json::Value::Null));
    assert_eq!(flags.overrides().await.unwrap().skipped, []);
    assert_eq!(flags.rules().await.unwrap().skipped, []);
}
