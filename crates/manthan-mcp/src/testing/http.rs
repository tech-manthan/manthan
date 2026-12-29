//! A local HTTP MCP server for tests: streamable HTTP (`POST /mcp`, JSON answers), the legacy
//! SSE transport (`GET /sse`, `POST /messages`), and a fake OAuth authorization server
//! (metadata, registration, an authorize page that approves at once, tokens and refresh).

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, PoisonError};

use axum::Router;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use base64::Engine as _;
use serde_json::{Value, json};
use sha2::Digest as _;
use tokio::sync::mpsc;

/// What the fake knows.
#[derive(Debug, Default)]
pub struct HttpState {
    /// Ask for a bearer token on `/mcp` and `/sse`.
    pub require_auth: bool,
    /// Valid access tokens.
    pub access: Vec<String>,
    /// Valid refresh tokens.
    pub refresh: Vec<String>,
    /// `expires_in` given with new tokens.
    pub expires_in: Option<u64>,
    /// Pending codes: code → (challenge, redirect, client).
    codes: BTreeMap<String, (String, String, String)>,
    /// Clients registered.
    pub registrations: u32,
    /// Tokens issued (for unique names).
    issued: u32,
    /// Tool calls answered.
    pub calls: u32,
    /// The `Authorization` headers seen on MCP requests.
    pub seen_auth: Vec<String>,
    sse: Option<mpsc::UnboundedSender<String>>,
}

/// A running fake.
#[derive(Debug, Clone)]
pub struct FakeHttpServer {
    /// Its address.
    pub addr: SocketAddr,
    /// Its state.
    pub state: Arc<Mutex<HttpState>>,
}

impl FakeHttpServer {
    /// Starts one on 127.0.0.1 with an OS-chosen port.
    pub async fn start(require_auth: bool) -> std::io::Result<Self> {
        let state = Arc::new(Mutex::new(HttpState {
            require_auth,
            ..HttpState::default()
        }));
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let addr = listener.local_addr()?;
        let app = Router::new()
            .route(
                "/mcp",
                post(mcp)
                    .get(|| async { StatusCode::METHOD_NOT_ALLOWED })
                    .delete(|| async { StatusCode::OK }),
            )
            .route("/sse", get(sse))
            .route("/messages", post(messages))
            .route(
                "/.well-known/oauth-protected-resource/mcp",
                get(resource_metadata),
            )
            .route(
                "/.well-known/oauth-authorization-server",
                get(server_metadata),
            )
            .route("/register", post(register))
            .route("/authorize", get(authorize))
            .route("/token", post(token))
            .with_state(Shared {
                state: Arc::clone(&state),
                addr,
            });
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Ok(Self { addr, state })
    }

    /// `http://127.0.0.1:<port>`.
    #[must_use]
    pub fn base(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Changes the state.
    pub fn with<R>(&self, f: impl FnOnce(&mut HttpState) -> R) -> R {
        f(&mut self.state.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

#[derive(Clone)]
struct Shared {
    state: Arc<Mutex<HttpState>>,
    addr: SocketAddr,
}

impl Shared {
    fn with<R>(&self, f: impl FnOnce(&mut HttpState) -> R) -> R {
        f(&mut self.state.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn base(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// `None` when the request may go on; else the 401 to send.
    fn check(&self, headers: &HeaderMap) -> Option<Response> {
        let auth = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned();
        let ok = self.with(|s| {
            if !auth.is_empty() {
                s.seen_auth.push(auth.clone());
            }
            !s.require_auth
                || auth
                    .strip_prefix("Bearer ")
                    .is_some_and(|t| s.access.iter().any(|a| a == t))
        });
        if ok {
            return None;
        }
        let challenge = format!(
            r#"Bearer error="invalid_token", resource_metadata="{}/.well-known/oauth-protected-resource/mcp", scope="read""#,
            self.base()
        );
        Some(
            (
                StatusCode::UNAUTHORIZED,
                [(header::WWW_AUTHENTICATE, challenge)],
            )
                .into_response(),
        )
    }
}

fn answer(shared: &Shared, message: &Value) -> Option<Value> {
    let id = message.get("id")?.clone();
    let method = message["method"].as_str().unwrap_or_default();
    let result = match method {
        "initialize" => json!({
            "protocolVersion": message["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "fake-http", "version": "1"}
        }),
        "ping" => json!({}),
        "tools/list" => {
            json!({"tools": [{"name": "echo", "description": "Echoes text back", "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}}}]})
        }
        "tools/call" => {
            shared.with(|s| s.calls += 1);
            let text = message["params"]["arguments"]["text"]
                .as_str()
                .unwrap_or_default();
            json!({"content": [{"type": "text", "text": format!("http says {text}")}]})
        }
        _ => {
            return Some(
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "method not found"}}),
            );
        }
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

async fn mcp(State(shared): State<Shared>, headers: HeaderMap, body: String) -> Response {
    if let Some(denied) = shared.check(&headers) {
        return denied;
    }
    let Ok(message) = serde_json::from_str::<Value>(&body) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    match answer(&shared, &message) {
        Some(reply) => (
            [(header::CONTENT_TYPE, "application/json")],
            reply.to_string(),
        )
            .into_response(),
        None => StatusCode::ACCEPTED.into_response(),
    }
}

async fn sse(State(shared): State<Shared>, headers: HeaderMap) -> Response {
    if let Some(denied) = shared.check(&headers) {
        return denied;
    }
    let (tx, rx) = mpsc::unbounded_channel::<String>();
    shared.with(|s| s.sse = Some(tx));
    let first = futures::stream::once(async {
        Ok::<_, std::convert::Infallible>(
            "event: endpoint\ndata: /messages?session=1\n\n".to_owned(),
        )
    });
    let rest = futures::stream::unfold(rx, |mut rx| async move {
        rx.recv()
            .await
            .map(|m| (Ok(format!("event: message\ndata: {m}\n\n")), rx))
    });
    let stream = futures::StreamExt::chain(first, rest);
    (
        [
            (header::CONTENT_TYPE, "text/event-stream"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        axum::body::Body::from_stream(stream),
    )
        .into_response()
}

async fn messages(State(shared): State<Shared>, body: String) -> StatusCode {
    let Ok(message) = serde_json::from_str::<Value>(&body) else {
        return StatusCode::BAD_REQUEST;
    };
    if let Some(reply) = answer(&shared, &message) {
        let tx = shared.with(|s| s.sse.clone());
        if let Some(tx) = tx {
            let _ = tx.send(reply.to_string());
        }
    }
    StatusCode::ACCEPTED
}

async fn resource_metadata(State(shared): State<Shared>) -> impl IntoResponse {
    axum::Json(json!({
        "resource": format!("{}/mcp", shared.base()),
        "authorization_servers": [shared.base()],
        "scopes_supported": ["read"]
    }))
}

async fn server_metadata(State(shared): State<Shared>) -> impl IntoResponse {
    let b = shared.base();
    axum::Json(json!({
        "issuer": b,
        "authorization_endpoint": format!("{b}/authorize"),
        "token_endpoint": format!("{b}/token"),
        "registration_endpoint": format!("{b}/register"),
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "code_challenge_methods_supported": ["S256"]
    }))
}

async fn register(State(shared): State<Shared>, axum::Json(body): axum::Json<Value>) -> Response {
    if body["redirect_uris"].as_array().is_none_or(Vec::is_empty) {
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(json!({"error": "invalid_redirect_uri"})),
        )
            .into_response();
    }
    let n = shared.with(|s| {
        s.registrations += 1;
        s.registrations
    });
    axum::Json(json!({"client_id": format!("client-{n}"), "redirect_uris": body["redirect_uris"]}))
        .into_response()
}

async fn authorize(
    State(shared): State<Shared>,
    Query(q): Query<BTreeMap<String, String>>,
) -> Response {
    let (Some(redirect), Some(state), Some(challenge), Some(client)) = (
        q.get("redirect_uri"),
        q.get("state"),
        q.get("code_challenge"),
        q.get("client_id"),
    ) else {
        return (StatusCode::BAD_REQUEST, "missing parameters").into_response();
    };
    if q.get("code_challenge_method").map(String::as_str) != Some("S256")
        || q.get("response_type").map(String::as_str) != Some("code")
    {
        return (
            StatusCode::BAD_REQUEST,
            "PKCE S256 and response_type=code are required",
        )
            .into_response();
    }
    let code = shared.with(|s| {
        s.issued += 1;
        let code = format!("code-{}", s.issued);
        s.codes.insert(
            code.clone(),
            (challenge.clone(), redirect.clone(), client.clone()),
        );
        code
    });
    Redirect::to(&format!("{redirect}?code={code}&state={state}")).into_response()
}

async fn token(State(shared): State<Shared>, body: String) -> Response {
    let form: BTreeMap<String, String> = url::form_urlencoded::parse(body.as_bytes())
        .into_owned()
        .collect();
    let bad = |why: &str| {
        (
            StatusCode::BAD_REQUEST,
            axum::Json(json!({"error": "invalid_grant", "error_description": why})),
        )
            .into_response()
    };
    let issue = |s: &mut HttpState| {
        s.issued += 1;
        let access = format!("at-{}", s.issued);
        let refresh = format!("rt-{}", s.issued);
        s.access.push(access.clone());
        s.refresh.push(refresh.clone());
        let mut body =
            json!({"access_token": access, "token_type": "Bearer", "refresh_token": refresh});
        if let Some(e) = s.expires_in {
            body["expires_in"] = json!(e);
        }
        body
    };
    match form.get("grant_type").map(String::as_str) {
        Some("authorization_code") => {
            let (Some(code), Some(verifier)) = (form.get("code"), form.get("code_verifier")) else {
                return bad("code and code_verifier are required");
            };
            let Some((challenge, redirect, client)) = shared.with(|s| s.codes.remove(code)) else {
                return bad("unknown code");
            };
            let computed = base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(sha2::Sha256::digest(verifier.as_bytes()));
            if computed != challenge {
                return bad("the code verifier does not match");
            }
            if form.get("redirect_uri") != Some(&redirect) || form.get("client_id") != Some(&client)
            {
                return bad("redirect_uri or client_id differ");
            }
            axum::Json(shared.with(issue)).into_response()
        }
        Some("refresh_token") => {
            let Some(rt) = form.get("refresh_token") else {
                return bad("refresh_token is required");
            };
            let known = shared.with(|s| {
                let before = s.refresh.len();
                s.refresh.retain(|r| r != rt);
                s.refresh.len() < before
            });
            if !known {
                return bad("unknown refresh token");
            }
            axum::Json(shared.with(issue)).into_response()
        }
        _ => bad("unsupported grant_type"),
    }
}
