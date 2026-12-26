//! Helpers: build the app, send requests, read JSON.

#![allow(dead_code)]

use std::sync::Arc;

use axum::body::Body;
use http::{Request, Response, StatusCode};
use http_body_util::BodyExt as _;
use manthan_auth::testing::{api_key, session, user};
use manthan_gateway::testing::TestApp;
use manthan_gateway::{AppState, router};
use manthan_protocol::manthan::{ApiKeyScope, Role};
use manthan_protocol::time::Clock as _;
use serde_json::Value;
use tower::ServiceExt as _;

pub const HOST: &str = "manthan.test";

/// Bearers known to the fake auth.
pub const ADMIN: &str = "jwt-admin";
pub const MEMBER: &str = "jwt-member";
pub const KEY: &str = "mk_live_inference";
pub const KEY_NO_SCOPE: &str = "mk_live_flags";

/// A test app with an admin, a member and two API keys.
pub fn app() -> TestApp {
    let app = TestApp::new();
    let now = app.clock.now();
    let mut admin = user(Role::Admin);
    admin.email_verified = true;
    app.auth.insert(ADMIN, session(admin, now));
    app.auth.insert(MEMBER, session(user(Role::Member), now));
    app.auth.insert(
        KEY,
        api_key(user(Role::Member), vec![ApiKeyScope::Inference]),
    );
    app.auth.insert(
        KEY_NO_SCOPE,
        api_key(user(Role::Member), vec![ApiKeyScope::FlagsRead]),
    );
    app
}

/// A request builder with the allowed `Host`.
pub fn req(method: &str, uri: &str) -> http::request::Builder {
    Request::builder()
        .method(method)
        .uri(uri)
        .header("host", HOST)
}

pub fn json_req(method: &str, uri: &str, bearer: Option<&str>, body: &Value) -> Request<Body> {
    let mut b = req(method, uri).header("content-type", "application/json");
    if let Some(bearer) = bearer {
        b = b.header("authorization", format!("Bearer {bearer}"));
    }
    b.body(Body::from(body.to_string())).unwrap()
}

pub fn get(uri: &str, bearer: Option<&str>) -> Request<Body> {
    let mut b = req("GET", uri);
    if let Some(bearer) = bearer {
        b = b.header("authorization", format!("Bearer {bearer}"));
    }
    b.body(Body::empty()).unwrap()
}

pub async fn send(state: &AppState, request: Request<Body>) -> Response<Body> {
    router(state.clone()).oneshot(request).await.unwrap()
}

pub async fn text(response: Response<Body>) -> String {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8(bytes.to_vec()).unwrap()
}

pub async fn json(response: Response<Body>) -> Value {
    let text = text(response).await;
    serde_json::from_str(&text).unwrap_or_else(|_| panic!("not JSON: {text}"))
}

/// Status and error code of an error response.
pub async fn error(response: Response<Body>) -> (StatusCode, String) {
    let status = response.status();
    let body = json(response).await;
    (
        status,
        body["error"]["code"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
    )
}

/// Replaces the site (public URL) of a state.
pub fn with_public_url(state: &mut AppState, url: &str) {
    let url: url::Url = url.parse().unwrap();
    state.site = Arc::new(manthan_gateway::site::Site::new(&url, &state.config));
    state.public_url = Arc::new(url);
}

/// A backend that records what it was asked and can report cached prompt tokens.
pub struct Spy {
    pub inner: manthan_backends::testing::MockBackend,
    pub chats: std::sync::Mutex<Vec<manthan_protocol::openai::ChatCompletionRequest>>,
    pub cached: u64,
    pub tokenized: std::sync::atomic::AtomicUsize,
    /// How long opening a chat stream takes (prompt processing).
    pub open_delay: std::sync::Mutex<std::time::Duration>,
    /// Thinking sent as `reasoning_content` before the answer of a chat stream.
    pub thinking: std::sync::Mutex<Option<String>>,
}

impl Spy {
    pub fn new(behaviour: manthan_backends::testing::MockBehaviour) -> Arc<Self> {
        Arc::new(Self {
            inner: manthan_backends::testing::MockBackend::with(
                manthan_gateway::testing::MODEL,
                behaviour,
            ),
            chats: std::sync::Mutex::default(),
            cached: 0,
            tokenized: std::sync::atomic::AtomicUsize::new(0),
            open_delay: std::sync::Mutex::default(),
            thinking: std::sync::Mutex::default(),
        })
    }
    pub fn calls(&self) -> usize {
        self.chats.lock().unwrap().len()
    }
    pub fn last(&self) -> manthan_protocol::openai::ChatCompletionRequest {
        self.chats.lock().unwrap().last().cloned().expect("a call")
    }
    fn cache(&self, usage: &mut manthan_protocol::openai::Usage) {
        if self.cached > 0 {
            usage.prompt_tokens_details = Some(
                serde_json::from_value(serde_json::json!({"cached_tokens": self.cached})).unwrap(),
            );
        }
    }
}

mod spy_impl {
    use futures::StreamExt as _;
    use futures::stream::BoxStream;
    use manthan_backends::{Backend, BackendError, BackendHealth, BackendRequestCtx, Capacity};
    use manthan_protocol::openai::*;

    use super::Spy;

    #[async_trait::async_trait]
    impl Backend for Spy {
        fn model_name(&self) -> &str {
            self.inner.model_name()
        }
        async fn chat(
            &self,
            req: ChatCompletionRequest,
            ctx: BackendRequestCtx,
        ) -> Result<ChatCompletion, BackendError> {
            self.chats.lock().unwrap().push(req.clone());
            let mut answer = self.inner.chat(req, ctx).await?;
            answer.system_fingerprint = Some("b1234-secret".to_owned());
            if let Some(usage) = &mut answer.usage {
                self.cache(usage);
            }
            Ok(answer)
        }
        async fn chat_stream(
            &self,
            req: ChatCompletionRequest,
            ctx: BackendRequestCtx,
        ) -> Result<BoxStream<'static, Result<ChatCompletionChunk, BackendError>>, BackendError>
        {
            self.chats.lock().unwrap().push(req.clone());
            let delay = *self.open_delay.lock().unwrap();
            tokio::time::sleep(delay).await;
            let cached = self.cached;
            let thinking = self.thinking.lock().unwrap().clone();
            let stream = self.inner.chat_stream(req, ctx).await?;
            let stream = match thinking {
                Some(text) => {
                    let first: ChatCompletionChunk = serde_json::from_value(serde_json::json!({
                        "id": "chatcmpl-think", "object": "chat.completion.chunk", "created": 0,
                        "model": manthan_gateway::testing::MODEL,
                        "choices": [{"index": 0, "delta": {"reasoning_content": text}, "finish_reason": null}],
                    }))
                    .unwrap();
                    futures::stream::once(async move { Ok(first) })
                        .chain(stream)
                        .boxed()
                }
                None => stream,
            };
            Ok(stream
                .map(move |c| {
                    c.map(|mut c| {
                        c.system_fingerprint = Some("b1234-secret".to_owned());
                        if let Some(Some(u)) = &mut c.usage
                            && cached > 0
                        {
                            u.prompt_tokens_details = Some(
                                serde_json::from_value(
                                    serde_json::json!({"cached_tokens": cached}),
                                )
                                .unwrap(),
                            );
                        }
                        c
                    })
                })
                .boxed())
        }
        async fn completion(
            &self,
            req: CompletionRequest,
            ctx: BackendRequestCtx,
        ) -> Result<TextCompletion, BackendError> {
            self.inner.completion(req, ctx).await
        }
        async fn completion_stream(
            &self,
            req: CompletionRequest,
            ctx: BackendRequestCtx,
        ) -> Result<BoxStream<'static, Result<TextCompletion, BackendError>>, BackendError>
        {
            self.inner.completion_stream(req, ctx).await
        }
        async fn embed(
            &self,
            req: EmbeddingRequest,
            ctx: BackendRequestCtx,
        ) -> Result<EmbeddingResponse, BackendError> {
            self.inner.embed(req, ctx).await
        }
        async fn count_tokens(&self, text: &str) -> Result<u32, BackendError> {
            self.tokenized
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.count_tokens(text).await
        }
        async fn health(&self) -> BackendHealth {
            self.inner.health().await
        }
        fn capacity(&self) -> Capacity {
            self.inner.capacity()
        }
    }
}

/// Puts `spy` behind the router of `app`.
pub fn with_spy(app: &mut TestApp, spy: &Arc<Spy>) -> Arc<manthan_router::testing::AdmitAll> {
    let models = Arc::new(manthan_backends::testing::StaticModelManager::new([
        spy.clone() as Arc<dyn manthan_backends::Backend>,
    ]));
    let router = Arc::new(
        manthan_router::testing::AdmitAll::new(models.clone())
            .with_model(manthan_gateway::testing::MODEL),
    );
    app.state.models = models;
    app.state.router = router.clone();
    router
}

/// A chat body for the test model.
pub fn chat_body(extra: Value) -> Value {
    let mut body = serde_json::json!({
        "model": manthan_gateway::testing::MODEL,
        "messages": [{"role": "user", "content": "hello there"}],
    });
    if let (Value::Object(b), Value::Object(e)) = (&mut body, extra) {
        b.extend(e);
    }
    body
}
