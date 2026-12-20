//! Rows in the real flag tables that do not decode.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use manthan_config::{DatabaseConfig, Secret};
use manthan_db::testing::execute_sql;
use manthan_db::{Database, FlagRepo, NewFlagRule};
use manthan_flags::{EvalContext, FlagAdmin, FlagService, FlagServiceOptions, FlagsExt};
use manthan_protocol::manthan::Role;
use manthan_protocol::manthan::flags::RuleMatch;
use manthan_protocol::time::UnixMillis;
use pretty_assertions::assert_eq;
use serde_json::{Value, json};
use uuid::Uuid;

const ANYONE: EvalContext = EvalContext {
    user_id: None,
    role: None,
    plan: None,
};

fn admin() -> EvalContext {
    EvalContext {
        role: Some(Role::Admin),
        ..ANYONE
    }
}

async fn database() -> (Database, Arc<dyn FlagRepo>) {
    let config = DatabaseConfig {
        url: Secret::new("sqlite::memory:".to_owned()),
        ..DatabaseConfig::default()
    };
    let db = Database::connect(&config).await.unwrap();
    db.migrate().await.unwrap();
    let flags = db.repos().flags;
    for (key, value) in [
        ("limits.max_images", json!(2)),
        ("limits.max_tools", json!(7)),
    ] {
        let now = UnixMillis(1);
        flags
            .set_override(key, &value, "", None, now)
            .await
            .unwrap();
    }
    rule(&*flags, 1, json!(1)).await;
    rule(&*flags, 2, json!(3)).await;
    (db, flags)
}

/// A rule of `limits.max_images` for admins.
async fn rule(flags: &dyn FlagRepo, priority: i32, value: Value) -> Uuid {
    let new = NewFlagRule {
        id: Uuid::now_v7(),
        flag_key: "limits.max_images".into(),
        priority,
        condition: RuleMatch {
            roles: Some(vec![Role::Admin]),
            ..RuleMatch::default()
        },
        value,
        enabled: true,
        description: String::new(),
        created_by: None,
        created_at: UnixMillis(1),
    };
    flags.create_rule(new).await.unwrap().id
}

async fn start(flags: &Arc<dyn FlagRepo>) -> Arc<FlagService> {
    let options = FlagServiceOptions {
        file: None,
        env: BTreeMap::new(),
        models: Vec::new(),
        turnstile_configured: false,
        poll_interval: Duration::ZERO,
    };
    FlagService::start(flags.clone(), options).await.unwrap()
}

#[tokio::test]
async fn an_undecodable_row_is_skipped_at_start() {
    let (db, repo) = database().await;
    for sql in [
        "UPDATE flag_overrides SET value_json = '{hunter2' WHERE flag_key = 'limits.max_images'",
        "UPDATE flag_rules SET match_json = '{\"team\":\"hunter2\"}' WHERE priority = 1",
    ] {
        assert_eq!(execute_sql(&db, sql).await.unwrap(), 1);
    }
    let flags = start(&repo).await;
    // As if the two rows were not there: the other override and the other rule still apply.
    assert_eq!(flags.limits_max_images(&ANYONE), 4);
    assert_eq!(flags.limits_max_images(&admin()), 3);
    assert_eq!(flags.limits_max_tools(&ANYONE), 7);
    let skipped = flags.skipped_rows();
    let tables: Vec<_> = skipped.iter().map(|s| s.table).collect();
    assert_eq!(tables, ["flag_overrides", "flag_rules"]);
    assert!(!format!("{skipped:?}").contains("hunter2"));
}

#[tokio::test]
async fn a_row_that_breaks_later_does_not_freeze_the_others() {
    let (db, repo) = database().await;
    let flags = start(&repo).await;
    execute_sql(
        &db,
        "UPDATE flag_overrides SET value_json = '{hunter2' WHERE flag_key = 'limits.max_images'",
    )
    .await
    .unwrap();
    execute_sql(
        &db,
        "UPDATE flag_rules SET value_json = '{hunter2' WHERE priority = 1",
    )
    .await
    .unwrap();
    repo.set_override("limits.max_tools", &json!(8), "", None, UnixMillis(2))
        .await
        .unwrap();
    flags.refresh().await.unwrap();
    assert_eq!(flags.limits_max_tools(&ANYONE), 8);
    // What the broken rows said before stays: dropping them could loosen a limit.
    assert_eq!(flags.limits_max_images(&ANYONE), 2);
    assert_eq!(flags.limits_max_images(&admin()), 1);
    assert_eq!(flags.skipped_rows().len(), 2);

    let key = "limits.max_images";
    let now = UnixMillis(3);
    repo.set_override(key, &json!(5), "", None, now)
        .await
        .unwrap();
    let broken = Uuid::parse_str(&flags.skipped_rows()[1].id).unwrap();
    repo.delete_rule(broken).await.unwrap();
    flags.refresh().await.unwrap();
    assert_eq!(flags.limits_max_images(&ANYONE), 5);
    assert_eq!(flags.limits_max_images(&admin()), 3);
    assert_eq!(flags.skipped_rows(), []);
}
