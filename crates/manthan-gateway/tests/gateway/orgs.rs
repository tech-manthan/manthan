//! Organisations, members, teams, usage, SCIM tokens, model requests in an org, and the isolation
//! between two orgs.

// Each test walks one story from start to end.
#![allow(clippy::too_many_lines)]

use http::StatusCode;
use manthan_auth::UserAuth;
use manthan_auth::testing::{api_key, session, user};
use manthan_db::{NewUser, UsageEndpoint, UsageStatus};
use manthan_gateway::testing::{MODEL, TestApp};
use manthan_protocol::ids::{RequestId, UserId};
use manthan_protocol::manthan::{ApiKeyScope, Priority, Role, SignupSource};
use manthan_protocol::time::Clock as _;
use serde_json::{Value, json};

use crate::common::*;

/// An account in the database and a session bearer for it.
async fn person(app: &TestApp, bearer: &str, role: Role) -> UserAuth {
    let mut u = user(role);
    u.email = format!("{bearer}@example.test");
    let now = app.clock.now();
    let new = NewUser {
        id: u.id,
        email: u.email.clone(),
        email_normalized: u.email.clone(),
        display_name: bearer.to_owned(),
        role,
        plan_id: u.plan.plan_id,
        signup_source: SignupSource::Admin,
        invited_by: None,
        email_verified_at: Some(now),
        created_at: now,
    };
    app.state.repos.users.create(new, None, None).await.unwrap();
    app.auth.insert(bearer, session(u.clone(), now));
    u
}

async fn call(
    app: &TestApp,
    method: &str,
    path: &str,
    bearer: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let request = if let Some(body) = body {
        json_req(method, path, Some(bearer), &body)
    } else {
        let mut b = req(method, path).header("authorization", format!("Bearer {bearer}"));
        if method != "GET" {
            b = b.header("content-type", "application/json");
        }
        b.body(axum::body::Body::empty()).unwrap()
    };
    let response = send(&app.state, request).await;
    let status = response.status();
    let text = text(response).await;
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

fn uid(u: &UserAuth) -> String {
    UserId::from_uuid(u.id).to_string()
}

fn on(app: &TestApp) {
    app.flags.set("orgs.enabled", json!(true));
}

/// An org created by a server admin with `owner` as owner; returns its id.
async fn org_of(app: &TestApp, owner: &UserAuth, slug: &str) -> String {
    let (status, body) = call(
        app,
        "POST",
        "/admin/orgs",
        "root",
        Some(json!({"slug": slug, "name": slug, "owner_email": owner.email})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_str().unwrap().to_owned()
}

async fn add(app: &TestApp, org: &str, by: &str, who: &UserAuth, role: &str) {
    let (status, body) = call(
        app,
        "POST",
        &format!("/v1/orgs/{org}/members"),
        by,
        Some(json!({"email": who.email, "role": role})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// Two orgs: `a` (owner `alice`, member `carol`) and `b` (owner `bob`, team `t`).
struct Two {
    app: TestApp,
    alice: UserAuth,
    bob: UserAuth,
    carol: UserAuth,
    a: String,
    b: String,
    b_team: String,
}

async fn two() -> Two {
    let app = TestApp::new();
    on(&app);
    app.flags.set("orgs.scim.enabled", json!(true));
    person(&app, "root", Role::Admin).await;
    let alice = person(&app, "alice", Role::Member).await;
    let bob = person(&app, "bob", Role::Member).await;
    let carol = person(&app, "carol", Role::Member).await;
    let a = org_of(&app, &alice, "org-a").await;
    let b = org_of(&app, &bob, "org-b").await;
    add(&app, &a, "alice", &carol, "member").await;
    let (_, team) = call(
        &app,
        "POST",
        &format!("/v1/orgs/{b}/teams"),
        "bob",
        Some(json!({"slug": "t", "name": "T"})),
    )
    .await;
    let b_team = team["id"].as_str().unwrap().to_owned();
    Two {
        app,
        alice,
        bob,
        carol,
        a,
        b,
        b_team,
    }
}

/// Every org-scoped route with a body that would succeed for an owner.
fn routes(
    org: &str,
    team: &str,
    user: &str,
    other: &str,
) -> Vec<(&'static str, String, Option<Value>)> {
    vec![
        ("GET", format!("/v1/orgs/{org}"), None),
        (
            "PATCH",
            format!("/v1/orgs/{org}"),
            Some(json!({"name": "Renamed"})),
        ),
        ("GET", format!("/v1/orgs/{org}/members"), None),
        (
            "POST",
            format!("/v1/orgs/{org}/members"),
            Some(json!({"email": other})),
        ),
        (
            "PATCH",
            format!("/v1/orgs/{org}/members/{user}"),
            Some(json!({"role": "admin"})),
        ),
        ("GET", format!("/v1/orgs/{org}/teams"), None),
        (
            "POST",
            format!("/v1/orgs/{org}/teams"),
            Some(json!({"slug": "x", "name": "X"})),
        ),
        (
            "PATCH",
            format!("/v1/orgs/{org}/teams/{team}"),
            Some(json!({"name": "Y"})),
        ),
        ("GET", format!("/v1/orgs/{org}/teams/{team}/members"), None),
        (
            "POST",
            format!("/v1/orgs/{org}/teams/{team}/members"),
            Some(json!({"user_id": user})),
        ),
        (
            "DELETE",
            format!("/v1/orgs/{org}/teams/{team}/members/{user}"),
            None,
        ),
        ("GET", format!("/v1/orgs/{org}/usage"), None),
        ("GET", format!("/v1/orgs/{org}/scim-tokens"), None),
        (
            "POST",
            format!("/v1/orgs/{org}/scim-tokens"),
            Some(json!({"name": "okta"})),
        ),
        (
            "DELETE",
            format!("/v1/orgs/{org}/scim-tokens/sct_0000000000000000000000"),
            None,
        ),
        ("DELETE", format!("/v1/orgs/{org}/teams/{team}"), None),
        ("DELETE", format!("/v1/orgs/{org}/members/{user}"), None),
        ("DELETE", format!("/v1/orgs/{org}"), None),
    ]
}

#[tokio::test]
async fn everything_is_off_by_default() {
    let app = app();
    for path in ["/v1/orgs", "/admin/orgs"] {
        let (status, code) = error(send(&app.state, get(path, Some(ADMIN))).await).await;
        assert_eq!(
            (status, code.as_str()),
            (StatusCode::FORBIDDEN, "feature_disabled"),
            "{path}"
        );
    }
    // Personal model requests ignore the org headers while organisations are off.
    let body = json!({"model": MODEL, "messages": [{"role": "user", "content": "hi"}]});
    let mut request = json_req("POST", "/v1/chat/completions", Some(KEY), &body);
    request.headers_mut().insert(
        "x-manthan-org",
        "org_0000000000000000000000".parse().unwrap(),
    );
    assert_eq!(send(&app.state, request).await.status(), StatusCode::OK);
    let event = app.usage.events().pop().unwrap();
    assert_eq!((event.org_id, event.team_id), (None, None));
}

#[tokio::test]
async fn self_service_creation_needs_its_flag_and_respects_the_limit() {
    let app = TestApp::new();
    on(&app);
    person(&app, "alice", Role::Member).await;
    let body = json!({"slug": "acme", "name": "Acme"});
    let (status, err) = call(&app, "POST", "/v1/orgs", "alice", Some(body.clone())).await;
    assert_eq!(
        (status, &err["error"]["param"]),
        (StatusCode::FORBIDDEN, &json!("orgs.self_create"))
    );
    app.flags.set("orgs.self_create", json!(true));
    app.flags.set("orgs.max_owned", json!(1));
    let (status, org) = call(&app, "POST", "/v1/orgs", "alice", Some(body.clone())).await;
    assert_eq!(status, StatusCode::CREATED, "{org}");
    assert_eq!(
        (org["role"].clone(), org["members_count"].clone()),
        (json!("owner"), json!(1))
    );
    let (status, _) = call(
        &app,
        "POST",
        "/v1/orgs",
        "alice",
        Some(json!({"slug": "two", "name": "Two"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // Only server admins name another owner.
    app.flags.set("orgs.max_owned", json!(5));
    let other = json!({"slug": "three", "name": "Three", "owner_email": "x@example.test"});
    let (status, err) = call(&app, "POST", "/v1/orgs", "alice", Some(other)).await;
    assert_eq!(
        (status, &err["error"]["code"]),
        (StatusCode::FORBIDDEN, &json!("admin_required"))
    );
    // Slugs are checked and unique.
    let (status, _) = call(
        &app,
        "POST",
        "/v1/orgs",
        "alice",
        Some(json!({"slug": "Bad Slug", "name": "x"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, err) = call(&app, "POST", "/v1/orgs", "alice", Some(body)).await;
    assert_eq!(
        (status, &err["error"]["code"]),
        (StatusCode::CONFLICT, &json!("already_exists"))
    );
    let (_, mine) = call(&app, "GET", "/v1/orgs", "alice", None).await;
    assert_eq!(mine["data"].as_array().unwrap().len(), 1);
    assert!(app.audit.events().iter().any(|e| e.action == "org.create"));
}

#[tokio::test]
async fn one_org_never_reads_or_changes_another() {
    let t = two().await;
    let carol = uid(&t.carol);
    for (method, path, body) in routes(&t.b, &t.b_team, &uid(&t.bob), &t.carol.email) {
        let (status, err) = call(&t.app, method, &path, "alice", body).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {path}: {err}");
    }
    // Nor with a person of org A in org B's path.
    for (method, path, body) in routes(&t.b, &t.b_team, &carol, &t.alice.email) {
        let (status, _) = call(&t.app, method, &path, "carol", body).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {path}");
    }
    // Org B is untouched, and its owner still has it all.
    let (status, org) = call(&t.app, "GET", &format!("/v1/orgs/{}", t.b), "bob", None).await;
    assert_eq!(
        (status, org["name"].clone()),
        (StatusCode::OK, json!("org-b"))
    );
    let (_, members) = call(
        &t.app,
        "GET",
        &format!("/v1/orgs/{}/members", t.b),
        "bob",
        None,
    )
    .await;
    assert_eq!(members["data"].as_array().unwrap().len(), 1);
    // The same routes work for org A's own owner (the last ones delete it).
    let (_, team) = call(
        &t.app,
        "POST",
        &format!("/v1/orgs/{}/teams", t.a),
        "alice",
        Some(json!({"slug": "own", "name": "Own"})),
    )
    .await;
    let team = team["id"].as_str().unwrap().to_owned();
    for (method, path, body) in routes(&t.a, &team, &carol, &t.bob.email) {
        let (status, body) = call(&t.app, method, &path, "alice", body).await;
        // The SCIM token id is made up, so revoking it finds nothing.
        let fine = status.is_success()
            || (path.contains("/scim-tokens/") && status == StatusCode::NOT_FOUND);
        assert!(fine, "{method} {path}: {status} {body}");
    }
}

#[tokio::test]
async fn roles_limit_what_members_may_do() {
    let t = two().await;
    let a = &t.a;
    let dave = person(&t.app, "dave", Role::Member).await;
    add(&t.app, a, "alice", &dave, "viewer").await;
    // A viewer reads but changes nothing.
    let (status, _) = call(
        &t.app,
        "GET",
        &format!("/v1/orgs/{a}/members"),
        "dave",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, err) = call(
        &t.app,
        "PATCH",
        &format!("/v1/orgs/{a}"),
        "dave",
        Some(json!({"name": "x"})),
    )
    .await;
    assert_eq!(
        (status, &err["error"]["code"]),
        (StatusCode::FORBIDDEN, &json!("org_role_required"))
    );
    let (status, _) = call(&t.app, "GET", &format!("/v1/orgs/{a}/usage"), "dave", None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // An admin manages members but cannot make or remove owners, nor delete the org.
    let carol = uid(&t.carol);
    let (status, _) = call(
        &t.app,
        "PATCH",
        &format!("/v1/orgs/{a}/members/{carol}"),
        "alice",
        Some(json!({"role": "admin"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = call(
        &t.app,
        "PATCH",
        &format!("/v1/orgs/{a}/members/{}", uid(&dave)),
        "carol",
        Some(json!({"role": "owner"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = call(
        &t.app,
        "DELETE",
        &format!("/v1/orgs/{a}/members/{}", uid(&t.alice)),
        "carol",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = call(&t.app, "DELETE", &format!("/v1/orgs/{a}"), "carol", None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // Plans are for server admins.
    let (status, err) = call(&t.app, "PATCH", &format!("/v1/orgs/{a}"), "alice", Some(json!({"plan_id": manthan_protocol::ids::PlanId::from_uuid(manthan_db::testing::PLAN_MEMBER)}))).await;
    assert_eq!(
        (status, &err["error"]["code"]),
        (StatusCode::FORBIDDEN, &json!("admin_required"))
    );
    // The last owner can neither leave nor be demoted.
    let me = uid(&t.alice);
    let (status, err) = call(
        &t.app,
        "DELETE",
        &format!("/v1/orgs/{a}/members/{me}"),
        "alice",
        None,
    )
    .await;
    assert_eq!(
        (status, &err["error"]["code"]),
        (StatusCode::CONFLICT, &json!("last_owner"))
    );
    let (status, err) = call(
        &t.app,
        "PATCH",
        &format!("/v1/orgs/{a}/members/{me}"),
        "alice",
        Some(json!({"role": "member"})),
    )
    .await;
    assert_eq!(
        (status, &err["error"]["code"]),
        (StatusCode::CONFLICT, &json!("last_owner"))
    );
    // A viewer may leave on their own.
    let (status, _) = call(
        &t.app,
        "DELETE",
        &format!("/v1/orgs/{a}/members/{}", uid(&dave)),
        "dave",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(
        t.app
            .audit
            .events()
            .iter()
            .any(|e| e.action == "org.member.leave")
    );
}

/// A key of `owner` bound to `org`, in the database and known to the fake auth; returns its
/// lookup prefix.
async fn org_key(app: &TestApp, bearer: &str, owner: &UserAuth, org: &str) -> String {
    let org: manthan_protocol::ids::OrgId = org.parse().unwrap();
    let id = uuid::Uuid::now_v7();
    let prefix = format!("{:x>12}", owner.id.simple().to_string().get(..8).unwrap());
    let new = manthan_db::NewApiKey {
        id,
        user_id: owner.id,
        name: "ci".to_owned(),
        prefix: prefix.clone(),
        key_hash: "0".repeat(64),
        scopes: vec![ApiKeyScope::Inference],
        priority: Priority::Interactive,
        created_at: app.clock.now(),
        expires_at: None,
        org_id: Some(org.uuid()),
    };
    app.state
        .repos
        .api_keys
        .create(new, manthan_db::ApiKeyGuard::default())
        .await
        .unwrap();
    let principal = api_key(owner.clone(), vec![ApiKeyScope::Inference]);
    let manthan_auth::AuthMethod::ApiKey(key) = &principal.via else {
        unreachable!("an API key principal")
    };
    let mut key = (**key).clone();
    key.id = id;
    key.org_id = Some(org.uuid());
    let principal = manthan_auth::Principal {
        user: principal.user.clone(),
        via: manthan_auth::AuthMethod::ApiKey(std::sync::Arc::new(key)),
    };
    app.auth.insert(bearer, principal);
    prefix
}

fn chat(bearer: &str, headers: &[(&str, &str)]) -> http::Request<axum::body::Body> {
    let body =
        json!({"model": MODEL, "max_tokens": 5, "messages": [{"role": "user", "content": "hi"}]});
    let mut request = json_req("POST", "/v1/chat/completions", Some(bearer), &body);
    for (k, v) in headers {
        request.headers_mut().insert(
            http::HeaderName::from_bytes(k.as_bytes()).unwrap(),
            http::HeaderValue::from_str(v).unwrap(),
        );
    }
    request
}

#[tokio::test]
async fn a_removed_member_loses_every_org_route_and_key_at_once() {
    let t = two().await;
    let a = &t.a;
    let key = org_key(&t.app, "mk_live_carol_org", &t.carol, a).await;
    let response = send(&t.app.state, chat("mk_live_carol_org", &[])).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        t.app.usage.events().pop().unwrap().org_id,
        Some(a.parse::<manthan_protocol::ids::OrgId>().unwrap().uuid())
    );
    let response = send(&t.app.state, chat("carol", &[("x-manthan-org", a)])).await;
    assert_eq!(response.status(), StatusCode::OK);

    let (status, _) = call(
        &t.app,
        "DELETE",
        &format!("/v1/orgs/{a}/members/{}", uid(&t.carol)),
        "alice",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    // Every org route answers 404 now, as for a stranger.
    for (method, path, body) in routes(
        a,
        "team_0000000000000000000000",
        &uid(&t.carol),
        &t.bob.email,
    ) {
        let (status, err) = call(&t.app, method, &path, "carol", body).await;
        assert!(
            status == StatusCode::NOT_FOUND || status == StatusCode::FORBIDDEN,
            "{method} {path}: {status} {err}"
        );
    }
    // The key bound to the org is revoked in the database and refused even while still cached.
    let row = t
        .app
        .state
        .repos
        .api_keys
        .find_by_prefix(&key)
        .await
        .unwrap();
    assert!(row.revoked_at.is_some());
    for request in [
        chat("mk_live_carol_org", &[]),
        chat("carol", &[("x-manthan-org", a)]),
        get("/v1/models", Some("mk_live_carol_org")),
    ] {
        let response = send(&t.app.state, request).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }
    // Nor can a new key for the org be made.
    let (status, _) = call(
        &t.app,
        "POST",
        "/v1/me/api-keys",
        "carol",
        Some(json!({"name": "k", "org_id": a})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // Personal use goes on.
    let response = send(&t.app.state, chat("carol", &[])).await;
    assert_eq!(response.status(), StatusCode::OK);
    let (_, mine) = call(&t.app, "GET", "/v1/orgs", "carol", None).await;
    assert_eq!(mine["data"], json!([]));
    assert!(
        t.app
            .audit
            .events()
            .iter()
            .any(|e| e.action == "org.member.remove")
    );
}

#[tokio::test]
async fn model_requests_carry_the_org_and_team() {
    let t = two().await;
    let b = &t.b;
    // A team needs a member of it, and the org a member.
    let (status, _) = call(
        &t.app,
        "POST",
        &format!("/v1/orgs/{b}/teams/{}/members", t.b_team),
        "bob",
        Some(json!({"user_id": uid(&t.bob)})),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let response = send(
        &t.app.state,
        chat(
            "bob",
            &[("x-manthan-org", b), ("x-manthan-team", &t.b_team)],
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let event = t.app.usage.events().pop().unwrap();
    assert!(event.org_id.is_some() && event.team_id.is_some());
    // Alice is not in org B; a team of B is not a team of A.
    let response = send(&t.app.state, chat("alice", &[("x-manthan-org", b)])).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let response = send(
        &t.app.state,
        chat(
            "alice",
            &[("x-manthan-org", &t.a), ("x-manthan-team", &t.b_team)],
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let response = send(
        &t.app.state,
        chat("alice", &[("x-manthan-team", &t.b_team)]),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    // A key bound to org A cannot be pointed at org B.
    org_key(&t.app, "mk_live_alice_org", &t.alice, &t.a).await;
    let response = send(
        &t.app.state,
        chat("mk_live_alice_org", &[("x-manthan-org", b)]),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    // A viewer may not use models in the org.
    let dave = person(&t.app, "dave", Role::Member).await;
    add(&t.app, b, "bob", &dave, "viewer").await;
    let (status, err) =
        error(send(&t.app.state, chat("dave", &[("x-manthan-org", b)])).await).await;
    assert_eq!(
        (status, err.as_str()),
        (StatusCode::FORBIDDEN, "org_role_required")
    );
    // With organisations off, a key bound to an org stops.
    t.app.flags.set("orgs.enabled", json!(false));
    let (status, err) = error(send(&t.app.state, chat("mk_live_alice_org", &[])).await).await;
    assert_eq!(
        (status, err.as_str()),
        (StatusCode::FORBIDDEN, "feature_disabled")
    );
}

/// Waits until the background quota counter has the tokens of finished requests.
async fn settle() {
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
}

#[tokio::test]
async fn budgets_refuse_and_alert_once() {
    let t = two().await;
    let a = &t.a;
    let (status, _) = call(
        &t.app,
        "PATCH",
        &format!("/v1/orgs/{a}"),
        "alice",
        Some(json!({"budget_tokens_per_month": 23, "budget_alert_percent": 50})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    // Each request uses 6 tokens. Off, the budget neither refuses nor alerts; usage still counts.
    assert_eq!(
        send(&t.app.state, chat("alice", &[("x-manthan-org", a)]))
            .await
            .status(),
        StatusCode::OK
    );
    settle().await;
    assert!(
        !t.app
            .audit
            .events()
            .iter()
            .any(|e| e.action == "org.budget.alert")
    );
    t.app.flags.set("orgs.budgets.enabled", json!(true));
    // 12 and 18 tokens: past the alert threshold (11.5) once, then again without a second alert.
    for _ in 0..2 {
        assert_eq!(
            send(&t.app.state, chat("alice", &[("x-manthan-org", a)]))
                .await
                .status(),
            StatusCode::OK
        );
        settle().await;
    }
    let response = send(&t.app.state, chat("alice", &[("x-manthan-org", a)])).await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(response.headers().contains_key("retry-after"));
    let body = json(response).await;
    assert_eq!(body["error"]["param"], "budget_tokens_per_month");
    // Personal requests are not under the org's budget.
    assert_eq!(
        send(&t.app.state, chat("alice", &[])).await.status(),
        StatusCode::OK
    );
    let alerts = t
        .app
        .audit
        .events()
        .iter()
        .filter(|e| e.action == "org.budget.alert")
        .count();
    assert_eq!(alerts, 1);
    let org = t
        .app
        .state
        .repos
        .orgs
        .get(a.parse::<manthan_protocol::ids::OrgId>().unwrap().uuid())
        .await
        .unwrap();
    assert!(org.budget_alerted_at.is_some());
    // The email flag is off by default: no mail.
    assert_eq!(t.app.auth.budget_alerts().len(), 0);
}

#[tokio::test]
async fn a_budget_alert_mails_the_owners_and_admins_once() {
    let t = two().await;
    let a = &t.a;
    let dave = person(&t.app, "dave", Role::Member).await;
    add(&t.app, a, "alice", &dave, "admin").await;
    // An admin without a verified address is left out.
    let mut erin = user(Role::Member);
    erin.email = "erin@example.test".into();
    let now = t.app.clock.now();
    let new = NewUser {
        id: erin.id,
        email: erin.email.clone(),
        email_normalized: erin.email.clone(),
        display_name: "erin".into(),
        role: Role::Member,
        plan_id: erin.plan.plan_id,
        signup_source: SignupSource::Admin,
        invited_by: None,
        email_verified_at: None,
        created_at: now,
    };
    t.app
        .state
        .repos
        .users
        .create(new, None, None)
        .await
        .unwrap();
    add(&t.app, a, "alice", &erin, "admin").await;
    let (status, _) = call(
        &t.app,
        "PATCH",
        &format!("/v1/orgs/{a}"),
        "alice",
        Some(json!({"budget_tokens_per_month": 100, "budget_alert_percent": 10})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    t.app.flags.set("orgs.budgets.enabled", json!(true));
    t.app.flags.set("orgs.budgets.alert_email", json!(true));
    // 6, 12 and 18 tokens: past 10 % on the second request, then no second mail this month.
    for _ in 0..3 {
        assert_eq!(
            send(&t.app.state, chat("alice", &[("x-manthan-org", a)]))
                .await
                .status(),
            StatusCode::OK
        );
        settle().await;
    }
    let mails = t.app.auth.budget_alerts();
    assert_eq!(mails.len(), 1, "{mails:?}");
    let mail = &mails[0];
    let mut to = mail.to.clone();
    to.sort();
    assert_eq!(to, ["alice@example.test", "dave@example.test"]);
    assert_eq!(mail.org_name, "org-a");
    assert_eq!((mail.budget, mail.percent), (100, 10));
    assert!(mail.used >= 10, "{mail:?}");
}

#[tokio::test]
async fn monthly_quotas_follow_their_flag() {
    let app = app();
    let mut u = user(Role::Member);
    let mut plan = (*u.plan).clone();
    plan.tokens_per_month = 1;
    u.plan = std::sync::Arc::new(plan);
    app.auth.insert("capped", session(u, app.clock.now()));
    assert_eq!(
        send(&app.state, chat("capped", &[])).await.status(),
        StatusCode::OK
    );
    app.flags.set("plans.monthly_quota.enabled", json!(true));
    let response = send(&app.state, chat("capped", &[])).await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    let body = json(response).await;
    assert_eq!(body["error"]["code"], "tokens_per_day_exceeded");
    assert_eq!(body["error"]["param"], "tokens_per_month");
}

#[tokio::test]
async fn org_usage_is_grouped_by_team_and_admin_usage_by_org() {
    let t = two().await;
    let b_id = t.b.parse::<manthan_protocol::ids::OrgId>().unwrap().uuid();
    let team = t
        .b_team
        .parse::<manthan_protocol::ids::TeamId>()
        .unwrap()
        .uuid();
    let now = manthan_protocol::time::UnixMillis(t.app.clock.now().0 - 1000);
    let event = |org, team, tokens| manthan_db::NewUsageEvent {
        id: uuid::Uuid::now_v7(),
        request_id: RequestId::new_v7(),
        user_id: t.bob.id,
        api_key_id: None,
        model_id: None,
        model_name: MODEL.to_owned(),
        requested_model: MODEL.to_owned(),
        endpoint: UsageEndpoint::Chat,
        stream: false,
        priority: Priority::Interactive,
        status: UsageStatus::Ok,
        error_code: None,
        prompt_tokens: tokens,
        completion_tokens: 1,
        cached_tokens: 0,
        queue_ms: 0,
        ttft_ms: None,
        duration_ms: 1,
        created_at: now,
        org_id: org,
        team_id: team,
    };
    t.app
        .state
        .repos
        .usage
        .insert_batch(vec![
            event(Some(b_id), Some(team), 10),
            event(Some(b_id), None, 5),
            event(None, None, 100),
        ])
        .await
        .unwrap();
    let (status, usage) = call(
        &t.app,
        "GET",
        &format!("/v1/orgs/{}/usage", t.b),
        "bob",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{usage}");
    assert_eq!(usage["totals"]["prompt_tokens"], 15);
    assert_eq!(usage["requests"], 2);
    let teams: Vec<&Value> = usage["by_team"].as_array().unwrap().iter().collect();
    assert!(
        teams
            .iter()
            .any(|b| b["team_id"] == json!(t.b_team) && b["totals"]["prompt_tokens"] == 10)
    );
    let (status, usage) = call(
        &t.app,
        "GET",
        &format!("/v1/orgs/{}/usage", t.a),
        "alice",
        None,
    )
    .await;
    assert_eq!(
        (status, usage["requests"].clone()),
        (StatusCode::OK, json!(0))
    );
    let (status, by_org) = call(&t.app, "GET", "/admin/usage?group_by=org", "root", None).await;
    assert_eq!(status, StatusCode::OK, "{by_org}");
    assert!(by_org.to_string().contains(&t.b), "{by_org}");
    let (status, _) = call(
        &t.app,
        "GET",
        &format!("/admin/usage?group_by=team&org={}", t.b),
        "root",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

/// Deleting one's own account is refused for the only owner of an organisation, and allowed
/// once someone else is an owner too. The account is then erased and its sessions end.
#[tokio::test]
async fn the_only_owner_of_an_org_cannot_delete_their_account() {
    let t = two().await;
    let app = &t.app;
    let body = json!({"confirm": t.alice.email});
    let (status, answer) = call(app, "POST", "/v1/me/delete", "alice", Some(body.clone())).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "off by default: {answer}");
    assert_eq!(answer["error"]["param"], "features.account_delete");
    app.flags.set("features.account_delete", json!(true));

    let wrong = json!({"confirm": "someone@else.test"});
    let (status, answer) = call(app, "POST", "/v1/me/delete", "alice", Some(wrong)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(answer["error"]["param"], "confirm");

    let (status, answer) = call(app, "POST", "/v1/me/delete", "alice", Some(body.clone())).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(answer["error"]["code"], "last_owner");
    assert!(
        answer["error"]["message"]
            .as_str()
            .unwrap()
            .contains("org-a"),
        "{answer}"
    );
    assert!(
        app.state
            .repos
            .users
            .get(t.alice.id)
            .await
            .unwrap()
            .deleted_at
            .is_none()
    );

    // Carol becomes an owner too; now Alice may go.
    let (status, _) = call(
        app,
        "PATCH",
        &format!("/v1/orgs/{}/members/{}", t.a, uid(&t.carol)),
        "alice",
        Some(json!({"role": "owner"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, answer) = call(app, "POST", "/v1/me/delete", "alice", Some(body)).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
    let row = app.state.repos.users.get(t.alice.id).await.unwrap();
    assert!(row.deleted_at.is_some());
    assert!(!row.email.contains("alice"), "{}", row.email);
}

/// An API key may not delete or export the account it belongs to; and both are off by default.
#[tokio::test]
async fn an_api_key_cannot_delete_or_export_an_account() {
    let app = app();
    let (status, answer) = call(&app, "POST", "/v1/me/export", MEMBER, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(answer["error"]["param"], "features.account_export");
    app.flags.set("features.account_delete", json!(true));
    app.flags.set("features.account_export", json!(true));
    for path in ["/v1/me/delete", "/v1/me/export"] {
        let (status, answer) = call(&app, "POST", path, KEY, Some(json!({"confirm": "x"}))).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(answer["error"]["code"], "api_key_not_allowed", "{path}");
    }
}
