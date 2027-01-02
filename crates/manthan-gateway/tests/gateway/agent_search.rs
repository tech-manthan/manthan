//! `POST /v1/agent/web_search`: the coding agent's web search through this server's SearXNG
//! provider, here a fake SearXNG on this machine. Flags, auth, limits, provider failures, and
//! the agent's own client (`ServerSearch`) against the real router.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{RawQuery, State};
use axum::response::{IntoResponse, Response};
use http::StatusCode;
use manthan_auth::testing::{api_key, session, user};
use manthan_gateway::chat::{ChatRuntime, FetchSettings, SearxngSearch};
use manthan_gateway::testing::TestApp;
use manthan_protocol::manthan::{ApiKeyScope, Role};
use manthan_protocol::time::Clock as _;
use manthan_tools::web_search::{SearchError, SearchQuery, ServerSearch, WebSearchProvider as _};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::common::*;

const PATH: &str = "/v1/agent/web_search";

/// One answer of the fake SearXNG.
#[derive(Clone)]
struct Answer {
    status: u16,
    headers: Vec<(&'static str, String)>,
    body: String,
    delay: Duration,
}

impl Answer {
    fn ok(body: &Value) -> Self {
        Self {
            status: 200,
            headers: vec![("content-type", "application/json".into())],
            body: body.to_string(),
            delay: Duration::ZERO,
        }
    }
    fn status(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: String::new(),
            delay: Duration::ZERO,
        }
    }
}

#[derive(Default)]
struct Fake {
    answers: VecDeque<Answer>,
    /// The query strings of the requests, in order.
    queries: Vec<String>,
}

type Shared = Arc<Mutex<Fake>>;

async fn fake_searxng(State(fake): State<Shared>, RawQuery(query): RawQuery) -> Response {
    let answer = {
        let mut f = fake.lock().unwrap();
        f.queries.push(query.unwrap_or_default());
        f.answers.pop_front().unwrap_or_else(|| Answer::status(500))
    };
    tokio::time::sleep(answer.delay).await;
    let mut response = (
        StatusCode::from_u16(answer.status).unwrap(),
        answer.body.clone(),
    )
        .into_response();
    for (name, value) in &answer.headers {
        response.headers_mut().insert(*name, value.parse().unwrap());
    }
    response
}

/// A fake SearXNG under `/searx/` on 127.0.0.1.
async fn start_fake() -> (String, Shared) {
    let fake: Shared = Arc::default();
    let router = axum::Router::new()
        .route("/searx/search", axum::routing::get(fake_searxng))
        .with_state(fake.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/searx", listener.local_addr().unwrap());
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    (base, fake)
}

fn push(fake: &Shared, answer: Answer) {
    fake.lock().unwrap().answers.push_back(answer);
}

fn queries(fake: &Shared) -> Vec<String> {
    fake.lock().unwrap().queries.clone()
}

/// The test app with the provider at `base` (timeout `timeout`), search off by flags.
fn with_provider(base: &str, timeout: Duration) -> TestApp {
    let mut app = app();
    let searxng = manthan_config::SearxngConfig {
        base_url: base.to_owned(),
        timeout,
    };
    let mut config = (*app.state.config).clone();
    config.web_search.searxng = searxng.clone();
    app.state.config = Arc::new(config);
    let search = SearxngSearch::from_config(&searxng).expect("a valid base URL");
    app.state.chat =
        Arc::new(ChatRuntime::new(FetchSettings::default()).with_search(Arc::new(search)));
    app
}

fn turn_on(app: &TestApp) {
    app.flags.set("web_search.provider", json!("searxng"));
    app.flags.set("chat.tools.web_search.enabled", json!(true));
}

fn results(n: usize) -> Value {
    let items: Vec<Value> = (0..n)
        .map(|i| {
            json!({"title": format!("Result {i}"), "url": format!("https://r{i}.test/page"),
                   "content": format!("snippet {i}")})
        })
        .collect();
    json!({ "results": items })
}

fn search(bearer: Option<&str>, body: &Value) -> http::Request<axum::body::Body> {
    json_req("POST", PATH, bearer, body)
}

#[tokio::test]
async fn a_search_goes_through_the_provider_with_the_admin_limits() {
    let (base, fake) = start_fake().await;
    let app = with_provider(&base, Duration::from_secs(5));
    turn_on(&app);
    app.flags.set("web_search.max_results", json!(3));
    app.flags.set("web_search.safe_search", json!(1));
    let body = json!({"results": [
        {"title": "A", "url": "https://a.test/x", "content": "alpha", "publishedDate": "2026-01-01"},
        {"title": "Bad", "url": "javascript:alert(1)", "content": "no"},
        {"title": "B", "url": "http://b.test/", "content": "beta"},
        {"title": "C", "url": "https://c.test/", "content": "gamma"},
        {"title": "D", "url": "https://d.test/", "content": "delta"}
    ]});
    push(&fake, Answer::ok(&body));
    let response = send(
        &app.state,
        search(
            Some(KEY),
            &json!({"q": "  otters sleep  ", "limit": 10, "language": "en", "safe": 0}),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let answer = json(response).await;
    assert_eq!(
        answer,
        json!({"results": [
            {"title": "A", "url": "https://a.test/x", "snippet": "alpha", "published": "2026-01-01"},
            {"title": "B", "url": "http://b.test/", "snippet": "beta", "published": null},
            {"title": "C", "url": "https://c.test/", "snippet": "gamma", "published": null}
        ]})
    );
    let seen = queries(&fake);
    assert_eq!(seen.len(), 1);
    let pairs: Vec<(String, String)> = url::form_urlencoded::parse(seen[0].as_bytes())
        .into_owned()
        .collect();
    let get = |k: &str| pairs.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    assert_eq!(get("q"), Some("otters sleep"));
    assert_eq!(get("format"), Some("json"));
    // Never less strict than the admin's level.
    assert_eq!(get("safesearch"), Some("1"));
    assert_eq!(get("language"), Some("en"));

    // A stricter level is kept; without limit and safe the admin's values apply.
    push(&fake, Answer::ok(&results(8)));
    let response = send(
        &app.state,
        search(Some(MEMBER), &json!({"q": "x", "safe": 2})),
    )
    .await;
    assert_eq!(json(response).await["results"].as_array().unwrap().len(), 3);
    push(&fake, Answer::ok(&results(1)));
    let response = send(
        &app.state,
        search(Some(KEY), &json!({"q": "y", "limit": 1})),
    )
    .await;
    assert_eq!(json(response).await["results"][0]["title"], "Result 0");
    let seen = queries(&fake);
    assert!(seen[1].contains("safesearch=2"), "{}", seen[1]);
    assert!(seen[2].contains("safesearch=1"), "{}", seen[2]);
    assert!(!seen[2].contains("language="), "{}", seen[2]);
}

#[tokio::test]
async fn search_is_not_found_until_both_flags_and_a_provider_are_there() {
    let (base, searx) = start_fake().await;
    let app = with_provider(&base, Duration::from_secs(5));
    let body = json!({"q": "x", "limit": 5, "safe": 1});
    // Default: provider off, tool off.
    assert_eq!(
        error(send(&app.state, search(Some(KEY), &body)).await).await,
        (StatusCode::NOT_FOUND, "not_found".to_owned())
    );
    app.flags.set("web_search.provider", json!("searxng"));
    assert_eq!(
        send(&app.state, search(Some(KEY), &body)).await.status(),
        StatusCode::NOT_FOUND,
        "chat.tools.web_search.enabled is still off"
    );
    app.flags.set("web_search.provider", json!("off"));
    app.flags.set("chat.tools.web_search.enabled", json!(true));
    assert_eq!(
        send(&app.state, search(Some(KEY), &body)).await.status(),
        StatusCode::NOT_FOUND,
        "web_search.provider is off"
    );
    // Off answers 404 even for a body that is not valid.
    assert_eq!(
        send(&app.state, search(Some(KEY), &json!({"nope": 1})))
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    // Both on, but no provider set up on this server.
    let unset = app_without_provider();
    turn_on(&unset);
    assert_eq!(
        send(&unset.state, search(Some(KEY), &body)).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(queries(&searx).len(), 0, "nothing reached the provider");
}

fn app_without_provider() -> TestApp {
    app()
}

#[tokio::test]
async fn callers_need_a_key_with_the_inference_scope() {
    let (base, fake) = start_fake().await;
    let app = with_provider(&base, Duration::from_secs(5));
    turn_on(&app);
    let body = json!({"q": "x", "limit": 5, "safe": 1});
    let (status, _) = error(send(&app.state, search(None, &body)).await).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = error(send(&app.state, search(Some("mk_live_unknown"), &body)).await).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        error(send(&app.state, search(Some(KEY_NO_SCOPE), &body)).await).await,
        (StatusCode::FORBIDDEN, "insufficient_scope".to_owned())
    );
    let mut unverified = user(Role::Member);
    unverified.email_verified = false;
    app.auth.insert(
        "mk_live_unverified",
        api_key(unverified, vec![ApiKeyScope::Inference]),
    );
    app.flags
        .set("auth.email_verification.required", json!(true));
    assert_eq!(
        error(send(&app.state, search(Some("mk_live_unverified"), &body)).await).await,
        (StatusCode::FORBIDDEN, "email_not_verified".to_owned())
    );
    assert_eq!(queries(&fake).len(), 0, "nothing reached the provider");
}

#[tokio::test]
async fn bad_queries_are_refused_before_the_provider() {
    let (base, fake) = start_fake().await;
    let app = with_provider(&base, Duration::from_secs(5));
    turn_on(&app);
    let long = "x".repeat(401);
    for (body, param) in [
        (json!({"q": "   "}), "q"),
        (json!({"q": long}), "q"),
        (json!({"q": "x", "limit": 0}), "limit"),
        (json!({"q": "x", "limit": 21}), "limit"),
        (json!({"q": "x", "safe": 3}), "safe"),
        (json!({"q": "x", "language": "en; rm -rf"}), "language"),
        (json!({"q": "x", "language": "a".repeat(36)}), "language"),
    ] {
        let response = send(&app.state, search(Some(KEY), &body)).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{body}");
        let answer = json(response).await;
        assert_eq!(answer["error"]["code"], "invalid_body", "{body}");
        assert_eq!(answer["error"]["param"], param, "{body}");
    }
    for body in [
        json!({"limit": 3}),
        json!({"q": "x", "limit": 300}),
        json!([1]),
    ] {
        let response = send(&app.state, search(Some(KEY), &body)).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{body}");
    }
    assert_eq!(queries(&fake).len(), 0, "nothing reached the provider");
}

#[tokio::test]
async fn provider_failures_become_clear_errors() {
    let (base, fake) = start_fake().await;
    let app = with_provider(&base, Duration::from_millis(400));
    turn_on(&app);
    let body = json!({"q": "x"});

    push(&fake, Answer::status(500));
    assert_eq!(
        error(send(&app.state, search(Some(KEY), &body)).await).await,
        (StatusCode::BAD_GATEWAY, "upstream_error".to_owned())
    );

    push(
        &fake,
        Answer {
            body: "<html>not json</html>".into(),
            ..Answer::status(200)
        },
    );
    assert_eq!(
        error(send(&app.state, search(Some(KEY), &body)).await).await,
        (StatusCode::BAD_GATEWAY, "upstream_error".to_owned())
    );

    push(
        &fake,
        Answer {
            headers: vec![("retry-after", "7".into())],
            ..Answer::status(429)
        },
    );
    let response = send(&app.state, search(Some(KEY), &body)).await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(response.headers()["retry-after"], "7");
    let answer = json(response).await;
    assert_eq!(answer["error"]["code"], "rate_limit_exceeded");
    assert_eq!(answer["error"]["param"], "web_search");

    push(
        &fake,
        Answer {
            delay: Duration::from_secs(3),
            ..Answer::ok(&results(1))
        },
    );
    let started = std::time::Instant::now();
    let response = send(&app.state, search(Some(KEY), &body)).await;
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "the timeout holds"
    );
    assert_eq!(
        error(response).await,
        (StatusCode::GATEWAY_TIMEOUT, "backend_timeout".to_owned())
    );

    // The details never reach the caller.
    push(&fake, Answer::status(503));
    let text = text(send(&app.state, search(Some(KEY), &body)).await).await;
    assert!(!text.contains("searx") && !text.contains("503"), "{text}");
}

#[tokio::test]
async fn an_unreachable_provider_is_an_upstream_error() {
    // Nothing listens on this port once the listener is dropped.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    drop(listener);
    // Windows retries a refused connection for about two seconds before it fails, so the
    // timeout is well above that: the refusal, not the timeout, must decide.
    let app = with_provider(&base, Duration::from_secs(15));
    turn_on(&app);
    assert_eq!(
        error(send(&app.state, search(Some(KEY), &json!({"q": "x"}))).await).await,
        (StatusCode::BAD_GATEWAY, "upstream_error".to_owned())
    );
}

#[tokio::test]
async fn searches_count_against_the_plans_requests_per_minute() {
    let (base, fake) = start_fake().await;
    let mut app = with_provider(&base, Duration::from_secs(5));
    app.state.attempts = Arc::new(manthan_auth::MemoryAttemptLimiter::new(app.clock.clone()));
    turn_on(&app);
    let mut u = user(Role::Member);
    let mut plan = (*u.plan).clone();
    plan.rpm = 2;
    u.plan = Arc::new(plan);
    app.auth
        .insert("mk_live_two", api_key(u, vec![ApiKeyScope::Inference]));
    let body = json!({"q": "x"});
    for _ in 0..2 {
        push(&fake, Answer::ok(&results(1)));
        let response = send(&app.state, search(Some("mk_live_two"), &body)).await;
        assert_eq!(response.status(), StatusCode::OK);
    }
    let response = send(&app.state, search(Some("mk_live_two"), &body)).await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    let retry: u64 = response.headers()["retry-after"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((1..=60).contains(&retry), "{retry}");
    assert_eq!(json(response).await["error"]["code"], "rate_limit_exceeded");
    assert_eq!(queries(&fake).len(), 2, "the refused search was not sent");
    // Others have their own budget; a minute later it is full again.
    push(&fake, Answer::ok(&results(1)));
    assert_eq!(
        send(&app.state, search(Some(KEY), &body)).await.status(),
        StatusCode::OK
    );
    app.clock.advance(Duration::from_secs(61));
    push(&fake, Answer::ok(&results(1)));
    assert_eq!(
        send(&app.state, search(Some("mk_live_two"), &body))
            .await
            .status(),
        StatusCode::OK
    );
}

#[tokio::test]
async fn a_used_up_monthly_quota_stops_searches_too() {
    let (base, fake) = start_fake().await;
    let app = with_provider(&base, Duration::from_secs(5));
    turn_on(&app);
    let mut u = user(Role::Member);
    let mut plan = (*u.plan).clone();
    plan.tokens_per_month = 10;
    u.plan = Arc::new(plan);
    let id = u.id;
    app.auth.insert("capped", session(u, app.clock.now()));
    app.flags.set("plans.monthly_quota.enabled", json!(true));
    push(&fake, Answer::ok(&results(1)));
    let body = json!({"q": "x"});
    assert_eq!(
        send(&app.state, search(Some("capped"), &body))
            .await
            .status(),
        StatusCode::OK
    );
    let subject = manthan_router::QuotaSubject {
        user_id: id,
        monthly_cap: 10,
        org: None,
    };
    app.state.quotas.record(&subject, 10).await;
    let response = send(&app.state, search(Some("capped"), &body)).await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    let answer = json(response).await;
    assert_eq!(answer["error"]["code"], "tokens_per_day_exceeded");
    assert_eq!(answer["error"]["param"], "tokens_per_month");
    assert_eq!(queries(&fake).len(), 1);
}

/// The router served on 127.0.0.1 with `public_url` pointing there, for the agent's client.
async fn serve(mut app: TestApp) -> (String, TestApp) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    with_public_url(&mut app.state, &base);
    let router = manthan_gateway::router(app.state.clone());
    tokio::spawn(async move {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
    });
    (base, app)
}

fn query(q: &str) -> SearchQuery {
    SearchQuery {
        q: q.into(),
        limit: 2,
        language: None,
        safe: 1,
    }
}

#[tokio::test]
async fn the_agents_client_reads_every_answer() {
    let (searx, fake) = start_fake().await;
    let mut app = with_provider(&searx, Duration::from_secs(5));
    app.state.attempts = Arc::new(manthan_auth::MemoryAttemptLimiter::new(app.clock.clone()));
    let mut u = user(Role::Member);
    let mut plan = (*u.plan).clone();
    plan.rpm = 2;
    u.plan = Arc::new(plan);
    app.auth
        .insert("mk_live_agent", api_key(u, vec![ApiKeyScope::Inference]));
    let (base, app) = serve(app).await;
    let client = |key: &str| ServerSearch::new(&base, key.into(), Duration::from_secs(5)).unwrap();
    let cancel = CancellationToken::new();
    let agent = client("mk_live_agent");

    // Off: the client says "not enabled".
    assert_eq!(
        agent.search(&query("x"), &cancel).await,
        Err(SearchError::Disabled)
    );
    turn_on(&app);
    push(&fake, Answer::ok(&results(4)));
    let found = agent.search(&query("otters"), &cancel).await.unwrap();
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].title, "Result 0");
    assert_eq!(found[0].url, "https://r0.test/page");
    assert_eq!(found[0].snippet, "snippet 0");
    assert!(queries(&fake)[0].contains("q=otters"));

    // The provider's failure, and then the plan's limit, as the client sees them.
    push(&fake, Answer::status(500));
    assert_eq!(
        agent.search(&query("x"), &cancel).await,
        Err(SearchError::Unavailable("HTTP 502".into()))
    );
    let Err(SearchError::RateLimited(Some(after))) = agent.search(&query("x"), &cancel).await
    else {
        panic!("rate limited")
    };
    assert!((1..=60).contains(&after), "{after}");

    // A wrong key is not "disabled".
    assert_eq!(
        client("mk_live_wrong").search(&query("x"), &cancel).await,
        Err(SearchError::Unavailable("HTTP 401".into()))
    );
}
