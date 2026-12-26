//! The web chat API: chats, answers, branches, export, sharing, projects, memory, tools, and who
//! may see chats made in an organisation.

// Each test walks one story from start to end.
#![allow(clippy::too_many_lines)]

use std::sync::Arc;

use http::StatusCode;
use manthan_auth::UserAuth;
use manthan_auth::testing::{session, user};
use manthan_backends::testing::{MockBehaviour, MockToolCall};
use manthan_db::NewUser;
use manthan_gateway::testing::{MODEL, TestApp};
use manthan_protocol::manthan::{Role, SignupSource};
use manthan_protocol::time::Clock as _;
use manthan_tools::testing::FakeWebSearch;
use manthan_tools::web_search::SearchResult;
use serde_json::{Value, json};

use crate::common::*;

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

/// One call; `org` goes in `X-Manthan-Org`.
async fn call_in(
    app: &TestApp,
    method: &str,
    path: &str,
    bearer: &str,
    org: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut b = req(method, path).header("authorization", format!("Bearer {bearer}"));
    if let Some(org) = org {
        b = b.header("x-manthan-org", org);
    }
    let request = match body {
        Some(body) => b
            .header("content-type", "application/json")
            .body(axum::body::Body::from(body.to_string()))
            .unwrap(),
        None if method == "GET" => b.body(axum::body::Body::empty()).unwrap(),
        None => b
            .header("content-type", "application/json")
            .body(axum::body::Body::empty())
            .unwrap(),
    };
    let response = send(&app.state, request).await;
    let status = response.status();
    let text = text(response).await;
    (
        status,
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    )
}

async fn call(
    app: &TestApp,
    method: &str,
    path: &str,
    bearer: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    call_in(app, method, path, bearer, None, body).await
}

const FLAGS: &[&str] = &[
    "features.web_chat_ui",
    "chat.projects.enabled",
    "chat.search.enabled",
    "chat.export.enabled",
    "chat.branches.enabled",
    "chat.custom_instructions.enabled",
    "chat.share.org.enabled",
    "chat.share.public.enabled",
    "chat.artifacts.enabled",
    "chat.memory.enabled",
    "chat.uploads.enabled",
    "features.files",
];

fn all_on(app: &TestApp) {
    for flag in FLAGS {
        app.flags.set(flag, json!(true));
    }
}

/// An app whose model records what it was sent.
fn spied() -> (TestApp, Arc<Spy>) {
    let mut app = TestApp::new();
    let spy = Spy::new(MockBehaviour::default());
    with_spy(&mut app, &spy);
    (app, spy)
}

/// Everything the model was sent last, as one string.
fn sent(spy: &Spy) -> String {
    serde_json::to_string(&spy.last()).unwrap()
}

async fn new_chat(app: &TestApp, bearer: &str, org: Option<&str>) -> String {
    let (status, body) = call_in(
        app,
        "POST",
        "/v1/conversations",
        bearer,
        org,
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_str().unwrap().to_owned()
}

async fn say(app: &TestApp, bearer: &str, chat: &str, text: &str) -> Value {
    let (status, body) = call(
        app,
        "POST",
        &format!("/v1/conversations/{chat}/messages"),
        bearer,
        Some(json!({"content": text, "stream": false})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

fn last(detail: &Value) -> &Value {
    detail["messages"].as_array().unwrap().last().unwrap()
}

fn ids(list: &Value) -> Vec<String> {
    list["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn chat_routes_are_off_until_the_chat_is_on() {
    let app = TestApp::new();
    person(&app, "ann", Role::Member).await;
    for (method, path) in [
        ("GET", "/v1/conversations"),
        ("POST", "/v1/conversations"),
        ("GET", "/v1/projects"),
        ("GET", "/v1/me/chat-settings"),
        ("GET", "/v1/me/memory"),
    ] {
        let (status, body) = call(&app, method, path, "ann", Some(json!({}))).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}: {body}");
        assert_eq!(
            body["error"]["param"], "features.web_chat_ui",
            "{method} {path}"
        );
    }
    let (status, _) = call(&app, "GET", "/v1/conversations", "nobody", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_chat_is_made_answered_renamed_and_deleted() {
    let (app, spy) = spied();
    app.flags.set("features.web_chat_ui", json!(true));
    person(&app, "ann", Role::Member).await;
    person(&app, "bob", Role::Member).await;
    let chat = new_chat(&app, "ann", None).await;

    let detail = say(&app, "ann", &chat, "Hello there, how are you?").await;
    let answer = last(&detail);
    assert_eq!(answer["role"], "assistant");
    assert_eq!(answer["status"], "complete", "{answer}");
    assert_eq!(answer["model"], MODEL);
    assert!(
        answer["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("tok0")
    );
    assert_eq!(detail["conversation"]["title"], "Hello there, how are you?");
    assert_eq!(detail["conversation"]["current_leaf_id"], answer["id"]);
    assert!(sent(&spy).contains("Hello there, how are you?"));
    assert_eq!(app.usage.events().len(), 1);

    let (status, list) = call(&app, "GET", "/v1/conversations", "ann", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ids(&list), vec![chat.clone()]);

    let (status, renamed) = call(
        &app,
        "PATCH",
        &format!("/v1/conversations/{chat}"),
        "ann",
        Some(json!({"title": "Greetings", "pinned": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{renamed}");
    assert_eq!(
        (renamed["title"].clone(), renamed["pinned"].clone()),
        (json!("Greetings"), json!(true))
    );

    // Someone else can neither see nor change it.
    for (method, path) in [
        ("GET", format!("/v1/conversations/{chat}")),
        ("PATCH", format!("/v1/conversations/{chat}")),
        ("DELETE", format!("/v1/conversations/{chat}")),
        ("POST", format!("/v1/conversations/{chat}/messages")),
    ] {
        let (status, _) = call(&app, method, &path, "bob", Some(json!({"content": "x"}))).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {path}");
    }

    // Search and export are off by default.
    let (status, _) = call(&app, "GET", "/v1/conversations?q=Greet", "ann", None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let export = format!("/v1/conversations/{chat}/export");
    let (status, _) = call(&app, "GET", &export, "ann", None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let path = format!("/v1/conversations/{chat}");
    let (status, gone) = call(&app, "DELETE", &path, "ann", None).await;
    assert_eq!(status, StatusCode::OK, "{gone}");
    assert_eq!(gone["deleted"], true);
    let (status, _) = call(&app, "GET", &path, "ann", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn answers_stream_as_server_sent_events() {
    let app = TestApp::new();
    app.flags.set("features.web_chat_ui", json!(true));
    person(&app, "ann", Role::Member).await;
    let chat = new_chat(&app, "ann", None).await;
    let response = send(
        &app.state,
        json_req(
            "POST",
            &format!("/v1/conversations/{chat}/messages"),
            Some("ann"),
            &json!({"content": "Hi", "stream": true}),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        response.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/event-stream")
    );
    let body = text(response).await;
    let events: Vec<Value> = body
        .lines()
        .filter_map(|l| l.strip_prefix("data: "))
        .map(|d| serde_json::from_str(d).unwrap())
        .collect();
    let kinds: Vec<&str> = events.iter().map(|e| e["type"].as_str().unwrap()).collect();
    assert_eq!(kinds.first(), Some(&"message"));
    assert!(kinds.contains(&"delta"), "{kinds:?}");
    assert_eq!(kinds.last(), Some(&"done"), "{kinds:?}");
    let text: String = events.iter().filter_map(|e| e["delta"].as_str()).collect();
    assert!(text.starts_with("tok0 tok1"), "{text}");
}

#[tokio::test]
async fn edits_and_regenerations_make_branches() {
    let app = TestApp::new();
    app.flags.set("features.web_chat_ui", json!(true));
    person(&app, "ann", Role::Member).await;
    let chat = new_chat(&app, "ann", None).await;
    let first = say(&app, "ann", &chat, "One").await;
    let answer = last(&first)["id"].as_str().unwrap().to_owned();
    let question = first["messages"][0]["id"].as_str().unwrap().to_owned();

    // Without the flag, neither a regeneration nor an edit (a second first message) works.
    let regen = format!("/v1/conversations/{chat}/messages/{answer}/regenerate");
    let (status, _) = call(&app, "POST", &regen, "ann", Some(json!({"stream": false}))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let edit = json!({"content": "Two", "parent_id": null, "stream": false});
    let path = format!("/v1/conversations/{chat}/messages");
    let (status, _) = call(&app, "POST", &path, "ann", Some(edit.clone())).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    app.flags.set("chat.branches.enabled", json!(true));
    let (status, again) = call(&app, "POST", &regen, "ann", Some(json!({"stream": false}))).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    let second = last(&again);
    assert_eq!(second["parent_id"], json!(question));
    assert_ne!(second["id"], json!(answer));
    let (status, edited) = call(&app, "POST", &path, "ann", Some(edit)).await;
    assert_eq!(status, StatusCode::OK, "{edited}");
    // One question with two answers, and the edited question with its answer.
    assert_eq!(edited["messages"].as_array().unwrap().len(), 5);
    let leaf = edited["conversation"]["current_leaf_id"].clone();

    let (status, back) = call(
        &app,
        "PATCH",
        &format!("/v1/conversations/{chat}"),
        "ann",
        Some(json!({"current_leaf_id": answer})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{back}");
    assert_eq!(back["current_leaf_id"], json!(answer));
    assert_ne!(back["current_leaf_id"], leaf);
}

#[tokio::test]
async fn export_settings_memory_and_search() {
    let (app, spy) = spied();
    all_on(&app);
    person(&app, "ann", Role::Member).await;
    let chat = new_chat(&app, "ann", None).await;
    say(&app, "ann", &chat, "Tell me about otters").await;

    let response = send(
        &app.state,
        get(
            &format!("/v1/conversations/{chat}/export?format=markdown"),
            Some("ann"),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(response.headers().contains_key("content-disposition"));
    let markdown = text(response).await;
    assert!(markdown.contains("Tell me about otters"), "{markdown}");
    let json_export = format!("/v1/conversations/{chat}/export?format=json");
    let (status, exported) = call(&app, "GET", &json_export, "ann", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        exported.to_string().contains("Tell me about otters"),
        "{exported}"
    );

    let (status, found) = call(&app, "GET", "/v1/conversations?q=otters", "ann", None).await;
    assert_eq!(status, StatusCode::OK, "{found}");
    assert_eq!(ids(&found), vec![chat.clone()]);
    let (_, none) = call(&app, "GET", "/v1/conversations?q=badgers", "ann", None).await;
    assert_eq!(ids(&none), Vec::<String>::new());

    let (status, settings) = call(
        &app,
        "PATCH",
        "/v1/me/chat-settings",
        "ann",
        Some(json!({"custom_instructions": "Answer in rhymes.", "memory_enabled": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{settings}");
    assert_eq!(settings["custom_instructions"], "Answer in rhymes.");
    let (status, remembered) = call(
        &app,
        "POST",
        "/v1/me/memory",
        "ann",
        Some(json!({"content": "Likes otters"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{remembered}");

    // Both go to the model with the next answer.
    say(&app, "ann", &chat, "And beavers?").await;
    let text = sent(&spy);
    assert!(text.contains("Answer in rhymes."), "{text}");
    assert!(text.contains("Likes otters"), "{text}");

    let id = remembered["id"].as_str().unwrap();
    let (status, _) = call(&app, "DELETE", &format!("/v1/me/memory/{id}"), "ann", None).await;
    assert!(status.is_success());
    let (_, list) = call(&app, "GET", "/v1/me/memory", "ann", None).await;
    assert_eq!(ids(&list), Vec::<String>::new());

    app.flags.set("chat.memory.enabled", json!(false));
    let (status, _) = call(&app, "GET", "/v1/me/memory", "ann", None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn public_links_show_the_chat_up_to_the_link_only() {
    let app = TestApp::new();
    all_on(&app);
    person(&app, "ann", Role::Member).await;
    let chat = new_chat(&app, "ann", None).await;
    say(&app, "ann", &chat, "Before the link").await;

    // An org link needs a chat made in an org.
    let shares = format!("/v1/conversations/{chat}/shares");
    let (status, _) = call(
        &app,
        "POST",
        &shares,
        "ann",
        Some(json!({"visibility": "org"})),
    )
    .await;
    assert!(status.is_client_error());
    let (status, share) = call(
        &app,
        "POST",
        &shares,
        "ann",
        Some(json!({"visibility": "public"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{share}");
    let token = share["token"].as_str().unwrap().to_owned();
    assert!(
        share["path"]
            .as_str()
            .unwrap()
            .ends_with(&format!("#{token}"))
    );
    say(&app, "ann", &chat, "After the link").await;

    let public = format!("/public/shares/{token}");
    let response = send(&app.state, get(&public, None)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let shown = json(response).await;
    let texts: Vec<&str> = shown["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["content"][0]["text"].as_str().unwrap())
        .collect();
    assert_eq!(texts.len(), 2, "{shown}");
    assert_eq!(texts[0], "Before the link");
    assert_eq!(shown["shared_by"], "", "the name is hidden by default");

    app.flags.set("chat.share.public.enabled", json!(false));
    let response = send(&app.state, get(&public, None)).await;
    assert!(response.status().is_client_error());
    app.flags.set("chat.share.public.enabled", json!(true));
    let id = share["share"]["id"].as_str().unwrap();
    let (status, _) = call(&app, "DELETE", &format!("/v1/shares/{id}"), "ann", None).await;
    assert_eq!(status, StatusCode::OK);
    let response = send(&app.state, get(&public, None)).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn projects_hold_chats_and_instructions() {
    let (app, spy) = spied();
    all_on(&app);
    person(&app, "ann", Role::Member).await;
    person(&app, "bob", Role::Member).await;
    let (status, project) = call(
        &app,
        "POST",
        "/v1/projects",
        "ann",
        Some(json!({"name": "Garden", "instructions": "Speak like a gardener."})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let id = project["id"].as_str().unwrap();
    let (status, chat) = call(
        &app,
        "POST",
        "/v1/conversations",
        "ann",
        Some(json!({"project_id": id})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{chat}");
    let chat = chat["id"].as_str().unwrap();
    say(&app, "ann", chat, "What to plant?").await;
    assert!(sent(&spy).contains("Speak like a gardener."));
    let inside = format!("/v1/conversations?project_id={id}");
    let (_, list) = call(&app, "GET", &inside, "ann", None).await;
    assert_eq!(ids(&list), vec![chat.to_owned()]);
    let (status, _) = call(&app, "GET", &format!("/v1/projects/{id}"), "bob", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = call(&app, "DELETE", &format!("/v1/projects/{id}"), "ann", None).await;
    assert_eq!(status, StatusCode::OK);
    // The chat stays, outside any project.
    let (status, kept) = call(
        &app,
        "GET",
        &format!("/v1/conversations/{chat}"),
        "ann",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(kept["conversation"]["project_id"].is_null());
}

#[tokio::test]
async fn web_search_runs_through_the_provider() {
    let (mut app, spy) = spied();
    app.flags.set("features.web_chat_ui", json!(true));
    person(&app, "ann", Role::Member).await;
    let search = Arc::new(FakeWebSearch::new(vec![SearchResult {
        title: "Otters".into(),
        url: "https://example.test/otters".into(),
        snippet: "Otters hold hands while they sleep.".into(),
        published: None,
    }]));
    app.state.chat = Arc::new(
        manthan_gateway::chat::ChatRuntime::new(manthan_gateway::chat::FetchSettings::default())
            .with_search(search.clone()),
    );
    spy.inner.set(MockBehaviour {
        tool_calls: vec![MockToolCall {
            name: "web_search".into(),
            arguments: r#"{"query":"otters sleeping"}"#.into(),
        }],
        ..MockBehaviour::default()
    });
    let chat = new_chat(&app, "ann", None).await;
    let body = json!({"content": "Do otters sleep?", "tools": ["web_search"], "stream": false});
    let path = format!("/v1/conversations/{chat}/messages");

    // Off: the tool cannot be asked for.
    let (status, _) = call(&app, "POST", &path, "ann", Some(body.clone())).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    app.flags.set("chat.tools.web_search.enabled", json!(true));
    let (status, _) = call(&app, "POST", &path, "ann", Some(body.clone())).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "the provider is still off");
    app.flags.set("web_search.provider", json!("searxng"));
    let (_, settings) = call(&app, "GET", "/v1/me/chat-settings", "ann", None).await;
    assert_eq!(settings["available_tools"], json!(["web_search"]));

    let (status, detail) = call(&app, "POST", &path, "ann", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    // The mock asks for the tool in every round that offers it: at most three.
    let queries = search.queries();
    assert!((1..=3).contains(&queries.len()), "{}", queries.len());
    assert!(queries.iter().all(|q| q.q == "otters sleeping"));
    let answer = last(&detail);
    let parts = answer["content"].as_array().unwrap();
    assert!(
        parts
            .iter()
            .any(|p| p["type"] == "tool" && p["name"] == "web_search"),
        "{answer}"
    );
    // The result went back to the model, and the last round offered no tools.
    let text = sent(&spy);
    assert!(text.contains("Otters hold hands"), "{text}");
    assert!(spy.last().tools.is_none_or(|t| t.is_empty()));
}

#[tokio::test]
async fn artifacts_keep_versions() {
    let (app, spy) = spied();
    all_on(&app);
    person(&app, "ann", Role::Member).await;
    let chat = new_chat(&app, "ann", None).await;
    for page in ["One", "Two"] {
        spy.inner.set(MockBehaviour {
            tokens: vec![format!("```html\n<p>{page}</p>\n```")],
            ..MockBehaviour::default()
        });
        say(&app, "ann", &chat, "A page").await;
    }
    let path = format!("/v1/conversations/{chat}/artifacts");
    let (status, list) = call(&app, "GET", &path, "ann", None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let items = list["data"].as_array().unwrap();
    assert_eq!(items.len(), 2, "{list}");
    assert!(
        items
            .iter()
            .all(|a| a["key"] == "html-1" && a["kind"] == "html")
    );
    let mut versions: Vec<i64> = items
        .iter()
        .map(|a| a["version"].as_i64().unwrap())
        .collect();
    versions.sort_unstable();
    assert_eq!(versions, vec![1, 2]);
    app.flags.set("chat.artifacts.enabled", json!(false));
    let (status, _) = call(&app, "GET", &path, "ann", None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

/// Org `a` with owner `olive`, admin `adam` and member `mia`; org `b` with owner `otto`.
struct Orgs {
    app: TestApp,
    a: String,
    b: String,
    mia: String,
}

async fn orgs() -> Orgs {
    let app = TestApp::new();
    all_on(&app);
    app.flags.set("orgs.enabled", json!(true));
    person(&app, "root", Role::Admin).await;
    let olive = person(&app, "olive", Role::Member).await;
    let adam = person(&app, "adam", Role::Member).await;
    let mia = person(&app, "mia", Role::Member).await;
    let otto = person(&app, "otto", Role::Member).await;
    let mut made = Vec::new();
    for (owner, slug) in [(&olive, "org-a"), (&otto, "org-b")] {
        let (status, body) = call(
            &app,
            "POST",
            "/admin/orgs",
            "root",
            Some(json!({"slug": slug, "name": slug, "owner_email": owner.email})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        made.push(body["id"].as_str().unwrap().to_owned());
    }
    for (who, role) in [(&adam, "admin"), (&mia, "member")] {
        let (status, body) = call(
            &app,
            "POST",
            &format!("/v1/orgs/{}/members", made[0]),
            "olive",
            Some(json!({"email": who.email, "role": role})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    Orgs {
        app,
        a: made[0].clone(),
        b: made[1].clone(),
        mia: manthan_protocol::ids::UserId::from_uuid(mia.id).to_string(),
    }
}

async fn leave(t: &Orgs) {
    let path = format!("/v1/orgs/{}/members/{}", t.a, t.mia);
    let (status, body) = call(&t.app, "DELETE", &path, "olive", None).await;
    assert!(status.is_success(), "{body}");
}

#[tokio::test]
async fn org_chats_belong_to_the_org_and_admins_can_read_them() {
    let t = orgs().await;
    let app = &t.app;
    let chat = new_chat(app, "mia", Some(&t.a)).await;
    say(app, "mia", &chat, "Quarterly numbers").await;
    let path = format!("/v1/conversations/{chat}");
    let (_, detail) = call(app, "GET", &path, "mia", None).await;
    assert_eq!(detail["conversation"]["org_id"], json!(t.a));

    // A plain member cannot list the org's chats.
    let org_list = "/v1/conversations?scope=org";
    let (status, _) = call_in(app, "GET", org_list, "mia", Some(&t.a), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // The admin can, and each read is audited.
    let before = app.audit.events().len();
    let (status, list) = call_in(app, "GET", org_list, "adam", Some(&t.a), None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(ids(&list), vec![chat.clone()]);
    assert_eq!(list["data"][0]["user_id"], json!(t.mia));
    // An admin reads in the org named by the header; without it the chat is not theirs.
    let (status, _) = call(app, "GET", &path, "adam", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, read) = call_in(app, "GET", &path, "adam", Some(&t.a), None).await;
    assert_eq!(status, StatusCode::OK, "{read}");
    let export = format!("/v1/conversations/{chat}/export?format=json");
    let (status, _) = call_in(app, "GET", &export, "adam", Some(&t.a), None).await;
    assert_eq!(status, StatusCode::OK);
    let reads = app.audit.events()[before..]
        .iter()
        .filter(|e| e.action == "org.content.read")
        .count();
    assert_eq!(reads, 3);

    // Reading is not writing: the admin cannot answer in, rename or delete her chat.
    for (method, target, body) in [
        ("POST", format!("{path}/messages"), json!({"content": "x"})),
        ("PATCH", path.clone(), json!({"title": "x"})),
        ("DELETE", path.clone(), json!({})),
    ] {
        let (status, _) = call_in(app, method, &target, "adam", Some(&t.a), Some(body)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {target}");
    }

    // Org links open only for signed-in members of the org.
    let (status, share) = call(
        app,
        "POST",
        &format!("{path}/shares"),
        "mia",
        Some(json!({"visibility": "org"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{share}");
    let public = format!("/public/shares/{}", share["token"].as_str().unwrap());
    let (status, _) = call(app, "GET", &public, "olive", None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = call(app, "GET", &public, "otto", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let response = send(&app.state, get(&public, None)).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    // The owner of another org sees nothing of it.
    for target in [
        path.clone(),
        export.clone(),
        format!("{path}/artifacts"),
        format!("{path}/shares"),
    ] {
        for org in [None, Some(t.b.as_str())] {
            let (status, _) = call_in(app, "GET", &target, "otto", org, None).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{target}");
        }
    }
    let (status, list) = call_in(app, "GET", org_list, "otto", Some(&t.b), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ids(&list), Vec::<String>::new());
    let (status, _) = call_in(app, "GET", org_list, "otto", Some(&t.a), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "not a member of org a");
}

#[tokio::test]
async fn someone_who_left_cannot_reach_the_org_chats() {
    let t = orgs().await;
    let app = &t.app;
    let chat = new_chat(app, "mia", Some(&t.a)).await;
    let detail = say(app, "mia", &chat, "Plans").await;
    let msg = last(&detail)["id"].as_str().unwrap().to_owned();
    let path = format!("/v1/conversations/{chat}");
    let (status, share) = call(
        app,
        "POST",
        &format!("{path}/shares"),
        "mia",
        Some(json!({"visibility": "org"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{share}");
    let token = share["token"].as_str().unwrap().to_owned();
    let (status, project) = call_in(
        app,
        "POST",
        "/v1/projects",
        "mia",
        Some(&t.a),
        Some(json!({"name": "Plans"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let project = format!("/v1/projects/{}", project["id"].as_str().unwrap());
    let personal = new_chat(app, "mia", None).await;

    leave(&t).await;

    for (method, target, body) in [
        ("GET", path.clone(), None),
        ("PATCH", path.clone(), Some(json!({"title": "x"}))),
        ("DELETE", path.clone(), None),
        (
            "POST",
            format!("{path}/messages"),
            Some(json!({"content": "x"})),
        ),
        (
            "POST",
            format!("{path}/messages/{msg}/regenerate"),
            Some(json!({})),
        ),
        ("POST", format!("{path}/stop"), None),
        ("GET", format!("{path}/export?format=json"), None),
        ("GET", format!("{path}/artifacts"), None),
        ("GET", format!("{path}/shares"), None),
        (
            "POST",
            format!("{path}/shares"),
            Some(json!({"visibility": "org"})),
        ),
        ("GET", format!("/public/shares/{token}"), None),
        ("GET", project.clone(), None),
        ("PATCH", project.clone(), Some(json!({"name": "x"}))),
        ("DELETE", project.clone(), None),
    ] {
        let (status, body) = call(app, method, &target, "mia", body).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {target}: {body}");
    }
    // Her lists no longer show the org's rows; her own chat stays hers.
    let (_, list) = call(app, "GET", "/v1/conversations", "mia", None).await;
    assert_eq!(ids(&list), vec![personal]);
    let (_, projects) = call(app, "GET", "/v1/projects", "mia", None).await;
    assert_eq!(ids(&projects), Vec::<String>::new());

    // The org keeps it: the owner still reads it, and lists the project.
    let (status, _) = call_in(app, "GET", &path, "olive", Some(&t.a), None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, list) = call_in(
        app,
        "GET",
        "/v1/projects?scope=org",
        "olive",
        Some(&t.a),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(ids(&list).len(), 1);
}

#[tokio::test]
async fn org_files_follow_the_same_rules() {
    let t = orgs().await;
    let app = &t.app;
    let boundary = "XBOUNDARY";
    let body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"purpose\"\r\n\r\nuser_data\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"notes.txt\"\r\nContent-Type: text/plain\r\n\r\nhello\r\n--{boundary}--\r\n"
    );
    let request = req("POST", "/v1/files")
        .header("authorization", "Bearer mia")
        .header("x-manthan-org", &t.a)
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(axum::body::Body::from(body))
        .unwrap();
    let response = send(&app.state, request).await;
    let status = response.status();
    let file = json(response).await;
    assert!(status.is_success(), "{file}");
    let file = format!("/v1/files/{}", file["id"].as_str().unwrap());

    let (status, _) = call_in(app, "GET", &file, "adam", Some(&t.a), None).await;
    assert_eq!(status, StatusCode::OK, "an org admin reads org files");
    let (status, _) = call(app, "GET", &file, "otto", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, list) = call_in(app, "GET", "/v1/files?scope=org", "adam", Some(&t.a), None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(ids(&list).len(), 1);

    leave(&t).await;
    for (method, target) in [
        ("GET", file.clone()),
        ("GET", format!("{file}/content")),
        ("DELETE", file.clone()),
    ] {
        let (status, _) = call(app, method, &target, "mia", None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {target}");
    }
    let (_, mine) = call(app, "GET", "/v1/files", "mia", None).await;
    assert_eq!(ids(&mine), Vec::<String>::new());
    let (status, _) = call_in(app, "GET", &file, "olive", Some(&t.a), None).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn the_chat_page_is_served_only_while_its_flag_is_on() {
    let app = TestApp::new();
    let response = send(&app.state, get("/chat/", None)).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    app.flags.set("features.web_chat_ui", json!(true));
    let response = send(&app.state, get("/chat/c/cnv_1", None)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let html = text(response).await;
    assert!(html.contains(r#"content="/chat""#), "{html}");
    assert!(
        html.contains(r#"name="manthan-console" content="/ui""#),
        "{html}"
    );
    let response = send(&app.state, get("/chat", None)).await;
    assert!(response.status().is_redirection());

    // A saved light or dark choice (the one cookie shared with the front page and the console)
    // is on the page before the app runs. The chat's old cookie is not read any more: the chat
    // moves it into the shared one.
    for (cookie, expected) in [
        ("a=b; manthan_theme=dark", Some("dark")),
        ("manthan_theme=light", Some("light")),
        ("manthan_theme=system", None),
        ("manthan_theme=\"><script>", None),
        ("manthan_chat_theme=dark", None),
        ("manthan_theme=dark; manthan_chat_theme=light", Some("dark")),
    ] {
        let request = req("GET", "/chat/")
            .header("cookie", cookie)
            .body(axum::body::Body::empty())
            .unwrap();
        let html = text(send(&app.state, request).await).await;
        match expected {
            Some(mode) => assert!(
                html.contains(&format!(r#"<html data-theme="{mode}" "#)),
                "{cookie}: {html}"
            ),
            None => assert!(!html.contains("data-theme"), "{cookie}: {html}"),
        }
    }
}

/// The chat settings' `theme` is another name for the account's choice: what one writes, the
/// other reads.
#[tokio::test]
async fn the_chat_settings_theme_is_the_account_theme() {
    let app = TestApp::new();
    app.flags.set("features.web_chat_ui", json!(true));
    person(&app, "ann", Role::Member).await;
    let (_, settings) = call(&app, "GET", "/v1/me/chat-settings", "ann", None).await;
    assert_eq!(settings["theme"], "system");
    let (_, prefs) = call(&app, "GET", "/v1/me/preferences", "ann", None).await;
    assert_eq!(prefs, json!({"object": "preferences", "theme": null}));

    // Written through the chat settings, kept with the account.
    let body = json!({"theme": "dark"});
    let (status, settings) = call(&app, "PATCH", "/v1/me/chat-settings", "ann", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{settings}");
    assert_eq!(settings["theme"], "dark");
    let (_, prefs) = call(&app, "GET", "/v1/me/preferences", "ann", None).await;
    assert_eq!(prefs["theme"], "dark");

    // Written with the account, read through the chat settings.
    let body = json!({"theme": "light"});
    let (status, prefs) = call(&app, "PATCH", "/v1/me/preferences", "ann", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{prefs}");
    assert_eq!(prefs["theme"], "light");
    let (_, settings) = call(&app, "GET", "/v1/me/chat-settings", "ann", None).await;
    assert_eq!(settings["theme"], "light");

    // A bad value changes nothing, through either name.
    let body = json!({"theme": "purple"});
    let (status, _) = call(&app, "PATCH", "/v1/me/chat-settings", "ann", Some(body)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (_, settings) = call(&app, "GET", "/v1/me/chat-settings", "ann", None).await;
    assert_eq!(settings["theme"], "light");
    let body = json!({"theme": "purple"});
    let (status, _) = call(&app, "PATCH", "/v1/me/preferences", "ann", Some(body)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn the_retention_sweep_deletes_old_chats_only_when_set() {
    let app = TestApp::new();
    app.flags.set("features.web_chat_ui", json!(true));
    person(&app, "ann", Role::Member).await;
    let old = new_chat(&app, "ann", None).await;
    app.clock.advance(std::time::Duration::from_hours(10 * 24));
    let fresh = new_chat(&app, "ann", None).await;
    assert_eq!(
        manthan_gateway::chat::retention_sweep_once(&app.state)
            .await
            .unwrap(),
        0,
        "kept forever by default"
    );
    app.flags.set("chat.retention", json!("7d"));
    assert_eq!(
        manthan_gateway::chat::retention_sweep_once(&app.state)
            .await
            .unwrap(),
        1
    );
    let (_, list) = call(&app, "GET", "/v1/conversations", "ann", None).await;
    assert_eq!(ids(&list), vec![fresh]);
    let (status, _) = call(
        &app,
        "GET",
        &format!("/v1/conversations/{old}"),
        "ann",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn thinking_is_stored_shown_only_with_its_flag_and_never_sent_back() {
    let (app, spy) = spied();
    app.flags.set("features.web_chat_ui", json!(true));
    person(&app, "ann", Role::Member).await;
    *spy.thinking.lock().unwrap() = Some("Let me think about otters.".into());
    let chat = new_chat(&app, "ann", None).await;
    let path = format!("/v1/conversations/{chat}/messages");

    // Flag off: no thinking stored or streamed, and no effort sent to the model.
    app.flags.set("features.reasoning_content", json!(false));
    let body = json!({"content": "Hi", "stream": false, "reasoning_effort": "high"});
    let (status, detail) = call(&app, "POST", &path, "ann", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert!(!detail.to_string().contains("otters"), "{detail}");
    assert!(spy.last().reasoning_effort.is_none());

    app.flags.set("features.reasoning_content", json!(true));
    let (status, _) = call(
        &app,
        "POST",
        &path,
        "ann",
        Some(json!({"content": "x", "reasoning_effort": "huge"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let response = send(
        &app.state,
        json_req(
            "POST",
            &path,
            Some("ann"),
            &json!({"content": "Otters?", "stream": true, "reasoning_effort": "high"}),
        ),
    )
    .await;
    let body = text(response).await;
    let events: Vec<Value> = body
        .lines()
        .filter_map(|l| l.strip_prefix("data: "))
        .map(|d| serde_json::from_str(d).unwrap())
        .collect();
    let kinds: Vec<&str> = events.iter().map(|e| e["type"].as_str().unwrap()).collect();
    let thinking = kinds
        .iter()
        .position(|k| *k == "reasoning")
        .expect("a reasoning event");
    let answer = kinds
        .iter()
        .position(|k| *k == "delta")
        .expect("a delta event");
    assert!(thinking < answer, "{kinds:?}");
    assert_eq!(spy.last().reasoning_effort.as_deref(), Some("high"));
    let done = events.last().unwrap();
    let parts = done["message"]["content"].as_array().unwrap();
    assert_eq!(parts[0]["type"], "reasoning", "{done}");
    assert_eq!(parts[0]["text"], "Let me think about otters.");
    assert!(parts[0]["seconds"].as_u64().is_some());

    // The next request carries the earlier answer's text, not its thinking.
    *spy.thinking.lock().unwrap() = None;
    say(&app, "ann", &chat, "And beavers?").await;
    let sent = sent(&spy);
    assert!(sent.contains("tok0"), "{sent}");
    assert!(!sent.contains("Let me think about otters."), "{sent}");
    // Shared pages and exports in Markdown show no thinking either.
    app.flags.set("chat.export.enabled", json!(true));
    let response = send(
        &app.state,
        get(
            &format!("/v1/conversations/{chat}/export?format=markdown"),
            Some("ann"),
        ),
    )
    .await;
    assert!(!text(response).await.contains("Let me think"));
}

#[tokio::test]
async fn an_answer_cut_at_the_length_limit_is_marked_truncated() {
    let (app, spy) = spied();
    app.flags.set("features.web_chat_ui", json!(true));
    person(&app, "ann", Role::Member).await;
    // More words than the model may write in one answer: the stream ends with `length`.
    spy.inner.set(MockBehaviour {
        tokens: vec!["word ".to_owned(); 9000],
        ..MockBehaviour::default()
    });
    let chat = new_chat(&app, "ann", None).await;
    let detail = say(&app, "ann", &chat, "Write a long story").await;
    let answer = last(&detail);
    assert_eq!(answer["status"], "truncated", "{}", answer["finish_reason"]);
    assert_eq!(answer["finish_reason"], "length");
    // A finished answer stays complete.
    spy.inner.set(MockBehaviour::default());
    let detail = say(&app, "ann", &chat, "Continue exactly where you stopped.").await;
    let answer = last(&detail);
    assert_eq!(answer["status"], "complete", "{answer}");
    assert_eq!(answer["finish_reason"], "stop");
}

#[tokio::test]
async fn stop_ends_an_answer_while_it_streams() {
    let mut app = TestApp::new();
    let spy = Spy::new(MockBehaviour {
        tokens: (0..400).map(|i| format!("tok{i} ")).collect(),
        latency: std::time::Duration::from_millis(25),
        ..MockBehaviour::default()
    });
    with_spy(&mut app, &spy);
    app.flags.set("features.web_chat_ui", json!(true));
    person(&app, "ann", Role::Member).await;
    let chat = new_chat(&app, "ann", None).await;
    let state = app.state.clone();
    let path = format!("/v1/conversations/{chat}/messages");
    let started = std::time::Instant::now();
    let streaming = tokio::spawn(async move {
        let request = json_req(
            "POST",
            &path,
            Some("ann"),
            &json!({"content": "Count", "stream": true, "max_tokens": 1000}),
        );
        text(send(&state, request).await).await
    });
    // Let it write a few tokens (the whole answer would take 10 s).
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let stop = format!("/v1/conversations/{chat}/stop");
    let (status, body) = call(&app, "POST", &stop, "ann", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["stopped"], true, "{body}");
    let body = tokio::time::timeout(std::time::Duration::from_secs(3), streaming)
        .await
        .expect("the stream ended soon after the stop")
        .unwrap();
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    let events: Vec<Value> = body
        .lines()
        .filter_map(|l| l.strip_prefix("data: "))
        .map(|d| serde_json::from_str(d).unwrap())
        .collect();
    let written: String = events.iter().filter_map(|e| e["delta"].as_str()).collect();
    assert!(written.starts_with("tok0 "), "{written}");
    assert!(!written.contains("tok399"), "cut short: {written}");

    let (_, detail) = call(
        &app,
        "GET",
        &format!("/v1/conversations/{chat}"),
        "ann",
        None,
    )
    .await;
    let answer = last(&detail);
    assert_eq!(answer["status"], "stopped", "{answer}");
    let kept = answer["content"][0]["text"].as_str().unwrap();
    assert!(
        kept.starts_with("tok0 "),
        "what was written is kept: {kept}"
    );
    // Nothing is left to stop.
    let (_, again) = call(&app, "POST", &stop, "ann", None).await;
    assert_eq!(again["stopped"], false);
}
