//! HTTP calls to Manthan Server: the device flow (RFC 8628), refresh, logout, `/v1/me`,
//! `/v1/models`, `/v1/flags` and `/v1/agent/policy` (`docs/specs/api.md`). Tokens never appear
//! in errors.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use url::Url;

use crate::CliError;

/// The `client_id` the CLI sends unless `--client-id` says otherwise; it must be listed in
/// the server's `auth.device_flow.client_ids` (whose default holds it).
pub const DEFAULT_CLIENT_ID: &str = "manthan-cli";

/// `urn:ietf:params:oauth:grant-type:device_code`.
pub const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

/// The answer of `POST /auth/device/code`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DeviceCode {
    /// Secret code the CLI polls with.
    pub device_code: String,
    /// Code the user types on the device page.
    pub user_code: String,
    /// The device page.
    pub verification_uri: String,
    /// The device page with the code filled in.
    #[serde(default)]
    pub verification_uri_complete: Option<String>,
    /// Seconds until the codes expire.
    pub expires_in: u64,
    /// Seconds between polls.
    #[serde(default = "default_interval")]
    pub interval: u64,
}

fn default_interval() -> u64 {
    5
}

/// The token response (body mode).
#[derive(Clone, Deserialize)]
pub struct TokenResponse {
    /// Access token (JWT).
    pub access_token: String,
    /// Seconds until it expires.
    #[serde(default)]
    pub expires_in: u64,
    /// Refresh token.
    #[serde(default)]
    pub refresh_token: Option<String>,
    /// The user.
    #[serde(default)]
    pub user: Option<UserInfo>,
}

impl std::fmt::Debug for TokenResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokenResponse")
            .field("expires_in", &self.expires_in)
            .field("user", &self.user)
            .finish_non_exhaustive()
    }
}

/// The parts of the user object the CLI shows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserInfo {
    /// `usr_…`.
    #[serde(default)]
    pub id: String,
    /// Email.
    #[serde(default)]
    pub email: String,
    /// Display name.
    #[serde(default)]
    pub display_name: Option<String>,
    /// `member` or `admin`.
    #[serde(default)]
    pub role: Option<String>,
}

/// The user object of `GET /v1/me` with the parts `/cost` shows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Account {
    /// Email.
    #[serde(default)]
    pub email: String,
    /// The plan and its limits.
    #[serde(default)]
    pub plan: Option<PlanInfo>,
    /// Tokens used in the current UTC day.
    #[serde(default)]
    pub usage_today: Option<TokenTotals>,
}

/// A plan's limits.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct PlanInfo {
    /// Display name.
    #[serde(default)]
    pub display_name: String,
    /// Slug.
    #[serde(default)]
    pub name: String,
    /// Requests per minute.
    #[serde(default)]
    pub rpm: u64,
    /// Tokens per UTC day.
    #[serde(default)]
    pub tokens_per_day: u64,
    /// Requests at once.
    #[serde(default)]
    pub concurrent_streams: u64,
    /// Context cap.
    #[serde(default)]
    pub max_context: u64,
    /// Cap of `max_tokens`.
    #[serde(default)]
    pub max_output_tokens: u64,
}

/// Token counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub struct TokenTotals {
    /// Prompt tokens.
    #[serde(default)]
    pub prompt_tokens: u64,
    /// Completion tokens.
    #[serde(default)]
    pub completion_tokens: u64,
    /// Sum.
    #[serde(default)]
    pub total_tokens: u64,
}

/// One poll of `POST /auth/device/token`.
#[derive(Debug)]
pub enum Poll {
    /// Approved.
    Token(Box<TokenResponse>),
    /// Not yet; keep polling at the interval.
    Pending,
    /// Polled too fast (or the server had an error): add 5 s to the interval.
    SlowDown,
    /// The user denied, the code expired or is unknown: stop with this message.
    Failed(String),
}

/// `GET /v1/flags`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FlagsResponse {
    /// Etag for `If-None-Match`.
    #[serde(default)]
    pub etag: Option<String>,
    /// Client-visible flags evaluated for the caller.
    #[serde(default)]
    pub flags: BTreeMap<String, serde_json::Value>,
}

/// `GET /v1/agent/policy`.
#[derive(Debug, Clone, PartialEq)]
pub enum PolicyAnswer {
    /// 304: the cached policy with this etag still holds.
    NotModified,
    /// 404: this server has no policy route (an older server); no org policy body.
    Absent,
    /// The policy (a settings file as JSON) and its etag.
    Policy {
        /// The settings object.
        body: serde_json::Value,
        /// Etag for `If-None-Match`.
        etag: Option<String>,
    },
}

/// A client for one server.
#[derive(Debug, Clone)]
pub struct ServerClient {
    base: Url,
    http: reqwest::Client,
}

#[derive(Deserialize)]
struct RfcError {
    error: String,
    #[serde(default)]
    error_description: Option<String>,
}

#[derive(Deserialize)]
struct ApiErrorBody {
    error: ApiError,
}

#[derive(Deserialize)]
struct ApiError {
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    message: Option<String>,
}

impl ServerClient {
    /// A client for the server at `base` (its `public_url`).
    pub fn new(base: Url) -> Result<Self, CliError> {
        if !matches!(base.scheme(), "http" | "https") {
            return Err(CliError::Config(format!(
                "server URL {base} must be http or https"
            )));
        }
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .user_agent(concat!("manthan-cli/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| CliError::Server(format!("HTTP client: {e}")))?;
        Ok(Self { base, http })
    }

    /// The server URL.
    pub fn base(&self) -> &Url {
        &self.base
    }

    /// `base` + `path` (`path` starts with `/`; a path prefix in `base` is kept).
    pub fn endpoint(&self, path: &str) -> Result<Url, CliError> {
        let text = format!("{}{path}", self.base.as_str().trim_end_matches('/'));
        Url::parse(&text).map_err(|e| CliError::Config(format!("{text}: {e}")))
    }

    fn unreachable(&self, e: &reqwest::Error) -> CliError {
        let what = if e.is_timeout() {
            "timed out"
        } else if e.is_connect() {
            "could not connect"
        } else {
            "request failed"
        };
        CliError::Server(format!("{}: {what}", self.base))
    }

    async fn api_error(&self, what: &str, response: reqwest::Response) -> CliError {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        let detail = serde_json::from_str::<ApiErrorBody>(&body)
            .ok()
            .map(|b| {
                let code = b.error.code.unwrap_or_default();
                let message = b.error.message.unwrap_or_default();
                format!("{code}: {message}")
            })
            .or_else(|| {
                serde_json::from_str::<RfcError>(&body)
                    .ok()
                    .map(|e| e.error_description.unwrap_or(e.error))
            })
            .unwrap_or_default();
        CliError::Server(format!("{what}: HTTP {} {detail}", status.as_u16()))
    }

    /// `POST /auth/device/code`.
    pub async fn device_code(&self, client_id: &str) -> Result<DeviceCode, CliError> {
        let response = self
            .http
            .post(self.endpoint("/auth/device/code")?)
            .json(&serde_json::json!({ "client_id": client_id }))
            .send()
            .await
            .map_err(|e| self.unreachable(&e))?;
        if !response.status().is_success() {
            return Err(self.api_error("device login", response).await);
        }
        response
            .json()
            .await
            .map_err(|e| CliError::Server(format!("device login: bad answer: {e}")))
    }

    /// One `POST /auth/device/token`.
    pub async fn poll_token(&self, client_id: &str, device_code: &str) -> Result<Poll, CliError> {
        let response = self
            .http
            .post(self.endpoint("/auth/device/token")?)
            .json(&serde_json::json!({
                "grant_type": DEVICE_GRANT,
                "device_code": device_code,
                "client_id": client_id,
            }))
            .send()
            .await
            .map_err(|e| self.unreachable(&e))?;
        let status = response.status();
        if status.is_success() {
            let token: TokenResponse = response
                .json()
                .await
                .map_err(|e| CliError::Server(format!("device login: bad token answer: {e}")))?;
            return Ok(Poll::Token(Box::new(token)));
        }
        if status.is_server_error() {
            return Ok(Poll::SlowDown);
        }
        let body = response.text().await.unwrap_or_default();
        let Ok(err) = serde_json::from_str::<RfcError>(&body) else {
            return Err(CliError::Server(format!(
                "device login: HTTP {}",
                status.as_u16()
            )));
        };
        Ok(match err.error.as_str() {
            "authorization_pending" => Poll::Pending,
            "slow_down" => Poll::SlowDown,
            "access_denied" => Poll::Failed("the login was denied".into()),
            "expired_token" => Poll::Failed("the code expired; run `manthan login` again".into()),
            "invalid_client" => Poll::Failed(format!(
                "the server does not accept this client id ({})",
                err.error_description.unwrap_or(err.error)
            )),
            _ => Poll::Failed(format!(
                "device login failed: {}",
                err.error_description.unwrap_or(err.error)
            )),
        })
    }

    /// `POST /auth/refresh` in body mode. `Ok(None)` when the refresh token is no longer
    /// valid (401): the user must log in again.
    pub async fn refresh(&self, refresh_token: &str) -> Result<Option<TokenResponse>, CliError> {
        let response = self
            .http
            .post(self.endpoint("/auth/refresh")?)
            .json(&serde_json::json!({
                "refresh_token": refresh_token,
                "token_delivery": "body",
            }))
            .send()
            .await
            .map_err(|e| self.unreachable(&e))?;
        if response.status() == reqwest::StatusCode::UNAUTHORIZED {
            return Ok(None);
        }
        if !response.status().is_success() {
            return Err(self.api_error("refresh", response).await);
        }
        response
            .json()
            .await
            .map(Some)
            .map_err(|e| CliError::Server(format!("refresh: bad answer: {e}")))
    }

    /// `POST /auth/logout` in body mode (204 even for an invalid token).
    pub async fn logout(&self, refresh_token: &str) -> Result<(), CliError> {
        let response = self
            .http
            .post(self.endpoint("/auth/logout")?)
            .json(&serde_json::json!({ "refresh_token": refresh_token }))
            .send()
            .await
            .map_err(|e| self.unreachable(&e))?;
        if response.status().is_success() {
            Ok(())
        } else {
            Err(self.api_error("logout", response).await)
        }
    }

    /// `GET /v1/me`.
    pub async fn me(&self, access_token: &str) -> Result<UserInfo, CliError> {
        let response = self
            .http
            .get(self.endpoint("/v1/me")?)
            .bearer_auth(access_token)
            .send()
            .await
            .map_err(|e| self.unreachable(&e))?;
        if !response.status().is_success() {
            return Err(self.api_error("account", response).await);
        }
        response
            .json()
            .await
            .map_err(|e| CliError::Server(format!("account: bad answer: {e}")))
    }

    /// `GET /v1/me` with the plan and today's usage (for `/cost`).
    pub async fn account(&self, access_token: &str) -> Result<Account, CliError> {
        let response = self
            .http
            .get(self.endpoint("/v1/me")?)
            .bearer_auth(access_token)
            .send()
            .await
            .map_err(|e| self.unreachable(&e))?;
        if !response.status().is_success() {
            return Err(self.api_error("account", response).await);
        }
        response
            .json()
            .await
            .map_err(|e| CliError::Server(format!("account: bad answer: {e}")))
    }

    /// `GET /readyz`: the HTTP status (200 ready, 503 not ready).
    pub async fn ready(&self) -> Result<u16, CliError> {
        let response = self
            .http
            .get(self.endpoint("/readyz")?)
            .send()
            .await
            .map_err(|e| self.unreachable(&e))?;
        Ok(response.status().as_u16())
    }

    /// Model ids from `GET /v1/models`.
    pub async fn models(&self, access_token: &str) -> Result<Vec<String>, CliError> {
        #[derive(Deserialize)]
        struct List {
            data: Vec<Model>,
        }
        #[derive(Deserialize)]
        struct Model {
            id: String,
        }
        let response = self
            .http
            .get(self.endpoint("/v1/models")?)
            .bearer_auth(access_token)
            .send()
            .await
            .map_err(|e| self.unreachable(&e))?;
        if !response.status().is_success() {
            return Err(self.api_error("models", response).await);
        }
        let list: List = response
            .json()
            .await
            .map_err(|e| CliError::Server(format!("models: bad answer: {e}")))?;
        Ok(list.data.into_iter().map(|m| m.id).collect())
    }

    /// `GET /v1/flags`. `Ok(None)` on 304 (the cached flags with `etag` still hold).
    pub async fn flags(
        &self,
        access_token: &str,
        etag: Option<&str>,
    ) -> Result<Option<FlagsResponse>, CliError> {
        let mut request = self
            .http
            .get(self.endpoint("/v1/flags")?)
            .bearer_auth(access_token);
        if let Some(etag) = etag {
            request = request.header(reqwest::header::IF_NONE_MATCH, etag);
        }
        let response = request.send().await.map_err(|e| self.unreachable(&e))?;
        if response.status() == reqwest::StatusCode::NOT_MODIFIED {
            return Ok(None);
        }
        if !response.status().is_success() {
            return Err(self.api_error("flags", response).await);
        }
        let etag_header = response
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let mut flags: FlagsResponse = response
            .json()
            .await
            .map_err(|e| CliError::Server(format!("flags: bad answer: {e}")))?;
        if flags.etag.is_none() {
            flags.etag = etag_header;
        }
        Ok(Some(flags))
    }

    /// `GET /v1/agent/policy`: the org's settings for the agent, evaluated for the caller.
    pub async fn agent_policy(
        &self,
        access_token: &str,
        etag: Option<&str>,
    ) -> Result<PolicyAnswer, CliError> {
        let mut request = self
            .http
            .get(self.endpoint("/v1/agent/policy")?)
            .bearer_auth(access_token);
        if let Some(etag) = etag {
            request = request.header(reqwest::header::IF_NONE_MATCH, etag);
        }
        let response = request.send().await.map_err(|e| self.unreachable(&e))?;
        match response.status() {
            reqwest::StatusCode::NOT_MODIFIED => return Ok(PolicyAnswer::NotModified),
            reqwest::StatusCode::NOT_FOUND => return Ok(PolicyAnswer::Absent),
            s if !s.is_success() => return Err(self.api_error("agent policy", response).await),
            _ => {}
        }
        let etag = response
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let body: serde_json::Value = response
            .json()
            .await
            .map_err(|e| CliError::Server(format!("agent policy: bad answer: {e}")))?;
        if !body.is_object() {
            return Err(CliError::Server(
                "agent policy: bad answer: not a JSON object".into(),
            ));
        }
        Ok(PolicyAnswer::Policy { body, etag })
    }
}
