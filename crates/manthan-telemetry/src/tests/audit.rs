use std::net::IpAddr;

use manthan_config::{DatabaseConfig, Secret};
use manthan_db::{
    AuditQuery, AuditRow, Database, NewFlagRule, Page, PageReq, Repos, testing::MemoryDb,
};
use manthan_protocol::ids::{RequestId, RuleId, UserId};
use manthan_protocol::time::{FakeClock, UnixMillis};
use pretty_assertions::assert_eq;

use super::*;

const NOW: UnixMillis = UnixMillis(1_800_000_000_000);

/// The real repositories on an in-memory database.
async fn sqlite() -> Repos {
    let config = DatabaseConfig {
        url: Secret::new("sqlite::memory:".to_owned()),
        ..DatabaseConfig::default()
    };
    let db = Database::connect(&config).await.unwrap();
    db.migrate().await.unwrap();
    db.repos()
}

fn sink(repo: Arc<dyn AuditRepo>) -> (DbAuditSink, Arc<Metrics>) {
    let metrics = Arc::new(Metrics::new([]));
    let clock = Arc::new(FakeClock::new(NOW));
    (DbAuditSink::new(repo, clock, metrics.clone()), metrics)
}

async fn entries(repos: &Repos, action: &str) -> Vec<AuditRow> {
    let query = AuditQuery {
        action_prefix: Some(action.to_owned()),
        ..AuditQuery::default()
    };
    let page = PageReq {
        limit: 100,
        after: None,
    };
    repos.audit.list(query, page).await.unwrap().items
}

fn login_failure(email: Option<&str>, reason: &str) -> AuditEvent {
    AuditEvent {
        actor: Actor::Anonymous,
        action: "auth.login.failure",
        target_kind: "user",
        target_id: String::new(),
        outcome: Outcome::Failure,
        ip: Some("203.0.113.7".parse::<IpAddr>().unwrap()),
        user_agent: Some("curl/8".to_owned()),
        request_id: Some(RequestId::new_v7()),
        details: json!({ "email": email, "reason": reason }),
    }
}

/// T-AUTH-01, the writing half: failures are stored as given. That the login flow passes `null`
/// for unknown addresses is up to `manthan-auth` (1.C).
#[tokio::test]
async fn auth_login_failures_are_audited() {
    let repos = sqlite().await;
    let (sink, _) = sink(repos.audit.clone());
    let known = login_failure(Some("a@x.test"), "password");
    let unknown = login_failure(None, "unknown");
    sink.record(known.clone()).await.unwrap();
    sink.record(unknown).await.unwrap();

    let mut rows = entries(&repos, "auth.login.failure").await;
    rows.sort_by_key(|row| row.id);
    let [first, second] = &rows[..] else {
        panic!("{rows:?}")
    };
    assert_eq!(
        *first,
        NewAuditRow {
            id: first.id,
            occurred_at: NOW,
            actor: Actor::Anonymous,
            action: "auth.login.failure".to_owned(),
            target_kind: "user".to_owned(),
            target_id: String::new(),
            outcome: Outcome::Failure,
            ip: "203.0.113.7".to_owned(),
            user_agent: "curl/8".to_owned(),
            request_id: known.request_id.unwrap().to_string(),
            details: json!({"email": "a@x.test", "reason": "password"}),
        }
    );
    assert_eq!(second.details, json!({"email": null, "reason": "unknown"}));
}

/// T-PRIV-02: a rule that logs the prompts of one user leaves an entry with old and new value.
#[tokio::test]
async fn enabling_log_prompts_is_audited() {
    let repos = sqlite().await;
    let (sink, _) = sink(repos.audit.clone());
    let (admin, rule) = (Uuid::now_v7(), Uuid::now_v7());
    let target: UserId = UserId::new_v7();
    let condition = RuleMatch {
        users: Some(vec![target]),
        ..RuleMatch::default()
    };
    let rule = repos
        .flags
        .create_rule(NewFlagRule {
            id: rule,
            flag_key: "privacy.log_prompts".to_owned(),
            priority: 100,
            condition: condition.clone(),
            value: json!(true),
            enabled: true,
            description: String::new(),
            created_by: None,
            created_at: NOW,
        })
        .await
        .unwrap();
    let rule_id = RuleId::from_uuid(rule.id).to_string();
    let change = FlagChange {
        action: "flag.rule.create",
        key: &rule.flag_key,
        rule: Some((&rule_id, &rule.condition)),
        old: &json!(false),
        new: &rule.value,
    };
    sink.record(AuditEvent::flag_change(Actor::User(admin), &change))
        .await
        .unwrap();

    let rows = entries(&repos, "flag.").await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].action, "flag.rule.create");
    assert_eq!(rows[0].actor, Actor::User(admin));
    assert_eq!(
        (rows[0].target_kind.as_str(), rows[0].target_id.as_str()),
        ("flag", "privacy.log_prompts")
    );
    assert_eq!(
        rows[0].details,
        json!({
            "old": false,
            "new": true,
            "rule_id": rule_id,
            "match": {"users": [target.to_string()]},
        })
    );
}

#[tokio::test]
async fn entries_never_hold_secrets() {
    let repos = MemoryDb::repos();
    let (sink, _) = sink(repos.audit.clone());
    sink.record(AuditEvent {
        action: "api_key.create",
        target_id: "mk_live_SENTINEL".to_owned(),
        user_agent: Some(format!("x\r\n token=SENTINEL {}", "y".repeat(2000))),
        details: json!({
            "name": "laptop",
            "key": "mk_live_SENTINEL",
            "invite_code": "SENTINEL",
            "before": {"password": "SENTINEL", "prompt": "SENTINEL"},
        }),
        ..login_failure(None, "")
    })
    .await
    .unwrap();
    let rows = entries(&repos, "api_key.create").await;
    let text = format!("{rows:?}");
    assert!(!text.contains("SENTINEL"), "{text}");
    assert_eq!(rows[0].details["name"], "laptop");
    assert!(rows[0].user_agent.len() <= MAX_USER_AGENT + 10);
    assert!(!rows[0].user_agent.contains('\n'));
}

struct Down;

#[async_trait]
impl AuditRepo for Down {
    async fn insert(&self, _: NewAuditRow) -> Result<(), RepoError> {
        Err(RepoError::Database("disk full".to_owned()))
    }
    async fn list(&self, _: AuditQuery, _: PageReq) -> Result<Page<AuditRow>, RepoError> {
        unreachable!()
    }
    async fn delete_before(&self, _: UnixMillis) -> Result<u64, RepoError> {
        unreachable!()
    }
}

#[tokio::test]
async fn a_lost_entry_is_an_error_and_is_counted() {
    let (sink, metrics) = sink(Arc::new(Down));
    let result = sink.record(login_failure(None, "unknown")).await;
    assert!(matches!(result, Err(RepoError::Database(_))), "{result:?}");
    assert!(metrics.render().contains("manthan_audit_failures_total 1"));
}

/// The list in api.md § Audit actions is the contract.
#[test]
fn actions_match_the_spec() {
    let spec = include_str!("../../../../docs/specs/api.md");
    let section = spec.split_once("\n## Audit actions\n").unwrap().1;
    let list = section.trim_start().lines().next().unwrap();
    let names: Vec<&str> = list.split('`').skip(1).step_by(2).collect();
    assert_eq!(names, AUDIT_ACTIONS);
}

/// Erasure (`POST /admin/users/{user_id}/anonymise`) has its own action (request 82).
#[test]
fn anonymise_is_in_the_catalogue_after_delete() {
    let at = |name: &str| AUDIT_ACTIONS.iter().position(|a| *a == name);
    assert_eq!(at("user.anonymise"), at("user.delete").map(|i| i + 1));
}
