//! Login, refresh and logout (body and cookie mode), password reset, disabled and demoted users.

use manthan_e2e::{PASSWORD, Server};
use manthan_protocol::manthan::Role;
use reqwest::Method;
use serde_json::json;

fn refresh_body(token: &str) -> serde_json::Value {
    json!({"refresh_token": token, "token_delivery": "body"})
}

/// Body mode (CLI, scripts): login gives both tokens, refresh rotates them, and logout revokes the
/// family, so the refresh token and the access token both stop working.
#[tokio::test]
async fn login_refresh_logout_in_body_mode() {
    let server = Server::start("").await;
    server.user("u@example.test", Role::Member).await;
    let first = server.login_body("u@example.test").await;
    assert_eq!(first["token_type"], "Bearer");
    assert!(first["expires_in"].as_u64().unwrap() <= 900);
    assert!(first["csrf_token"].is_null(), "no CSRF token in body mode");
    let access = first["access_token"].as_str().unwrap();
    let refresh = first["refresh_token"].as_str().unwrap();
    let me = server.get("/v1/me", access).await;
    assert_eq!(me.status, 200, "{}", me.text);
    assert_eq!(me.body["email"], "u@example.test");

    let r = server
        .post("/auth/refresh", "", refresh_body(refresh))
        .await;
    assert_eq!(r.status, 200, "{}", r.text);
    assert!(r.cookies().is_empty(), "body mode sets no cookies");
    let access2 = r.body["access_token"].as_str().unwrap().to_owned();
    let refresh2 = r.body["refresh_token"].as_str().unwrap().to_owned();
    assert_ne!(refresh2, refresh);
    assert_eq!(server.get("/v1/me", &access2).await.status, 200);

    let r = server
        .post("/auth/logout", "", json!({"refresh_token": refresh2}))
        .await;
    assert_eq!(r.status, 204, "{}", r.text);
    let r = server
        .post("/auth/refresh", "", refresh_body(&refresh2))
        .await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (401, "invalid_refresh_token"),
        "{}",
        r.text
    );
    let r = server.get("/v1/me", &access2).await;
    assert_eq!(r.status, 401, "the family is revoked: {}", r.text);
    // Logout of an already invalid token is still 204.
    let r = server
        .post("/auth/logout", "", json!({"refresh_token": refresh2}))
        .await;
    assert_eq!(r.status, 204);
    // Wrong password: one generic error.
    let r = server
        .post(
            "/auth/login",
            "",
            json!({"email": "u@example.test", "password": "wrong-password-1", "token_delivery": "body"}),
        )
        .await;
    assert_eq!((r.status, r.code().as_str()), (401, "invalid_credentials"));
    let r = server
        .post(
            "/auth/login",
            "",
            json!({"email": "nobody@example.test", "password": PASSWORD, "token_delivery": "body"}),
        )
        .await;
    assert_eq!((r.status, r.code().as_str()), (401, "invalid_credentials"));
    server.stop().await;
}

/// Threat: T-SESS-03. With idempotent replay off, presenting an old refresh token again revokes
/// the whole family: the newest refresh token fails too.
#[tokio::test]
async fn refresh_token_reuse_revokes_the_family() {
    let server = Server::start("\n[flags.auth.session]\nrefresh_replay_window = \"0s\"\n").await;
    server.user("r@example.test", Role::Member).await;
    let first = server.login_body("r@example.test").await;
    let old = first["refresh_token"].as_str().unwrap();
    let r = server.post("/auth/refresh", "", refresh_body(old)).await;
    assert_eq!(r.status, 200, "{}", r.text);
    let newer = r.body["refresh_token"].as_str().unwrap().to_owned();
    let r = server.post("/auth/refresh", "", refresh_body(old)).await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (401, "invalid_refresh_token"),
        "{}",
        r.text
    );
    let r = server.post("/auth/refresh", "", refresh_body(&newer)).await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (401, "invalid_refresh_token"),
        "{}",
        r.text
    );
    server.stop().await;
}

/// Threat: T-CSRF-01. Cookie mode (browser): the refresh token is only in an HttpOnly,
/// SameSite=Strict cookie scoped to `/auth`; refresh and logout need the CSRF header matching the
/// CSRF cookie.
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn login_refresh_logout_in_cookie_mode() {
    let server = Server::start("").await;
    server.user("b@example.test", Role::Member).await;
    let r = server
        .post(
            "/auth/login",
            "",
            json!({"email": "b@example.test", "password": PASSWORD, "token_delivery": "cookie"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.text);
    assert!(
        r.body["refresh_token"].is_null(),
        "not in the body: {}",
        r.text
    );
    let csrf = r.body["csrf_token"].as_str().unwrap().to_owned();
    let refresh_cookie = r
        .cookies()
        .into_iter()
        .find(|c| c.starts_with("manthan_refresh="))
        .unwrap_or_else(|| panic!("no refresh cookie: {:?}", r.cookies()));
    for attribute in ["HttpOnly", "SameSite=Strict", "Path=/auth"] {
        assert!(refresh_cookie.contains(attribute), "{refresh_cookie}");
    }
    assert!(!refresh_cookie.contains("Domain"), "{refresh_cookie}");
    let refresh = r.cookie("manthan_refresh").unwrap();
    let (csrf_name, csrf_cookie) = ["__Host-manthan_csrf", "manthan_csrf"]
        .iter()
        .find_map(|n| r.cookie(n).map(|v| (*n, v)))
        .expect("csrf cookie");
    assert_eq!(csrf_cookie, csrf);
    let cookies = format!("manthan_refresh={refresh}; {csrf_name}={csrf}");

    // Without the header: refused.
    let r = server
        .send(
            Method::POST,
            "/auth/refresh",
            "",
            Some(json!({})),
            &[("cookie", &cookies)],
        )
        .await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (403, "csrf_failed"),
        "{}",
        r.text
    );
    // A wrong header, or a foreign Origin: refused.
    let r = server
        .send(
            Method::POST,
            "/auth/refresh",
            "",
            Some(json!({})),
            &[("cookie", &cookies), ("x-csrf-token", "wrong")],
        )
        .await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (403, "csrf_failed"),
        "{}",
        r.text
    );
    let r = server
        .send(
            Method::POST,
            "/auth/refresh",
            "",
            Some(json!({})),
            &[
                ("cookie", &cookies),
                ("x-csrf-token", &csrf),
                ("origin", "https://evil.example"),
            ],
        )
        .await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (403, "csrf_failed"),
        "{}",
        r.text
    );

    // Right header: a new access token and both cookies reset.
    let r = server
        .send(
            Method::POST,
            "/auth/refresh",
            "",
            Some(json!({})),
            &[("cookie", &cookies), ("x-csrf-token", &csrf)],
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.text);
    let access = r.body["access_token"].as_str().unwrap().to_owned();
    let refresh = r.cookie("manthan_refresh").expect("rotated refresh cookie");
    let csrf = r.body["csrf_token"].as_str().unwrap().to_owned();
    assert_eq!(server.get("/v1/me", &access).await.status, 200);

    let cookies = format!("manthan_refresh={refresh}; {csrf_name}={csrf}");
    let r = server
        .send(
            Method::POST,
            "/auth/logout",
            "",
            Some(json!({})),
            &[("cookie", &cookies), ("x-csrf-token", &csrf)],
        )
        .await;
    assert_eq!(r.status, 204, "{}", r.text);
    assert!(
        r.cookies()
            .iter()
            .any(|c| c.starts_with("manthan_refresh=")),
        "logout clears the cookie: {:?}",
        r.cookies()
    );
    assert_eq!(server.get("/v1/me", &access).await.status, 401);
    server.stop().await;
}

/// Threat: T-AUTH-06, T-SESS-06. `auth_password_reset_revokes_all_sessions`: a reset revokes every
/// session (refresh → 401 `invalid_refresh_token`, access → 401 `invalid_access_token`) and every
/// API key; the reset token works once; the new password works.
#[tokio::test]
async fn auth_password_reset_revokes_all_sessions() {
    let server = Server::start("").await;
    server.user("p@example.test", Role::Member).await;
    let one = server.login_body("p@example.test").await;
    let two = server.login_body("p@example.test").await;
    let (key, _) = server
        .api_key(one["access_token"].as_str().unwrap(), json!({"name": "k"}))
        .await;
    assert_eq!(server.get("/v1/models", &key).await.status, 200);

    let r = server
        .post(
            "/auth/password/forgot",
            "",
            json!({"email": "p@example.test"}),
        )
        .await;
    assert_eq!(r.status, 202);
    let unknown = server
        .post(
            "/auth/password/forgot",
            "",
            json!({"email": "nobody@example.test"}),
        )
        .await;
    assert_eq!(
        (unknown.status, &unknown.text),
        (202, &r.text),
        "no enumeration"
    );
    let token = server.mail_secret("p@example.test", "#token=").await;
    let new_password = "another-horse-battery-7";
    let reset = json!({"token": token, "new_password": new_password});
    let r = server.post("/auth/password/reset", "", reset.clone()).await;
    assert_eq!(r.status, 200, "{}", r.text);
    let r = server.post("/auth/password/reset", "", reset).await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (400, "invalid_token"),
        "single use: {}",
        r.text
    );

    for session in [&one, &two] {
        let refresh = session["refresh_token"].as_str().unwrap();
        let r = server
            .post("/auth/refresh", "", refresh_body(refresh))
            .await;
        assert_eq!(
            (r.status, r.code().as_str()),
            (401, "invalid_refresh_token"),
            "{}",
            r.text
        );
        let r = server
            .get("/v1/me", session["access_token"].as_str().unwrap())
            .await;
        assert_eq!(
            (r.status, r.code().as_str()),
            (401, "invalid_access_token"),
            "{}",
            r.text
        );
    }
    let r = server.get("/v1/models", &key).await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (401, "invalid_api_key"),
        "{}",
        r.text
    );

    let r = server
        .post(
            "/auth/login",
            "",
            json!({"email": "p@example.test", "password": new_password, "token_delivery": "body"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.text);
    server.stop().await;
}

/// Threat: T-SESS-01. `jwt_rejected_for_disabled_user`: an admin disables a user; the user's live
/// JWT and API key are refused at once.
#[tokio::test]
async fn jwt_rejected_for_disabled_user() {
    let server = Server::start("").await;
    let (_, admin) = server.admin().await;
    let user = server.user("d@example.test", Role::Member).await;
    let token = server.login("d@example.test").await;
    let (key, _) = server.api_key(&token, json!({"name": "k"})).await;
    assert_eq!(server.get("/v1/models", &token).await.status, 200);
    assert_eq!(server.get("/v1/models", &key).await.status, 200);
    let r = server
        .call(
            Method::PATCH,
            &format!("/admin/users/{}", user.user.id),
            &admin,
            Some(json!({"status": "disabled"})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.text);
    let r = server.get("/v1/models", &token).await;
    assert!(matches!(r.status, 401 | 403), "{}", r.text);
    let r = server.get("/v1/models", &key).await;
    assert!(matches!(r.status, 401 | 403), "{}", r.text);
    // And the right password no longer logs in (same answer as a wrong one).
    let r = server
        .post(
            "/auth/login",
            "",
            json!({"email": "d@example.test", "password": PASSWORD, "token_delivery": "body"}),
        )
        .await;
    assert_eq!((r.status, r.code().as_str()), (401, "invalid_credentials"));
    server.stop().await;
}

/// Threat: T-SESS-04. `demoted_admin_jwt_rejected_on_admin_routes`: admins A and B; A demotes B;
/// B's existing JWT gets 403 `admin_required` (or 401, since a role change also revokes B's
/// sessions) on `GET /admin/users`; never 200.
#[tokio::test]
async fn demoted_admin_jwt_rejected_on_admin_routes() {
    let server = Server::start("").await;
    let (_, a) = server.admin().await;
    let b = server.user("b-admin@example.test", Role::Admin).await;
    let b_token = server.login("b-admin@example.test").await;
    assert_eq!(server.get("/admin/users", &b_token).await.status, 200);
    let r = server
        .call(
            Method::PATCH,
            &format!("/admin/users/{}", b.user.id),
            &a,
            Some(json!({"role": "member"})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.text);
    let r = server.get("/admin/users", &b_token).await;
    assert!(
        (r.status, r.code().as_str()) == (403, "admin_required") || r.status == 401,
        "{} {}",
        r.status,
        r.text
    );
    // A fresh login as member: 403 admin_required.
    let fresh = server.login("b-admin@example.test").await;
    let r = server.get("/admin/users", &fresh).await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (403, "admin_required"),
        "{}",
        r.text
    );
    server.stop().await;
}
