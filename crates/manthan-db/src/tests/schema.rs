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

/// The organisation, sign-in, chat and cluster tables keep their rules on both engines:
/// isolation keys (a team member must be an org member, a message's parent is in the same
/// conversation), single owners of secrets, and the same range checks as the older tables.
pub async fn org_identity_and_chat_tables_keep_their_rules(db: &Database) {
    let r = db.repos();
    user(&r, "a@x").await;
    user(&r, "b@x").await;
    let ok = [
        "INSERT INTO organizations (id, slug, display_name, created_at, updated_at) VALUES ('o1', 'acme', 'Acme', 1, 1)",
        "INSERT INTO organizations (id, slug, display_name, created_at, updated_at) VALUES ('o2', 'beta', 'Beta', 1, 1)",
        "INSERT INTO org_memberships (id, org_id, user_id, role, created_at, updated_at) SELECT 'm1', 'o1', id, 'owner', 1, 1 FROM users ORDER BY id LIMIT 1",
        "INSERT INTO teams (id, org_id, slug, display_name, created_at, updated_at) VALUES ('t1', 'o1', 'core', 'Core', 1, 1)",
        "INSERT INTO team_memberships (team_id, org_id, user_id, created_at) SELECT 't1', 'o1', id, 1 FROM users ORDER BY id LIMIT 1",
        "INSERT INTO identity_providers (id, slug, kind, display_name, source, created_at, updated_at) VALUES ('p1', 'corp', 'oidc', 'Corp', 'admin', 1, 1)",
        "INSERT INTO user_identities (id, user_id, provider_id, subject, created_at) SELECT 'i1', id, 'p1', 'sub-1', 1 FROM users ORDER BY id LIMIT 1",
        "INSERT INTO conversations (id, user_id, created_at, updated_at) SELECT 'c1', id, 1, 1 FROM users ORDER BY id LIMIT 1",
        "INSERT INTO conversations (id, user_id, created_at, updated_at) SELECT 'c2', id, 1, 1 FROM users ORDER BY id LIMIT 1",
        "INSERT INTO messages (id, conversation_id, role, created_at) VALUES ('m-a', 'c1', 'user', 1)",
        "INSERT INTO messages (id, conversation_id, parent_id, role, created_at) VALUES ('m-b', 'c1', 'm-a', 'assistant', 2)",
        "INSERT INTO messages (id, conversation_id, parent_id, role, created_at) VALUES ('m-c', 'c1', 'm-a', 'assistant', 3)",
        "INSERT INTO leader_leases (name, holder, lease_until, acquired_at) VALUES ('retention', 'r1', 10, 1)",
    ];
    for sql in ok {
        raw(db, sql).await.unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
    for sql in [
        // The second user is not a member of o1, so cannot join its team.
        "INSERT INTO team_memberships (team_id, org_id, user_id, created_at) SELECT 't1', 'o1', id, 1 FROM users ORDER BY id DESC LIMIT 1",
        // A team of o1 cannot be joined through o2.
        "INSERT INTO team_memberships (team_id, org_id, user_id, created_at) SELECT 't1', 'o2', id, 1 FROM users ORDER BY id LIMIT 1",
        // A parent in another conversation.
        "INSERT INTO messages (id, conversation_id, parent_id, role, created_at) VALUES ('m-x', 'c2', 'm-a', 'user', 4)",
        "INSERT INTO organizations (id, slug, display_name, created_at, updated_at) VALUES ('o3', 'acme', 'Again', 1, 1)",
        "INSERT INTO organizations (id, slug, display_name, created_at, updated_at) VALUES ('o4', 'Upper', 'U', 1, 1)",
        "INSERT INTO user_identities (id, user_id, provider_id, subject, created_at) SELECT 'i2', id, 'p1', 'sub-1', 1 FROM users ORDER BY id DESC LIMIT 1",
        "UPDATE org_memberships SET role = 'superuser'",
        "UPDATE organizations SET budget_alert_percent = 0",
        "UPDATE organizations SET require_mfa = 'perhaps'",
        "UPDATE plans SET tokens_per_month = -1",
        "UPDATE identity_providers SET source = 'config', secret_sealed = 'x'",
        "UPDATE messages SET content = 'hello'",
        "UPDATE messages SET status = 'done'",
        "UPDATE leader_leases SET lease_until = 'later'",
        "INSERT INTO share_links (id, conversation_id, created_by, visibility, token_hash, upto_message_id, created_at) SELECT 's1', 'c1', id, 'org', '0000000000000000000000000000000000000000000000000000000000000000', 'm-b', 1 FROM users ORDER BY id LIMIT 1",
        "INSERT INTO usage_events (id, request_id, user_id, model_name, requested_model, endpoint, stream, priority, status, created_at) SELECT 'u1', 'r', id, 'm', 'm', 'images', FALSE, 'interactive', 'ok', 1 FROM users ORDER BY id LIMIT 1",
    ] {
        assert!(raw(db, sql).await.is_err(), "accepted: {sql}");
    }
    // The rebuilt usage_events takes the new endpoints and the org.
    let rerank = "INSERT INTO usage_events (id, request_id, user_id, model_name, requested_model, endpoint, stream, priority, status, created_at, org_id) SELECT 'u2', 'r', id, 'm', 'm', 'rerank', FALSE, 'interactive', 'ok', 1, 'o1' FROM users ORDER BY id LIMIT 1";
    assert_eq!(raw(db, rerank).await.unwrap(), 1);
    // Leaving the org leaves its teams; deleting a conversation deletes its messages.
    raw(db, "DELETE FROM org_memberships").await.unwrap();
    assert_eq!(raw(db, "DELETE FROM team_memberships").await.unwrap(), 0);
    raw(db, "DELETE FROM conversations WHERE id = 'c1'")
        .await
        .unwrap();
    assert_eq!(raw(db, "DELETE FROM messages").await.unwrap(), 0);
}

/// The account-theme migration copies a choice saved with the chat settings into `users.theme`,
/// and refuses a value that is not a choice.
pub async fn the_chat_theme_moves_to_the_account(db: &Database) {
    const MIGRATION: &str = include_str!("../../migrations/0011_account_theme.sql");
    let copy = &MIGRATION[MIGRATION.find("UPDATE users").expect("the copy statement")..];
    let r = db.repos();
    let mut ids = Vec::new();
    for (n, settings) in [
        serde_json::json!({"theme": "dark", "default_model": "m"}),
        serde_json::json!({"default_model": "m", "theme": "system"}),
        serde_json::json!({"theme": "purple"}),
        serde_json::json!({}),
    ]
    .into_iter()
    .enumerate()
    {
        let id = user(&r, &format!("u{n}@x")).await;
        let mut row = r.chat.settings(id, T0).await.unwrap();
        row.settings = settings;
        r.chat.put_settings(row).await.unwrap();
        ids.push(id);
    }
    // One with a choice of its own already, and one without chat settings.
    r.users.set_theme(ids[3], "light").await.unwrap();
    let bare = user(&r, "bare@x").await;
    raw(db, copy).await.unwrap();
    let mut got = Vec::new();
    for id in ids.iter().chain([&bare]) {
        got.push(r.users.theme(*id).await.unwrap());
    }
    let want = [Some("dark"), Some("system"), None, Some("light"), None];
    assert_eq!(got, want.map(|t| t.map(str::to_owned)));
    assert!(raw(db, "UPDATE users SET theme = 'purple'").await.is_err());
    assert!(raw(db, "UPDATE users SET theme = 'Dark'").await.is_err());
    assert!(raw(db, "UPDATE users SET theme = NULL").await.is_ok());
}
