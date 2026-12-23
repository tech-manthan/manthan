//! Plan limits → 429 with `Retry-After`, and the daily token quota across a restart.

use manthan_e2e::Server;
use manthan_protocol::manthan::Role;
use reqwest::Method;
use serde_json::json;

/// Makes plan `name` with the given limits and puts `email` on it.
async fn plan_for(
    server: &Server,
    admin: &str,
    name: &str,
    rpm: u32,
    tokens_per_day: u64,
    email: &str,
) {
    let r = server
        .post(
            "/admin/plans",
            admin,
            json!({"name": name, "display_name": name, "rpm": rpm, "tokens_per_day": tokens_per_day,
                   "concurrent_streams": 2, "max_context": 4096, "max_output_tokens": 512,
                   "allowed_models": ["*"]}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.text);
    let user = server.user(email, Role::Member).await;
    let r = server
        .call(
            Method::PATCH,
            &format!("/admin/users/{}", user.user.id),
            admin,
            Some(json!({"plan": name})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.text);
}

fn retry_after(r: &manthan_e2e::Resp) -> u64 {
    r.header("retry-after")
        .unwrap_or_else(|| panic!("429 without retry-after: {:?}", r.headers))
        .parse()
        .expect("seconds")
}

/// Requests per minute: the third request in a minute on an `rpm = 2` plan is 429
/// `rate_limit_exceeded` with `Retry-After` and the OpenAI rate-limit headers.
#[tokio::test]
async fn rpm_limit_returns_429_with_retry_after() {
    let server = Server::start("").await;
    let (_, admin) = server.admin().await;
    plan_for(
        &server,
        &admin,
        "tiny-rpm",
        2,
        1_000_000,
        "rpm@example.test",
    )
    .await;
    let token = server.login("rpm@example.test").await;
    for _ in 0..2 {
        let r = server.chat(&token, "hi").await;
        assert_eq!(r.status, 200, "{}", r.text);
        assert_eq!(r.header("x-ratelimit-limit-requests").as_deref(), Some("2"));
    }
    let r = server.chat(&token, "hi").await;
    assert_eq!(r.status, 429, "{}", r.text);
    assert!(retry_after(&r) >= 1);
    assert_eq!(
        r.header("x-ratelimit-remaining-requests").as_deref(),
        Some("0")
    );
    assert_eq!(r.body["error"]["type"], "rate_limit_error", "{}", r.text);
    // Another user is not affected.
    server.user("other@example.test", Role::Member).await;
    let other = server.login("other@example.test").await;
    assert_eq!(server.chat(&other, "hi").await.status, 200);
    server.stop().await;
}

/// Threat: T-DATA-05. `daily_tokens_reseeded_after_restart`: tokens used today are counted
/// again after a restart (from `usage_events`), so the quota is still exceeded: 429
/// `tokens_per_day_exceeded` with `Retry-After`.
#[tokio::test]
async fn daily_tokens_reseeded_after_restart() {
    let server = Server::start("").await;
    let (_, admin) = server.admin().await;
    // The mock answers 16 tokens per request (`max_tokens` 16); 100 tokens a day allow a few.
    plan_for(
        &server,
        &admin,
        "tiny-tokens",
        1000,
        100,
        "quota@example.test",
    )
    .await;
    let token = server.login("quota@example.test").await;
    let small = json!({"model": manthan_e2e::MODEL, "max_tokens": 16,
                       "messages": [{"role": "user", "content": "hi"}]});
    let r = server
        .post("/v1/chat/completions", &token, small.clone())
        .await;
    assert_eq!(r.status, 200, "{}", r.text);
    let mut refused = None;
    for _ in 0..20 {
        let r = server
            .post("/v1/chat/completions", &token, small.clone())
            .await;
        if r.status == 429 {
            refused = Some(r);
            break;
        }
    }
    let r = refused.expect("the token quota is enforced");
    assert_eq!(r.code(), "tokens_per_day_exceeded", "{}", r.text);
    assert!(retry_after(&r) >= 1);

    let dir = server.stop().await;
    let server = Server::start_in(dir).await;
    let token = server.login("quota@example.test").await;
    let r = server.post("/v1/chat/completions", &token, small).await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (429, "tokens_per_day_exceeded"),
        "{}",
        r.text
    );
    assert!(retry_after(&r) >= 1);
    server.stop().await;
}
