//! [`S3FileStore`]: upload bytes in an S3-compatible bucket (AWS S3, Cloudflare R2, Backblaze B2,
//! MinIO, Garage), signed with AWS Signature Version 4.
//!
//! Up to [`PART`] bytes go up in one `PUT`; larger files as a multipart upload of [`PART`]-sized
//! parts, aborted when the body fails or passes `max_bytes`, so nothing half-written is ever
//! visible under the key. Only `PutObject`, `GetObject`, `DeleteObject`, the multipart calls and
//! `AbortMultipartUpload` are used: the server never creates, lists or deletes buckets.

use std::fmt::Write as _;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use bytes::{Bytes, BytesMut};
use futures::StreamExt as _;
use manthan_config::{S3Config, Secret};
use manthan_db::{ByteStream, FileStore, FileStoreError, StoredBlob};
use reqwest::{Method, StatusCode};
use sha2::{Digest as _, Sha256};
use url::Url;

/// One part of a multipart upload, and the largest single `PUT`. S3 needs at least 5 MiB per part
/// except the last.
pub const PART: usize = 8 * 1024 * 1024;
/// SHA-256 of nothing.
const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

/// Everything the store needs, resolved from `[files.s3]` and the environment.
#[derive(Clone)]
pub struct S3Settings {
    /// Bucket name.
    pub bucket: String,
    /// Signing region.
    pub region: String,
    /// `https://s3.<region>.amazonaws.com` when `files.s3.endpoint` is empty.
    pub endpoint: Url,
    /// `endpoint/bucket/key` instead of `bucket.endpoint/key`.
    pub path_style: bool,
    /// Before every key.
    pub prefix: String,
    /// Access key id.
    pub access_key_id: String,
    /// Its secret.
    pub secret_access_key: Secret<String>,
    /// `AWS_SESSION_TOKEN`, for temporary credentials from the environment.
    pub session_token: Option<Secret<String>>,
    /// Per request.
    pub timeout: Duration,
}

impl std::fmt::Debug for S3Settings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("S3Settings")
            .field("bucket", &self.bucket)
            .field("region", &self.region)
            .field("endpoint", &self.endpoint.as_str())
            .field("path_style", &self.path_style)
            .finish_non_exhaustive()
    }
}

impl S3Settings {
    /// From `[files.s3]`; the credentials fall back to `AWS_ACCESS_KEY_ID`,
    /// `AWS_SECRET_ACCESS_KEY` and `AWS_SESSION_TOKEN` in `env` when `access_key_id` is empty.
    ///
    /// # Errors
    /// Missing credentials or a bad endpoint, naming the key.
    pub fn from_config(
        config: &S3Config,
        env: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Self, String> {
        let endpoint = if config.endpoint.is_empty() {
            format!("https://s3.{}.amazonaws.com", config.region)
        } else {
            config.endpoint.trim_end_matches('/').to_owned()
        };
        let endpoint =
            Url::parse(&endpoint).map_err(|_| "files.s3.endpoint: not a URL".to_owned())?;
        let (access_key_id, secret, token) = if config.access_key_id.is_empty() {
            let id = env("AWS_ACCESS_KEY_ID").filter(|s| !s.is_empty());
            let secret = env("AWS_SECRET_ACCESS_KEY").filter(|s| !s.is_empty());
            let token = env("AWS_SESSION_TOKEN").filter(|s| !s.is_empty());
            match (id, secret) {
                (Some(id), Some(secret)) => (id, Secret::new(secret), token.map(Secret::new)),
                _ => {
                    return Err(
                        "files.s3.access_key_id: not set, and AWS_ACCESS_KEY_ID with \
                                AWS_SECRET_ACCESS_KEY are not in the environment"
                            .to_owned(),
                    );
                }
            }
        } else {
            let secret = config.secret_access_key.clone().ok_or_else(|| {
                "files.s3.secret_access_key: required with files.s3.access_key_id".to_owned()
            })?;
            (config.access_key_id.clone(), secret, None)
        };
        Ok(Self {
            bucket: config.bucket.clone(),
            region: config.region.clone(),
            endpoint,
            path_style: config.path_style,
            prefix: config.prefix.clone(),
            access_key_id,
            secret_access_key: secret,
            session_token: token,
            timeout: config.timeout,
        })
    }
}

/// The store.
pub struct S3FileStore {
    settings: S3Settings,
    http: reqwest::Client,
}

impl std::fmt::Debug for S3FileStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("S3FileStore")
            .field("settings", &self.settings)
            .finish_non_exhaustive()
    }
}

/// Lowercase hex.
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn hmac(key: &[u8], data: &[u8]) -> Vec<u8> {
    let key = aws_lc_rs::hmac::Key::new(aws_lc_rs::hmac::HMAC_SHA256, key);
    aws_lc_rs::hmac::sign(&key, data).as_ref().to_vec()
}

/// RFC 3986 encoding as SigV4 wants it: everything but `A-Za-z0-9-_.~` (and `/` in paths).
fn uri_encode(text: &str, keep_slash: bool) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric()
            || matches!(b, b'-' | b'_' | b'.' | b'~')
            || (keep_slash && b == b'/')
        {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// `(YYYYMMDD'T'HHMMSS'Z', YYYYMMDD)` in UTC.
fn amz_date(at: SystemTime) -> (String, String) {
    let secs = at.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    let rest = secs % 86_400;
    // Civil date from days since 1970-01-01 (H. Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let date = format!("{year:04}{month:02}{day:02}");
    let time = format!(
        "{date}T{:02}{:02}{:02}Z",
        rest / 3600,
        (rest / 60) % 60,
        rest % 60
    );
    (time, date)
}

/// A request signed with SigV4: the headers to send (besides `Host`, which reqwest sets from the
/// URL to the same value).
#[derive(Debug, PartialEq, Eq)]
struct Signed {
    headers: Vec<(String, String)>,
}

fn host_of(url: &Url) -> String {
    let host = url.host_str().unwrap_or_default();
    match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }
}

/// Signs `method url` with the payload's SHA-256 and the extra `x-amz-*` headers.
fn sign(
    s: &S3Settings,
    method: &str,
    url: &Url,
    payload_sha256: &str,
    extra: &[(&str, &str)],
    at: SystemTime,
) -> Signed {
    let (amz, date) = amz_date(at);
    let mut headers: Vec<(String, String)> = vec![
        ("host".into(), host_of(url)),
        ("x-amz-content-sha256".into(), payload_sha256.into()),
        ("x-amz-date".into(), amz.clone()),
    ];
    if let Some(token) = &s.session_token {
        headers.push(("x-amz-security-token".into(), token.expose().clone()));
    }
    for (k, v) in extra {
        headers.push((k.to_ascii_lowercase(), v.trim().to_owned()));
    }
    headers.sort();
    let mut query: Vec<(String, String)> = url
        .query_pairs()
        .map(|(k, v)| (uri_encode(&k, false), uri_encode(&v, false)))
        .collect();
    query.sort();
    let query = query
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&");
    let canonical_headers = headers.iter().fold(String::new(), |mut out, (k, v)| {
        out.push_str(k);
        out.push(':');
        out.push_str(v);
        out.push('\n');
        out
    });
    let signed_headers = headers
        .iter()
        .map(|(k, _)| k.as_str())
        .collect::<Vec<_>>()
        .join(";");
    // The URL's path is already percent-encoded by `object_url`.
    let canonical = format!(
        "{method}\n{}\n{query}\n{canonical_headers}\n{signed_headers}\n{payload_sha256}",
        url.path()
    );
    let scope = format!("{date}/{}/s3/aws4_request", s.region);
    let to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz}\n{scope}\n{}",
        sha256_hex(canonical.as_bytes())
    );
    let mut key = hmac(
        format!("AWS4{}", s.secret_access_key.expose()).as_bytes(),
        date.as_bytes(),
    );
    for part in [s.region.as_str(), "s3", "aws4_request"] {
        key = hmac(&key, part.as_bytes());
    }
    let signature = hex(&hmac(&key, to_sign.as_bytes()));
    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed_headers}, Signature={signature}",
        s.access_key_id
    );
    headers.retain(|(k, _)| k != "host");
    headers.push(("authorization".into(), authorization));
    Signed { headers }
}

/// The `Authorization` header a request would get (for the fake server of the tests).
#[cfg(test)]
pub(crate) fn sign_for_test(
    s: &S3Settings,
    method: &str,
    url: &Url,
    payload_sha256: &str,
    at: SystemTime,
) -> String {
    let signed = sign(s, method, url, payload_sha256, &[], at);
    signed
        .headers
        .into_iter()
        .find(|(k, _)| k == "authorization")
        .map(|(_, v)| v)
        .unwrap_or_default()
}

/// Text between `<tag>` and `</tag>`, for the two answers we read (`UploadId`, `Code`).
fn xml_value(body: &str, tag: &str) -> Option<String> {
    let start = body.find(&format!("<{tag}>"))? + tag.len() + 2;
    let end = body[start..].find(&format!("</{tag}>"))? + start;
    Some(body[start..end].trim().to_owned())
}

fn valid_key(key: &str) -> bool {
    (2..=128).contains(&key.len())
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn net(error: &reqwest::Error) -> FileStoreError {
    let what = if error.is_timeout() {
        "timed out"
    } else if error.is_connect() {
        "cannot connect"
    } else {
        "request failed"
    };
    FileStoreError::Io(format!("bucket: {what}"))
}

impl S3FileStore {
    /// A store for `settings`. Makes no request yet.
    ///
    /// # Errors
    /// The HTTP client cannot be built.
    pub fn new(settings: S3Settings) -> Result<Self, FileStoreError> {
        let http = reqwest::Client::builder()
            .connect_timeout(settings.timeout.min(Duration::from_secs(10)))
            .read_timeout(settings.timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| FileStoreError::Io("bucket: HTTP client".into()))?;
        Ok(Self { settings, http })
    }

    /// The URL of an object (key already validated), with a query string.
    fn object_url(&self, key: &str, query: &str) -> Url {
        let s = &self.settings;
        let mut url = s.endpoint.clone();
        let object = uri_encode(&format!("{}{key}", s.prefix), true);
        if s.path_style {
            url.set_path(&format!("/{}/{object}", s.bucket));
        } else {
            let host = format!("{}.{}", s.bucket, s.endpoint.host_str().unwrap_or_default());
            let _ = url.set_host(Some(&host));
            url.set_path(&format!("/{object}"));
        }
        url.set_query((!query.is_empty()).then_some(query));
        url
    }

    async fn send(
        &self,
        method: Method,
        url: Url,
        body: Bytes,
        timeout: bool,
    ) -> Result<reqwest::Response, FileStoreError> {
        let hash = if body.is_empty() {
            EMPTY_SHA256.to_owned()
        } else {
            sha256_hex(&body)
        };
        let signed = sign(
            &self.settings,
            method.as_str(),
            &url,
            &hash,
            &[],
            SystemTime::now(),
        );
        let mut request = self.http.request(method, url);
        for (k, v) in &signed.headers {
            request = request.header(k, v);
        }
        if timeout {
            request = request.timeout(self.settings.timeout);
        }
        request.body(body).send().await.map_err(|e| net(&e))
    }

    /// Fails with the S3 error code (never the message, which can echo the key or bucket).
    async fn ok(response: reqwest::Response) -> Result<reqwest::Response, FileStoreError> {
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        let body = response.text().await.unwrap_or_default();
        let code = xml_value(&body, "Code").unwrap_or_else(|| status.as_u16().to_string());
        let code: String = code
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .take(64)
            .collect();
        Err(FileStoreError::Io(format!("bucket: {code}")))
    }

    async fn put_object(&self, key: &str, body: Bytes) -> Result<(), FileStoreError> {
        let url = self.object_url(key, "");
        Self::ok(self.send(Method::PUT, url, body, true).await?).await?;
        Ok(())
    }

    async fn multipart(
        &self,
        key: &str,
        first: Bytes,
        body: &mut ByteStream,
        max_bytes: u64,
        hasher: &mut Sha256,
        written: &mut u64,
    ) -> Result<(), FileStoreError> {
        let start = self.send(
            Method::POST,
            self.object_url(key, "uploads"),
            Bytes::new(),
            true,
        );
        let answer = Self::ok(start.await?).await?;
        let text = answer.text().await.map_err(|e| net(&e))?;
        let upload = xml_value(&text, "UploadId")
            .ok_or_else(|| FileStoreError::Io("bucket: no upload id".into()))?;
        let result = self
            .upload_parts(key, &upload, first, body, max_bytes, hasher, written)
            .await;
        if result.is_err() {
            let query = format!("uploadId={}", uri_encode(&upload, false));
            let abort = self.send(
                Method::DELETE,
                self.object_url(key, &query),
                Bytes::new(),
                true,
            );
            if let Err(error) = abort.await {
                tracing::warn!(%error, "multipart upload not aborted; a bucket lifecycle rule removes it");
            }
        }
        result
    }

    #[allow(clippy::too_many_arguments)]
    async fn upload_parts(
        &self,
        key: &str,
        upload: &str,
        first: Bytes,
        body: &mut ByteStream,
        max_bytes: u64,
        hasher: &mut Sha256,
        written: &mut u64,
    ) -> Result<(), FileStoreError> {
        let mut etags = Vec::new();
        let mut part = Some(first);
        let upload_q = uri_encode(upload, false);
        while let Some(bytes) = part.take() {
            let number = etags.len() + 1;
            let query = format!("partNumber={number}&uploadId={upload_q}");
            let sent = self.send(Method::PUT, self.object_url(key, &query), bytes, true);
            let answer = Self::ok(sent.await?).await?;
            let etag = answer
                .headers()
                .get("etag")
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| FileStoreError::Io("bucket: no ETag".into()))?
                .to_owned();
            etags.push(etag);
            let next = read_part(body, max_bytes, hasher, written).await?;
            if !next.is_empty() {
                part = Some(next);
            }
        }
        let mut xml = String::from("<CompleteMultipartUpload>");
        for (n, etag) in etags.iter().enumerate() {
            let etag = etag.replace('&', "&amp;").replace('<', "&lt;");
            let _ = write!(
                xml,
                "<Part><PartNumber>{}</PartNumber><ETag>{etag}</ETag></Part>",
                n + 1
            );
        }
        xml.push_str("</CompleteMultipartUpload>");
        let query = format!("uploadId={upload_q}");
        let done = self.send(
            Method::POST,
            self.object_url(key, &query),
            Bytes::from(xml),
            true,
        );
        let answer = Self::ok(done.await?).await?;
        // S3 may answer 200 with an error in the body.
        let text = answer.text().await.map_err(|e| net(&e))?;
        if text.contains("<Error>") {
            let code = xml_value(&text, "Code").unwrap_or_default();
            let code: String = code
                .chars()
                .filter(char::is_ascii_alphanumeric)
                .take(64)
                .collect();
            return Err(FileStoreError::Io(format!("bucket: {code}")));
        }
        Ok(())
    }
}

/// Up to [`PART`] bytes of `body`; empty at the end. Counts and hashes them.
async fn read_part(
    body: &mut ByteStream,
    max_bytes: u64,
    hasher: &mut Sha256,
    written: &mut u64,
) -> Result<Bytes, FileStoreError> {
    let mut buf = BytesMut::new();
    while buf.len() < PART {
        let Some(chunk) = body.next().await else {
            break;
        };
        let chunk = chunk?;
        *written += chunk.len() as u64;
        if *written > max_bytes {
            return Err(FileStoreError::TooLarge { limit: max_bytes });
        }
        hasher.update(&chunk);
        buf.extend_from_slice(&chunk);
    }
    Ok(buf.freeze())
}

#[async_trait]
impl FileStore for S3FileStore {
    async fn put(
        &self,
        key: &str,
        mut body: ByteStream,
        max_bytes: u64,
    ) -> Result<StoredBlob, FileStoreError> {
        if !valid_key(key) {
            return Err(FileStoreError::Io("invalid storage key".to_owned()));
        }
        let mut hasher = Sha256::new();
        let mut written = 0_u64;
        let first = read_part(&mut body, max_bytes, &mut hasher, &mut written).await?;
        if first.len() < PART {
            self.put_object(key, first).await?;
        } else {
            self.multipart(key, first, &mut body, max_bytes, &mut hasher, &mut written)
                .await?;
        }
        Ok(StoredBlob {
            bytes: written,
            sha256: hex(&hasher.finalize()),
        })
    }

    async fn get(&self, key: &str) -> Result<ByteStream, FileStoreError> {
        if !valid_key(key) {
            return Err(FileStoreError::NotFound);
        }
        let url = self.object_url(key, "");
        let response = self.send(Method::GET, url, Bytes::new(), false).await?;
        if response.status() == StatusCode::NOT_FOUND {
            return Err(FileStoreError::NotFound);
        }
        let response = Self::ok(response).await?;
        let stream = response
            .bytes_stream()
            .map(|chunk| chunk.map_err(|e| net(&e)));
        Ok(Box::pin(stream))
    }

    async fn delete(&self, key: &str) -> Result<(), FileStoreError> {
        if !valid_key(key) {
            return Ok(());
        }
        let url = self.object_url(key, "");
        let response = self.send(Method::DELETE, url, Bytes::new(), true).await?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(());
        }
        Self::ok(response).await?;
        Ok(())
    }

    /// Writes, reads back and deletes a small object: the bucket exists and the credentials may
    /// write, read and delete.
    async fn check(&self) -> Result<(), FileStoreError> {
        let id = uuid::Uuid::now_v7().simple().to_string();
        let key = format!("manthan-check-{id}");
        let probe = Bytes::from_static(b"manthan check");
        self.put_object(&key, probe.clone()).await?;
        let mut back = self.get(&key).await?;
        let mut read = Vec::new();
        while let Some(chunk) = back.next().await {
            read.extend_from_slice(&chunk?);
        }
        self.delete(&key).await?;
        if read != probe {
            return Err(FileStoreError::Io(
                "bucket: read back something else".into(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example() -> S3Settings {
        S3Settings {
            bucket: "examplebucket".into(),
            region: "us-east-1".into(),
            endpoint: Url::parse("https://s3.amazonaws.com").unwrap(),
            path_style: false,
            prefix: String::new(),
            access_key_id: "AKIAIOSFODNN7EXAMPLE".into(),
            secret_access_key: Secret::new("wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".into()),
            session_token: None,
            timeout: Duration::from_secs(5),
        }
    }

    /// The `GET Object` example of the AWS Signature Version 4 documentation for S3.
    #[test]
    fn the_aws_documentation_example_signs_alike() {
        let at = UNIX_EPOCH + Duration::from_hours(380_376); // 2013-05-24T00:00:00Z
        let url = Url::parse("https://examplebucket.s3.amazonaws.com/test.txt").unwrap();
        let signed = sign(
            &example(),
            "GET",
            &url,
            EMPTY_SHA256,
            &[("range", "bytes=0-9")],
            at,
        );
        let auth = &signed
            .headers
            .iter()
            .find(|(k, _)| k == "authorization")
            .unwrap()
            .1;
        assert_eq!(
            auth,
            "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request, \
             SignedHeaders=host;range;x-amz-content-sha256;x-amz-date, \
             Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41"
        );
    }

    #[test]
    fn dates_are_utc() {
        let at = UNIX_EPOCH + Duration::from_secs(951_782_400 + 3_661); // 2000-02-29 01:01:01
        assert_eq!(amz_date(at), ("20000229T010101Z".into(), "20000229".into()));
        assert_eq!(amz_date(UNIX_EPOCH).1, "19700101");
    }

    #[test]
    fn urls_are_virtual_hosted_or_path_style() {
        let store = S3FileStore::new(S3Settings {
            prefix: "up/".into(),
            ..example()
        })
        .unwrap();
        assert_eq!(
            store.object_url("abc", "uploads").as_str(),
            "https://examplebucket.s3.amazonaws.com/up/abc?uploads"
        );
        let store = S3FileStore::new(S3Settings {
            path_style: true,
            endpoint: Url::parse("http://127.0.0.1:9000").unwrap(),
            ..example()
        })
        .unwrap();
        assert_eq!(
            store.object_url("abc", "").as_str(),
            "http://127.0.0.1:9000/examplebucket/abc"
        );
        assert_eq!(uri_encode("a b/c~", true), "a%20b/c~");
        assert_eq!(
            xml_value("<a><UploadId> x1 </UploadId></a>", "UploadId").as_deref(),
            Some("x1")
        );
    }

    #[test]
    fn credentials_come_from_config_or_the_environment() {
        let config = S3Config {
            bucket: "b".into(),
            ..S3Config::default()
        };
        let none = |_: &str| None;
        assert!(S3Settings::from_config(&config, &none).is_err());
        let env = |name: &str| match name {
            "AWS_ACCESS_KEY_ID" => Some("id".to_owned()),
            "AWS_SECRET_ACCESS_KEY" => Some("secret".to_owned()),
            _ => None,
        };
        let s = S3Settings::from_config(&config, &env).unwrap();
        assert_eq!(s.endpoint.as_str(), "https://s3.us-east-1.amazonaws.com/");
        assert_eq!(s.access_key_id, "id");
        let explicit = S3Config {
            access_key_id: "cfg".into(),
            ..config
        };
        assert!(
            S3Settings::from_config(&explicit, &env).is_err(),
            "secret missing"
        );
    }
}
