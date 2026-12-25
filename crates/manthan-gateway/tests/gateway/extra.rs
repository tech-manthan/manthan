//! Rerank, transcription, the Files API and fetched image URLs.

use std::sync::Arc;

use axum::body::Body;
use http::StatusCode;
use manthan_backends::testing::{MockBackend, MockBehaviour, StaticModelManager};
use manthan_db::{UsageEndpoint, UsageStatus};
use manthan_gateway::testing::{MODEL, TestApp};
use manthan_router::ResolvedModel;
use manthan_router::testing::AdmitAll;
use serde_json::{Value, json};

use crate::common::*;

/// Models `rr` (rerank), `asr` (transcription) and `eyes` (vision) on the mock backend.
fn models(app: &mut TestApp, spy: Option<&Arc<Spy>>) {
    let backend: Arc<dyn manthan_backends::Backend> = match spy {
        Some(spy) => spy.clone(),
        None => Arc::new(MockBackend::new(MODEL)),
    };
    let manager = Arc::new(StaticModelManager::new([backend]));
    let model = |requested: &str, capability: &str| ResolvedModel {
        model_id: uuid::Uuid::now_v7(),
        name: MODEL.to_owned(),
        requested: requested.to_owned(),
        capabilities: vec![capability.to_owned()],
        max_context: 8192,
        max_output_tokens: 1024,
    };
    let mut eyes = model("eyes", "chat");
    eyes.capabilities.push("vision".to_owned());
    let router = AdmitAll::new(manager.clone())
        .with_resolved(model("rr", "rerank"))
        .with_resolved(model("asr", "transcription"))
        .with_resolved(model("chat-only", "chat"))
        .with_resolved(eyes);
    app.state.models = manager;
    app.state.router = Arc::new(router);
}

const BOUNDARY: &str = "XtestBOUNDARYx";

enum Part<'a> {
    Text(&'a str, &'a str),
    File(&'a str, &'a str, &'a str, &'a [u8]),
}

fn form(uri: &str, bearer: &str, parts: &[Part<'_>]) -> http::Request<Body> {
    let mut body = Vec::new();
    for part in parts {
        body.extend(format!("--{BOUNDARY}\r\n").bytes());
        match part {
            Part::Text(name, value) => {
                body.extend(
                    format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n")
                        .bytes(),
                );
            }
            Part::File(name, filename, kind, data) => {
                body.extend(
                    format!(
                        "Content-Disposition: form-data; name=\"{name}\"; filename=\"{filename}\"\r\nContent-Type: {kind}\r\n\r\n"
                    )
                    .bytes(),
                );
                body.extend_from_slice(data);
                body.extend(b"\r\n");
            }
        }
    }
    body.extend(format!("--{BOUNDARY}--\r\n").bytes());
    req("POST", uri)
        .header("authorization", format!("Bearer {bearer}"))
        .header(
            "content-type",
            format!("multipart/form-data; boundary={BOUNDARY}"),
        )
        .body(Body::from(body))
        .unwrap()
}

fn wav(bytes: usize) -> Vec<u8> {
    let mut data = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
    data.resize(bytes, 0);
    data
}

#[tokio::test]
async fn rerank_sorts_cuts_and_records_usage() {
    let mut app = app();
    models(&mut app, None);
    let body = json!({
        "model": "rr", "query": "giant panda",
        "documents": ["hello world", "the giant panda eats bamboo", "a panda"],
        "top_n": 2, "return_documents": true,
    });
    let off = send(&app.state, json_req("POST", "/v1/rerank", Some(KEY), &body)).await;
    assert_eq!(
        error(off).await,
        (StatusCode::FORBIDDEN, "feature_disabled".to_owned())
    );
    app.flags.set("features.rerank", json!(true));
    let response = send(&app.state, json_req("POST", "/v1/rerank", Some(KEY), &body)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let answer = json(response).await;
    assert!(answer["id"].as_str().unwrap().starts_with("rerank-"));
    assert_eq!(answer["model"], MODEL);
    let results = answer["results"].as_array().unwrap();
    assert_eq!(results.len(), 2);
    assert_eq!(results[0]["index"], 1);
    assert_eq!(
        results[0]["document"]["text"],
        "the giant panda eats bamboo"
    );
    assert!(answer["usage"]["total_tokens"].as_u64().unwrap() > 0);
    let events = app.usage.events();
    let last = events.last().unwrap();
    assert_eq!(
        (last.endpoint, last.status),
        (UsageEndpoint::Rerank, UsageStatus::Ok)
    );
    assert!(last.prompt_tokens > 0);

    for (bad, param) in [
        (
            json!({"model": "rr", "query": "", "documents": ["a"]}),
            "query",
        ),
        (
            json!({"model": "rr", "query": "q", "documents": []}),
            "documents",
        ),
        (
            json!({"model": "rr", "query": "q", "documents": ["a"], "top_n": 0}),
            "top_n",
        ),
        (
            json!({"model": "chat-only", "query": "q", "documents": ["a"]}),
            "model",
        ),
    ] {
        let response = send(&app.state, json_req("POST", "/v1/rerank", Some(KEY), &bad)).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{bad}");
        assert_eq!(json(response).await["error"]["param"], param, "{bad}");
    }
}

#[tokio::test]
#[allow(clippy::too_many_lines)] // one case after another
async fn transcriptions_take_a_form_and_answer_in_each_format() {
    let mut app = app();
    models(&mut app, None);
    let audio = wav(64_000);
    let parts = |format: &'static str| {
        vec![
            Part::File("file", "hello.wav", "audio/wav", &audio),
            Part::Text("model", "asr"),
            Part::Text("response_format", format),
        ]
    };
    let off = send(
        &app.state,
        form("/v1/audio/transcriptions", KEY, &parts("json")),
    )
    .await;
    assert_eq!(error(off).await.1, "feature_disabled");
    app.flags.set("features.audio_transcriptions", json!(true));

    let response = send(
        &app.state,
        form("/v1/audio/transcriptions", KEY, &parts("json")),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json(response).await;
    assert_eq!(body, json!({"text": "mock transcript of 64000 bytes"}));
    let last = app.usage.events().last().cloned().unwrap();
    assert_eq!(last.endpoint, UsageEndpoint::Transcriptions);
    assert_eq!(last.prompt_tokens, 2, "two seconds of audio");

    let verbose = json(
        send(
            &app.state,
            form("/v1/audio/transcriptions", KEY, &parts("verbose_json")),
        )
        .await,
    )
    .await;
    assert_eq!(verbose["duration"], 2.0);
    assert_eq!(verbose["segments"][0]["id"], 0);
    let srt = text(
        send(
            &app.state,
            form("/v1/audio/transcriptions", KEY, &parts("srt")),
        )
        .await,
    )
    .await;
    assert!(
        srt.starts_with("1\n00:00:00,000 --> 00:00:02,000\n"),
        "{srt}"
    );
    let vtt = send(
        &app.state,
        form("/v1/audio/transcriptions", KEY, &parts("vtt")),
    )
    .await;
    assert_eq!(vtt.headers()["content-type"], "text/vtt; charset=utf-8");
    let plain = text(
        send(
            &app.state,
            form("/v1/audio/transcriptions", KEY, &parts("text")),
        )
        .await,
    )
    .await;
    assert_eq!(plain, "mock transcript of 64000 bytes\n");

    // Not audio, a model without the capability, a bad format, an unknown field, too large.
    let cases: Vec<(Vec<Part<'_>>, StatusCode, &str)> = vec![
        (
            vec![
                Part::File("file", "a.txt", "text/plain", b"hello"),
                Part::Text("model", "asr"),
            ],
            StatusCode::BAD_REQUEST,
            "file",
        ),
        (
            vec![
                Part::File("file", "a.wav", "audio/wav", &audio),
                Part::Text("model", "chat-only"),
            ],
            StatusCode::BAD_REQUEST,
            "model",
        ),
        (
            vec![
                Part::File("file", "a.wav", "audio/wav", &audio),
                Part::Text("model", "asr"),
                Part::Text("response_format", "xml"),
            ],
            StatusCode::BAD_REQUEST,
            "response_format",
        ),
        (
            vec![
                Part::File("file", "a.wav", "audio/wav", &audio),
                Part::Text("model", "asr"),
                Part::Text("speed", "2"),
            ],
            StatusCode::BAD_REQUEST,
            "speed",
        ),
    ];
    for (parts, status, param) in cases {
        let response = send(&app.state, form("/v1/audio/transcriptions", KEY, &parts)).await;
        assert_eq!(response.status(), status, "{param}");
        assert_eq!(json(response).await["error"]["param"], param);
    }
    app.flags.set("files.max_bytes", json!(1024));
    let response = send(
        &app.state,
        form("/v1/audio/transcriptions", KEY, &parts("json")),
    )
    .await;
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(json(response).await["error"]["param"], "files.max_bytes");

    // A JSON body is the wrong media type here.
    let json_body = json_req("POST", "/v1/audio/transcriptions", Some(KEY), &json!({}));
    assert_eq!(
        send(&app.state, json_body).await.status(),
        StatusCode::UNSUPPORTED_MEDIA_TYPE
    );
}

async fn upload(
    app: &TestApp,
    bearer: &str,
    name: &str,
    data: &[u8],
    extra: &[Part<'_>],
) -> http::Response<Body> {
    let mut parts = vec![
        Part::Text("purpose", "user_data"),
        Part::File("file", name, "application/octet-stream", data),
    ];
    parts.extend(extra.iter().map(|p| match p {
        Part::Text(a, b) => Part::Text(a, b),
        Part::File(a, b, c, d) => Part::File(a, b, c, d),
    }));
    send(&app.state, form("/v1/files", bearer, &parts)).await
}

#[tokio::test]
async fn files_are_private_listed_downloaded_and_deleted() {
    let app = app();
    let off = upload(&app, KEY, "a.txt", b"hello", &[]).await;
    assert_eq!(error(off).await.1, "feature_disabled");
    app.flags.set("features.files", json!(true));

    let response = upload(&app, KEY, "../notes;1 é.txt", b"hello files", &[]).await;
    assert_eq!(response.status(), StatusCode::OK);
    let file = json(response).await;
    let id = file["id"].as_str().unwrap().to_owned();
    assert!(id.starts_with("file_"));
    assert_eq!(file["object"], "file");
    assert_eq!(file["bytes"], 11);
    assert_eq!(file["filename"], "notes;1 é.txt");
    assert_eq!(file["purpose"], "user_data");
    assert_eq!(file["status"], "uploaded");
    assert_eq!(file["expires_at"], Value::Null);

    let png = b"\x89PNG\r\n\x1a\n0000";
    let image = json(
        upload(
            &app,
            KEY,
            "p.png",
            png,
            &[Part::Text("expires_after_seconds", "60")],
        )
        .await,
    )
    .await;
    assert_eq!(
        image["content_type"], "image/png",
        "sniffed, not the declared type"
    );
    assert_eq!(
        image["expires_at"].as_i64().unwrap(),
        image["created_at"].as_i64().unwrap() + 60
    );

    let sdk = [
        Part::Text("expires_after[anchor]", "created_at"),
        Part::Text("expires_after[seconds]", "3600"),
    ];
    let sdk = json(upload(&app, MEMBER, "s.txt", b"from an sdk", &sdk).await).await;
    assert_eq!(
        sdk["expires_at"].as_i64().unwrap(),
        sdk["created_at"].as_i64().unwrap() + 3600
    );
    let list = json(send(&app.state, get("/v1/files?limit=1", Some(KEY))).await).await;
    assert_eq!(list["data"].as_array().unwrap().len(), 1);
    assert_eq!(list["has_more"], true);
    let next = format!(
        "/v1/files?limit=5&after={}",
        list["last_id"].as_str().unwrap()
    );
    let rest = json(send(&app.state, get(&next, Some(KEY))).await).await;
    assert_eq!(rest["data"][0]["id"], id);
    let only = json(send(&app.state, get("/v1/files?purpose=vision", Some(KEY))).await).await;
    assert_eq!(only["data"].as_array().unwrap().len(), 0);

    let response = send(
        &app.state,
        get(&format!("/v1/files/{id}/content"), Some(KEY)),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let headers = response.headers().clone();
    assert!(
        headers["content-disposition"]
            .to_str()
            .unwrap()
            .starts_with("attachment; filename=\"notes_1 _.txt\"")
    );
    assert_eq!(headers["x-content-type-options"], "nosniff");
    assert_eq!(text(response).await, "hello files");

    // Another person sees nothing, as for a file that does not exist.
    for uri in [format!("/v1/files/{id}"), format!("/v1/files/{id}/content")] {
        let response = send(&app.state, get(&uri, Some(ADMIN))).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{uri}");
    }
    let other = json(send(&app.state, get("/v1/files", Some(ADMIN))).await).await;
    assert_eq!(other["data"].as_array().unwrap().len(), 0);
    let theirs = req("DELETE", &format!("/v1/files/{id}"))
        .header("authorization", format!("Bearer {ADMIN}"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        send(&app.state, theirs).await.status(),
        StatusCode::NOT_FOUND
    );

    let delete = req("DELETE", &format!("/v1/files/{id}"))
        .header("authorization", format!("Bearer {KEY}"))
        .body(Body::empty())
        .unwrap();
    let gone = json(send(&app.state, delete).await).await;
    assert_eq!(gone, json!({"id": id, "object": "file", "deleted": true}));
    let response = send(&app.state, get(&format!("/v1/files/{id}"), Some(KEY))).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn upload_limits_answer_413_naming_the_flag_and_keep_nothing() {
    let app = app();
    app.flags.set("features.files", json!(true));
    app.flags.set("files.max_bytes", json!(1024));
    let response = upload(&app, KEY, "big.bin", &[7; 2000], &[]).await;
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(json(response).await["error"]["param"], "files.max_bytes");

    app.flags.set("files.max_bytes", json!(4 * 1024 * 1024));
    app.flags.set("files.storage_per_user_mb", json!(1));
    let response = upload(&app, KEY, "a.bin", &vec![1; 700 * 1024], &[]).await;
    assert_eq!(response.status(), StatusCode::OK);
    let response = upload(&app, KEY, "b.bin", &vec![1; 400 * 1024], &[]).await;
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(
        json(response).await["error"]["param"],
        "files.storage_per_user_mb"
    );
    app.flags.set("files.storage_per_user_mb", json!(0));
    let response = upload(&app, KEY, "c.bin", b"x", &[]).await;
    assert_eq!(
        json(response).await["error"]["param"],
        "files.storage_per_user_mb"
    );

    // A form without a purpose stores nothing.
    app.flags.set("files.storage_per_user_mb", json!(10));
    let parts = [Part::File(
        "file",
        "d.bin",
        "application/octet-stream",
        b"data",
    )];
    let response = send(&app.state, form("/v1/files", KEY, &parts)).await;
    assert_eq!(json(response).await["error"]["param"], "purpose");
    let list = json(send(&app.state, get("/v1/files", Some(KEY))).await).await;
    assert_eq!(
        list["data"].as_array().unwrap().len(),
        1,
        "only the first upload is kept"
    );
}

#[tokio::test]
async fn expired_files_are_hidden_then_swept() {
    let app = app();
    app.flags.set("features.files", json!(true));
    app.flags.set("files.default_ttl", json!("1h"));
    let file = json(upload(&app, KEY, "a.txt", b"soon gone", &[]).await).await;
    let id = file["id"].as_str().unwrap().to_owned();
    assert!(file["expires_at"].is_i64());
    app.clock.advance(std::time::Duration::from_secs(3601));
    let response = send(&app.state, get(&format!("/v1/files/{id}"), Some(KEY))).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        manthan_gateway::files_api::sweep_once(&app.state)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        manthan_gateway::files_api::sweep_once(&app.state)
            .await
            .unwrap(),
        0
    );
}

/// Serves a PNG at `/a.png`, a redirect to `to` at `/hop`, and text at `/t.txt`.
async fn image_host(to: Option<String>) -> std::net::SocketAddr {
    use axum::routing::get as route;
    let png: &'static [u8] = b"\x89PNG\r\n\x1a\nIHDR-fake";
    let to = to.unwrap_or_default();
    let app = axum::Router::new()
        .route(
            "/a.png",
            route(move || async move { ([("content-type", "image/png")], png) }),
        )
        .route(
            "/t.txt",
            route(|| async { ([("content-type", "image/png")], "not an image") }),
        )
        .route(
            "/hop",
            route(move || {
                let to = to.clone();
                async move { (StatusCode::FOUND, [("location", to)], "") }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    addr
}

fn image_chat(url: &str) -> Value {
    let content = json!([{"type": "text", "text": "what is this"}, {"type": "image_url", "image_url": {"url": url}}]);
    json!({"model": "eyes", "messages": [{"role": "user", "content": content}]})
}

fn allow(app: &mut TestApp, networks: &[&str]) {
    let mut config = (*app.state.config).clone();
    config.images.fetch_allowed_networks = networks.iter().map(|n| n.parse().unwrap()).collect();
    app.state.config = Arc::new(config);
}

#[tokio::test]
async fn image_urls_are_fetched_once_and_checked() {
    let mut app = app();
    let spy = Spy::new(MockBehaviour::default());
    models(&mut app, Some(&spy));
    let addr = image_host(Some("http://[::1]:9/a.png".to_owned())).await;
    let url = format!("http://{addr}/a.png");
    let chat = |state: &manthan_gateway::AppState, body: Value| {
        let state = state.clone();
        async move {
            send(
                &state,
                json_req("POST", "/v1/chat/completions", Some(KEY), &body),
            )
            .await
        }
    };

    // Off by default: only data: URLs.
    let body = json(chat(&app.state, image_chat(&url)).await).await;
    assert_eq!(body["error"]["code"], "unsupported_content_part");
    app.flags.set("features.vision_remote_urls", json!(true));

    // On, but loopback is refused until config allows it.
    let body = json(chat(&app.state, image_chat(&url)).await).await;
    assert_eq!(
        body["error"]["param"],
        "messages[0].content[1].image_url.url"
    );
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("private or local"),
        "{body}"
    );
    assert_eq!(spy.calls(), 0);

    allow(&mut app, &["127.0.0.0/8"]);
    let response = chat(&app.state, image_chat(&url)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let sent = serde_json::to_value(spy.last()).unwrap();
    let url_sent = sent["messages"][0]["content"][1]["image_url"]["url"]
        .as_str()
        .unwrap();
    assert!(url_sent.starts_with("data:image/png;base64,"), "{url_sent}");

    // A redirect to an address outside the allowed networks is refused, as is content that
    // is not the image it claims to be, and a model without vision never fetches.
    for (path, words) in [("/hop", "private or local"), ("/t.txt", "does not match")] {
        let body = json(chat(&app.state, image_chat(&format!("http://{addr}{path}"))).await).await;
        assert!(
            body["error"]["message"].as_str().unwrap().contains(words),
            "{path}: {body}"
        );
    }
    let mut no_vision = image_chat(&url);
    no_vision["model"] = json!("chat-only");
    let body = json(chat(&app.state, no_vision).await).await;
    assert_eq!(body["error"]["message"], "This model does not take images.");
}
