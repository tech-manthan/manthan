//! Flag overrides change behaviour live; clients cannot set flags.

use manthan_e2e::{EMBED_MODEL, MODEL, Server};
use manthan_protocol::manthan::Role;
use reqwest::Method;
use serde_json::{Value, json};

fn tool_request() -> Value {
    json!({
        "model": MODEL,
        "messages": [{"role": "user", "content": "weather?"}],
        "tools": [{"type": "function", "function": {"name": "weather", "parameters": {"type": "object", "properties": {}}}}]
    })
}

/// An override set through the admin API changes behaviour on the next request, `explain` names
/// the override as the source, and clearing it restores the default. Covers a model feature
/// (`features.tools`), the maintenance switch and a model kill switch.
#[tokio::test]
async fn flag_override_changes_behaviour_live() {
    let server = Server::start("").await;
    let (_, admin) = server.admin().await;
    server.user("f@example.test", Role::Member).await;
    let token = server.login("f@example.test").await;

    assert_eq!(
        server
            .post("/v1/chat/completions", &token, tool_request())
            .await
            .status,
        200
    );
    server
        .set_flag(&admin, "features.tools", json!(false))
        .await;
    let r = server
        .post("/v1/chat/completions", &token, tool_request())
        .await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (403, "feature_disabled"),
        "{}",
        r.text
    );
    let explain = server
        .get("/admin/flags/features.tools/explain", &admin)
        .await;
    assert_eq!(explain.body["source"], "override", "{}", explain.text);
    assert_eq!(explain.body["value"], false);
    let visible = server.get("/v1/flags", &token).await;
    assert_eq!(visible.status, 200, "{}", visible.text);
    assert!(visible.text.contains("features.tools"), "{}", visible.text);
    let r = server
        .call(
            Method::DELETE,
            "/admin/flags/features.tools/override",
            &admin,
            None,
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.text);
    assert_eq!(
        server
            .post("/v1/chat/completions", &token, tool_request())
            .await
            .status,
        200
    );

    // Maintenance: model routes 503, account routes keep working.
    server
        .set_flag(&admin, "ops.maintenance.enabled", json!(true))
        .await;
    let r = server.chat(&token, "hi").await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (503, "maintenance"),
        "{}",
        r.text
    );
    assert_eq!(server.get("/v1/me", &token).await.status, 200);
    server
        .set_flag(&admin, "ops.maintenance.enabled", json!(false))
        .await;
    assert_eq!(server.chat(&token, "hi").await.status, 200);

    // A model kill switch: the model disappears.
    server
        .set_flag(&admin, &format!("models.{MODEL}.enabled"), json!(false))
        .await;
    let r = server.chat(&token, "hi").await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (404, "model_not_found"),
        "{}",
        r.text
    );
    assert!(
        !server
            .get("/v1/models", &token)
            .await
            .text
            .contains(&format!("\"{MODEL}\""))
    );
    server
        .set_flag(&admin, &format!("models.{MODEL}.enabled"), json!(true))
        .await;
    assert_eq!(server.chat(&token, "hi").await.status, 200);

    // Embeddings on the on-demand mock model, then switched off.
    let embed = json!({"model": EMBED_MODEL, "input": ["a", "b"]});
    let r = server.post("/v1/embeddings", &token, embed.clone()).await;
    assert_eq!(r.status, 200, "{}", r.text);
    assert_eq!(r.body["data"].as_array().map(Vec::len), Some(2));
    server
        .set_flag(&admin, "features.embeddings", json!(false))
        .await;
    let r = server.post("/v1/embeddings", &token, embed).await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (403, "feature_disabled"),
        "{}",
        r.text
    );
    server.stop().await;
}

/// Threat: T-ADM-04. `client_sent_flag_values_are_ignored`: a header or body field naming a flag
/// does not turn `features.tools` back on.
#[tokio::test]
async fn client_sent_flag_values_are_ignored() {
    let server = Server::start("").await;
    let (_, admin) = server.admin().await;
    server.user("c@example.test", Role::Member).await;
    let token = server.login("c@example.test").await;
    server
        .set_flag(&admin, "features.tools", json!(false))
        .await;
    let mut body = tool_request();
    body["features"] = json!({"tools": true});
    body["flags"] = json!({"features.tools": true});
    let r = server
        .send(
            Method::POST,
            "/v1/chat/completions",
            &token,
            Some(body),
            &[
                ("x-manthan-flag-features.tools", "true"),
                ("x-manthan-flags", "features.tools=true"),
            ],
        )
        .await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (403, "feature_disabled"),
        "{}",
        r.text
    );
    server.stop().await;
}

/// Threat: T-PRIV-02. `me_reports_prompt_logging_state`: `/v1/me` shows the effective
/// `privacy.log_prompts` for the caller; a rule for one user turns it on for that user only.
#[tokio::test]
async fn me_reports_prompt_logging_state() {
    let server = Server::start("").await;
    let (_, admin) = server.admin().await;
    let watched = server.user("watched@example.test", Role::Member).await;
    server.user("other@example.test", Role::Member).await;
    let token = server.login("watched@example.test").await;
    let other = server.login("other@example.test").await;
    assert_eq!(
        server.get("/v1/me", &token).await.body["prompt_logging"],
        false
    );
    let r = server
        .post(
            "/admin/flags/privacy.log_prompts/rules",
            &admin,
            json!({"match": {"users": [watched.user.id.to_string()]}, "value": true,
                   "priority": 100, "enabled": true, "description": "e2e"}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.text);
    let me = server.get("/v1/me", &token).await;
    assert_eq!(me.body["prompt_logging"], true, "{}", me.text);
    assert_eq!(
        server.get("/v1/me", &other).await.body["prompt_logging"],
        false
    );
    // Enabling it is audited.
    assert_ne!(
        server.audit(&admin, "flag.rule.create").await,
        Vec::<Value>::new()
    );
    server.stop().await;
}
