//! Abuse reports (`POST /v1/reports`, the admin queue and its decisions) and the moderation hook,
//! against a local fake moderation endpoint.

// Each test walks one story from start to end.
#![allow(clippy::too_many_lines)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::routing::post;
use http::{HeaderMap, StatusCode};
use manthan_auth::testing::{session, user};
use manthan_config::Secret;
use manthan_db::NewUser;
use manthan_gateway::moderation::Moderator;
use manthan_gateway::testing::{MODEL, TestApp};
use manthan_protocol::manthan::{Role, SignupSource};
use manthan_protocol::time::Clock as _;
use serde_json::{Value, json};

use crate::common::*;

async fn person(app: &TestApp, bearer: &str, role: Role) -> String {
    let mut u = user(role);
    u.email = format!("{bearer}@example.test");
    u.email_verified = true;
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
    manthan_protocol::ids::UserId::from_uuid(u.id).to_string()
}

async fn call(
    app: &TestApp,
    method: &str,
    path: &str,
    bearer: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let request = match body {
        Some(body) => json_req(method, path, Some(bearer), &body),
        None => get(path, Some(bearer)),
    };
    let response = send(&app.state, request).await;
    let status = response.status();
    let text = text(response).await;
    (
        status,
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    )
}

/// A chat of `bearer` with one answered message and a public link; (message id, share id,
/// share token).
async fn shared_chat(app: &TestApp, bearer: &str, text: &str) -> (String, String, String) {
    let (status, chat) = call(app, "POST", "/v1/conversations", bearer, Some(json!({}))).await;
    assert_eq!(status, StatusCode::CREATED, "{chat}");
    let chat = chat["id"].as_str().unwrap().to_owned();
    let (status, said) = call(
        app,
        "POST",
        &format!("/v1/conversations/{chat}/messages"),
        bearer,
        Some(json!({"content": text, "stream": false})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{said}");
    let (status, share) = call(
        app,
        "POST",
        &format!("/v1/conversations/{chat}/shares"),
        bearer,
        Some(json!({"visibility": "public"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{share}");
    let token = share["token"].as_str().unwrap().to_owned();
    let response = send(&app.state, get(&format!("/public/shares/{token}"), None)).await;
    let page = json(response).await;
    let message = page["messages"][0]["id"].as_str().unwrap().to_owned();
    let share_id = page["share_id"].as_str().unwrap().to_owned();
    assert_eq!(share_id, share["share"]["id"].as_str().unwrap());
    (message, share_id, token)
}

fn chat_on(app: &TestApp) {
    for flag in ["features.web_chat_ui", "chat.share.public.enabled"] {
        app.flags.set(flag, json!(true));
    }
}

#[tokio::test]
async fn reports_are_off_until_their_flag_is_on_and_take_a_session() {
    let app = app();
    let body = json!({"target_kind": "user", "target_id": "usr_0190e7a4c7a17a7f8f0e9a4c7a17a7f8", "reason": "spam"});
    let response = send(
        &app.state,
        json_req("POST", "/v1/reports", Some(MEMBER), &body),
    )
    .await;
    let status = response.status();
    let error = json(response).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(error["error"]["code"], "feature_disabled");
    assert_eq!(error["error"]["param"], "abuse.reports.enabled");

    app.flags.set("abuse.reports.enabled", json!(true));
    let response = send(
        &app.state,
        json_req("POST", "/v1/reports", Some(KEY), &body),
    )
    .await;
    assert_eq!(
        error_of(response).await,
        (StatusCode::FORBIDDEN, "api_key_not_allowed".to_owned())
    );
    let response = send(&app.state, json_req("POST", "/v1/reports", None, &body)).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    // The admin queue is for admins.
    let response = send(&app.state, get("/admin/reports", Some(MEMBER))).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

async fn error_of(response: http::Response<axum::body::Body>) -> (StatusCode, String) {
    error(response).await
}

#[tokio::test]
async fn a_report_is_checked_capped_and_shown_to_admins_only() {
    let app = TestApp::new();
    chat_on(&app);
    app.flags.set("abuse.reports.enabled", json!(true));
    app.flags.set("abuse.reports.per_day", json!(2));
    let ann = person(&app, "ann", Role::Member).await;
    let bob = person(&app, "bob", Role::Member).await;
    person(&app, "root", Role::Admin).await;
    let (message, _, _) = shared_chat(&app, "ann", "Buy cheap watches at example.test").await;

    // Ill-formed and unknown targets, oneself, too long details.
    let unknown_message =
        manthan_protocol::ids::MessageId::from_uuid(uuid::Uuid::now_v7()).to_string();
    for (body, status, param) in [
        (
            json!({"target_kind": "message", "target_id": ann, "reason": "spam"}),
            StatusCode::BAD_REQUEST,
            "target_id",
        ),
        (
            json!({"target_kind": "message", "target_id": unknown_message, "reason": "spam"}),
            StatusCode::NOT_FOUND,
            "target_id",
        ),
        (
            json!({"target_kind": "user", "target_id": bob, "reason": "other"}),
            StatusCode::BAD_REQUEST,
            "target_id",
        ),
        (
            json!({"target_kind": "message", "target_id": message, "reason": "spam", "details": "x".repeat(2001)}),
            StatusCode::BAD_REQUEST,
            "details",
        ),
    ] {
        let (got, error) = call(&app, "POST", "/v1/reports", "bob", Some(body)).await;
        assert_eq!(got, status, "{error}");
        assert_eq!(error["error"]["param"], param, "{error}");
    }

    let report = json!({"target_kind": "message", "target_id": message, "reason": "spam", "details": "  Spam link  "});
    let (status, filed) = call(&app, "POST", "/v1/reports", "bob", Some(report.clone())).await;
    assert_eq!(status, StatusCode::CREATED, "{filed}");
    assert_eq!(filed["object"], "report");
    assert_eq!(filed["status"], "open");
    assert_eq!(filed["action"], "none");
    assert_eq!(filed["details"], "Spam link");
    // The reporter sees no ids of people and no admin fields.
    for field in ["reporter_id", "target_user_id", "excerpt", "decided_by"] {
        assert!(filed.get(field).is_none(), "{field} in {filed}");
    }
    let about_ann = json!({"target_kind": "user", "target_id": ann, "reason": "harassment"});
    let (status, _) = call(&app, "POST", "/v1/reports", "bob", Some(about_ann)).await;
    assert_eq!(status, StatusCode::CREATED);
    // The third of the day is refused.
    let request = json_req("POST", "/v1/reports", Some("bob"), &report);
    let response = send(&app.state, request).await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(response.headers()["retry-after"], "86400");
    let error = json(response).await;
    assert_eq!(error["error"]["code"], "too_many_attempts");
    assert_eq!(error["error"]["param"], "abuse.reports.per_day");

    // The admin queue: newest first, with the person behind each report and an excerpt.
    let (status, queue) = call(&app, "GET", "/admin/reports?status=open", "root", None).await;
    assert_eq!(status, StatusCode::OK, "{queue}");
    let items = queue["data"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["target_kind"], "user");
    assert_eq!(items[0]["excerpt"], "ann");
    assert_eq!(items[1]["target_kind"], "message");
    assert_eq!(items[1]["excerpt"], "Buy cheap watches at example.test");
    assert_eq!(items[1]["target_user_id"], ann);
    assert_eq!(items[1]["reporter_id"], bob);
    let (_, messages) = call(&app, "GET", "/admin/reports?kind=message", "root", None).await;
    assert_eq!(messages["data"].as_array().unwrap().len(), 1);
    let (_, done) = call(&app, "GET", "/admin/reports?status=resolved", "root", None).await;
    assert_eq!(done["data"], json!([]));
    let (status, _) = call(&app, "GET", "/admin/reports?status=closed", "root", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn resolving_revokes_the_link_or_disables_the_person_and_is_audited() {
    let app = TestApp::new();
    chat_on(&app);
    app.flags.set("abuse.reports.enabled", json!(true));
    let ann = person(&app, "ann", Role::Member).await;
    person(&app, "bob", Role::Member).await;
    person(&app, "root", Role::Admin).await;
    let (message, share, token) = shared_chat(&app, "ann", "Hello").await;
    let file = |kind: &str, id: &str| {
        let body = json!({"target_kind": kind, "target_id": id, "reason": "illegal"});
        let app = &app;
        async move {
            let (status, r) = call(app, "POST", "/v1/reports", "bob", Some(body)).await;
            assert_eq!(status, StatusCode::CREATED, "{r}");
            r["id"].as_str().unwrap().to_owned()
        }
    };
    let on_share = file("share_link", &share).await;
    let on_message = file("message", &message).await;
    let on_other = file("message", &message).await;
    let resolve = |id: &str, body: Value| {
        let path = format!("/admin/reports/{id}/resolve");
        let app = &app;
        async move { call(app, "POST", &path, "root", Some(body)).await }
    };

    // Actions that do not fit.
    let (status, e) = resolve(
        &on_message,
        json!({"status": "resolved", "action": "revoke_share"}),
    )
    .await;
    assert_eq!(
        (status, &e["error"]["param"]),
        (StatusCode::BAD_REQUEST, &json!("action"))
    );
    let (status, e) = resolve(
        &on_message,
        json!({"status": "dismissed", "action": "disable_user"}),
    )
    .await;
    assert_eq!(
        (status, &e["error"]["param"]),
        (StatusCode::BAD_REQUEST, &json!("action"))
    );
    let (status, e) = resolve(&on_message, json!({"status": "open"})).await;
    assert_eq!(
        (status, &e["error"]["param"]),
        (StatusCode::BAD_REQUEST, &json!("status"))
    );
    let (status, _) = resolve(
        &manthan_protocol::ids::ReportId::from_uuid(uuid::Uuid::now_v7()).to_string(),
        json!({"status": "dismissed"}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(app.audit.actions().iter().all(|a| *a != "report.resolve"));

    // Revoke the shared link.
    let (status, decided) = resolve(
        &on_share,
        json!({"status": "resolved", "action": "revoke_share", "note": "scam page"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{decided}");
    assert_eq!(decided["status"], "resolved");
    assert_eq!(decided["action"], "revoke_share");
    assert_eq!(decided["note"], "scam page");
    assert!(decided["decided_at"].is_i64());
    let response = send(&app.state, get(&format!("/public/shares/{token}"), None)).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    // Once only.
    let (status, e) = resolve(&on_share, json!({"status": "dismissed"})).await;
    assert_eq!(
        (status, &e["error"]["code"]),
        (StatusCode::CONFLICT, &json!("already_decided"))
    );

    // Disable the person behind a message.
    let (status, decided) = resolve(
        &on_message,
        json!({"status": "resolved", "action": "disable_user"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{decided}");
    assert_eq!(decided["action"], "disable_user");
    assert_eq!(decided["target_user_id"], ann);

    // Dismiss.
    let (status, decided) = resolve(&on_other, json!({"status": "dismissed"})).await;
    assert_eq!(status, StatusCode::OK, "{decided}");
    assert_eq!(
        (&decided["status"], &decided["action"]),
        (&json!("dismissed"), &json!("none"))
    );

    let audited: Vec<_> = app
        .audit
        .events()
        .into_iter()
        .filter(|e| e.action == "report.resolve")
        .collect();
    assert_eq!(audited.len(), 3);
    assert_eq!(audited[0].target_id, on_share);
    assert_eq!(audited[0].details["action"], "revoke_share");
    assert_eq!(audited[1].details["action"], "disable_user");
    assert_eq!(audited[1].details["target_user_id"], ann);
    assert_eq!(audited[2].details["status"], "dismissed");
}

// --- moderation ----------------------------------------------------------------------------------

/// What the fake endpoint saw: (authorization header, body).
type Seen = Arc<Mutex<Vec<(String, Value)>>>;

/// A local `/v1/moderations` that flags any input containing "forbidden", after `delay`.
async fn fake_moderation(delay: Duration, status: StatusCode) -> (String, Seen) {
    let seen: Seen = Arc::default();
    let log = seen.clone();
    let handler = move |headers: HeaderMap, Json(body): Json<Value>| {
        let log = log.clone();
        async move {
            let auth = headers
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_owned();
            log.lock().unwrap().push((auth, body.clone()));
            tokio::time::sleep(delay).await;
            let results: Vec<Value> = body["input"]
                .as_array()
                .unwrap()
                .iter()
                .map(|i| {
                    let bad = i.as_str().unwrap().contains("forbidden");
                    json!({"flagged": bad, "categories": {"violence": bad, "hate": false}, "category_scores": {}})
                })
                .collect();
            (
                status,
                Json(json!({"id": "modr-1", "model": "guard", "results": results})),
            )
        }
    };
    let router = axum::Router::new().route("/v1/moderations", post(handler));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await });
    (format!("http://{addr}/v1/moderations"), seen)
}

fn moderated(app: &mut TestApp, url: &str, timeout: Duration) {
    app.state.moderation = Arc::new(Moderator::new(
        url,
        Some(Secret::new("mod-key".to_owned())),
        "guard",
        timeout,
    ));
    app.flags.set("abuse.moderation.enabled", json!(true));
}

fn chat_body(text: &str) -> Value {
    json!({
        "model": MODEL,
        "messages": [
            {"role": "system", "content": "Be brief."},
            {"role": "user", "content": "an earlier question"},
            {"role": "assistant", "content": "an earlier answer"},
            {"role": "user", "content": [{"type": "text", "text": text}]}
        ]
    })
}

#[tokio::test]
async fn flagged_prompts_never_reach_the_model_and_are_recorded() {
    let (url, seen) = fake_moderation(Duration::ZERO, StatusCode::OK).await;
    let mut app = app();
    let spy = Spy::new(manthan_backends::testing::MockBehaviour::default());
    with_spy(&mut app, &spy);
    // Off by default: nothing is checked.
    let request = json_req(
        "POST",
        "/v1/chat/completions",
        Some(KEY),
        &chat_body("forbidden"),
    );
    assert_eq!(send(&app.state, request).await.status(), StatusCode::OK);
    moderated(&mut app, &url, Duration::from_secs(5));
    app.flags.set("abuse.moderation.enabled", json!(false));
    let request = json_req(
        "POST",
        "/v1/chat/completions",
        Some(KEY),
        &chat_body("forbidden"),
    );
    assert_eq!(send(&app.state, request).await.status(), StatusCode::OK);
    assert!(seen.lock().unwrap().is_empty());

    app.flags.set("abuse.moderation.enabled", json!(true));
    let request = json_req(
        "POST",
        "/v1/chat/completions",
        Some(KEY),
        &chat_body("hello there"),
    );
    let response = send(&app.state, request).await;
    assert_eq!(response.status(), StatusCode::OK);
    {
        let seen = seen.lock().unwrap();
        let (auth, body) = seen.last().unwrap();
        assert_eq!(auth, "Bearer mod-key");
        // Only the newest user turn is checked, with the configured model.
        assert_eq!(body, &json!({"input": ["hello there"], "model": "guard"}));
    }

    let calls = spy.chats.lock().unwrap().len();
    let request = json_req(
        "POST",
        "/v1/chat/completions",
        Some(KEY),
        &chat_body("something forbidden"),
    );
    let response = send(&app.state, request).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let error = json(response).await;
    assert_eq!(error["error"]["code"], "content_flagged");
    assert_eq!(error["error"]["type"], "invalid_request_error");
    assert_eq!(
        spy.chats.lock().unwrap().len(),
        calls,
        "the model was not asked"
    );
    let flagged: Vec<_> = app
        .audit
        .events()
        .into_iter()
        .filter(|e| e.action == "moderation.flagged")
        .collect();
    assert_eq!(flagged.len(), 1);
    assert_eq!(flagged[0].details, json!({"categories": ["violence"]}));
    assert!(!flagged[0].details.to_string().contains("forbidden"));
    let refused = app.usage.counted_rejections();
    assert!(
        refused
            .iter()
            .any(|e| e.error_code == Some(manthan_protocol::error::ErrorCode::ContentFlagged)),
        "{refused:?}"
    );

    // The other chat endpoints go through the same check.
    app.flags.set("features.anthropic_messages", json!(true));
    app.flags.set("features.responses_api", json!(true));
    let messages = json!({"model": MODEL, "max_tokens": 16, "messages": [{"role": "user", "content": "forbidden words"}]});
    let request = json_req("POST", "/v1/messages", Some(KEY), &messages);
    assert_eq!(
        send(&app.state, request).await.status(),
        StatusCode::BAD_REQUEST
    );
    let responses = json!({"model": MODEL, "input": "forbidden words"});
    let request = json_req("POST", "/v1/responses", Some(KEY), &responses);
    let response = send(&app.state, request).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn an_unreachable_check_refuses_unless_it_fails_open() {
    // A port nobody listens on.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let closed = format!("http://{}/v1/moderations", listener.local_addr().unwrap());
    drop(listener);
    let (slow, _) = fake_moderation(Duration::from_secs(5), StatusCode::OK).await;
    let (broken, _) = fake_moderation(Duration::ZERO, StatusCode::INTERNAL_SERVER_ERROR).await;
    for url in [closed.as_str(), slow.as_str(), broken.as_str(), ""] {
        let mut app = app();
        moderated(&mut app, url, Duration::from_millis(300));
        let request = json_req(
            "POST",
            "/v1/chat/completions",
            Some(KEY),
            &chat_body("hello"),
        );
        let response = send(&app.state, request).await;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE, "{url}");
        assert!(response.headers().contains_key("retry-after"));
        assert_eq!(
            json(response).await["error"]["code"],
            "moderation_unavailable"
        );

        app.flags.set("abuse.moderation.fail_open", json!(true));
        let request = json_req(
            "POST",
            "/v1/chat/completions",
            Some(KEY),
            &chat_body("hello"),
        );
        assert_eq!(
            send(&app.state, request).await.status(),
            StatusCode::OK,
            "{url}"
        );
    }
}

#[tokio::test]
async fn the_web_chat_checks_the_message_before_storing_it() {
    let (url, seen) = fake_moderation(Duration::ZERO, StatusCode::OK).await;
    let mut app = TestApp::new();
    chat_on(&app);
    person(&app, "ann", Role::Member).await;
    moderated(&mut app, &url, Duration::from_secs(5));
    let (status, chat) = call(&app, "POST", "/v1/conversations", "ann", Some(json!({}))).await;
    assert_eq!(status, StatusCode::CREATED);
    let chat = chat["id"].as_str().unwrap();
    let path = format!("/v1/conversations/{chat}/messages");
    let body = json!({"content": "a forbidden plan", "stream": false});
    let (status, error) = call(&app, "POST", &path, "ann", Some(body)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
    assert_eq!(error["error"]["code"], "content_flagged");
    let (_, detail) = call(
        &app,
        "GET",
        &format!("/v1/conversations/{chat}"),
        "ann",
        None,
    )
    .await;
    assert_eq!(detail["messages"], json!([]), "nothing was stored");
    let body = json!({"content": "a fine plan", "stream": false});
    let (status, _) = call(&app, "POST", &path, "ann", Some(body)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        seen.lock().unwrap().last().unwrap().1["input"],
        json!(["a fine plan"])
    );
}
