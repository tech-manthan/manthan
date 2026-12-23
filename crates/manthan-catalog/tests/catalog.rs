//! The catalog against local mock servers (no internet): a fake Hugging Face, a fake CDN and a
//! fake Ollama store. Threat tests T-CAT-01…07.

#![allow(
    clippy::format_collect,
    clippy::cast_possible_truncation,
    clippy::needless_pass_by_value,
    clippy::too_many_lines
)]

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::Router;
use axum::body::Body;
use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use manthan_catalog::{
    Catalog, CatalogError, CatalogOptions, DownloadRequest, OllamaImportRequest, RegisterModel,
    Registrar,
};
use manthan_config::{Config, Secret};
use manthan_db::testing::MemoryDb;
use manthan_db::{DownloadFile, DownloadRow, DownloadSource, DownloadStatus, NewDownload, Repos};
use manthan_flags::testing::StaticFlags;
use manthan_protocol::time::{Clock, SystemClock};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

const SHA: &str = "c0ffee0000000000000000000000000000000001";
const TOKEN: &str = "hf_test_token_value_123";

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn gguf(len: usize, seed: u8) -> Vec<u8> {
    let mut v = b"GGUF".to_vec();
    v.extend((0..len).map(|i| seed.wrapping_add(i as u8)));
    v
}

/// What a mock saw.
#[derive(Clone, Debug)]
struct Seen {
    path: String,
    auth: Option<String>,
    range: Option<String>,
}

#[derive(Default)]
struct Hub {
    /// Repo file → (served bytes, advertised sha256).
    files: BTreeMap<String, (Vec<u8>, String)>,
    /// Extra tree entries that are not served.
    extra_tree: Vec<Value>,
    /// Redirect file requests to this base (`…/blob/<path>`).
    redirect_to: Option<String>,
    /// Cut the first response of a file after this many bytes.
    cut_first: Option<usize>,
    cut_done: bool,
    /// Wait this long between 1 KiB chunks.
    slow: Option<Duration>,
    /// Answer the first ranged request with this (wrong) start in Content-Range.
    lie_range_start: Option<usize>,
    /// Answer search with 40 MiB: streamed (no Content-Length) or in one body.
    huge_search: Option<bool>,
    seen: Vec<Seen>,
}

type Shared = Arc<Mutex<Hub>>;

fn record(hub: &Shared, path: &str, headers: &HeaderMap) {
    let h = |k| {
        headers
            .get(k)
            .and_then(|v: &header::HeaderValue| v.to_str().ok())
            .map(str::to_owned)
    };
    hub.lock().unwrap().seen.push(Seen {
        path: path.to_owned(),
        auth: h(header::AUTHORIZATION),
        range: h(header::RANGE),
    });
}

async fn search(State(hub): State<Shared>, headers: HeaderMap) -> Response {
    record(&hub, "/api/models", &headers);
    let huge = hub.lock().unwrap().huge_search;
    match huge {
        Some(true) => {
            let chunk = bytes::Bytes::from(vec![b' '; 1 << 20]);
            let chunks = (0..40).map(move |_| Ok::<_, std::io::Error>(chunk.clone()));
            return Body::from_stream(futures::stream::iter(chunks)).into_response();
        }
        Some(false) => return vec![b' '; 40 << 20].into_response(),
        None => {}
    }
    axum::Json(json!([
        {"id": "o/r", "downloads": 10, "likes": 2, "tags": ["gguf", "license:apache-2.0"], "lastModified": "2026-01-01"},
        {"id": "../evil", "downloads": 1},
        {"id": "a/b", "downloads": 1, "gated": "manual"}
    ]))
    .into_response()
}

async fn info(
    State(hub): State<Shared>,
    UrlPath((o, r, rev)): UrlPath<(String, String, String)>,
    headers: HeaderMap,
) -> Response {
    record(
        &hub,
        &format!("/api/models/{o}/{r}/revision/{rev}"),
        &headers,
    );
    if o != "o" {
        return StatusCode::NOT_FOUND.into_response();
    }
    axum::Json(
        json!({"id": "o/r", "sha": SHA, "gated": false, "cardData": {"license": "apache-2.0"}}),
    )
    .into_response()
}

async fn tree(
    State(hub): State<Shared>,
    UrlPath((o, r, s)): UrlPath<(String, String, String)>,
    headers: HeaderMap,
) -> Response {
    record(&hub, &format!("/api/models/{o}/{r}/tree/{s}"), &headers);
    let hub = hub.lock().unwrap();
    let mut entries: Vec<Value> = hub
        .files
        .iter()
        .map(|(p, (bytes, sum))| json!({"type": "file", "path": p, "size": bytes.len(), "oid": "x", "lfs": {"oid": sum, "size": bytes.len()}}))
        .collect();
    entries.extend(hub.extra_tree.clone());
    entries.push(json!({"type": "file", "path": "README.md", "size": 3, "oid": "y"}));
    axum::Json(Value::Array(entries)).into_response()
}

fn serve(hub: &Shared, bytes: Vec<u8>, headers: &HeaderMap) -> Response {
    let from = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|r| r.strip_prefix("bytes="))
        .and_then(|r| r.strip_suffix('-'))
        .and_then(|n| n.parse::<usize>().ok());
    let total = bytes.len();
    let lie = from.and_then(|_| hub.lock().unwrap().lie_range_start.take());
    let (status, body, range) = match from {
        Some(n) if n <= total => {
            // A lying server sends the bytes from `start` but says they start at `n`.
            let start = lie.unwrap_or(n).min(total);
            let range = format!("bytes {n}-{}/{total}", total.saturating_sub(1));
            (
                StatusCode::PARTIAL_CONTENT,
                bytes[start..].to_vec(),
                Some(range),
            )
        }
        _ => (StatusCode::OK, bytes, None),
    };
    let (status, range) = match lie {
        // The wrong start is also what Content-Range reports.
        Some(start) => (
            status,
            Some(format!("bytes {start}-{}/{total}", total.saturating_sub(1))),
        ),
        None => (status, range),
    };
    let (cut, slow) = {
        let mut h = hub.lock().unwrap();
        let cut = if h.cut_done { None } else { h.cut_first };
        if cut.is_some() {
            h.cut_done = true;
        }
        (cut, h.slow)
    };
    let body = match cut {
        Some(n) => body[..n.min(body.len())].to_vec(),
        None => body,
    };
    let chunks: Vec<Result<bytes::Bytes, std::io::Error>> = body
        .chunks(1024)
        .map(|c| Ok(bytes::Bytes::copy_from_slice(c)))
        .collect();
    let stream = futures::stream::iter(chunks).then(move |c| async move {
        if let Some(d) = slow {
            tokio::time::sleep(d).await;
        }
        c
    });
    let mut response = (status, Body::from_stream(stream)).into_response();
    if let Some(r) = range {
        response
            .headers_mut()
            .insert(header::CONTENT_RANGE, r.parse().unwrap());
    }
    response
}

use futures::StreamExt as _;

async fn resolve(
    State(hub): State<Shared>,
    UrlPath((o, r, s, path)): UrlPath<(String, String, String, String)>,
    headers: HeaderMap,
) -> Response {
    record(&hub, &format!("/{o}/{r}/resolve/{s}/{path}"), &headers);
    let (bytes, redirect) = {
        let h = hub.lock().unwrap();
        (
            h.files.get(&path).map(|f| f.0.clone()),
            h.redirect_to.clone(),
        )
    };
    let Some(bytes) = bytes else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if let Some(base) = redirect {
        return (
            StatusCode::FOUND,
            [(header::LOCATION, format!("{base}/blob/{path}?sig=1"))],
        )
            .into_response();
    }
    serve(&hub, bytes, &headers)
}

async fn blob(
    State(hub): State<Shared>,
    UrlPath(path): UrlPath<String>,
    headers: HeaderMap,
) -> Response {
    record(&hub, &format!("/blob/{path}"), &headers);
    let bytes = hub.lock().unwrap().files.get(&path).map(|f| f.0.clone());
    match bytes {
        Some(b) => serve(&hub, b, &headers),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn start(hub: Shared, host: &str) -> SocketAddr {
    let app = Router::new()
        .route("/api/models", get(search))
        .route("/api/models/{o}/{r}/revision/{rev}", get(info))
        .route("/api/models/{o}/{r}/tree/{s}", get(tree))
        .route("/{o}/{r}/resolve/{s}/{*path}", get(resolve))
        .route("/blob/{*path}", get(blob))
        .with_state(hub);
    let listener = tokio::net::TcpListener::bind((host, 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    addr
}

#[derive(Default)]
struct FakeRegistrar {
    calls: Mutex<Vec<RegisterModel>>,
    /// Held by a test to keep a job in `registering`.
    hold: tokio::sync::Mutex<()>,
}

#[async_trait]
impl Registrar for FakeRegistrar {
    async fn register(&self, _job: &DownloadRow, model: RegisterModel) -> Result<Uuid, String> {
        let _held = self.hold.lock().await;
        self.calls.lock().unwrap().push(model);
        Ok(Uuid::now_v7())
    }
}

struct World {
    hub: Shared,
    cdn: Shared,
    cdn_addr: SocketAddr,
    dir: tempfile::TempDir,
    flags: Arc<StaticFlags>,
    repos: Repos,
    registrar: Arc<FakeRegistrar>,
    config: Config,
}

impl World {
    async fn new() -> Self {
        let hub = Shared::default();
        let cdn = Shared::default();
        let addr = start(hub.clone(), "127.0.0.1").await;
        let cdn_addr = start(cdn.clone(), "127.0.0.1").await;
        let dir = tempfile::tempdir().unwrap();
        let mut config = Config::default();
        config.backends.models_dir = dir.path().join("models");
        std::fs::create_dir_all(&config.backends.models_dir).unwrap();
        config.catalog.hf.base_url = format!("http://127.0.0.1:{}", addr.port()).parse().unwrap();
        config.catalog.hf.download_hosts = vec!["localhost".to_owned()];
        config.catalog.ollama.dir = dir.path().join("ollama");
        config.catalog.read_timeout = Duration::from_secs(5);
        let flags = Arc::new(StaticFlags::new());
        flags.set("models.catalog.enabled", json!(true));
        flags.set("models.ollama.import_enabled", json!(true));
        // The tests must not depend on this machine's free disk space: no margin, and a
        // generous reading unless a test injects its own (`space_limits_are_enforced`).
        flags.set("models.catalog.min_free_disk_mb", json!(0));
        Self {
            hub,
            cdn,
            cdn_addr,
            dir,
            flags,
            repos: MemoryDb::repos(),
            registrar: Arc::default(),
            config,
        }
    }

    fn models(&self) -> PathBuf {
        self.config.backends.models_dir.clone()
    }

    fn add(&self, path: &str, bytes: Vec<u8>) -> String {
        let sum = sha(&bytes);
        for hub in [&self.hub, &self.cdn] {
            hub.lock()
                .unwrap()
                .files
                .insert(path.to_owned(), (bytes.clone(), sum.clone()));
        }
        sum
    }

    fn catalog_with(&self, options: CatalogOptions) -> Arc<Catalog> {
        self.build(&self.config, options)
    }

    fn catalog_from(&self, config: &Config) -> Arc<Catalog> {
        self.build(config, CatalogOptions::default())
    }

    fn build(&self, config: &Config, options: CatalogOptions) -> Arc<Catalog> {
        let clock: Arc<dyn Clock> = Arc::new(SystemClock);
        Catalog::with_options(
            config,
            self.flags.clone(),
            self.repos.clone(),
            self.registrar.clone(),
            clock,
            CatalogOptions {
                loopback_http: true,
                free_space: options
                    .free_space
                    .or_else(|| Some(Arc::new(|_: &Path| Some(1 << 40)))),
            },
        )
        .unwrap()
    }

    fn catalog(&self) -> Arc<Catalog> {
        self.catalog_with(CatalogOptions::default())
    }

    fn seen(&self) -> Vec<Seen> {
        self.hub.lock().unwrap().seen.clone()
    }
}

fn request(files: &[&str]) -> DownloadRequest {
    serde_json::from_value(json!({
        "repo": "o/r", "files": files, "name": "tiny", "accept_license": true,
        "capabilities": ["chat"], "ctx_size": 2048
    }))
    .unwrap()
}

async fn finish(c: &Catalog, id: Uuid) -> DownloadRow {
    tokio::time::timeout(Duration::from_secs(20), c.wait(id, |_| {}))
        .await
        .expect("job did not finish")
        .unwrap()
}

#[tokio::test]
async fn search_files_and_curated() {
    let w = World::new().await;
    w.add("m-Q8_0.gguf", gguf(100, 1));
    w.add("m-Q4_K_M-00001-of-00002.gguf", gguf(50, 2));
    w.add("m-Q4_K_M-00002-of-00002.gguf", gguf(50, 3));
    w.add("mmproj-m-f16.gguf", gguf(10, 4));
    w.hub.lock().unwrap().extra_tree.push(json!({"type": "file", "path": "../x.gguf", "size": 1, "lfs": {"oid": "a".repeat(64), "size": 1}}));
    let c = w.catalog();
    let hits = c.search("m", None).await.unwrap();
    assert_eq!(
        hits.iter().map(|h| h.id.as_str()).collect::<Vec<_>>(),
        ["o/r", "a/b"]
    );
    assert_eq!(hits[0].license.as_deref(), Some("apache-2.0"));
    assert_eq!(hits[1].gated, json!("manual"));
    let repo = c.repo_files("o/r", None, None).await.unwrap();
    assert_eq!(
        (repo.sha.as_str(), repo.license.as_deref()),
        (SHA, Some("apache-2.0"))
    );
    let ids: Vec<_> = repo
        .variants
        .iter()
        .map(|v| (v.id.as_str(), v.shards, v.quantization.clone()))
        .collect();
    assert_eq!(
        ids,
        [
            ("m-Q4_K_M-00001-of-00002.gguf", 2, Some("Q4_K_M".into())),
            ("m-Q8_0.gguf", 1, Some("Q8_0".into()))
        ]
    );
    assert!(repo.variants.iter().all(|v| v.fits && v.complete));
    assert_eq!(repo.mmproj.len(), 1);
    assert_eq!(
        repo.other_files, 2,
        "README and the traversal entry are not offered"
    );
    assert!(c.curated().unwrap().len() >= 3);
    assert!(matches!(
        c.search("", None).await,
        Err(CatalogError::Invalid { .. })
    ));
    assert!(matches!(
        c.repo_files("x/r", None, None).await,
        Err(CatalogError::NotFound)
    ));
}

#[tokio::test]
async fn flags_off_give_feature_disabled() {
    let w = World::new().await;
    w.flags.set("models.catalog.enabled", json!(false));
    w.flags.set("models.ollama.import_enabled", json!(false));
    let c = w.catalog();
    let off = CatalogError::Disabled("models.catalog.enabled");
    assert_eq!(c.curated().unwrap_err(), off);
    assert_eq!(c.search("m", None).await.unwrap_err(), off);
    assert_eq!(c.repo_files("o/r", None, None).await.unwrap_err(), off);
    assert_eq!(
        c.start_download(request(&["a.gguf"]), None)
            .await
            .unwrap_err(),
        off
    );
    let ollama = CatalogError::Disabled("models.ollama.import_enabled");
    assert_eq!(c.ollama_list().unwrap_err(), ollama);
    let imp: OllamaImportRequest =
        serde_json::from_value(json!({"ollama_name": "q", "name": "q", "accept_license": true}))
            .unwrap();
    assert_eq!(c.start_ollama_import(imp, None).await.unwrap_err(), ollama);
    assert!(w.seen().is_empty(), "nothing was fetched");
    assert_eq!(off.code().as_str(), "feature_disabled");
}

/// Threat: T-CAT-07.
#[tokio::test]
async fn catalog_download_requires_license_acceptance() {
    let w = World::new().await;
    w.add("m.gguf", gguf(10, 1));
    let c = w.catalog();
    for accept in [json!(false), Value::Null] {
        let mut req = request(&["m.gguf"]);
        req.accept_license = accept.as_bool();
        assert_eq!(
            c.start_download(req, None).await.unwrap_err(),
            CatalogError::LicenseNotAccepted
        );
    }
    assert!(w.seen().is_empty());
    let by = Uuid::now_v7();
    let row = c
        .start_download(request(&["m.gguf"]), Some(by))
        .await
        .unwrap();
    assert_eq!(
        (row.license.as_deref(), row.license_accepted),
        (Some("apache-2.0"), true)
    );
    finish(&c, row.id).await;
    let calls = w.registrar.calls.lock().unwrap();
    assert_eq!(calls[0].origin["license"], "apache-2.0");
    assert_eq!(calls[0].origin["revision"], SHA);
    assert!(
        calls[0].origin["license_accepted_by"]
            .as_str()
            .unwrap()
            .starts_with("usr_")
    );
}

/// Threat: T-CAT-05.
#[tokio::test]
async fn catalog_refuses_download_over_size_or_disk_margin() {
    let w = World::new().await;
    w.add("m.gguf", gguf(4 << 20, 1));
    w.flags
        .set("models.catalog.max_download_bytes", json!(1_048_576));
    let c = w.catalog();
    let err = c
        .start_download(request(&["m.gguf"]), None)
        .await
        .unwrap_err();
    assert!(matches!(err, CatalogError::TooLarge { .. }), "{err:?}");
    w.flags
        .set("models.catalog.max_download_bytes", json!(1u64 << 40));
    w.flags.set("models.catalog.min_free_disk_mb", json!(100));
    let tight = w.catalog_with(CatalogOptions {
        free_space: Some(Arc::new(|_: &Path| Some(50 << 20))),
        ..CatalogOptions::default()
    });
    let err = tight
        .start_download(request(&["m.gguf"]), None)
        .await
        .unwrap_err();
    assert!(
        matches!(err, CatalogError::InsufficientStorage { .. }),
        "{err:?}"
    );
    assert_eq!(err.code().status(), 507);
    assert!(!w.models().join("hf").exists());

    // Review L5: the bytes a running job still has to write are reserved. 200 MiB free, a
    // margin of 100 MiB: one 4 MiB job fits, but not next to a live job with 98 MiB to go.
    let roomy = w.catalog_with(CatalogOptions {
        free_space: Some(Arc::new(|_: &Path| Some(200 << 20))),
        ..CatalogOptions::default()
    });
    let mut live = job(&gguf(10, 1));
    live.model_name = "other".to_owned();
    live.bytes_total = 98 << 20;
    w.repos.downloads.create(live).await.unwrap();
    let err = roomy
        .start_download(request(&["m.gguf"]), None)
        .await
        .unwrap_err();
    assert!(
        matches!(err, CatalogError::InsufficientStorage { .. }),
        "{err:?}"
    );
}

/// The default margin (5 GiB) is enforced, against an injected reading rather than this
/// machine's disk, so the result is the same on every machine.
#[tokio::test]
async fn the_default_disk_margin_is_enforced() {
    let w = World::new().await;
    w.add("m.gguf", gguf(1000, 1));
    w.flags.set("models.catalog.min_free_disk_mb", json!(5120));
    let reading = |free: u64| CatalogOptions {
        free_space: Some(Arc::new(move |_: &Path| Some(free))),
        ..CatalogOptions::default()
    };
    let err = w
        .catalog_with(reading(5 << 30))
        .start_download(request(&["m.gguf"]), None)
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            CatalogError::InsufficientStorage {
                needed_mb: 5121,
                free_mb: 5120
            }
        ),
        "{err:?}"
    );
    let c = w.catalog_with(reading(6 << 30));
    let row = c.start_download(request(&["m.gguf"]), None).await.unwrap();
    c.cancel(row.id).await.ok();
}

/// Review L5: free space is measured where the files will land, even before `models_dir`
/// exists (its nearest existing ancestor), not in the working directory.
#[tokio::test]
async fn free_space_is_measured_on_the_models_filesystem() {
    let mut w = World::new().await;
    w.config.backends.models_dir = w.dir.path().join("not/yet/models");
    w.add("m.gguf", gguf(1000, 1));
    let probed = Arc::new(Mutex::new(Vec::new()));
    let seen = probed.clone();
    let c = w.catalog_with(CatalogOptions {
        free_space: Some(Arc::new(move |p: &Path| {
            seen.lock().unwrap().push(p.to_path_buf());
            Some(u64::MAX)
        })),
        ..CatalogOptions::default()
    });
    let row = c.start_download(request(&["m.gguf"]), None).await.unwrap();
    assert_eq!(probed.lock().unwrap()[0], w.dir.path());
    c.cancel(row.id).await.ok();
}

/// Threat: T-CAT-01.
#[tokio::test]
async fn catalog_redirect_to_unlisted_host_is_refused() {
    let mut w = World::new().await;
    w.add("m.gguf", gguf(10, 1));
    w.config.catalog.hf.download_hosts = vec![];
    w.hub.lock().unwrap().redirect_to = Some(format!("http://localhost:{}", w.cdn_addr.port()));
    let c = w.catalog();
    let row = c.start_download(request(&["m.gguf"]), None).await.unwrap();
    let done = finish(&c, row.id).await;
    assert_eq!(done.status, DownloadStatus::Failed);
    assert_eq!(done.error_code.as_deref(), Some("redirect_refused"));
    assert!(
        w.cdn.lock().unwrap().seen.is_empty(),
        "the other host got no request"
    );
    assert!(
        !w.models()
            .join(".partial")
            .join(row.id.to_string())
            .exists()
    );
    assert!(w.registrar.calls.lock().unwrap().is_empty());
}

/// Threat: T-CAT-02.
#[tokio::test]
async fn catalog_names_cannot_escape_models_dir() {
    let w = World::new().await;
    let c = w.catalog();
    for repo in ["../x", "a/../../b", "/etc/x", "%2e%2e/x", "a\0/b", "a\\b/c"] {
        let mut req = request(&["m.gguf"]);
        req.repo = repo.to_owned();
        assert!(
            matches!(c.start_download(req, None).await, Err(CatalogError::Invalid { ref param, .. }) if param == "repo"),
            "{repo:?}"
        );
        assert!(matches!(
            c.repo_files(repo, None, None).await,
            Err(CatalogError::Invalid { .. })
        ));
    }
    for file in [
        "../x.gguf",
        "a/../../x.gguf",
        "/etc/x.gguf",
        "%2e%2e/x.gguf",
        "x\0.gguf",
        "a\\x.gguf",
    ] {
        let r = c.start_download(request(&[file]), None).await;
        assert!(
            matches!(r, Err(CatalogError::Invalid { ref param, .. }) if param == "files"),
            "{file:?}"
        );
    }
    let mut req = request(&["m.gguf"]);
    req.revision = Some("../main".to_owned());
    assert!(c.start_download(req, None).await.is_err());
    for name in ["../x", "a/b", "catalog"] {
        let mut req = request(&["m.gguf"]);
        req.name = name.to_owned();
        assert!(matches!(
            c.start_download(req, None).await,
            Err(CatalogError::Invalid { .. })
        ));
    }
    let imp = |n: &str| {
        serde_json::from_value::<OllamaImportRequest>(
            json!({"ollama_name": n, "name": "q", "accept_license": true}),
        )
        .unwrap()
    };
    for n in ["../x", "a/../b", "x:../t", "/abs"] {
        assert!(
            matches!(
                c.start_ollama_import(imp(n), None).await,
                Err(CatalogError::Invalid { .. })
            ),
            "{n:?}"
        );
    }
    assert!(w.seen().is_empty(), "nothing was fetched");
    assert_eq!(
        std::fs::read_dir(w.models()).unwrap().count(),
        0,
        "nothing was written"
    );
}

/// Threat: T-CAT-03.
#[tokio::test]
async fn catalog_checksum_mismatch_deletes_file_and_fails_job() {
    let w = World::new().await;
    w.add("m.gguf", gguf(3000, 1));
    // Serve other bytes than the tree's oid says.
    w.hub.lock().unwrap().files.get_mut("m.gguf").unwrap().0 = gguf(3000, 9);
    let c = w.catalog();
    let row = c.start_download(request(&["m.gguf"]), None).await.unwrap();
    let done = finish(&c, row.id).await;
    assert_eq!(
        (done.status, done.error_code.as_deref()),
        (DownloadStatus::Failed, Some("checksum_mismatch"))
    );
    assert!(!w.models().join("hf/o/r/m.gguf").exists());
    assert!(
        !w.models()
            .join(".partial")
            .join(row.id.to_string())
            .exists()
    );
    assert!(w.registrar.calls.lock().unwrap().is_empty());
}

/// Threat: T-CAT-03.
#[tokio::test]
async fn catalog_refuses_non_gguf_file() {
    let w = World::new().await;
    w.add("m.gguf", b"NOTGGUF-bytes".to_vec());
    let c = w.catalog();
    let row = c.start_download(request(&["m.gguf"]), None).await.unwrap();
    let done = finish(&c, row.id).await;
    assert_eq!(done.error_code.as_deref(), Some("not_gguf"));
    assert!(!w.models().join("hf/o/r/m.gguf").exists());
}

#[tokio::test]
async fn resume_after_an_interrupted_download() {
    let w = World::new().await;
    let bytes = gguf(10_000, 5);
    w.add("m.gguf", bytes.clone());
    w.hub.lock().unwrap().cut_first = Some(4096);
    let c = w.catalog();
    let row = c.start_download(request(&["m.gguf"]), None).await.unwrap();
    let done = finish(&c, row.id).await;
    assert_eq!(
        done.status,
        DownloadStatus::Done,
        "{:?}",
        done.error_message
    );
    assert_eq!(
        std::fs::read(w.models().join("hf/o/r/m.gguf")).unwrap(),
        bytes
    );
    let ranges: Vec<_> = w
        .seen()
        .into_iter()
        .filter(|s| s.path.contains("/resolve/"))
        .map(|s| s.range)
        .collect();
    assert_eq!(ranges, [None, Some("bytes=4096-".to_owned())]);
    let calls = w.registrar.calls.lock().unwrap();
    assert_eq!(calls[0].body["path"], "hf/o/r/m.gguf");
    assert_eq!(calls[0].body["sha256"], json!(sha(&bytes)));
    assert_eq!(c.view(&done).bytes_done, bytes.len() as u64);
}

#[tokio::test]
async fn split_shards_are_downloaded_together() {
    let w = World::new().await;
    w.add("s-Q4_0-00001-of-00002.gguf", gguf(2000, 1));
    w.add("s-Q4_0-00002-of-00002.gguf", gguf(2000, 2));
    let c = w.catalog();
    // One shard alone is not a variant.
    assert!(
        c.start_download(request(&["s-Q4_0-00002-of-00002.gguf"]), None)
            .await
            .is_err()
    );
    let row = c
        .start_download(
            request(&["s-Q4_0-00002-of-00002.gguf", "s-Q4_0-00001-of-00002.gguf"]),
            None,
        )
        .await
        .unwrap();
    assert_eq!(row.files.len(), 2);
    assert_eq!(finish(&c, row.id).await.status, DownloadStatus::Done);
    assert!(
        w.models()
            .join("hf/o/r/s-Q4_0-00002-of-00002.gguf")
            .exists()
    );
    let calls = w.registrar.calls.lock().unwrap();
    assert_eq!(calls[0].body["path"], "hf/o/r/s-Q4_0-00001-of-00002.gguf");
    // Review L10: every shard's SHA-256 is recorded, first shard first.
    assert_eq!(
        calls[0].body["settings"]["shards"],
        json!([
            {"path": "hf/o/r/s-Q4_0-00001-of-00002.gguf", "sha256": sha(&gguf(2000, 1))},
            {"path": "hf/o/r/s-Q4_0-00002-of-00002.gguf", "sha256": sha(&gguf(2000, 2))},
        ])
    );
}

#[tokio::test]
async fn cancel_stops_the_job_and_deletes_the_partial_file() {
    let w = World::new().await;
    w.add("m.gguf", gguf(200_000, 1));
    w.hub.lock().unwrap().slow = Some(Duration::from_millis(20));
    let c = w.catalog();
    let row = c.start_download(request(&["m.gguf"]), None).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let cancelled = c.cancel(row.id).await.unwrap();
    assert_eq!(cancelled.status, DownloadStatus::Cancelled);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        !w.models()
            .join(".partial")
            .join(row.id.to_string())
            .exists()
    );
    assert!(!w.models().join("hf/o/r/m.gguf").exists());
    assert_eq!(c.cancel(row.id).await.unwrap_err(), CatalogError::Finished);
    assert_eq!(
        c.get(row.id).await.unwrap().status,
        DownloadStatus::Cancelled
    );
}

/// Review M2: once registration starts the job cannot be cancelled, so a registered model never
/// belongs to a job that reads `cancelled`.
#[tokio::test]
async fn cancel_is_refused_once_registration_started() {
    let w = World::new().await;
    w.add("m.gguf", gguf(5000, 1));
    let c = w.catalog();
    let held = w.registrar.hold.lock().await;
    let row = c.start_download(request(&["m.gguf"]), None).await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while c.get(row.id).await.unwrap().status != DownloadStatus::Registering {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the job reached registering");
    assert_eq!(
        c.cancel(row.id).await.unwrap_err(),
        CatalogError::Registering
    );
    drop(held);
    let done = finish(&c, row.id).await;
    assert_eq!(done.status, DownloadStatus::Done);
    assert!(done.model_id.is_some());
    assert!(w.models().join("hf/o/r/m.gguf").exists());
}

/// Review M3: a job belongs to one runner. A second process (here a second `Catalog` on the
/// same database, as `serve` next to a `models` CLI) neither resumes it nor writes its file,
/// and a cancel from the other process stops the runner through its heartbeat.
#[tokio::test]
async fn a_job_has_one_runner_at_a_time() {
    let mut w = World::new().await;
    w.config.catalog.job_lease = Duration::from_millis(300);
    w.add("m.gguf", gguf(200_000, 1));
    w.hub.lock().unwrap().slow = Some(Duration::from_millis(5));
    let cli = w.catalog();
    let row = cli
        .start_download(request(&["m.gguf"]), None)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    let held = w.repos.downloads.get(row.id).await.unwrap();
    assert_eq!(held.status, DownloadStatus::Running);
    assert!(held.runner_id.is_some());
    // The server starts while the CLI is downloading: the live lease is left alone.
    let server = w.catalog();
    assert_eq!(server.recover().await.unwrap(), 0);
    let requests = w.seen().len();
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(
        w.repos.downloads.get(row.id).await.unwrap().runner_id,
        held.runner_id,
        "lease renewed"
    );
    // The server cancels it; the CLI's heartbeat notices and stops writing.
    let cancelled = server.cancel(row.id).await.unwrap();
    assert_eq!(cancelled.status, DownloadStatus::Cancelled);
    tokio::time::sleep(Duration::from_millis(600)).await;
    let partial = w.models().join(".partial").join(row.id.to_string());
    assert!(
        !partial.exists(),
        "the partial file is gone and not recreated"
    );
    assert!(!w.models().join("hf/o/r/m.gguf").exists());
    assert_eq!(
        w.seen().len(),
        requests,
        "the server never fetched the file"
    );
    assert_eq!(w.registrar.calls.lock().unwrap().len(), 0);
}

/// Review M3: an expired lease (the runner died) is taken over at start.
#[tokio::test]
async fn an_expired_lease_is_taken_over() {
    let w = World::new().await;
    let bytes = gguf(4000, 2);
    w.add("m.gguf", bytes.clone());
    let row = w.repos.downloads.create(job(&bytes)).await.unwrap();
    let past = manthan_protocol::time::UnixMillis(SystemClock.now().0 - 1);
    assert!(
        w.repos
            .downloads
            .claim(row.id, "dead-cli", past, past)
            .await
            .unwrap()
    );
    let c = w.catalog();
    assert_eq!(c.recover().await.unwrap(), 1);
    assert_eq!(finish(&c, row.id).await.status, DownloadStatus::Done);
}

/// Review L1: a 206 whose Content-Range does not start where the partial file ends is not
/// appended; the file is restarted from zero.
#[tokio::test]
async fn a_resume_with_the_wrong_content_range_restarts_the_file() {
    let w = World::new().await;
    let bytes = gguf(10_000, 6);
    w.add("m.gguf", bytes.clone());
    {
        let mut hub = w.hub.lock().unwrap();
        hub.cut_first = Some(4096);
        hub.lie_range_start = Some(1000);
    }
    let c = w.catalog();
    let row = c.start_download(request(&["m.gguf"]), None).await.unwrap();
    let done = finish(&c, row.id).await;
    assert_eq!(
        done.status,
        DownloadStatus::Done,
        "{:?}",
        done.error_message
    );
    assert_eq!(
        std::fs::read(w.models().join("hf/o/r/m.gguf")).unwrap(),
        bytes
    );
    let ranges: Vec<_> = w
        .seen()
        .into_iter()
        .filter(|s| s.path.contains("/resolve/"))
        .map(|s| s.range)
        .collect();
    assert_eq!(ranges, [None, Some("bytes=4096-".to_owned()), None]);
}

/// Review L2: something that is not a regular file at the target (a FIFO here, which would
/// block a reader forever) fails the job at once instead of being hashed.
#[cfg(unix)]
#[tokio::test]
async fn a_fifo_at_the_target_is_not_read() {
    let w = World::new().await;
    w.add("m.gguf", gguf(3000, 7));
    let target = w.models().join("hf/o/r/m.gguf");
    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
    let made = std::process::Command::new("mkfifo")
        .arg(&target)
        .status()
        .unwrap();
    assert!(made.success());
    let c = w.catalog();
    let row = c.start_download(request(&["m.gguf"]), None).await.unwrap();
    let done = tokio::time::timeout(Duration::from_secs(5), c.wait(row.id, |_| {}))
        .await
        .expect("the job did not hang on the FIFO")
        .unwrap();
    assert_eq!(done.error_code.as_deref(), Some("already_exists"));
}

/// Review L3: a job that registered its model and was interrupted before it was marked done
/// is finished on retry with that model, not failed with `register_failed`.
#[tokio::test]
async fn a_retry_after_registration_marks_the_job_done() {
    use manthan_db::{ModelSettings, ModelSource, NewModel};
    use manthan_protocol::manthan::admin::{BackendKind, LoadMode};
    let w = World::new().await;
    let bytes = gguf(3000, 8);
    w.add("m.gguf", bytes.clone());
    let row = w.repos.downloads.create(job(&bytes)).await.unwrap();
    let target = w.models().join("hf/o/r/m.gguf");
    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
    std::fs::write(&target, &bytes).unwrap();
    let download_id = manthan_protocol::ids::DownloadId::from_uuid(row.id).to_string();
    let model = w
        .repos
        .models
        .create(NewModel {
            id: Uuid::now_v7(),
            name: "tiny".to_owned(),
            display_name: "tiny".to_owned(),
            source: ModelSource::Admin,
            backend: BackendKind::LlamaServer,
            capabilities: vec!["chat".to_owned()],
            path: Some("hf/o/r/m.gguf".to_owned()),
            sha256: Some(sha(&bytes)),
            mmproj_path: None,
            mmproj_sha256: None,
            url: None,
            settings: ModelSettings {
                origin: Some(json!({"kind": "huggingface", "download_id": download_id})),
                ..ModelSettings::default()
            },
            ctx_size: 2048,
            max_context: 2048,
            max_output_tokens: 512,
            load_mode: LoadMode::OnDemand,
            idle_unload_ms: 0,
            memory_estimate_mb: 0,
            allowed_plans: vec!["*".to_owned()],
            enabled: true,
            owned_by: "manthan".to_owned(),
            created_at: SystemClock.now(),
        })
        .await
        .unwrap();
    w.repos
        .downloads
        .set_status(
            row.id,
            DownloadStatus::Registering,
            None,
            None,
            SystemClock.now(),
        )
        .await
        .unwrap();
    let c = w.catalog();
    assert_eq!(c.recover().await.unwrap(), 1);
    let done = finish(&c, row.id).await;
    assert_eq!(
        (done.status, done.model_id),
        (DownloadStatus::Done, Some(model.id))
    );
    assert_eq!(
        w.registrar.calls.lock().unwrap().len(),
        0,
        "not registered twice"
    );
}

/// Review L4: two jobs racing for one model name: the database keeps one, the other is a 409.
#[tokio::test]
async fn concurrent_jobs_for_one_name_leave_one() {
    let w = World::new().await;
    w.add("m.gguf", gguf(3000, 9));
    w.hub.lock().unwrap().slow = Some(Duration::from_millis(2));
    let c = w.catalog();
    let (a, b) = tokio::join!(
        c.start_download(request(&["m.gguf"]), None),
        c.start_download(request(&["m.gguf"]), None)
    );
    let errors: Vec<_> = [&a, &b]
        .into_iter()
        .filter_map(|r| r.as_ref().err())
        .collect();
    assert_eq!(errors.len(), 1, "{a:?} {b:?}");
    assert_eq!(
        errors[0].code(),
        manthan_protocol::error::ErrorCode::AlreadyExists
    );
    let ok = a.or(b).unwrap();
    assert_eq!(finish(&c, ok.id).await.status, DownloadStatus::Done);
}

/// Review L6: a metadata answer over 32 MiB is refused, by Content-Length or while streaming.
#[tokio::test]
async fn huge_metadata_answers_are_refused() {
    let w = World::new().await;
    let c = w.catalog();
    for streamed in [true, false] {
        w.hub.lock().unwrap().huge_search = Some(streamed);
        let err = c.search("x", None).await.unwrap_err();
        assert_eq!(
            err,
            CatalogError::Upstream("answer too large".to_owned()),
            "streamed: {streamed}"
        );
    }
}

/// Review L7: names that a flat `<name>-<tag>` would merge get different targets.
#[tokio::test]
async fn ollama_targets_never_collide() {
    let w = World::new().await;
    let store = w.dir.path().join("ollama");
    let one = crate_header("llama", 3000);
    let two = crate_header("qwen3", 3000);
    ollama_model(&store, "foo-bar", "baz", &one, &one);
    ollama_model(&store, "foo", "bar-baz", &two, &two);
    let c = w.catalog();
    let mut targets = Vec::new();
    for (name, model) in [("foo-bar:baz", "m1"), ("foo:bar-baz", "m2")] {
        let mut req = import(name);
        req.name = model.to_owned();
        let row = c.start_ollama_import(req, None).await.unwrap();
        let done = finish(&c, row.id).await;
        assert_eq!(
            done.status,
            DownloadStatus::Done,
            "{name}: {:?}",
            done.error_message
        );
        targets.push(done.files[0].target.clone());
    }
    assert_eq!(
        targets,
        [
            "ollama/library/foo-bar/baz/model.gguf",
            "ollama/library/foo/bar-baz/model.gguf"
        ]
    );
}

fn job(status_bytes: &[u8]) -> NewDownload {
    NewDownload {
        id: Uuid::now_v7(),
        source: DownloadSource::HuggingFace,
        repo: "o/r".to_owned(),
        revision: SHA.to_owned(),
        files: vec![DownloadFile {
            path: "m.gguf".to_owned(),
            size: status_bytes.len() as u64,
            sha256: sha(status_bytes),
            target: "hf/o/r/m.gguf".to_owned(),
            kind: "model".to_owned(),
        }],
        model_name: "tiny".to_owned(),
        request: json!({"load": false, "ctx_size": 2048}),
        bytes_total: status_bytes.len() as u64,
        license: None,
        created_by: None,
        created_at: SystemClock.now(),
    }
}

#[tokio::test]
async fn restart_recovery_resumes_or_fails_jobs() {
    let w = World::new().await;
    let bytes = gguf(8000, 3);
    w.add("m.gguf", bytes.clone());
    // A job a crash left running, with half the file on disk.
    let row = w.repos.downloads.create(job(&bytes)).await.unwrap();
    w.repos
        .downloads
        .set_status(
            row.id,
            DownloadStatus::Running,
            None,
            None,
            SystemClock.now(),
        )
        .await
        .unwrap();
    let partial = w.models().join(".partial").join(row.id.to_string());
    std::fs::create_dir_all(&partial).unwrap();
    std::fs::write(partial.join("0.part"), &bytes[..3000]).unwrap();
    let c = w.catalog();
    assert_eq!(c.recover().await.unwrap(), 1);
    assert_eq!(finish(&c, row.id).await.status, DownloadStatus::Done);
    let ranges: Vec<_> = w.seen().into_iter().filter_map(|s| s.range).collect();
    assert_eq!(ranges, ["bytes=3000-"]);
    // With the flag off a restart fails the job and deletes its partial files.
    let other = w.repos.downloads.create(job(&bytes)).await.unwrap();
    let partial = w.models().join(".partial").join(other.id.to_string());
    std::fs::create_dir_all(&partial).unwrap();
    w.flags.set("models.catalog.enabled", json!(false));
    assert_eq!(w.catalog().recover().await.unwrap(), 0);
    let failed = w.repos.downloads.get(other.id).await.unwrap();
    assert_eq!(
        (failed.status, failed.error_code.as_deref()),
        (DownloadStatus::Failed, Some("interrupted"))
    );
    assert!(!partial.exists());
}

/// Threat: T-CAT-04.
#[tokio::test(flavor = "current_thread")]
async fn catalog_token_never_logged_or_sent_to_other_hosts() {
    let logs = Arc::new(Mutex::new(Vec::<u8>::new()));
    let sink = logs.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || Writer(sink.clone()))
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    let mut w = World::new().await;
    w.config.catalog.hf.token = Some(Secret::new(TOKEN.to_owned()));
    w.add("m.gguf", gguf(5000, 1));
    w.hub.lock().unwrap().redirect_to = Some(format!("http://localhost:{}", w.cdn_addr.port()));
    let c = w.catalog();
    let row = c.start_download(request(&["m.gguf"]), None).await.unwrap();
    let done = finish(&c, row.id).await;
    assert_eq!(
        done.status,
        DownloadStatus::Done,
        "{:?}",
        done.error_message
    );
    let bearer = format!("Bearer {TOKEN}");
    assert!(
        w.seen()
            .iter()
            .all(|s| s.auth.as_deref() == Some(bearer.as_str())),
        "the base origin gets the token"
    );
    let cdn = w.cdn.lock().unwrap().seen.clone();
    assert!(
        !cdn.is_empty() && cdn.iter().all(|s| s.auth.is_none()),
        "{cdn:?}"
    );
    let text = String::from_utf8(logs.lock().unwrap().clone()).unwrap();
    assert!(!text.contains(TOKEN));
    assert!(!format!("{:?} {:?}", c.view(&done), w.config).contains(TOKEN));
}

struct Writer(Arc<Mutex<Vec<u8>>>);
impl std::io::Write for Writer {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

// --- Ollama -------------------------------------------------------------------------------------

/// Writes a manifest and its blobs; returns the model digest.
fn ollama_model(store: &Path, name: &str, tag: &str, model: &[u8], digest_of: &[u8]) -> String {
    let blobs = store.join("blobs");
    std::fs::create_dir_all(&blobs).unwrap();
    let digest = sha(digest_of);
    std::fs::write(blobs.join(format!("sha256-{digest}")), model).unwrap();
    let license = b"Apache License 2.0\nmore text";
    let ld = sha(license);
    std::fs::write(blobs.join(format!("sha256-{ld}")), license).unwrap();
    let dir = store
        .join("manifests/registry.ollama.ai/library")
        .join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = json!({"schemaVersion": 2, "layers": [
        {"mediaType": "application/vnd.ollama.image.model", "digest": format!("sha256:{digest}"), "size": model.len()},
        {"mediaType": "application/vnd.ollama.image.license", "digest": format!("sha256:{ld}"), "size": license.len()}
    ]});
    std::fs::write(dir.join(tag), manifest.to_string()).unwrap();
    digest
}

fn listing(dir: &Path) -> Vec<(PathBuf, u64)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_owned()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let m = std::fs::symlink_metadata(e.path()).unwrap();
            if m.is_dir() {
                stack.push(e.path());
            } else {
                out.push((e.path(), m.len()));
            }
        }
    }
    out.sort();
    out
}

fn import(name: &str) -> OllamaImportRequest {
    serde_json::from_value(json!({"ollama_name": name, "name": "q", "accept_license": true}))
        .unwrap()
}

/// Threat: T-CAT-06.
#[tokio::test]
async fn ollama_import_verifies_digest_and_never_writes_store() {
    let w = World::new().await;
    let store = w.dir.path().join("ollama");
    let bytes = crate_header("qwen3", 4000);
    let digest = ollama_model(&store, "qwen3", "0.6b", &bytes, &bytes);
    ollama_model(&store, "bad", "latest", &bytes, b"other bytes");
    let before = listing(&store);
    let c = w.catalog();
    let list = c.ollama_list().unwrap();
    assert!(list.dir_found);
    let q = list.data.iter().find(|m| m.ollama_name == "qwen3").unwrap();
    assert_eq!(
        (q.compatible, q.architecture.as_deref(), q.tag.as_str()),
        (true, Some("qwen3"), "0.6b")
    );
    assert_eq!(
        q.license.as_deref().map(|l| l.starts_with("Apache")),
        Some(true)
    );
    // Copied by default (review M4): the model never shares an inode with the store.
    let row = c
        .start_ollama_import(import("qwen3:0.6b"), None)
        .await
        .unwrap();
    assert_eq!(row.license.as_deref(), Some("Apache License 2.0"));
    assert_eq!(finish(&c, row.id).await.status, DownloadStatus::Done);
    let target = w.models().join("ollama/library/qwen3/0.6b/model.gguf");
    let blob = store.join(format!("blobs/sha256-{digest}"));
    assert_eq!(std::fs::read(&target).unwrap(), bytes);
    assert!(
        !std::fs::symlink_metadata(&target)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let ino = |p: &std::path::Path| std::fs::metadata(p).unwrap().ino();
        assert_ne!(ino(&target), ino(&blob));
        // Hard-linked only when catalog.ollama.hard_link is on.
        std::fs::remove_file(&target).unwrap();
        let mut config = w.config.clone();
        config.catalog.ollama.hard_link = true;
        let linking = w.catalog_from(&config);
        let mut req = import("qwen3:0.6b");
        req.name = "q2".to_owned();
        let row = linking.start_ollama_import(req, None).await.unwrap();
        assert_eq!(finish(&linking, row.id).await.status, DownloadStatus::Done);
        assert_eq!(ino(&target), ino(&blob));
    }
    // A blob that does not match its digest.
    let mut req = import("bad");
    req.name = "q3".to_owned();
    let row = c.start_ollama_import(req, None).await.unwrap();
    let done = finish(&c, row.id).await;
    assert_eq!(done.error_code.as_deref(), Some("checksum_mismatch"));
    assert!(
        !w.models()
            .join("ollama/library/bad/latest/model.gguf")
            .exists()
    );
    assert_eq!(listing(&store), before, "the store is unchanged");
    let calls = w.registrar.calls.lock().unwrap();
    assert_eq!(calls[0].origin["kind"], "ollama");
    assert_eq!(
        calls[0].body["path"],
        "ollama/library/qwen3/0.6b/model.gguf"
    );
}

/// Threat: T-CAT-06.
#[tokio::test]
async fn ollama_import_refuses_bad_magic() {
    let w = World::new().await;
    let store = w.dir.path().join("ollama");
    let bytes = b"not a gguf blob".to_vec();
    ollama_model(&store, "odd", "latest", &bytes, &bytes);
    let c = w.catalog();
    let m = &c.ollama_list().unwrap().data[0];
    assert!(!m.compatible && m.note.is_some());
    let err = c
        .start_ollama_import(import("odd"), None)
        .await
        .unwrap_err();
    assert!(matches!(err, CatalogError::Incompatible(_)), "{err:?}");
    assert_eq!(err.code().as_str(), "incompatible_model_file");
    assert!(matches!(
        c.start_ollama_import(import("none"), None).await,
        Err(CatalogError::NotFound)
    ));
}

/// A GGUF v3 header naming `arch`, padded to `len` bytes.
fn crate_header(arch: &str, len: usize) -> Vec<u8> {
    let mut out = b"GGUF".to_vec();
    out.extend(3u32.to_le_bytes());
    out.extend(0u64.to_le_bytes());
    out.extend(1u64.to_le_bytes());
    let key = "general.architecture";
    out.extend((key.len() as u64).to_le_bytes());
    out.extend(key.as_bytes());
    out.extend(8u32.to_le_bytes());
    out.extend((arch.len() as u64).to_le_bytes());
    out.extend(arch.as_bytes());
    out.resize(len, 0);
    out
}
