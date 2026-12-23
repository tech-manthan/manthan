//! `/admin/catalog/*` (api.md § Model catalog): gates, validation before any outbound request,
//! and registration of a finished job through the `POST /admin/models` checks.

use http::StatusCode;
use manthan_catalog::{RegisterModel, Registrar as _};
use manthan_db::{DownloadFile, DownloadSource, NewDownload};
use manthan_gateway::admin_catalog::GatewayRegistrar;
use serde_json::json;

use crate::common::*;

const ROUTES: [(&str, &str); 9] = [
    ("GET", "/admin/catalog/curated"),
    ("GET", "/admin/catalog/search?q=qwen"),
    ("GET", "/admin/catalog/repos/o/r/files"),
    ("POST", "/admin/catalog/downloads"),
    ("GET", "/admin/catalog/downloads"),
    (
        "GET",
        "/admin/catalog/downloads/dl_01h455vb4pex5vsknk084sn02q",
    ),
    (
        "DELETE",
        "/admin/catalog/downloads/dl_01h455vb4pex5vsknk084sn02q",
    ),
    ("GET", "/admin/catalog/ollama"),
    ("POST", "/admin/catalog/ollama/import"),
];

fn call(method: &str, uri: &str, bearer: &str) -> http::Request<axum::body::Body> {
    if method == "POST" {
        json_req(method, uri, Some(bearer), &json!({}))
    } else {
        req(method, uri)
            .header("authorization", format!("Bearer {bearer}"))
            .body(axum::body::Body::empty())
            .unwrap()
    }
}

#[tokio::test]
async fn catalog_routes_are_admin_only_and_off_by_default() {
    let app = app();
    for (method, uri) in ROUTES {
        let member = send(&app.state, call(method, uri, MEMBER)).await;
        assert_eq!(member.status(), StatusCode::FORBIDDEN, "{method} {uri}");
        let off = send(&app.state, call(method, uri, ADMIN)).await;
        let body = json(off).await;
        assert_eq!(
            body["error"]["code"], "feature_disabled",
            "{method} {uri}: {body}"
        );
        assert!(
            body["error"]["param"]
                .as_str()
                .unwrap()
                .starts_with("models.")
        );
    }
    assert_eq!(app.audit.actions(), [""; 0]);
}

#[tokio::test]
async fn catalog_checks_inputs_before_any_request() {
    let app = app();
    app.flags.set("models.catalog.enabled", json!(true));
    app.flags.set("models.ollama.import_enabled", json!(true));
    let curated = json(send(&app.state, get("/admin/catalog/curated", Some(ADMIN))).await).await;
    assert!(curated["data"].as_array().unwrap().len() >= 3);
    assert_eq!(curated["data"][0]["object"], "curated_model");
    let post =
        |body: serde_json::Value| json_req("POST", "/admin/catalog/downloads", Some(ADMIN), &body);
    let ok = json!({"repo": "o/r", "files": ["m.gguf"], "name": "m", "accept_license": true});
    let mut no_licence = ok.clone();
    no_licence["accept_license"] = json!(false);
    let (status, code) = error(send(&app.state, post(no_licence)).await).await;
    assert_eq!(
        (status, code.as_str()),
        (StatusCode::BAD_REQUEST, "license_not_accepted")
    );
    for (field, value) in [
        ("repo", json!("../x")),
        ("files", json!(["../m.gguf"])),
        ("name", json!("catalog")),
    ] {
        let mut body = ok.clone();
        body[field] = value;
        let response = json(send(&app.state, post(body)).await).await;
        assert_eq!(response["error"]["code"], "invalid_body");
        assert_eq!(response["error"]["param"], field);
    }
    let unknown = send(
        &app.state,
        get("/admin/catalog/repos/a/..%2Fb/files", Some(ADMIN)),
    )
    .await;
    assert_eq!(unknown.status(), StatusCode::BAD_REQUEST);
    let search = error(send(&app.state, get("/admin/catalog/search", Some(ADMIN))).await).await;
    assert_eq!(search.1, "invalid_body");
    let list = json(send(&app.state, get("/admin/catalog/downloads", Some(ADMIN))).await).await;
    assert_eq!(list["data"], json!([]));
    let missing = send(
        &app.state,
        get(
            "/admin/catalog/downloads/dl_01h455vb4pex5vsknk084sn02q",
            Some(ADMIN),
        ),
    )
    .await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    let bad_id = send(
        &app.state,
        get(
            "/admin/catalog/downloads/mdl_01h455vb4pex5vsknk084sn02q",
            Some(ADMIN),
        ),
    )
    .await;
    assert_eq!(bad_id.status(), StatusCode::NOT_FOUND);
    let import = json_req(
        "POST",
        "/admin/catalog/ollama/import",
        Some(ADMIN),
        &json!({"ollama_name": "../x", "name": "q", "accept_license": true}),
    );
    assert_eq!(
        error(send(&app.state, import).await).await.1,
        "invalid_body"
    );
}

/// A finished job becomes an admin model with its origin, audited `model.create`.
#[tokio::test]
async fn a_finished_job_is_registered_like_post_admin_models() {
    let app = app();
    let registrar = GatewayRegistrar::new();
    registrar.bind(app.state.clone());
    let by = uuid::Uuid::now_v7();
    let job = app
        .state
        .repos
        .downloads
        .create(NewDownload {
            id: uuid::Uuid::now_v7(),
            source: DownloadSource::HuggingFace,
            repo: "o/r".into(),
            revision: "a".repeat(40),
            files: vec![DownloadFile {
                path: "m.gguf".into(),
                size: 1,
                sha256: "b".repeat(64),
                target: "hf/o/r/m.gguf".into(),
                kind: "model".into(),
            }],
            model_name: "fresh".into(),
            request: json!({}),
            bytes_total: 1,
            license: Some("apache-2.0".into()),
            created_by: Some(by),
            created_at: app.state.clock.now(),
        })
        .await
        .unwrap();
    let body = |path: &str| {
        json!({
            "name": "fresh", "backend": "llama_server", "capabilities": ["chat"], "path": path,
            "sha256": "b".repeat(64), "ctx_size": 2048, "max_output_tokens": 512,
            "settings": {"memory_estimate_mb": 3}
        })
    };
    let model = |path: &str| RegisterModel {
        body: body(path),
        origin: json!({"kind": "huggingface", "license": "apache-2.0"}),
        load: false,
    };
    let refused = registrar
        .register(&job, model("../escape.gguf"))
        .await
        .unwrap_err();
    assert!(refused.starts_with("invalid_model_path"), "{refused}");
    let id = registrar
        .register(&job, model("hf/o/r/m.gguf"))
        .await
        .unwrap();
    let row = app.state.repos.models.get(id).await.unwrap();
    assert_eq!(
        row.settings.origin.as_ref().unwrap()["license"],
        "apache-2.0"
    );
    assert_eq!(row.path.as_deref(), Some("hf/o/r/m.gguf"));
    let event = app
        .audit
        .events()
        .into_iter()
        .find(|e| e.action == "model.create")
        .unwrap();
    assert_eq!(event.actor, manthan_db::Actor::User(by));
    assert_eq!(event.details["origin"]["kind"], "huggingface");
    let listed = json(send(&app.state, get("/admin/models", Some(ADMIN))).await).await;
    let fresh = listed["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == "fresh")
        .unwrap()
        .clone();
    assert_eq!(fresh["origin"]["license"], "apache-2.0");
}

/// Review M1: the flag is checked before the body, path or query is parsed.
#[tokio::test]
async fn catalog_flags_are_checked_before_the_body_is_parsed() {
    let app = app();
    for uri in ["/admin/catalog/downloads", "/admin/catalog/ollama/import"] {
        let request = req("POST", uri)
            .header("authorization", format!("Bearer {ADMIN}"))
            .header("content-type", "application/json")
            .body(axum::body::Body::from("{not json"))
            .unwrap();
        let body = json(send(&app.state, request).await).await;
        assert_eq!(body["error"]["code"], "feature_disabled", "{uri}: {body}");
    }
    for uri in [
        "/admin/catalog/search?limit=nope",
        "/admin/catalog/downloads?status=bogus",
    ] {
        let body = json(send(&app.state, get(uri, Some(ADMIN))).await).await;
        assert_eq!(body["error"]["code"], "feature_disabled", "{uri}: {body}");
    }
    app.flags.set("models.catalog.enabled", json!(true));
    let request = req("POST", "/admin/catalog/downloads")
        .header("authorization", format!("Bearer {ADMIN}"))
        .header("content-type", "application/json")
        .body(axum::body::Body::from("{not json"))
        .unwrap();
    assert_eq!(
        error(send(&app.state, request).await).await.1,
        "invalid_json"
    );
}
