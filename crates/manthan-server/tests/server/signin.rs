//! The sign-in routes over HTTP with the real services: a second step with an authenticator app,
//! the sign-in page's list of methods, providers from config, and the provider callback.

use manthan_auth::totp;
use manthan_protocol::manthan::Role;
use reqwest::Method;
use serde_json::{Value, json};

use crate::common::*;

async fn post(running: &manthan_server::serve::Running, path: &str, body: &Value) -> (u16, Value) {
    let response = reqwest::Client::new()
        .post(format!("{}{path}", base(running)))
        .json(body)
        .send()
        .await
        .unwrap();
    let status = response.status().as_u16();
    (status, response.json().await.unwrap_or(Value::Null))
}

fn now_code(secret: &[u8]) -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    totp::code_at(secret, totp::step_at(secs))
}

#[tokio::test]
async fn a_second_step_and_providers_over_http() {
    let tmp = tempfile::tempdir().unwrap();
    let key_file = tmp.path().join("sealing.key");
    std::fs::write(&key_file, manthan_auth::sealer::new_sealing_key().expose()).unwrap();
    let key = key_file.display().to_string().replace('\\', "/");
    let extra = format!(
        r#"
[secrets]
sealing_key_file = "{key}"

[auth.identity_providers.corp]
kind = "oidc"
display_name = "Corp"
enabled = true
settings = {{ issuer = "https://idp.example.test", client_id = "manthan" }}

[flags.auth.mfa.totp]
enabled = true

[flags.auth.providers.oidc]
enabled = true
"#
    );
    let (_dir, loaded) = config(&extra);
    let running = start(loaded).await;
    user(&running, "a@x.test", Role::Admin).await;
    let token = login(&running, "a@x.test").await;

    // The sign-in page sees the config provider.
    let (status, methods) = call(&running, Method::GET, "/auth/providers", "", None).await;
    assert_eq!(status, 200);
    assert_eq!(methods["providers"][0]["slug"], "corp");
    let (_, rows) = call(
        &running,
        Method::GET,
        "/admin/identity-providers",
        &token,
        None,
    )
    .await;
    assert_eq!(rows["data"][0]["source"], "config");

    // Turn on an authenticator app.
    let (status, setup) = call(
        &running,
        Method::POST,
        "/auth/totp/setup",
        &token,
        Some(json!({})),
    )
    .await;
    assert_eq!(status, 200, "{setup}");
    let secret = totp::base32_decode(setup["secret"].as_str().unwrap()).unwrap();
    let body = json!({"code": now_code(&secret)});
    let (status, codes) = call(
        &running,
        Method::POST,
        "/auth/totp/enable",
        &token,
        Some(body),
    )
    .await;
    assert_eq!(status, 200, "{codes}");
    let recovery = codes["codes"][0].as_str().unwrap().to_owned();

    // Now the password answers 202 and the second step gives the tokens.
    let login_body = json!({"email": "a@x.test", "password": PASSWORD, "token_delivery": "body"});
    let (status, step) = post(&running, "/auth/login", &login_body).await;
    assert_eq!(status, 202, "{step}");
    assert_eq!(step["status"], "mfa_required");
    let verify = json!({"challenge_id": step["challenge_id"], "recovery_code": recovery,
        "token_delivery": "body"});
    let (status, tokens) = post(&running, "/auth/mfa/verify", &verify).await;
    assert_eq!(status, 200, "{tokens}");
    assert!(tokens["access_token"].is_string());

    // A callback with a state nobody issued goes back to the sign-in page with the error.
    let response = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
        .get(format!(
            "{}/auth/callback/corp?state=nope&code=x",
            base(&running)
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 302);
    let location = response.headers()["location"].to_str().unwrap();
    assert!(
        location.ends_with("/login#error=invalid_token"),
        "{location}"
    );

    running.shutdown().await;
}
