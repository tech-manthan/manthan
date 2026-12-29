//! `GET /v1/agent/policy`: the coding agent's org settings, the flag `agent.policy` evaluated
//! for the caller.

use http::StatusCode;
use manthan_flags::FlagAdmin as _;
use serde_json::json;

use crate::common::*;

#[tokio::test]
async fn the_policy_is_the_flag_for_the_caller_with_an_etag() {
    let app = app();
    // Nothing set: an empty settings object.
    let response = send(&app.state, get("/v1/agent/policy", Some(MEMBER))).await;
    assert_eq!(response.status(), StatusCode::OK);
    let empty_etag = response.headers()["etag"].to_str().unwrap().to_owned();
    assert_eq!(json(response).await, json!({}));

    let policy = json!({"permissions": {"deny": ["Bash(curl:*)"]}, "deniedMcpServers": ["evil"]});
    app.flags.set("agent.policy", policy.clone());
    let response = send(&app.state, get("/v1/agent/policy", Some(KEY_NO_SCOPE))).await;
    let etag = response.headers()["etag"].to_str().unwrap().to_owned();
    assert_ne!(etag, empty_etag);
    assert_eq!(json(response).await, policy);

    let mut again = get("/v1/agent/policy", Some(MEMBER));
    again
        .headers_mut()
        .insert("if-none-match", etag.parse().unwrap());
    let response = send(&app.state, again).await;
    assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(response.headers()["etag"].to_str().unwrap(), etag);
}

#[tokio::test]
async fn the_policy_needs_a_caller_with_the_flags_scope() {
    let app = app();
    let response = send(&app.state, get("/v1/agent/policy", None)).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let response = send(&app.state, get("/v1/agent/policy", Some(KEY))).await;
    assert_eq!(error(response).await.1, "insufficient_scope");
}

#[test]
fn only_a_settings_object_of_bounded_size_is_accepted() {
    let app = app();
    for bad in [json!([1]), json!("text"), json!(3)] {
        assert!(
            app.flags.validate_value("agent.policy", &bad).is_err(),
            "{bad}"
        );
    }
    let huge = json!({"env": {"A": "x".repeat(70 * 1024)}});
    let err = app.flags.validate_value("agent.policy", &huge).unwrap_err();
    assert!(err.to_string().contains("64 KiB"), "{err}");
    assert!(app.flags.validate_value("agent.policy", &json!({})).is_ok());
}

#[test]
fn agent_flags_reach_clients_and_the_policy_does_not() {
    let app = app();
    let visible: Vec<String> = app
        .flags
        .definitions()
        .into_iter()
        .filter(|(k, d)| k.starts_with("agent.") && d.client_visible)
        .map(|(k, _)| k)
        .collect();
    assert_eq!(visible.len(), 13, "{visible:?}");
    assert!(!visible.iter().any(|k| k == "agent.policy"));
}
