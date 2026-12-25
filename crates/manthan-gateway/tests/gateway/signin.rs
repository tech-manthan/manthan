//! The sign-in routes at the edge: they are real routes now, the provider's form post gets
//! through the content-type rule, and the callback always ends at the web UI.

use axum::body::Body;
use http::{Request, StatusCode, header};

use crate::common::*;

#[tokio::test]
async fn the_sign_in_page_lists_its_methods() {
    let app = app();
    let response = send(&app.state, get("/auth/providers", None)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json(response).await;
    assert_eq!(body["object"], "sign_in_methods");
    assert_eq!(body["password"], true);
}

#[tokio::test]
async fn a_form_post_callback_reaches_the_handler_and_redirects_to_the_ui() {
    let app = app();
    let request = Request::builder()
        .method("POST")
        .uri("/auth/callback/apple")
        .header(header::HOST, HOST)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from("state=abc&code=xyz"))
        .unwrap();
    let response = send(&app.state, request).await;
    assert_eq!(response.status(), StatusCode::FOUND);
    let location = response.headers()[header::LOCATION].to_str().unwrap();
    assert!(location.starts_with("https://manthan.test/"), "{location}");
    assert!(location.contains("/login#error="), "{location}");
    // Other form posts are still refused.
    let request = Request::builder()
        .method("POST")
        .uri("/auth/login")
        .header(header::HOST, HOST)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from("email=a"))
        .unwrap();
    let response = send(&app.state, request).await;
    assert_eq!(response.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
}

#[tokio::test]
async fn account_and_admin_sign_in_routes_check_the_caller() {
    let app = app();
    let response = send(&app.state, get("/v1/me/passkeys", None)).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let response = send(&app.state, get("/admin/identity-providers", Some(MEMBER))).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let response = send(&app.state, get("/admin/identity-providers", Some(ADMIN))).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json(response).await["object"], "list");
}
