//! MCP connectors: a small client for remote MCP servers over Streamable HTTP (JSON-RPC 2.0:
//! `initialize`, `notifications/initialized`, `tools/list`, `tools/call`), and what the chat
//! needs from the connectors an admin registered.
//!
//! Every request, to the connector and to its OAuth token endpoint, goes through the same
//! address guard as the fetch page tool (no private, loopback or link-local addresses unless
//! `chat.mcp.allowed_networks` lists them), with a time limit and a cap on the answer read.
//! Redirects are not followed. stdio servers are not supported: the server never starts
//! programs for a connector.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use futures::StreamExt as _;
use manthan_config::McpConfig;
use manthan_db::{ConnectorAuth, ConnectorRow};
use manthan_flags::EvalContext;
use manthan_protocol::manthan::Role;
use manthan_protocol::manthan::connectors::{ConnectorOauth, ConnectorTool};
use manthan_protocol::openai::{FunctionDefinition, Tool};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

/// The MCP protocol revision asked for in `initialize`.
pub const PROTOCOL_VERSION: &str = "2025-06-18";
/// Pages of `tools/list` read, and tools kept from one server.
const MAX_PAGES: usize = 10;
const MAX_TOOLS_LISTED: usize = 200;
/// Separator of the model's tool names: `<connector>__<tool>`.
pub const SEPARATOR: &str = "__";

/// The non-secret settings of a connector (`mcp_connectors.settings`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ConnectorSettings {
    /// For `oauth_client_credentials`.
    pub oauth: Option<ConnectorOauth>,
    /// Empty = every plan.
    pub allowed_plans: Vec<String>,
    /// Empty = every role.
    pub allowed_roles: Vec<Role>,
    /// Tools that run without asking.
    pub read_only_tools: Vec<String>,
    /// Small arguments go to the audit log.
    pub log_arguments: bool,
}

impl ConnectorSettings {
    /// From the row; a row that does not parse has the defaults (nobody is allowed more).
    #[must_use]
    pub fn of(row: &ConnectorRow) -> Self {
        serde_json::from_value(row.settings.clone()).unwrap_or_default()
    }

    /// Whether the person may use it (the flag is checked by the caller).
    #[must_use]
    pub fn allows(&self, who: &EvalContext) -> bool {
        let plan_ok = self.allowed_plans.is_empty()
            || who
                .plan
                .as_ref()
                .is_some_and(|p| self.allowed_plans.iter().any(|a| a == p));
        let role_ok = self.allowed_roles.is_empty()
            || who.role.is_some_and(|r| self.allowed_roles.contains(&r));
        plan_ok && role_ok
    }
}

/// The tools of a row, as stored at the last test.
#[must_use]
pub fn tools_of(row: &ConnectorRow) -> Vec<ConnectorTool> {
    serde_json::from_value(row.tools.clone()).unwrap_or_default()
}

/// The model's name of a connector tool: `<connector>__<tool>`, only `a-z A-Z 0-9 _ -`, at most
/// 64 characters.
#[must_use]
pub fn model_name(connector: &str, tool: &str) -> String {
    let clean: String = tool
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut name = format!("{connector}{SEPARATOR}{clean}");
    name.truncate(64);
    name
}

/// One connector tool offered in a chat.
#[derive(Debug, Clone)]
pub struct Offered {
    /// The connector's row id.
    pub connector_id: Uuid,
    /// Its name and title.
    pub connector: String,
    /// Title, for the confirm card.
    pub title: String,
    /// The tool's own name.
    pub tool: String,
    /// Runs without asking.
    pub read_only: bool,
    /// The definition the model gets.
    pub definition: Tool,
}

/// The tools of `rows` for the model, at most `max` in all.
#[must_use]
pub fn offer(rows: &[ConnectorRow], max: usize) -> Vec<Offered> {
    let mut out = Vec::new();
    for row in rows {
        let settings = ConnectorSettings::of(row);
        for t in tools_of(row) {
            if out.len() >= max {
                return out;
            }
            let name = model_name(&row.name, &t.name);
            let mut parameters = t.input_schema.clone();
            if !parameters.is_object() {
                parameters = json!({"type": "object", "properties": {}});
            }
            let description: String = format!("[{}] {}", row.title, t.description)
                .chars()
                .take(1024)
                .collect();
            out.push(Offered {
                connector_id: row.id,
                connector: row.name.clone(),
                title: row.title.clone(),
                read_only: settings.read_only_tools.iter().any(|r| r == &t.name),
                tool: t.name,
                definition: Tool {
                    tool_type: "function".to_owned(),
                    function: Some(FunctionDefinition {
                        name,
                        description: Some(description),
                        parameters: Some(parameters),
                        strict: None,
                    }),
                },
            });
        }
    }
    out
}

/// Where and how to reach a connector.
#[derive(Clone)]
pub struct Endpoint {
    /// The MCP URL.
    pub url: url::Url,
    /// `Authorization` header value, if any (never logged).
    pub authorization: Option<String>,
}

impl std::fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Endpoint")
            .field("url", &self.url.as_str())
            .field("authorization", &self.authorization.as_ref().map(|_| "…"))
            .finish()
    }
}

/// Limits of one exchange with a connector.
#[derive(Debug, Clone)]
pub struct Limits {
    /// Networks allowed besides public addresses.
    pub allowed_networks: Vec<ipnet::IpNet>,
    /// One request.
    pub timeout: Duration,
    /// Largest answer read.
    pub max_bytes: usize,
}

impl Limits {
    /// From `[chat.mcp]`.
    #[must_use]
    pub fn from_config(c: &McpConfig) -> Self {
        Self {
            allowed_networks: c.allowed_networks.clone(),
            timeout: c.timeout,
            max_bytes: usize::try_from(c.max_response_bytes).unwrap_or(usize::MAX),
        }
    }
}

/// An open MCP session: the endpoint and the session id the server gave.
struct Session<'a> {
    endpoint: &'a Endpoint,
    limits: &'a Limits,
    id: Option<String>,
    next: u64,
}

/// Reads at most `max` bytes of the body.
async fn read_body(response: reqwest::Response, max: usize) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| "The connector's answer broke off.".to_owned())?;
        if body.len() + chunk.len() > max {
            return Err("The connector's answer is too large.".to_owned());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// The JSON-RPC answer with `id` from a JSON body or an event stream.
fn find_answer(body: &[u8], event_stream: bool, id: u64) -> Option<Value> {
    let matches = |v: &Value| v.get("id").and_then(Value::as_u64) == Some(id);
    if !event_stream {
        let v: Value = serde_json::from_slice(body).ok()?;
        return match v {
            Value::Array(items) => items.into_iter().find(matches),
            v if matches(&v) => Some(v),
            _ => None,
        };
    }
    let text = String::from_utf8_lossy(body);
    let mut data = String::new();
    for line in text.lines().chain(std::iter::once("")) {
        if let Some(rest) = line.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(rest.strip_prefix(' ').unwrap_or(rest));
        } else if line.is_empty() && !data.is_empty() {
            if let Ok(v) = serde_json::from_str::<Value>(&data)
                && matches(&v)
            {
                return Some(v);
            }
            data.clear();
        }
    }
    None
}

impl Session<'_> {
    /// One POST; the answer to `id` when it is a request.
    async fn post(&mut self, message: &Value, id: Option<u64>) -> Result<Option<Value>, String> {
        let client = crate::images::guarded_client(
            &self.limits.allowed_networks,
            &self.endpoint.url,
            "connector",
        )
        .await?;
        let mut request = client
            .post(self.endpoint.url.clone())
            .timeout(self.limits.timeout)
            .header(http::header::ACCEPT, "application/json, text/event-stream")
            .header("mcp-protocol-version", PROTOCOL_VERSION)
            .json(message);
        if let Some(auth) = &self.endpoint.authorization {
            request = request.header(http::header::AUTHORIZATION, auth);
        }
        if let Some(session) = &self.id {
            request = request.header("mcp-session-id", session);
        }
        let response = request.send().await.map_err(|e| {
            if e.is_timeout() {
                "The connector took too long to answer.".to_owned()
            } else {
                "The connector could not be reached.".to_owned()
            }
        })?;
        let status = response.status();
        if let Some(session) = response
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
            .filter(|v| !v.is_empty() && v.len() <= 200 && v.is_ascii())
        {
            self.id = Some(session.to_owned());
        }
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err("The connector refused the credentials.".to_owned());
        }
        if status.is_redirection() {
            return Err(
                "The connector answered with a redirect, which is not followed.".to_owned(),
            );
        }
        if !status.is_success() {
            return Err(format!("The connector answered HTTP {}.", status.as_u16()));
        }
        let Some(id) = id else {
            return Ok(None);
        };
        let event_stream = response
            .headers()
            .get(http::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("text/event-stream"));
        let body = tokio::time::timeout(
            self.limits.timeout,
            read_body(response, self.limits.max_bytes),
        )
        .await
        .map_err(|_| "The connector took too long to answer.".to_owned())??;
        let answer = find_answer(&body, event_stream, id)
            .ok_or_else(|| "The connector gave no answer.".to_owned())?;
        if let Some(error) = answer.get("error") {
            let message: String = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("error")
                .chars()
                .take(200)
                .collect();
            return Err(format!("The connector refused: {message}"));
        }
        Ok(Some(answer.get("result").cloned().unwrap_or(Value::Null)))
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.next += 1;
        let id = self.next;
        let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        Ok(self.post(&message, Some(id)).await?.unwrap_or(Value::Null))
    }
}

impl<'a> Session<'a> {
    /// `initialize` and `notifications/initialized`; the server's name.
    async fn open(
        endpoint: &'a Endpoint,
        limits: &'a Limits,
    ) -> Result<(Self, Option<String>), String> {
        let mut s = Session {
            endpoint,
            limits,
            id: None,
            next: 0,
        };
        let init = s
            .request(
                "initialize",
                json!({
                    "protocolVersion": PROTOCOL_VERSION,
                    "capabilities": {},
                    "clientInfo": {"name": "manthan", "version": env!("CARGO_PKG_VERSION")},
                }),
            )
            .await?;
        let name = init
            .pointer("/serverInfo/name")
            .and_then(Value::as_str)
            .map(|n| n.chars().take(100).collect());
        let note = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        s.post(&note, None).await?;
        Ok((s, name))
    }
}

/// Lists the tools of a connector; also the server's name.
///
/// # Errors
/// A message for the admin, without secrets.
pub async fn list_tools(
    endpoint: &Endpoint,
    limits: &Limits,
) -> Result<(Vec<ConnectorTool>, Option<String>), String> {
    let (mut s, name) = Session::open(endpoint, limits).await?;
    let mut tools = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..MAX_PAGES {
        let params = match &cursor {
            Some(c) => json!({"cursor": c}),
            None => json!({}),
        };
        let page = s.request("tools/list", params).await?;
        for t in page
            .get("tools")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(tool_name) = t.get("name").and_then(Value::as_str) else {
                continue;
            };
            if tool_name.is_empty() || tool_name.len() > 128 || tools.len() >= MAX_TOOLS_LISTED {
                continue;
            }
            let hint = |k: &str| {
                t.pointer(&format!("/annotations/{k}"))
                    .and_then(Value::as_bool)
            };
            tools.push(ConnectorTool {
                name: tool_name.to_owned(),
                description: t
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .chars()
                    .take(1000)
                    .collect(),
                input_schema: t
                    .get("inputSchema")
                    .cloned()
                    .unwrap_or(json!({"type": "object"})),
                read_only_hint: hint("readOnlyHint"),
                destructive_hint: hint("destructiveHint"),
            });
        }
        cursor = page
            .get("nextCursor")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if cursor.is_none() {
            break;
        }
    }
    Ok((tools, name))
}

/// Calls one tool: whether it succeeded and its text (text content joined; other content
/// described), at most `max_chars`.
///
/// # Errors
/// A message for the model and the person.
pub async fn call_tool(
    endpoint: &Endpoint,
    limits: &Limits,
    tool: &str,
    arguments: &Value,
    max_chars: usize,
) -> Result<(bool, String), String> {
    let (mut s, _) = Session::open(endpoint, limits).await?;
    let arguments = if arguments.is_object() {
        arguments.clone()
    } else {
        json!({})
    };
    let result = s
        .request("tools/call", json!({"name": tool, "arguments": arguments}))
        .await?;
    let failed = result.get("isError").and_then(Value::as_bool) == Some(true);
    let mut text = Vec::new();
    for part in result
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        match part.get("type").and_then(Value::as_str) {
            Some("text") => text.push(
                part.get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            ),
            Some(other) => text.push(format!("[{other} content not shown]")),
            None => {}
        }
    }
    if text.is_empty()
        && let Some(structured) = result.get("structuredContent")
    {
        text.push(structured.to_string());
    }
    let text: String = text.join("\n").chars().take(max_chars).collect();
    Ok((!failed, text))
}

/// OAuth tokens of client-credentials connectors, per connector until shortly before they
/// expire. A connector changed since (new `updated_at`) gets a new one.
#[derive(Default)]
pub struct TokenCache(Mutex<HashMap<Uuid, (i64, String, Instant)>>);

impl std::fmt::Debug for TokenCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TokenCache")
    }
}

impl TokenCache {
    fn get(&self, row: &ConnectorRow) -> Option<String> {
        let map = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        map.get(&row.id)
            .filter(|(v, _, until)| *v == row.updated_at.0 && Instant::now() < *until)
            .map(|(_, t, _)| t.clone())
    }

    fn put(&self, row: &ConnectorRow, token: String, lifetime: Duration) {
        let until = Instant::now() + lifetime.saturating_sub(Duration::from_secs(30));
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(row.id, (row.updated_at.0, token, until));
    }
}

/// The seal context of a connector's secret: a sealed value moved to another row does not open.
#[must_use]
pub fn seal_context(id: Uuid) -> String {
    format!("mcp_connector:{id}")
}

/// The endpoint of a row, with credentials: the bearer token opened, or an OAuth token from the
/// cache or the token endpoint.
///
/// # Errors
/// A message for the admin or the person, without secrets.
pub async fn endpoint(
    row: &ConnectorRow,
    sealer: &dyn manthan_auth::identity::SecretSealer,
    tokens: &TokenCache,
    limits: &Limits,
) -> Result<Endpoint, String> {
    let url: url::Url = row
        .url
        .parse()
        .map_err(|_| "The connector URL is not valid.".to_owned())?;
    let secret = || -> Result<String, String> {
        let stored = row
            .secret_sealed
            .as_deref()
            .ok_or_else(|| "The connector has no stored secret.".to_owned())?;
        let open = sealer
            .open(stored, &seal_context(row.id))
            .map_err(|_| "The connector's secret cannot be opened (sealing key?).".to_owned())?;
        String::from_utf8(open.expose().clone())
            .map_err(|_| "The connector's secret is not text.".to_owned())
    };
    let authorization = match row.auth_kind {
        ConnectorAuth::None => None,
        ConnectorAuth::Bearer => Some(format!("Bearer {}", secret()?)),
        ConnectorAuth::OauthClientCredentials => {
            if let Some(token) = tokens.get(row) {
                Some(format!("Bearer {token}"))
            } else {
                let settings = ConnectorSettings::of(row);
                let oauth = settings
                    .oauth
                    .ok_or_else(|| "The connector has no OAuth client.".to_owned())?;
                let (token, lifetime) = client_credentials(&oauth, &secret()?, limits).await?;
                tokens.put(row, token.clone(), lifetime);
                Some(format!("Bearer {token}"))
            }
        }
    };
    Ok(Endpoint { url, authorization })
}

/// An access token from an OAuth 2.0 token endpoint (client credentials grant, RFC 6749
/// § 4.4), and how long it lasts.
async fn client_credentials(
    oauth: &ConnectorOauth,
    secret: &str,
    limits: &Limits,
) -> Result<(String, Duration), String> {
    let url: url::Url = oauth
        .token_url
        .parse()
        .map_err(|_| "The OAuth token URL is not valid.".to_owned())?;
    let client = crate::images::guarded_client(&limits.allowed_networks, &url, "token").await?;
    let mut form = vec![
        ("grant_type", "client_credentials"),
        ("client_id", oauth.client_id.as_str()),
        ("client_secret", secret),
    ];
    if !oauth.scope.trim().is_empty() {
        form.push(("scope", oauth.scope.trim()));
    }
    let body = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(form)
        .finish();
    let response = client
        .post(url)
        .timeout(limits.timeout)
        .header(
            http::header::CONTENT_TYPE,
            "application/x-www-form-urlencoded",
        )
        .header(http::header::ACCEPT, "application/json")
        .body(body)
        .send()
        .await
        .map_err(|_| "The OAuth token endpoint could not be reached.".to_owned())?;
    if !response.status().is_success() {
        return Err(format!(
            "The OAuth token endpoint answered HTTP {}.",
            response.status().as_u16()
        ));
    }
    let body = read_body(response, 64 * 1024).await?;
    let v: Value = serde_json::from_slice(&body)
        .map_err(|_| "The OAuth token endpoint did not answer JSON.".to_owned())?;
    let token = v
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty() && t.is_ascii())
        .ok_or_else(|| "The OAuth token endpoint gave no access token.".to_owned())?;
    let lifetime = v
        .get("expires_in")
        .and_then(Value::as_u64)
        .map_or(Duration::from_secs(300), Duration::from_secs);
    Ok((token.to_owned(), lifetime))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_names_are_namespaced_and_clean() {
        assert_eq!(model_name("docs", "search"), "docs__search");
        assert_eq!(model_name("docs", "get page/v2"), "docs__get_page_v2");
        assert_eq!(model_name("d", &"x".repeat(100)).len(), 64);
    }

    #[test]
    fn answers_are_found_in_json_and_event_streams() {
        let one = br#"{"jsonrpc":"2.0","id":3,"result":{"ok":true}}"#;
        assert_eq!(find_answer(one, false, 3).unwrap()["result"]["ok"], true);
        assert!(find_answer(one, false, 4).is_none());
        let sse = b"event: message\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}\n\nevent: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":2,\n data: \"result\":{}}\n\n";
        // A data field split over lines is joined with a newline, which JSON allows.
        let sse = String::from_utf8_lossy(sse).replace("\n data: ", "\ndata: ");
        assert!(find_answer(sse.as_bytes(), true, 2).is_some());
    }

    #[test]
    fn plans_and_roles_limit_who_may_use_a_connector() {
        let s = ConnectorSettings {
            allowed_plans: vec!["team".into()],
            allowed_roles: vec![Role::Admin],
            ..ConnectorSettings::default()
        };
        let who = |plan: &str, role| EvalContext {
            user_id: None,
            role: Some(role),
            plan: Some(plan.to_owned()),
        };
        assert!(s.allows(&who("team", Role::Admin)));
        assert!(!s.allows(&who("free", Role::Admin)));
        assert!(!s.allows(&who("team", Role::Member)));
        assert!(ConnectorSettings::default().allows(&who("free", Role::Member)));
    }

    #[tokio::test]
    async fn connector_urls_go_through_the_address_guard() {
        let limits = Limits::from_config(&McpConfig::default());
        for url in [
            "http://127.0.0.1:9/mcp",
            "http://[::1]/",
            "http://169.254.169.254/",
            "file:///x",
        ] {
            let e = Endpoint {
                url: url.parse().unwrap(),
                authorization: None,
            };
            let error = list_tools(&e, &limits).await.unwrap_err();
            assert!(
                error.contains("private or local") || error.contains("http or https"),
                "{url}: {error}"
            );
        }
    }
}
