//! [`S3FileStore`] against an in-process fake S3 (path style), which checks every request's
//! SigV4 signature and payload hash and keeps objects and multipart uploads in memory.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use futures::StreamExt as _;
use manthan_config::Secret;
use manthan_db::{ByteStream, FileStore as _, FileStoreError};
use pretty_assertions::assert_eq;
use sha2::{Digest as _, Sha256};
use url::Url;

use crate::s3::{PART, S3FileStore, S3Settings};

#[derive(Default)]
struct Fake {
    objects: HashMap<String, Vec<u8>>,
    uploads: HashMap<String, BTreeMap<u32, Vec<u8>>>,
    aborted: u32,
    requests: Vec<String>,
    /// Refuse part uploads (to test the abort).
    fail_parts: bool,
}

type Shared = Arc<Mutex<Fake>>;

fn settings(endpoint: &str) -> S3Settings {
    S3Settings {
        bucket: "uploads".into(),
        region: "garage".into(),
        endpoint: Url::parse(endpoint).unwrap(),
        path_style: true,
        prefix: "m/".into(),
        access_key_id: "GKtest".into(),
        secret_access_key: Secret::new("secret-key".into()),
        session_token: None,
        timeout: Duration::from_secs(5),
    }
}

use crate::s3::hex;

/// Recomputes the signature from what arrived, as a real server does.
fn verify(endpoint: &str, method: &Method, uri: &Uri, headers: &HeaderMap, body: &[u8]) -> bool {
    let get = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
    };
    if get("x-amz-content-sha256") != hex(&Sha256::digest(body)) {
        return false;
    }
    let amz = get("x-amz-date");
    let Some(at) = parse_amz(amz) else {
        return false;
    };
    let url = Url::parse(&format!("http://{}{}", get("host"), uri)).unwrap();
    let signed = super::s3::sign_for_test(
        &settings(endpoint),
        method.as_str(),
        &url,
        get("x-amz-content-sha256"),
        at,
    );
    signed == get("authorization")
}

#[allow(clippy::many_single_char_names)]
fn parse_amz(text: &str) -> Option<SystemTime> {
    // YYYYMMDDTHHMMSSZ: only for the round trip of our own dates.
    let n = |r: std::ops::Range<usize>| text.get(r)?.parse::<u64>().ok();
    let (y, mo, d) = (n(0..4)?, n(4..6)?, n(6..8)?);
    let (h, mi, s) = (n(9..11)?, n(11..13)?, n(13..15)?);
    let days_before = |y: u64| -> u64 {
        (1970..y)
            .map(|y| {
                if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 {
                    366
                } else {
                    365
                }
            })
            .sum()
    };
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let months = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let days = days_before(y) + months[..usize::try_from(mo - 1).ok()?].iter().sum::<u64>() + d - 1;
    Some(SystemTime::UNIX_EPOCH + Duration::from_secs(days * 86_400 + h * 3600 + mi * 60 + s))
}

async fn handle(
    State((fake, endpoint)): State<(Shared, String)>,
    method: Method,
    uri: Uri,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !verify(&endpoint, &method, &uri, &headers, &body) {
        return (
            StatusCode::FORBIDDEN,
            "<Error><Code>SignatureDoesNotMatch</Code></Error>",
        )
            .into_response();
    }
    let key = uri.path().trim_start_matches("/uploads/").to_owned();
    let mut fake = fake.lock().unwrap();
    fake.requests
        .push(format!("{method} {}", uri.query().unwrap_or("")));
    match (
        method.as_str(),
        query.get("uploadId"),
        query.get("partNumber"),
    ) {
        ("POST", None, _) if query.contains_key("uploads") => {
            let id = format!("up{}", fake.uploads.len() + 1);
            fake.uploads.insert(id.clone(), BTreeMap::new());
            format!("<InitiateMultipartUploadResult><UploadId>{id}</UploadId></InitiateMultipartUploadResult>").into_response()
        }
        ("PUT", Some(id), Some(n)) => {
            if fake.fail_parts && n != "1" {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "<Error><Code>InternalError</Code></Error>",
                )
                    .into_response();
            }
            let n: u32 = n.parse().unwrap();
            fake.uploads.get_mut(id).unwrap().insert(n, body.to_vec());
            ([("etag", format!("\"etag{n}\""))], "").into_response()
        }
        ("POST", Some(id), None) => {
            let parts = fake.uploads.remove(id).unwrap();
            let text = String::from_utf8(body.to_vec()).unwrap();
            assert_eq!(text.matches("<Part>").count(), parts.len());
            let joined: Vec<u8> = parts.into_values().flatten().collect();
            fake.objects.insert(key, joined);
            "<CompleteMultipartUploadResult></CompleteMultipartUploadResult>".into_response()
        }
        ("DELETE", Some(id), None) => {
            fake.uploads.remove(id);
            fake.aborted += 1;
            StatusCode::NO_CONTENT.into_response()
        }
        ("PUT", None, None) => {
            fake.objects.insert(key, body.to_vec());
            StatusCode::OK.into_response()
        }
        ("GET", None, None) => match fake.objects.get(&key) {
            Some(bytes) => bytes.clone().into_response(),
            None => (
                StatusCode::NOT_FOUND,
                "<Error><Code>NoSuchKey</Code></Error>",
            )
                .into_response(),
        },
        ("DELETE", None, None) => {
            fake.objects.remove(&key);
            StatusCode::NO_CONTENT.into_response()
        }
        _ => StatusCode::BAD_REQUEST.into_response(),
    }
}

async fn fake_s3() -> (Shared, String) {
    let fake = Shared::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let app = axum::Router::new()
        .fallback(handle)
        .layer(axum::extract::DefaultBodyLimit::disable())
        .with_state((fake.clone(), endpoint.clone()));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (fake, endpoint)
}

fn body(chunks: Vec<Vec<u8>>) -> ByteStream {
    Box::pin(futures::stream::iter(
        chunks.into_iter().map(|c| Ok(axum::body::Bytes::from(c))),
    ))
}

async fn read_all(store: &S3FileStore, key: &str) -> Vec<u8> {
    let mut stream = store.get(key).await.unwrap();
    let mut out = Vec::new();
    while let Some(chunk) = stream.next().await {
        out.extend_from_slice(&chunk.unwrap());
    }
    out
}

#[tokio::test]
async fn small_files_are_one_put_and_large_ones_multipart() {
    let (fake, endpoint) = fake_s3().await;
    let store = S3FileStore::new(settings(&endpoint)).unwrap();
    store.check().await.unwrap();

    let stored = store
        .put("k1", body(vec![b"hel".to_vec(), b"lo".to_vec()]), 10)
        .await
        .unwrap();
    assert_eq!(stored.bytes, 5);
    assert_eq!(stored.sha256, hex(&Sha256::digest(b"hello")));
    assert_eq!(read_all(&store, "k1").await, b"hello");
    assert!(
        fake.lock().unwrap().objects.contains_key("m/k1"),
        "prefix and key"
    );

    let big: Vec<u8> = (0..PART * 2 + 1234)
        .map(|i| u8::try_from(i % 251).unwrap())
        .collect();
    let chunks: Vec<Vec<u8>> = big.chunks(64 * 1024).map(<[u8]>::to_vec).collect();
    let stored = store.put("big", body(chunks), u64::MAX).await.unwrap();
    assert_eq!(stored.bytes, big.len() as u64);
    assert_eq!(stored.sha256, hex(&Sha256::digest(&big)));
    assert_eq!(read_all(&store, "big").await, big);
    let parts = fake
        .lock()
        .unwrap()
        .requests
        .iter()
        .filter(|r| r.contains("partNumber"))
        .count();
    assert_eq!(parts, 3);

    store.delete("k1").await.unwrap();
    store.delete("k1").await.unwrap();
    assert!(matches!(
        store.get("k1").await,
        Err(FileStoreError::NotFound)
    ));
    assert!(store.put("../x", body(vec![]), 1).await.is_err());
}

#[tokio::test]
async fn too_large_or_failed_uploads_keep_nothing() {
    let (fake, endpoint) = fake_s3().await;
    let store = S3FileStore::new(settings(&endpoint)).unwrap();
    assert_eq!(
        store.put("kk", body(vec![vec![0; 11]]), 10).await,
        Err(FileStoreError::TooLarge { limit: 10 })
    );
    let big = vec![vec![1_u8; PART], vec![2; PART], vec![3; 10]];
    let limit = (PART + 5) as u64;
    assert_eq!(
        store.put("kk", body(big.clone()), limit).await,
        Err(FileStoreError::TooLarge { limit })
    );
    fake.lock().unwrap().fail_parts = true;
    assert!(matches!(
        store.put("kk", body(big), u64::MAX).await,
        Err(FileStoreError::Io(m)) if m == "bucket: InternalError"
    ));
    let fake = fake.lock().unwrap();
    assert!(fake.objects.is_empty() && fake.uploads.is_empty());
    assert_eq!(fake.aborted, 2);
}

#[tokio::test]
async fn a_wrong_secret_is_refused_by_the_bucket() {
    let (_fake, endpoint) = fake_s3().await;
    let store = S3FileStore::new(S3Settings {
        secret_access_key: Secret::new("wrong".into()),
        ..settings(&endpoint)
    })
    .unwrap();
    assert_eq!(
        store.check().await,
        Err(FileStoreError::Io("bucket: SignatureDoesNotMatch".into()))
    );
}
