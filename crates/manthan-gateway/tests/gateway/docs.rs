//! The embedded documentation site at `/docs` (flag `features.docs`).

use http::StatusCode;
use manthan_gateway::docs;
use manthan_gateway::edge::DOCS_CSP;
use serde_json::json;

use crate::common::*;

/// Public pages with the docs CSP: Pagefind's WebAssembly is the only addition to the SPA policy.
#[tokio::test]
async fn docs_are_public_with_their_own_csp() {
    let app = app();
    let bare = send(&app.state, get("/docs", None)).await;
    assert_eq!(bare.status(), StatusCode::FOUND);
    assert_eq!(bare.headers()["location"], "/docs/");
    for path in ["/docs", "/docs/", "/docs/no-such-page/"] {
        let response = send(&app.state, get(path, None)).await;
        let h = response.headers();
        assert_eq!(h["content-security-policy"], DOCS_CSP, "{path}");
        assert_eq!(h["x-frame-options"], "DENY", "{path}");
    }
    assert!(DOCS_CSP.contains("script-src 'self' 'wasm-unsafe-eval';"));
    assert!(!DOCS_CSP.contains("unsafe-inline") && !DOCS_CSP.contains("'unsafe-eval'"));

    let home = send(&app.state, get("/docs/", None)).await;
    assert_eq!(home.status(), StatusCode::OK);
    assert_eq!(home.headers()["content-type"], "text/html; charset=utf-8");
    assert_eq!(home.headers()["cache-control"], "no-cache");
    let html = text(home).await;
    assert!(html.contains("Manthan documentation"), "{html}");

    let missing = send(&app.state, get("/docs/no-such-page/", None)).await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        missing.headers()["content-type"],
        "text/html; charset=utf-8"
    );
}

/// With the site built: pages, the trailing-slash redirect, hashed assets and the search index.
#[tokio::test]
async fn built_docs_serve_pages_assets_and_the_search_index() {
    if !docs::built() {
        return; // `just docs` not run: the placeholder is tested above
    }
    let app = app();
    let page = send(&app.state, get("/docs/connect/python/", None)).await;
    assert_eq!(page.status(), StatusCode::OK);
    let html = text(page).await;
    assert!(!html.contains("<script>"), "no inline script");
    let redirect = send(&app.state, get("/docs/connect/python", None)).await;
    assert_eq!(redirect.status(), StatusCode::PERMANENT_REDIRECT);
    assert_eq!(redirect.headers()["location"], "./python/");
    let entry = send(&app.state, get("/docs/pagefind/pagefind-entry.json", None)).await;
    assert_eq!(entry.status(), StatusCode::OK);
    assert_eq!(entry.headers()["cache-control"], "no-cache");
    let script = send(&app.state, get("/docs/pagefind/pagefind.js", None)).await;
    assert_eq!(script.status(), StatusCode::OK);
    assert!(
        script.headers()["content-type"]
            .to_str()
            .unwrap()
            .contains("javascript")
    );
}

#[tokio::test]
async fn the_flag_turns_the_docs_off() {
    let app = app();
    app.flags.set("features.docs", json!(false));
    for path in ["/docs", "/docs/", "/docs/connect/"] {
        let response = send(&app.state, get(path, None)).await;
        assert_eq!(
            error(response).await,
            (StatusCode::NOT_FOUND, "not_found".into()),
            "{path}"
        );
    }
    // The console and the API do not depend on it.
    assert_eq!(
        send(&app.state, get("/ui/", None)).await.status(),
        StatusCode::OK
    );
}
