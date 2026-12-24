//! API keys: authentication, scopes, ownership, the kill switch.

use manthan_e2e::{MODEL, Server};
use manthan_protocol::manthan::Role;
use reqwest::Method;
use serde_json::json;

/// API key auth on the model routes, streaming and not, and the `x-manthan-model` header.
#[tokio::test]
async fn api_key_authenticates_model_routes() {
    let server = Server::start("").await;
    server.user("k@example.test", Role::Member).await;
    let jwt = server.login("k@example.test").await;
    let (key, _) = server.api_key(&jwt, json!({"name": "cli"})).await;
    assert!(key.starts_with("mk_live_"), "{key}");

    let models = server.get("/v1/models", &key).await;
    assert_eq!(models.status, 200, "{}", models.text);
    assert!(models.text.contains(MODEL));
    let r = server.chat(&key, "hello").await;
    assert_eq!(r.status, 200, "{}", r.text);
    assert_eq!(r.header("x-manthan-model").as_deref(), Some(MODEL));
    assert_eq!(r.body["object"], "chat.completion");
    assert!(r.body["usage"]["completion_tokens"].as_u64().unwrap() > 0);
    assert!(r.header("x-ratelimit-limit-requests").is_some());

    let stream = server
        .post(
            "/v1/chat/completions",
            &key,
            json!({"model": MODEL, "stream": true, "messages": [{"role": "user", "content": "hi"}]}),
        )
        .await;
    assert_eq!(stream.status, 200);
    assert!(
        stream.text.trim_end().ends_with("data: [DONE]"),
        "{}",
        stream.text
    );

    // Garbage, a well-formed unknown key, and no key at all.
    for bad in [
        "mk_live_000000000000000000000000000000000000000000",
        "nonsense",
    ] {
        let r = server.get("/v1/models", bad).await;
        assert_eq!(r.status, 401, "{bad}: {}", r.text);
    }
    assert_eq!(server.get("/v1/models", "").await.status, 401);
    server.stop().await;
}

/// Threat: T-KEY-02. `api_key_scope_enforced`: a key with only `me:read` reads `/v1/me` but gets
/// 403 `insufficient_scope` on chat; keys never manage keys or invites.
#[tokio::test]
async fn api_key_scope_enforced() {
    let server = Server::start("").await;
    server.user("s@example.test", Role::Member).await;
    let jwt = server.login("s@example.test").await;
    let (key, _) = server
        .api_key(&jwt, json!({"name": "ro", "scopes": ["me:read"]}))
        .await;
    assert_eq!(server.get("/v1/me", &key).await.status, 200);
    let r = server.chat(&key, "hi").await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (403, "insufficient_scope"),
        "{}",
        r.text
    );
    let r = server.get("/v1/flags", &key).await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (403, "insufficient_scope"),
        "{}",
        r.text
    );
    server.stop().await;
}

/// Threat: T-KEY-01. `api_key_secret_never_returned_after_create`: neither the owner's list nor
/// the admin listing contains the key.
#[tokio::test]
async fn api_key_secret_never_returned_after_create() {
    let server = Server::start("").await;
    let (_, admin) = server.admin().await;
    let user = server.user("o@example.test", Role::Member).await;
    let jwt = server.login("o@example.test").await;
    let (key, id) = server.api_key(&jwt, json!({"name": "k"})).await;
    let own = server.get("/v1/me/api-keys", &jwt).await;
    let listed = server
        .get(&format!("/admin/users/{}/api-keys", user.user.id), &admin)
        .await;
    for r in [&own, &listed] {
        assert_eq!(r.status, 200, "{}", r.text);
        assert!(r.text.contains(&id), "{}", r.text);
        assert!(!r.text.contains(&key), "secret leaked: {}", r.text);
        for entry in r.body["data"].as_array().unwrap() {
            assert!(entry.get("key").is_none(), "{entry}");
        }
    }
    server.stop().await;
}

/// Threat: T-KEY-03. `api_keys_kill_switch_rejects_existing_keys`: the override
/// `auth.api_keys.enabled = false` refuses an existing key on the next request, without a
/// restart; clearing it brings the key back.
#[tokio::test]
async fn api_keys_kill_switch_rejects_existing_keys() {
    let server = Server::start("").await;
    let (_, admin) = server.admin().await;
    server.user("ks@example.test", Role::Member).await;
    let jwt = server.login("ks@example.test").await;
    let (key, _) = server.api_key(&jwt, json!({"name": "k"})).await;
    assert_eq!(server.get("/v1/models", &key).await.status, 200);
    server
        .set_flag(&admin, "auth.api_keys.enabled", json!(false))
        .await;
    let r = server.get("/v1/models", &key).await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (401, "invalid_api_key"),
        "{}",
        r.text
    );
    let r = server
        .call(
            Method::DELETE,
            "/admin/flags/auth.api_keys.enabled/override",
            &admin,
            None,
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.text);
    assert_eq!(server.get("/v1/models", &key).await.status, 200);
    server.stop().await;
}

/// Threat: T-ADM-06. `user_cannot_revoke_other_users_api_key`: B deleting A's key id gets 404 and
/// A's key keeps working.
#[tokio::test]
async fn user_cannot_revoke_other_users_api_key() {
    let server = Server::start("").await;
    server.user("a@example.test", Role::Member).await;
    server.user("b@example.test", Role::Member).await;
    let a = server.login("a@example.test").await;
    let b = server.login("b@example.test").await;
    let (key, id) = server.api_key(&a, json!({"name": "a"})).await;
    let r = server
        .call(Method::DELETE, &format!("/v1/me/api-keys/{id}"), &b, None)
        .await;
    assert_eq!(r.status, 404, "{}", r.text);
    assert_eq!(server.get("/v1/models", &key).await.status, 200);
    server.stop().await;
}

/// Threat: T-ADM-06. `user_cannot_revoke_other_users_invite`: with member invites on, B cannot
/// revoke A's invite (404), and the invite still works.
#[tokio::test]
async fn user_cannot_revoke_other_users_invite() {
    let server = Server::start(
        "\n[flags.auth.invites]\nwho_can_invite = \"members\"\n[flags.auth.signup]\nper_ip_limit = 0\nhide_existing_accounts = false\n",
    )
    .await;
    server.user("a@example.test", Role::Member).await;
    server.user("b@example.test", Role::Member).await;
    let a = server.login("a@example.test").await;
    let b = server.login("b@example.test").await;
    let r = server.post("/v1/me/invites", &a, json!({})).await;
    assert_eq!(r.status, 201, "{}", r.text);
    let id = r.body["id"].as_str().unwrap().to_owned();
    let code = r.body["code"].as_str().unwrap().to_owned();
    assert_eq!(r.body["role"], "member", "member invites grant member");
    let r = server
        .call(Method::DELETE, &format!("/v1/me/invites/{id}"), &b, None)
        .await;
    assert_eq!(r.status, 404, "{}", r.text);
    let r = server
        .post(
            "/auth/signup",
            "",
            json!({"email": "c@example.test", "password": manthan_e2e::PASSWORD,
                   "invite_code": code, "token_delivery": "body"}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.text);
    server.stop().await;
}

/// Threat: T-ADM-06. `wrong_prefix_id_returns_404`: an id of another kind is not found.
#[tokio::test]
async fn wrong_prefix_id_returns_404() {
    let server = Server::start("").await;
    let user = server.user("w@example.test", Role::Member).await;
    let jwt = server.login("w@example.test").await;
    let path = format!("/v1/me/api-keys/{}", user.user.id);
    let r = server.call(Method::DELETE, &path, &jwt, None).await;
    assert_eq!(r.status, 404, "{}", r.text);
    let r = server
        .call(Method::DELETE, "/v1/me/api-keys/not-an-id", &jwt, None)
        .await;
    assert_eq!(r.status, 404, "{}", r.text);
    server.stop().await;
}
