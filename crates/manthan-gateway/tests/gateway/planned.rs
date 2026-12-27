//! Routes whose feature is not built yet: 403 `feature_disabled` while off, 501 when on.

use http::StatusCode;
use manthan_gateway::openapi::ENDPOINTS;
use manthan_gateway::planned::GATES;
use serde_json::json;

use crate::common::*;

fn concrete(template: &str) -> String {
    template
        .split('/')
        .map(|s| if s.starts_with('{') { "x_1" } else { s })
        .collect::<Vec<_>>()
        .join("/")
}

#[tokio::test]
async fn every_planned_route_is_documented_and_off_by_default() {
    let app = app();
    for (method, path, gate) in GATES {
        assert!(
            ENDPOINTS.iter().any(|(m, p, ..)| m == method && p == path),
            "{method} {path} missing from ENDPOINTS"
        );
        let response = send(
            &app.state,
            json_req(method, &concrete(path), Some(ADMIN), &json!({})),
        )
        .await;
        let status = response.status();
        let body = json(response).await;
        match gate.first() {
            Some(flag) => {
                assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}");
                assert_eq!(body["error"]["code"], "feature_disabled", "{method} {path}");
                assert_eq!(body["error"]["param"], *flag, "{method} {path}");
            }
            None => assert_eq!(status, StatusCode::NOT_IMPLEMENTED, "{method} {path}"),
        }
    }
}

#[tokio::test]
async fn a_planned_route_says_not_implemented_once_its_flag_is_on() {
    let app = app();
    app.flags.set("auth.providers.saml.enabled", json!(true));
    let response = send(&app.state, get("/auth/saml/x_1/metadata", None)).await;
    assert_eq!(response.status(), StatusCode::NOT_IMPLEMENTED);
    let body = json(response).await;
    assert_eq!(body["error"]["code"], "not_implemented");
    assert_eq!(body["error"]["type"], "server_error");
}

#[tokio::test]
async fn a_planned_route_checks_the_caller_before_the_flag() {
    let app = app();
    let response = send(&app.state, get("/v1/orgs", None)).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let response = send(&app.state, get("/admin/cluster", Some(KEY_NO_SCOPE))).await;
    assert_eq!(json(response).await["error"]["code"], "api_key_not_allowed");
}
