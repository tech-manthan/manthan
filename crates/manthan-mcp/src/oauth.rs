//! OAuth 2.1 for HTTP servers: metadata discovery (protected resource, then authorization
//! server), dynamic client registration when no client id is configured, the authorization
//! code flow with PKCE and a loopback redirect on a port the OS picks, refresh, and the token
//! file `mcp-credentials.json` (mode 0600, one entry per server URL).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use rand::Rng as _;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Digest as _;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::{McpError, OAuthSettings};

fn auth_error(message: impl Into<String>) -> McpError {
    McpError::Config(format!("sign-in: {}", message.into()))
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

/// What is stored for one server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredToken {
    /// The access token.
    pub access_token: String,
    /// The refresh token, when one was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    /// Unix seconds when the access token expires.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<u64>,
    /// Token endpoint, for refresh.
    pub token_endpoint: String,
    /// The client id used (registered or configured).
    pub client_id: String,
    /// The client secret, when registration gave one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<String>,
}

impl StoredToken {
    /// Expired, or expiring within a minute.
    #[must_use]
    pub fn expired(&self) -> bool {
        self.expires_at.is_some_and(|at| at <= now() + 60)
    }
}

/// `mcp-credentials.json`.
#[derive(Debug, Clone)]
pub struct CredentialStore {
    path: PathBuf,
}

impl CredentialStore {
    /// The store at `path`.
    #[must_use]
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// The store in a Manthan home folder.
    #[must_use]
    pub fn in_home(home: &Path) -> Self {
        Self::new(home.join("mcp-credentials.json"))
    }

    /// Its file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn read_all(&self) -> Result<BTreeMap<String, StoredToken>, McpError> {
        match std::fs::read_to_string(&self.path) {
            Ok(text) => serde_json::from_str(&text)
                .map_err(|e| McpError::Config(format!("{}: {e}", self.path.display()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(e) => Err(McpError::Config(format!("{}: {e}", self.path.display()))),
        }
    }

    /// The token for `server_url`.
    pub fn get(&self, server_url: &str) -> Result<Option<StoredToken>, McpError> {
        Ok(self.read_all()?.remove(server_url))
    }

    /// Saves (or with `None` removes) the token for `server_url`.
    pub fn put(&self, server_url: &str, token: Option<StoredToken>) -> Result<(), McpError> {
        let mut all = self.read_all()?;
        match token {
            Some(t) => {
                all.insert(server_url.to_owned(), t);
            }
            None => {
                all.remove(server_url);
            }
        }
        let text =
            serde_json::to_string_pretty(&all).map_err(|e| McpError::Config(e.to_string()))?;
        write_private(&self.path, text.as_bytes())
            .map_err(|e| McpError::Config(format!("{}: {e}", self.path.display())))
    }
}

/// Writes a file only its owner can read (0600 on Unix), replacing it atomically.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    std::io::Write::write_all(&mut file, bytes)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(tmp, path)
}

/// What a `WWW-Authenticate: Bearer …` header says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Challenge {
    /// `resource_metadata`: the protected resource metadata URL.
    pub resource_metadata: Option<String>,
    /// `scope`.
    pub scope: Option<String>,
}

/// Parses a `WWW-Authenticate` header value.
#[must_use]
pub fn parse_challenge(header: &str) -> Challenge {
    let mut out = Challenge::default();
    let rest = header.trim();
    let rest = rest
        .strip_prefix("Bearer")
        .or_else(|| rest.strip_prefix("bearer"))
        .unwrap_or(rest);
    let mut chars = rest.chars().peekable();
    loop {
        while chars.peek().is_some_and(|c| *c == ',' || c.is_whitespace()) {
            chars.next();
        }
        let key: String = chars.by_ref().take_while(|c| *c != '=').collect();
        if key.is_empty() {
            break;
        }
        let value: String = if chars.peek() == Some(&'"') {
            chars.next();
            let mut v = String::new();
            while let Some(c) = chars.next() {
                match c {
                    '\\' => {
                        if let Some(n) = chars.next() {
                            v.push(n);
                        }
                    }
                    '"' => break,
                    c => v.push(c),
                }
            }
            v
        } else {
            chars
                .by_ref()
                .take_while(|c| *c != ',')
                .collect::<String>()
                .trim()
                .to_owned()
        };
        match key.trim() {
            "resource_metadata" => out.resource_metadata = Some(value),
            "scope" => out.scope = Some(value),
            _ => {}
        }
    }
    out
}

/// The authorization server's endpoints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthServer {
    /// `authorization_endpoint`.
    pub authorization_endpoint: String,
    /// `token_endpoint`.
    pub token_endpoint: String,
    /// `registration_endpoint`.
    pub registration_endpoint: Option<String>,
    /// Scopes to ask for (the challenge's, else the resource's `scopes_supported`).
    pub scopes: Vec<String>,
}

async fn get_json(http: &reqwest::Client, url: &str) -> Option<Value> {
    let r = http
        .get(url)
        .header("Accept", "application/json")
        .send()
        .await
        .ok()?;
    if !r.status().is_success() {
        return None;
    }
    r.json().await.ok()
}

/// `<origin>/.well-known/<name><path>`, the RFC 8414 / RFC 9728 placement.
fn well_known(url: &url::Url, name: &str, with_path: bool) -> String {
    let path = url.path().trim_end_matches('/');
    let origin = url.origin().ascii_serialization();
    if with_path && !path.is_empty() {
        format!("{origin}/.well-known/{name}{path}")
    } else {
        format!("{origin}/.well-known/{name}")
    }
}

/// Finds the authorization server of `server_url`.
pub async fn discover(
    http: &reqwest::Client,
    server_url: &str,
    challenge: &Challenge,
) -> Result<AuthServer, McpError> {
    let resource = url::Url::parse(server_url).map_err(|e| auth_error(format!("bad URL: {e}")))?;
    let mut prm = None;
    let mut candidates = Vec::new();
    if let Some(u) = &challenge.resource_metadata {
        candidates.push(u.clone());
    }
    candidates.push(well_known(&resource, "oauth-protected-resource", true));
    candidates.push(well_known(&resource, "oauth-protected-resource", false));
    for c in candidates {
        if let Some(v) = get_json(http, &c).await {
            prm = Some(v);
            break;
        }
    }
    let issuer = prm
        .as_ref()
        .and_then(|p| p["authorization_servers"][0].as_str().map(str::to_owned))
        .unwrap_or_else(|| resource.origin().ascii_serialization());
    let issuer_url =
        url::Url::parse(&issuer).map_err(|e| auth_error(format!("bad issuer: {e}")))?;
    let mut meta = None;
    for c in [
        well_known(&issuer_url, "oauth-authorization-server", true),
        well_known(&issuer_url, "openid-configuration", true),
        well_known(&issuer_url, "oauth-authorization-server", false),
    ] {
        if let Some(v) = get_json(http, &c).await {
            meta = Some(v);
            break;
        }
    }
    let meta =
        meta.ok_or_else(|| auth_error(format!("no authorization server metadata at {issuer}")))?;
    let field = |k: &str| meta[k].as_str().map(str::to_owned);
    let methods = meta["code_challenge_methods_supported"].as_array();
    if methods.is_some_and(|m| !m.iter().any(|x| x == "S256")) {
        return Err(auth_error(
            "the authorization server does not support PKCE (S256)",
        ));
    }
    let scopes = match &challenge.scope {
        Some(s) => s.split_whitespace().map(str::to_owned).collect(),
        None => prm
            .as_ref()
            .and_then(|p| p["scopes_supported"].as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|s| s.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default(),
    };
    Ok(AuthServer {
        authorization_endpoint: field("authorization_endpoint")
            .ok_or_else(|| auth_error("the metadata has no authorization_endpoint"))?,
        token_endpoint: field("token_endpoint")
            .ok_or_else(|| auth_error("the metadata has no token_endpoint"))?,
        registration_endpoint: field("registration_endpoint"),
        scopes,
    })
}

fn random_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// The S256 code challenge of a verifier.
#[must_use]
pub fn code_challenge(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(sha2::Sha256::digest(verifier.as_bytes()))
}

fn form(pairs: &[(&str, &str)]) -> String {
    let mut s = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in pairs {
        s.append_pair(k, v);
    }
    s.finish()
}

async fn token_request(
    http: &reqwest::Client,
    endpoint: &str,
    pairs: &[(&str, &str)],
) -> Result<Value, McpError> {
    let r = http
        .post(endpoint)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Accept", "application/json")
        .body(form(pairs))
        .send()
        .await
        .map_err(|e| auth_error(format!("token endpoint: {e}")))?;
    let status = r.status();
    let body: Value = r.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        let why = body["error_description"]
            .as_str()
            .or_else(|| body["error"].as_str())
            .unwrap_or("no reason given");
        return Err(auth_error(format!(
            "the token endpoint answered {status}: {why}"
        )));
    }
    Ok(body)
}

fn token_from(
    body: &Value,
    endpoint: &str,
    client_id: &str,
    secret: Option<&str>,
    old_refresh: Option<&str>,
) -> Result<StoredToken, McpError> {
    Ok(StoredToken {
        access_token: body["access_token"]
            .as_str()
            .ok_or_else(|| auth_error("the token answer has no access_token"))?
            .to_owned(),
        refresh_token: body["refresh_token"]
            .as_str()
            .or(old_refresh)
            .map(str::to_owned),
        expires_at: body["expires_in"].as_u64().map(|s| now() + s),
        token_endpoint: endpoint.to_owned(),
        client_id: client_id.to_owned(),
        client_secret: secret.map(str::to_owned),
    })
}

/// A sign-in waiting for the browser to come back to the loopback redirect.
#[derive(Debug)]
pub struct PendingSignIn {
    authorize_url: String,
    listener: tokio::net::TcpListener,
    redirect_uri: String,
    state: String,
    verifier: String,
    server_url: String,
    auth: AuthServer,
    client_id: String,
    client_secret: Option<String>,
    http: reqwest::Client,
}

/// Asks `server_url` without a token to learn its challenge (`None` when it does not ask).
pub async fn probe(
    http: &reqwest::Client,
    server_url: &str,
) -> Result<Option<Challenge>, McpError> {
    let r = http
        .post(server_url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .body(r#"{"jsonrpc":"2.0","id":0,"method":"ping"}"#)
        .send()
        .await
        .map_err(|e| auth_error(format!("could not reach {server_url}: {e}")))?;
    if r.status() != reqwest::StatusCode::UNAUTHORIZED {
        return Ok(None);
    }
    Ok(Some(parse_challenge(
        r.headers()
            .get("www-authenticate")
            .and_then(|v| v.to_str().ok())
            .unwrap_or(""),
    )))
}

/// Discovers, registers when needed and prepares the browser step. Open
/// [`PendingSignIn::authorize_url`], then call [`PendingSignIn::finish`].
pub async fn begin_sign_in(
    http: &reqwest::Client,
    server_url: &str,
    challenge: &Challenge,
    settings: Option<&OAuthSettings>,
) -> Result<PendingSignIn, McpError> {
    let mut auth = discover(http, server_url, challenge).await?;
    if let Some(s) = settings
        && !s.scopes.is_empty()
    {
        auth.scopes.clone_from(&s.scopes);
    }
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|e| auth_error(format!("could not open the loopback redirect: {e}")))?;
    let port = listener
        .local_addr()
        .map_err(|e| auth_error(e.to_string()))?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}/callback");
    let (client_id, client_secret) = if let Some(s) = settings {
        (s.client_id.clone(), None)
    } else {
        {
            let endpoint = auth.registration_endpoint.clone().ok_or_else(|| {
                auth_error(
                    "the server does not offer client registration; set oauth.clientId in mcp.json",
                )
            })?;
            let r = http
                .post(&endpoint)
                .json(&serde_json::json!({
                    "client_name": "Manthan",
                    "redirect_uris": [redirect_uri],
                    "grant_types": ["authorization_code", "refresh_token"],
                    "response_types": ["code"],
                    "token_endpoint_auth_method": "none",
                }))
                .send()
                .await
                .map_err(|e| auth_error(format!("registration: {e}")))?;
            let status = r.status();
            let body: Value = r.json().await.unwrap_or(Value::Null);
            if !status.is_success() {
                return Err(auth_error(format!("registration answered {status}")));
            }
            (
                body["client_id"]
                    .as_str()
                    .ok_or_else(|| auth_error("registration gave no client_id"))?
                    .to_owned(),
                body["client_secret"].as_str().map(str::to_owned),
            )
        }
    };
    let verifier = random_token();
    let state = random_token();
    let mut url = url::Url::parse(&auth.authorization_endpoint)
        .map_err(|e| auth_error(format!("bad authorization endpoint: {e}")))?;
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("response_type", "code")
            .append_pair("client_id", &client_id)
            .append_pair("redirect_uri", &redirect_uri)
            .append_pair("code_challenge", &code_challenge(&verifier))
            .append_pair("code_challenge_method", "S256")
            .append_pair("state", &state)
            .append_pair("resource", server_url);
        if !auth.scopes.is_empty() {
            q.append_pair("scope", &auth.scopes.join(" "));
        }
    }
    Ok(PendingSignIn {
        authorize_url: url.to_string(),
        listener,
        redirect_uri,
        state,
        verifier,
        server_url: server_url.to_owned(),
        auth,
        client_id,
        client_secret,
        http: http.clone(),
    })
}

impl PendingSignIn {
    /// The page to open in the browser.
    #[must_use]
    pub fn authorize_url(&self) -> &str {
        &self.authorize_url
    }

    /// Waits (up to `timeout`) for the redirect, exchanges the code and stores the token.
    pub async fn finish(
        self,
        store: &CredentialStore,
        timeout: Duration,
    ) -> Result<StoredToken, McpError> {
        let code = tokio::time::timeout(timeout, self.wait_for_code())
            .await
            .map_err(|_| auth_error("no answer from the browser in time"))??;
        let mut pairs = vec![
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", self.redirect_uri.as_str()),
            ("client_id", self.client_id.as_str()),
            ("code_verifier", self.verifier.as_str()),
            ("resource", self.server_url.as_str()),
        ];
        if let Some(s) = &self.client_secret {
            pairs.push(("client_secret", s));
        }
        let body = token_request(&self.http, &self.auth.token_endpoint, &pairs).await?;
        let token = token_from(
            &body,
            &self.auth.token_endpoint,
            &self.client_id,
            self.client_secret.as_deref(),
            None,
        )?;
        store.put(&self.server_url, Some(token.clone()))?;
        Ok(token)
    }

    async fn wait_for_code(&self) -> Result<String, McpError> {
        loop {
            let (mut stream, _) = self
                .listener
                .accept()
                .await
                .map_err(|e| auth_error(e.to_string()))?;
            let mut buf = vec![0u8; 8192];
            let mut len = 0;
            while len < buf.len() {
                let Ok(n) = stream.read(&mut buf[len..]).await else {
                    break;
                };
                if n == 0 {
                    break;
                }
                len += n;
                if buf[..len].windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            let head = String::from_utf8_lossy(&buf[..len]);
            let target = head
                .lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
                .unwrap_or("");
            let Ok(url) = url::Url::parse(&format!("http://127.0.0.1{target}")) else {
                continue;
            };
            if url.path() != "/callback" {
                let _ = stream
                    .write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .await;
                continue;
            }
            let q: BTreeMap<String, String> = url.query_pairs().into_owned().collect();
            let (status, page, result) = if q.get("state") != Some(&self.state) {
                (
                    "400 Bad Request",
                    "The sign-in answer did not match. Try again from Manthan.",
                    None,
                )
            } else if let Some(e) = q.get("error") {
                (
                    "400 Bad Request",
                    "The sign-in was refused. You can close this tab.",
                    Some(Err(auth_error(format!(
                        "the authorization server refused: {e}"
                    )))),
                )
            } else if let Some(code) = q.get("code") {
                (
                    "200 OK",
                    "Signed in. You can close this tab and go back to Manthan.",
                    Some(Ok(code.clone())),
                )
            } else {
                ("400 Bad Request", "The sign-in answer had no code.", None)
            };
            let html = format!("<!DOCTYPE html><html><body><p>{page}</p></body></html>");
            let _ = stream
                .write_all(format!("HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}", html.len()).as_bytes())
                .await;
            if let Some(r) = result {
                return r;
            }
        }
    }
}

/// Refreshes the stored token of `server_url`. `Ok(None)` when there is no refresh token;
/// a refused refresh removes the stored token (the user must sign in again).
pub async fn refresh(
    http: &reqwest::Client,
    store: &CredentialStore,
    server_url: &str,
) -> Result<Option<StoredToken>, McpError> {
    let Some(old) = store.get(server_url)? else {
        return Ok(None);
    };
    let Some(refresh_token) = old.refresh_token.clone() else {
        return Ok(None);
    };
    let mut pairs = vec![
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token.as_str()),
        ("client_id", old.client_id.as_str()),
        ("resource", server_url),
    ];
    if let Some(s) = &old.client_secret {
        pairs.push(("client_secret", s));
    }
    match token_request(http, &old.token_endpoint, &pairs).await {
        Ok(body) => {
            let token = token_from(
                &body,
                &old.token_endpoint,
                &old.client_id,
                old.client_secret.as_deref(),
                Some(&refresh_token),
            )?;
            store.put(server_url, Some(token.clone()))?;
            Ok(Some(token))
        }
        Err(e) => {
            store.put(server_url, None)?;
            Err(e)
        }
    }
}

#[cfg(test)]
#[allow(clippy::assert_is_empty)] // `assert!(x.is_empty())` reads plainly
mod tests {
    use super::*;

    #[test]
    fn challenges_parse() {
        let c = parse_challenge(
            r#"Bearer error="invalid_token", resource_metadata="http://h/.well-known/oauth-protected-resource/mcp", scope="read write""#,
        );
        assert_eq!(
            c.resource_metadata.as_deref(),
            Some("http://h/.well-known/oauth-protected-resource/mcp")
        );
        assert_eq!(c.scope.as_deref(), Some("read write"));
        let c = parse_challenge("Bearer realm=x, scope=repo");
        assert_eq!(c.scope.as_deref(), Some("repo"));
        assert!(c.resource_metadata.is_none());
        assert_eq!(parse_challenge(""), Challenge::default());
        assert_eq!(
            parse_challenge(r#"Bearer scope="a\"b""#).scope.as_deref(),
            Some("a\"b")
        );
    }

    #[test]
    fn pkce_matches_the_rfc_example() {
        // RFC 7636 appendix B.
        assert_eq!(
            code_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        assert_ne!(random_token(), random_token());
        assert_eq!(random_token().len(), 43);
    }

    #[test]
    fn well_known_urls() {
        let u = url::Url::parse("https://h.example:8443/mcp/").unwrap();
        assert_eq!(
            well_known(&u, "oauth-protected-resource", true),
            "https://h.example:8443/.well-known/oauth-protected-resource/mcp"
        );
        assert_eq!(
            well_known(&u, "oauth-protected-resource", false),
            "https://h.example:8443/.well-known/oauth-protected-resource"
        );
    }

    #[test]
    fn the_store_is_private_and_keyed_by_url() {
        let dir = tempfile::tempdir().unwrap();
        let store = CredentialStore::in_home(dir.path());
        assert!(store.get("http://a").unwrap().is_none());
        let token = StoredToken {
            access_token: "at".into(),
            refresh_token: Some("rt".into()),
            expires_at: Some(now() + 3600),
            token_endpoint: "http://a/token".into(),
            client_id: "c".into(),
            client_secret: None,
        };
        store.put("http://a", Some(token.clone())).unwrap();
        store
            .put(
                "http://b",
                Some(StoredToken {
                    expires_at: Some(1),
                    ..token.clone()
                }),
            )
            .unwrap();
        assert_eq!(store.get("http://a").unwrap(), Some(token));
        assert!(store.get("http://b").unwrap().unwrap().expired());
        assert!(!store.get("http://a").unwrap().unwrap().expired());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(store.path())
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        store.put("http://a", None).unwrap();
        assert!(store.get("http://a").unwrap().is_none());
        std::fs::write(store.path(), "not json").unwrap();
        assert!(store.get("http://b").is_err());
    }
}
