//! GPU engines against recorded answers (`tests/fixtures/engines`) and fake engine servers on
//! free ports: tool-call formats, constrained output, and the routing of a model over workers.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::response::Response;
use futures::StreamExt as _;
use manthan_backends::tool_calls::{normalise_completion, normalise_stream};
use manthan_backends::{
    Backend, BackendError, BackendRequestCtx, OpenAiCompatBackend, WorkerDirectory, WorkerPool,
    WorkerReport, backend_http_client,
};
use manthan_config::ToolCallFormat;
use manthan_db::{ModelRow, ModelSettings, ModelSource, WorkerEngine, WorkerRow, WorkerStatus};
use manthan_flags::testing::StaticFlags;
use manthan_protocol::ids::RequestId;
use manthan_protocol::manthan::admin::{BackendKind, LoadMode};
use manthan_protocol::openai::{ChatCompletionRequest, FinishReason};
use manthan_protocol::time::{Clock as _, FakeClock, UnixMillis};
use serde_json::{Value, json};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

fn fixture(name: &str) -> String {
    let path = format!(
        "{}/tests/fixtures/engines/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(path).unwrap()
}

/// What a fake engine answers to `POST /v1/chat/completions`.
#[derive(Clone)]
enum Answer {
    Json(String),
    Sse(String),
    /// A chat answer whose content is the engine's name.
    Name,
    Status(u16),
}

struct Engine {
    name: String,
    url: url::Url,
    answer: Arc<Mutex<Answer>>,
    hits: Arc<AtomicU32>,
    bodies: Arc<Mutex<Vec<Value>>>,
}

type Shared = (
    String,
    Arc<Mutex<Answer>>,
    Arc<AtomicU32>,
    Arc<Mutex<Vec<Value>>>,
);

async fn handle(State((name, answer, hits, bodies)): State<Shared>, req: Request) -> Response {
    let path = req.uri().path().to_owned();
    let bytes = axum::body::to_bytes(req.into_body(), 1 << 20)
        .await
        .unwrap();
    if path != "/v1/chat/completions" {
        return Response::builder().status(404).body(Body::empty()).unwrap();
    }
    hits.fetch_add(1, Ordering::SeqCst);
    bodies
        .lock()
        .unwrap()
        .push(serde_json::from_slice(&bytes).unwrap_or(Value::Null));
    let answer = answer.lock().unwrap().clone();
    let (status, kind, body) = match answer {
        Answer::Json(text) => (200, "application/json", text),
        Answer::Sse(text) => (200, "text/event-stream", text),
        Answer::Name => (
            200,
            "application/json",
            json!({"id": "x", "object": "chat.completion", "created": 1, "model": "m",
                "choices": [{"index": 0, "message": {"role": "assistant", "content": name},
                "finish_reason": "stop"}],
                "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}})
            .to_string(),
        ),
        Answer::Status(code) => (
            code,
            "application/json",
            r#"{"error":{"message":"boom"}}"#.to_owned(),
        ),
    };
    Response::builder()
        .status(status)
        .header("content-type", kind)
        .body(Body::from(body))
        .unwrap()
}

impl Engine {
    async fn start(name: &str, answer: Answer) -> Self {
        let answer = Arc::new(Mutex::new(answer));
        let hits = Arc::new(AtomicU32::new(0));
        let bodies: Arc<Mutex<Vec<Value>>> = Arc::default();
        let state: Shared = (
            name.to_owned(),
            answer.clone(),
            hits.clone(),
            bodies.clone(),
        );
        let app = Router::new().fallback(handle).with_state(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/v1/", listener.local_addr().unwrap())
            .parse()
            .unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            name: name.to_owned(),
            url,
            answer,
            hits,
            bodies,
        }
    }

    fn backend(&self) -> OpenAiCompatBackend {
        OpenAiCompatBackend::new(self.url.clone(), None, backend_http_client().unwrap())
            .with_model("m", 4)
    }

    fn hits(&self) -> u32 {
        self.hits.load(Ordering::SeqCst)
    }

    fn set(&self, answer: Answer) {
        *self.answer.lock().unwrap() = answer;
    }
}

fn ctx() -> BackendRequestCtx {
    BackendRequestCtx {
        request_id: RequestId::new_v7(),
        cancel: CancellationToken::new(),
        deadline: Instant::now() + Duration::from_secs(30),
    }
}

fn chat(model: &str, system: &str, extra: Value) -> ChatCompletionRequest {
    let mut body = json!({
        "model": model,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": "What is the weather in Pune?"},
        ],
    });
    if let (Value::Object(b), Value::Object(e)) = (&mut body, extra) {
        b.extend(e);
    }
    serde_json::from_value(body).unwrap()
}

fn tools() -> Vec<String> {
    vec!["get_weather".to_owned()]
}

fn weather_tools() -> Value {
    json!({"tools": [{"type": "function", "function": {"name": "get_weather",
        "parameters": {"type": "object", "properties": {"city": {"type": "string"}}}}}]})
}

#[tokio::test]
async fn each_tool_call_format_becomes_openai_tool_calls() {
    let cases = [
        (
            "vllm_hermes.json",
            ToolCallFormat::Hermes,
            Some("I'll check that for you."),
        ),
        ("sglang_qwen_xml.json", ToolCallFormat::Qwen, None),
        ("llamacpp_llama3.json", ToolCallFormat::Llama3, None),
        ("vllm_mistral.json", ToolCallFormat::Mistral, None),
        (
            "vllm_hermes.json",
            ToolCallFormat::Auto,
            Some("I'll check that for you."),
        ),
        ("sglang_qwen_xml.json", ToolCallFormat::Auto, None),
        ("vllm_mistral.json", ToolCallFormat::Auto, None),
    ];
    for (file, format, text) in cases {
        let engine = Engine::start("e", Answer::Json(fixture(file))).await;
        let mut answer = engine
            .backend()
            .chat(chat("m", "s", weather_tools()), ctx())
            .await
            .unwrap();
        assert!(
            normalise_completion(&mut answer, format, &tools()),
            "{file} {format:?}"
        );
        let choice = &answer.choices[0];
        let calls = choice.message.tool_calls.as_ref().unwrap();
        assert_eq!(calls.len(), 1, "{file}");
        assert_eq!(calls[0].function.name, "get_weather");
        assert!(calls[0].id.starts_with("call_"), "{file}");
        let args: Value = serde_json::from_str(&calls[0].function.arguments).unwrap();
        assert_eq!(args, json!({"city": "Pune", "unit": "celsius"}), "{file}");
        assert_eq!(choice.finish_reason, Some(FinishReason::ToolCalls));
        assert_eq!(choice.message.content.as_deref(), text, "{file}");
    }
}

#[tokio::test]
async fn native_tool_calls_and_unknown_tools_stay_as_they_are() {
    let engine = Engine::start("e", Answer::Json(fixture("vllm_native_tools.json"))).await;
    let mut answer = engine
        .backend()
        .chat(chat("m", "s", weather_tools()), ctx())
        .await
        .unwrap();
    let before = answer.clone();
    assert!(!normalise_completion(
        &mut answer,
        ToolCallFormat::Auto,
        &tools()
    ));
    assert_eq!(answer, before);

    engine.set(Answer::Json(fixture("vllm_hermes.json")));
    let mut answer = engine
        .backend()
        .chat(chat("m", "s", weather_tools()), ctx())
        .await
        .unwrap();
    let other = vec!["send_mail".to_owned()];
    assert!(!normalise_completion(
        &mut answer,
        ToolCallFormat::Hermes,
        &other
    ));
    assert!(
        answer.choices[0]
            .message
            .tool_calls
            .as_ref()
            .is_none_or(Vec::is_empty)
    );
}

async fn streamed_calls(
    file: &str,
    format: ToolCallFormat,
) -> (String, String, String, Option<FinishReason>) {
    let engine = Engine::start("e", Answer::Sse(fixture(file))).await;
    let stream = engine
        .backend()
        .chat_stream(chat("m", "s", weather_tools()), ctx())
        .await
        .unwrap();
    let chunks: Vec<_> = normalise_stream(stream, format, tools()).collect().await;
    let (mut text, mut name, mut args, mut finish) =
        (String::new(), String::new(), String::new(), None);
    for chunk in chunks {
        let chunk = chunk.unwrap();
        for choice in chunk.choices {
            text.push_str(choice.delta.content.as_deref().unwrap_or_default());
            for call in choice.delta.tool_calls.into_iter().flatten() {
                if let Some(f) = call.function {
                    name.push_str(f.name.as_deref().unwrap_or_default());
                    args.push_str(f.arguments.as_deref().unwrap_or_default());
                }
            }
            if choice.finish_reason.is_some() {
                finish = choice.finish_reason;
            }
        }
    }
    (text, name, args, finish)
}

#[tokio::test]
async fn streamed_tool_calls_are_normalised_while_text_streams() {
    let (text, name, args, finish) =
        streamed_calls("vllm_hermes_stream.sse", ToolCallFormat::Hermes).await;
    assert_eq!(text.trim(), "Checking.");
    assert_eq!(name, "get_weather");
    assert_eq!(
        serde_json::from_str::<Value>(&args).unwrap(),
        json!({"city": "Pune"})
    );
    assert_eq!(finish, Some(FinishReason::ToolCalls));

    let (text, name, args, finish) =
        streamed_calls("llamacpp_llama3_stream.sse", ToolCallFormat::Llama3).await;
    assert_eq!(text, "");
    assert_eq!(name, "get_weather");
    assert_eq!(
        serde_json::from_str::<Value>(&args).unwrap(),
        json!({"city": "Pune"})
    );
    assert_eq!(finish, Some(FinishReason::ToolCalls));
}

#[tokio::test]
async fn json_schema_output_is_passed_to_the_engine() {
    let engine = Engine::start("e", Answer::Json(fixture("vllm_json_schema.json"))).await;
    let schema = json!({"type": "object", "properties": {"city": {"type": "string"},
        "temperature": {"type": "number"}}, "required": ["city", "temperature"]});
    let format = json!({"response_format": {"type": "json_schema",
        "json_schema": {"name": "weather", "schema": schema, "strict": true}}});
    let answer = engine
        .backend()
        .chat(chat("m", "s", format), ctx())
        .await
        .unwrap();
    let sent = engine.bodies.lock().unwrap().last().unwrap().clone();
    assert_eq!(sent["response_format"]["type"], "json_schema");
    assert_eq!(sent["response_format"]["json_schema"]["schema"], schema);
    let content: Value =
        serde_json::from_str(answer.choices[0].message.content.as_deref().unwrap()).unwrap();
    assert_eq!(content["city"], "Pune");
}

// ---- Routing over workers ----

const T0: UnixMillis = UnixMillis(1_800_000_000_000);

fn model_row(name: &str, adapters: &[&str]) -> ModelRow {
    ModelRow {
        id: uuid::Uuid::now_v7(),
        name: name.to_owned(),
        display_name: name.to_owned(),
        source: ModelSource::Config,
        backend: BackendKind::OpenaiCompat,
        capabilities: vec!["chat".to_owned()],
        path: None,
        sha256: None,
        mmproj_path: None,
        mmproj_sha256: None,
        url: None,
        settings: ModelSettings {
            engine: Some(manthan_config::ModelEngine::Vllm),
            lora_adapters: adapters.iter().map(|a| (*a).to_owned()).collect(),
            ..ModelSettings::default()
        },
        ctx_size: 8192,
        max_context: 8192,
        max_output_tokens: 1024,
        load_mode: LoadMode::OnDemand,
        idle_unload_ms: 0,
        memory_estimate_mb: 0,
        allowed_plans: vec!["*".to_owned()],
        enabled: true,
        owned_by: "manthan".to_owned(),
        created_at: T0,
        updated_at: T0,
        deleted_at: None,
    }
}

fn worker_row(engine: &Engine, report: &WorkerReport, beat: UnixMillis) -> WorkerRow {
    WorkerRow {
        id: uuid::Uuid::now_v7(),
        name: engine.name.clone(),
        engine: WorkerEngine::Vllm,
        base_url: engine.url.to_string(),
        models: vec!["m".to_owned()],
        status: WorkerStatus::Ready,
        capacity: serde_json::to_value(report).unwrap(),
        token_hash: format!("{:064}", engine.name.len()),
        registered_at: T0,
        last_heartbeat_at: beat,
    }
}

struct Cluster {
    engines: Vec<Engine>,
    rows: Vec<WorkerRow>,
    directory: Arc<WorkerDirectory>,
    flags: Arc<StaticFlags>,
    clock: Arc<FakeClock>,
}

impl Cluster {
    async fn new(reports: &[WorkerReport]) -> Self {
        let flags = Arc::new(StaticFlags::new());
        let clock = Arc::new(FakeClock::new(T0));
        let directory = Arc::new(WorkerDirectory::new(
            backend_http_client().unwrap(),
            None,
            flags.clone(),
            clock.clone(),
        ));
        let mut engines = Vec::new();
        let mut rows = Vec::new();
        for (i, report) in reports.iter().enumerate() {
            let engine = Engine::start(&format!("gpu-{i}"), Answer::Name).await;
            rows.push(worker_row(&engine, report, T0));
            engines.push(engine);
        }
        directory.replace_all(&rows);
        Self {
            engines,
            rows,
            directory,
            flags,
            clock,
        }
    }

    fn pool(&self, adapters: &[&str]) -> WorkerPool {
        WorkerPool::new(
            model_row("m", adapters),
            self.directory.clone(),
            self.flags.clone(),
        )
    }

    fn hits(&self) -> Vec<u32> {
        self.engines.iter().map(Engine::hits).collect()
    }
}

async fn answered_by(
    pool: &WorkerPool,
    req: ChatCompletionRequest,
) -> Result<String, BackendError> {
    let answer = pool.chat(req, ctx()).await?;
    Ok(answer.choices[0]
        .message
        .content
        .clone()
        .unwrap_or_default())
}

#[tokio::test]
async fn prefix_affinity_keeps_a_conversation_on_one_worker() {
    let reports = vec![
        WorkerReport {
            max_concurrency: Some(8),
            ..WorkerReport::default()
        };
        3
    ];
    let cluster = Cluster::new(&reports).await;
    cluster.flags.set("routing.prefix_affinity", json!(true));
    let pool = cluster.pool(&[]);
    let mut seen = std::collections::BTreeSet::new();
    for agent in 0..12 {
        let system = format!("You are coding agent number {agent}.");
        let first = answered_by(&pool, chat("m", &system, json!({})))
            .await
            .unwrap();
        for _ in 0..3 {
            assert_eq!(
                answered_by(&pool, chat("m", &system, json!({})))
                    .await
                    .unwrap(),
                first
            );
        }
        seen.insert(first);
    }
    assert!(
        seen.len() >= 2,
        "different prefixes spread over the workers: {seen:?}"
    );
    assert_eq!(cluster.hits().iter().sum::<u32>(), 48);
}

#[tokio::test]
async fn kv_admission_skips_full_workers_and_refuses_when_all_are_full() {
    let full = WorkerReport {
        kv_blocks_total: Some(1000),
        kv_blocks_free: Some(0),
        kv_cache_usage: Some(1.0),
        ..WorkerReport::default()
    };
    let room = WorkerReport {
        kv_blocks_total: Some(1000),
        kv_blocks_free: Some(900),
        kv_cache_usage: Some(0.1),
        ..WorkerReport::default()
    };
    let cluster = Cluster::new(&[full.clone(), room]).await;
    cluster.flags.set("routing.kv_admission", json!(true));
    let pool = cluster.pool(&[]);
    for _ in 0..4 {
        assert_eq!(
            answered_by(&pool, chat("m", "s", json!({}))).await.unwrap(),
            "gpu-1"
        );
    }
    let all_full = Cluster::new(&[full.clone(), full]).await;
    all_full.flags.set("routing.kv_admission", json!(true));
    let refused = answered_by(&all_full.pool(&[]), chat("m", "s", json!({}))).await;
    assert!(
        matches!(
            refused,
            Err(BackendError::Unavailable {
                retry_after: Some(_),
                ..
            })
        ),
        "{refused:?}"
    );
    assert_eq!(all_full.hits(), [0, 0]);
}

#[tokio::test]
async fn lora_adapters_go_to_the_workers_that_have_them() {
    let plain = WorkerReport::default();
    let tuned = WorkerReport {
        loras: vec!["m-sql".to_owned()],
        ..WorkerReport::default()
    };
    let cluster = Cluster::new(&[plain.clone(), tuned, plain]).await;
    cluster.flags.set("routing.lora_adapters", json!(true));
    let pool = cluster.pool(&["m-sql"]);
    for i in 0..5 {
        let system = format!("prompt {i}");
        let worker = answered_by(&pool, chat("m-sql", &system, json!({})))
            .await
            .unwrap();
        assert_eq!(worker, "gpu-1");
    }
    let sent = cluster.engines[1]
        .bodies
        .lock()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert_eq!(sent["model"], "m-sql", "the adapter name goes upstream");
}

#[tokio::test]
async fn a_failing_worker_falls_back_to_the_next_only_when_enabled() {
    let reports = vec![WorkerReport::default(); 2];
    let cluster = Cluster::new(&reports).await;
    cluster.flags.set("routing.prefix_affinity", json!(true));
    let pool = cluster.pool(&[]);
    let first = answered_by(&pool, chat("m", "sticky", json!({})))
        .await
        .unwrap();
    let (bad, good) = if first == "gpu-0" { (0, 1) } else { (1, 0) };
    cluster.engines[bad].set(Answer::Status(500));
    let failed = answered_by(&pool, chat("m", "sticky", json!({}))).await;
    assert!(
        matches!(failed, Err(BackendError::Upstream { status: 500, .. })),
        "{failed:?}"
    );

    cluster.flags.set("routing.fallbacks.enabled", json!(true));
    let answered = answered_by(&pool, chat("m", "sticky", json!({})))
        .await
        .unwrap();
    assert_eq!(answered, cluster.engines[good].name);
    // A 4xx is the request's fault: no other worker is tried.
    cluster.engines[bad].set(Answer::Status(400));
    let before = cluster.engines[good].hits();
    assert!(
        answered_by(&pool, chat("m", "sticky", json!({})))
            .await
            .is_err()
    );
    assert_eq!(cluster.engines[good].hits(), before);
}

#[tokio::test]
async fn silent_workers_drop_out_of_routing() {
    let reports = vec![WorkerReport::default(); 2];
    let cluster = Cluster::new(&reports).await;
    let pool = cluster.pool(&[]);
    assert!(answered_by(&pool, chat("m", "s", json!({}))).await.is_ok());
    cluster
        .flags
        .set("ops.workers.heartbeat_timeout", json!("30s"));
    cluster.clock.advance(Duration::from_secs(20));
    // gpu-1 beats; gpu-0 stays silent.
    let mut beat = cluster.rows[1].clone();
    beat.last_heartbeat_at = cluster.clock.now();
    cluster.directory.upsert(&beat);
    cluster.clock.advance(Duration::from_secs(15));
    for i in 0..4 {
        let worker = answered_by(&pool, chat("m", &format!("p{i}"), json!({})))
            .await
            .unwrap();
        assert_eq!(worker, "gpu-1");
    }
    let views = cluster.directory.list();
    let routable: Vec<_> = views
        .iter()
        .map(|v| (v.row.name.clone(), v.routable))
        .collect();
    assert!(
        routable.contains(&("gpu-0".to_owned(), false)),
        "{routable:?}"
    );
    cluster.clock.advance(Duration::from_secs(60));
    let none = answered_by(&pool, chat("m", "s", json!({}))).await;
    assert!(
        matches!(none, Err(BackendError::Unavailable { .. })),
        "{none:?}"
    );
}
