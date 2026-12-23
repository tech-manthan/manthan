//! Hugging Face over HTTPS: search, repo info, tree, file responses. Redirects are followed by hand
//! and only to allow-listed https hosts; the token goes only to the origin of `base_url`
//! (T-CAT-01, T-CAT-04).

use std::time::Duration;

use manthan_config::{CatalogConfig, Secret};
use reqwest::header::{AUTHORIZATION, HeaderValue, LOCATION, RANGE};
use reqwest::{Response, StatusCode};
use serde::Serialize;
use serde_json::Value;
use url::Url;

use crate::CatalogError;
use crate::names::{is_commit, is_sha256, valid_file, valid_repo};
use crate::variants::RepoFile;

/// The HTTP side of the catalog.
#[derive(Clone)]
pub struct HfClient {
    base: Url,
    hosts: Vec<String>,
    token: Option<Secret<String>>,
    http: reqwest::Client,
    api_timeout: Duration,
    max_redirects: u32,
    loopback_http: bool,
}

/// A search hit (api.md CatalogModel).
#[allow(missing_docs)] // Fields as in api.md § Model catalog.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CatalogModel {
    pub id: String,
    pub object: &'static str,
    pub author: String,
    pub downloads: u64,
    pub likes: u64,
    pub gated: Value,
    pub license: Option<String>,
    pub tags: Vec<String>,
    pub last_modified: Option<String>,
}

/// What `GET /api/models/{repo}/revision/{rev}` says.
#[allow(missing_docs)] // Fields as in api.md § Model catalog.
#[derive(Clone, Debug, PartialEq)]
pub struct RepoInfo {
    pub sha: String,
    pub gated: Value,
    pub license: Option<String>,
    pub license_name: Option<String>,
    pub license_link: Option<String>,
}

/// Why a request was refused before it was sent.
pub const REDIRECT_REFUSED: &str = "redirect_refused";

impl HfClient {
    /// From `[catalog]`. `loopback_http` (tests only) also allows `http` to loopback hosts.
    pub fn new(config: &CatalogConfig, loopback_http: bool) -> Result<Self, CatalogError> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(config.connect_timeout)
            .read_timeout(config.read_timeout)
            .user_agent(concat!("manthan-server/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| CatalogError::Internal(format!("http client: {e}")))?;
        Ok(Self {
            base: config.hf.base_url.clone(),
            hosts: config.hf.download_hosts.clone(),
            token: config.hf.token.clone(),
            http,
            api_timeout: config.api_timeout,
            max_redirects: config.max_redirects,
            loopback_http,
        })
    }

    fn loopback(url: &Url) -> bool {
        match url.host() {
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            Some(url::Host::Domain(d)) => d == "localhost",
            None => false,
        }
    }

    /// May a request (first or after a redirect) go to `url`?
    pub fn allowed(&self, url: &Url) -> bool {
        let scheme_ok = url.scheme() == "https"
            || (self.loopback_http && url.scheme() == "http" && Self::loopback(url));
        let Some(host) = url.host_str() else {
            return false;
        };
        let host = host.to_ascii_lowercase();
        let listed = self.hosts.iter().any(|p| match p.strip_prefix("*.") {
            Some(parent) => host.ends_with(&format!(".{parent}")),
            None => *p == host,
        });
        scheme_ok
            && url.username().is_empty()
            && url.password().is_none()
            && (listed || self.base.host_str() == Some(host.as_str()))
    }

    fn same_origin(&self, url: &Url) -> bool {
        url.origin() == self.base.origin()
    }

    fn url(&self, path: &str) -> Url {
        let mut url = self.base.clone();
        url.set_path(path);
        url
    }

    /// GET with hand-followed redirects. `api` bounds the whole request by `catalog.api_timeout`.
    pub async fn get(
        &self,
        url: Url,
        from: Option<u64>,
        api: bool,
    ) -> Result<Response, CatalogError> {
        let mut url = url;
        let mut hops = 0;
        loop {
            if !self.allowed(&url) {
                return Err(CatalogError::Upstream(format!(
                    "{REDIRECT_REFUSED}: a redirect went to a host outside catalog.hf.download_hosts ({})",
                    url.host_str().unwrap_or("?")
                )));
            }
            let mut req = self.http.get(url.clone());
            if api {
                req = req.timeout(self.api_timeout);
            }
            if let Some(from) = from.filter(|n| *n > 0) {
                req = req.header(RANGE, format!("bytes={from}-"));
            }
            if let (Some(token), true) = (&self.token, self.same_origin(&url))
                && let Ok(mut value) = HeaderValue::from_str(&format!("Bearer {}", token.expose()))
            {
                value.set_sensitive(true);
                req = req.header(AUTHORIZATION, value);
            }
            let resp = req.send().await.map_err(|e| {
                if e.is_timeout() {
                    CatalogError::Timeout
                } else {
                    CatalogError::Upstream(format!(
                        "request to {} failed",
                        url.host_str().unwrap_or("?")
                    ))
                }
            })?;
            if !resp.status().is_redirection() {
                return Ok(resp);
            }
            hops += 1;
            if hops > self.max_redirects {
                return Err(CatalogError::Upstream("too many redirects".to_owned()));
            }
            let next = resp
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .and_then(|loc| url.join(loc).ok())
                .ok_or_else(|| CatalogError::Upstream("redirect without a location".to_owned()))?;
            url = next;
        }
    }

    async fn json(&self, url: Url) -> Result<(Value, Option<String>), CatalogError> {
        let resp = self.get(url, None, true).await?;
        match resp.status() {
            s if s.is_success() => {}
            StatusCode::NOT_FOUND => return Err(CatalogError::NotFound),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                return Err(CatalogError::Upstream(
                    "Hugging Face refused access (gated or private repo: accept its terms there and set catalog.hf.token)".to_owned(),
                ));
            }
            s => {
                return Err(CatalogError::Upstream(format!(
                    "Hugging Face answered {}",
                    s.as_u16()
                )));
            }
        }
        let next = resp
            .headers()
            .get(reqwest::header::LINK)
            .and_then(|v| v.to_str().ok())
            .and_then(next_link);
        let bytes = read_capped(resp, MAX_METADATA).await?;
        let value = serde_json::from_slice(&bytes)
            .map_err(|_| CatalogError::Upstream("Hugging Face sent malformed JSON".to_owned()))?;
        Ok((value, next))
    }

    /// GGUF repos matching `q`, most downloaded first.
    pub async fn search(&self, q: &str, limit: u32) -> Result<Vec<CatalogModel>, CatalogError> {
        let mut url = self.url("/api/models");
        url.query_pairs_mut()
            .append_pair("search", q)
            .append_pair("filter", "gguf")
            .append_pair("sort", "downloads")
            .append_pair("direction", "-1")
            .append_pair("limit", &limit.to_string());
        let (value, _) = self.json(url).await?;
        let items = value.as_array().cloned().unwrap_or_default();
        Ok(items.iter().filter_map(hit).take(limit as usize).collect())
    }

    /// Repo info at `revision`, with the commit sha.
    pub async fn info(&self, repo: &str, revision: &str) -> Result<RepoInfo, CatalogError> {
        let url = self.url(&format!("/api/models/{repo}/revision/{revision}"));
        let (v, _) = self.json(url).await?;
        let sha = v["sha"].as_str().filter(|s| is_commit(s)).ok_or_else(|| {
            CatalogError::Upstream("Hugging Face sent no commit for this revision".to_owned())
        })?;
        let card = &v["cardData"];
        let license = match &card["license"] {
            Value::String(s) => Some(s.clone()),
            Value::Array(a) => a.first().and_then(Value::as_str).map(str::to_owned),
            _ => license_tag(&v["tags"]),
        };
        let text = |k: &str| card[k].as_str().map(|s| s.chars().take(200).collect());
        Ok(RepoInfo {
            sha: sha.to_ascii_lowercase(),
            gated: match &v["gated"] {
                Value::String(s) => Value::String(s.clone()),
                Value::Bool(true) => Value::Bool(true),
                _ => Value::Bool(false),
            },
            license: license.map(|l| l.chars().take(100).collect()),
            license_name: text("license_name"),
            license_link: text("license_link"),
        })
    }

    /// GGUF files with an LFS SHA-256 at commit `sha`. Entries that fail the name rules are
    /// dropped; the count of other files is returned too.
    pub async fn tree(
        &self,
        repo: &str,
        sha: &str,
    ) -> Result<(Vec<RepoFile>, usize), CatalogError> {
        let mut url = self.url(&format!("/api/models/{repo}/tree/{sha}"));
        url.query_pairs_mut().append_pair("recursive", "true");
        let (mut files, mut other) = (Vec::new(), 0);
        for _ in 0..20 {
            let (value, next) = self.json(url.clone()).await?;
            for entry in value.as_array().map(Vec::as_slice).unwrap_or_default() {
                if entry["type"] != "file" {
                    continue;
                }
                let path = entry["path"].as_str().unwrap_or_default();
                let oid = entry["lfs"]["oid"].as_str().unwrap_or_default();
                let size = entry["lfs"]["size"]
                    .as_u64()
                    .or_else(|| entry["size"].as_u64());
                match size {
                    Some(size) if valid_file(path) && is_sha256(oid) => files.push(RepoFile {
                        path: path.to_owned(),
                        size,
                        sha256: oid.to_owned(),
                    }),
                    _ => other += 1,
                }
            }
            match next.and_then(|n| url.join(&n).ok()) {
                Some(n) if self.same_origin(&n) => url = n,
                _ => break,
            }
        }
        Ok((files, other))
    }

    /// The response for one file at a commit, from byte `from`.
    pub async fn file(
        &self,
        repo: &str,
        sha: &str,
        path: &str,
        from: u64,
    ) -> Result<Response, CatalogError> {
        let url = self.url(&format!("/{repo}/resolve/{sha}/{path}"));
        self.get(url, Some(from), false).await
    }
}

fn license_tag(tags: &Value) -> Option<String> {
    tags.as_array()?
        .iter()
        .filter_map(Value::as_str)
        .find_map(|t| t.strip_prefix("license:"))
        .map(str::to_owned)
}

fn hit(v: &Value) -> Option<CatalogModel> {
    let id = v["id"].as_str().or_else(|| v["modelId"].as_str())?;
    if !valid_repo(id) {
        return None;
    }
    let tags: Vec<String> = v["tags"]
        .as_array()
        .map(|t| {
            t.iter()
                .filter_map(Value::as_str)
                .take(20)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    Some(CatalogModel {
        id: id.to_owned(),
        object: "catalog_model",
        author: id.split('/').next().unwrap_or_default().to_owned(),
        downloads: v["downloads"].as_u64().unwrap_or(0),
        likes: v["likes"].as_u64().unwrap_or(0),
        gated: match &v["gated"] {
            Value::String(s) => Value::String(s.clone()),
            _ => Value::Bool(false),
        },
        license: license_tag(&v["tags"]),
        tags,
        last_modified: v["lastModified"].as_str().map(str::to_owned),
    })
}

/// `<url>; rel="next"` from a Link header.
fn next_link(header: &str) -> Option<String> {
    header.split(',').find_map(|part| {
        let (target, params) = part.split_once(';')?;
        params.contains("rel=\"next\"").then(|| {
            target
                .trim()
                .trim_start_matches('<')
                .trim_end_matches('>')
                .to_owned()
        })
    })
}

/// The largest metadata answer read (a tree page, a search result).
pub(crate) const MAX_METADATA: usize = 32 << 20;

/// Reads a body of at most `max` bytes: refused up front by `Content-Length`, and while
/// streaming otherwise, so an endless or huge answer is never buffered (review L6).
pub(crate) async fn read_capped(
    resp: reqwest::Response,
    max: usize,
) -> Result<Vec<u8>, CatalogError> {
    let too_large = || CatalogError::Upstream("answer too large".to_owned());
    if resp.content_length().is_some_and(|n| n > max as u64) {
        return Err(too_large());
    }
    let mut out = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = futures::StreamExt::next(&mut stream).await {
        let chunk = chunk.map_err(|e| {
            if e.is_timeout() {
                CatalogError::Timeout
            } else {
                CatalogError::Upstream("reading the answer failed".to_owned())
            }
        })?;
        if out.len() + chunk.len() > max {
            return Err(too_large());
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}
