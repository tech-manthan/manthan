use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use manthan_config::{OtlpConfig, OtlpProtocol, Secret};
use manthan_protocol::ids::RequestId;
use opentelemetry_sdk::error::OTelSdkResult;
use opentelemetry_sdk::trace::{SpanData, SpanExporter};
use pretty_assertions::assert_eq;
use serde_json::Value;
use tracing::dispatcher::{set_default, with_default};
use tracing::field::Empty;

use super::*;
use crate::{log_completion, log_prompt, request_span};

const JWT: &str = "eyJhbGciOiJFZERTQSJ9.eyJzdWIiOiJ1c3JfMSJ9.SENTINELc2lnbmF0dXJl";
/// Shaped like refresh, CSRF, email and device tokens.
const OPAQUE: &str = "SENTINELcxhwAzkoEqiMEg_DnyEysNkuNhszIySk9eS";

/// What a subscriber wrote.
#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Captured {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
    fn json(&self) -> Vec<Value> {
        let text = self.text();
        text.lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}

impl Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn config(log_format: LogFormat) -> TelemetryConfig {
    TelemetryConfig {
        log_format,
        ..TelemetryConfig::default()
    }
}

fn capture(log_format: LogFormat, level: &str) -> (Dispatch, Telemetry, Captured) {
    let out = Captured::default();
    let writer = out.clone();
    let (dispatch, telemetry) =
        Telemetry::build(&config(log_format), level, move || writer.clone()).unwrap();
    (dispatch, telemetry, out)
}

/// What `f` logs in each format.
fn in_both_formats(level: &str, f: impl Fn()) -> [String; 2] {
    [LogFormat::Json, LogFormat::Pretty].map(|format| {
        let (dispatch, _telemetry, out) = capture(format, level);
        with_default(&dispatch, &f);
        out.text()
    })
}

#[derive(Debug, thiserror::Error)]
#[error("request failed")]
struct Outer(#[source] Inner);

#[derive(Debug, thiserror::Error)]
#[error("upstream said: {0}")]
struct Inner(String);

#[derive(Debug)]
#[allow(dead_code)]
struct Login {
    email: &'static str,
    password: &'static str,
    nested: Option<Vec<(&'static str, String)>>,
}

/// T-PRIV-01, for this crate: real subscriber output, both formats, every way to log a value.
#[test]
fn no_planted_secret_reaches_the_log() {
    for out in in_both_formats("trace", || {
        let login = Login {
            email: "a@x.test",
            password: "SENTINEL, \"pass\" phrase",
            nested: Some(vec![(
                "cookie",
                format!("a=b; __Host-manthan_refresh={OPAQUE}"),
            )]),
        };
        let outer = tracing::info_span!(
            "outer",
            token = "SENTINEL",
            api_key = %"mk_live_SENTINEL",
            login = ?login,
            later = Empty,
            invite_code = Empty,
        );
        outer.record("later", format!("Bearer {JWT}"));
        outer.record("invite_code", "SENTINEL");
        let _outer = outer.enter();
        let _inner =
            tracing::debug_span!("inner", url = "/x?code=SENTINEL", password = 1_234_567).entered();

        tracing::info!("marker: key mk_live_SENTINEL, jwt {JWT}, invite mki_SENTINEL");
        tracing::info!(password = "SENTINEL", secret = ?Some("SENTINEL"), "marker");
        tracing::info!(access_token = %JWT, refreshed = OPAQUE, "marker");
        tracing::info!(?login, "marker");
        tracing::info!(headers = ?[("authorization", "Basic SENTINEL"), ("cookie", "SENTINEL")], "marker");
        tracing::info!(
            link = "https://manthan.test/ui/reset-password#token=SENTINEL",
            "marker"
        );
        tracing::info!(smtp = ?Secret::new("SENTINEL"), "marker");
        let error = Outer(Inner(format!(
            r#"{{"refresh_token":"SENTINEL","k":"{OPAQUE}"}}"#
        )));
        tracing::error!(error = &error as &dyn std::error::Error, "marker");
        tracing::error!(%error, source = ?error, "marker");
        tracing::warn!(prompt = "SENTINEL", completion = "SENTINEL", "marker");
        tracing::warn!(body = r#"{"messages":[{"content":"SENTINEL"}]}"#, "marker");
        tracing::warn!("marker: {:?}", r#"{"messages":[{"content":"SENTINEL"}]}"#);
    }) {
        assert!(!out.contains("SENTINEL"), "{out}");
        assert!(!out.contains("1234567"), "{out}");
        assert_eq!(out.matches("marker").count(), 12, "{out}");
        assert!(
            out.contains("a@x.test") && out.contains("request failed: upstream said"),
            "{out}"
        );
    }
}

/// T-PRIV-01: the log can show prompts, but only through the gated calls.
#[test]
fn prompts_are_logged_only_when_the_flag_is_on() {
    let id = RequestId::new_v7();
    for out in in_both_formats("debug", || {
        log_prompt(false, &id, "OFF_PROMPT");
        log_completion(false, &id, "OFF_COMPLETION");
        tracing::debug!(prompt = "OTHER_PROMPT", "not through the gate");
        log_prompt(true, &id, "ON_PROMPT with mk_live_SENTINEL");
        log_completion(true, &id, "ON_COMPLETION");
    }) {
        for hidden in ["OFF_", "OTHER_PROMPT", "SENTINEL"] {
            assert!(!out.contains(hidden), "{out}");
        }
        assert!(out.contains("ON_PROMPT with"), "{out}");
        assert!(out.contains("ON_COMPLETION"), "{out}");
        assert!(out.contains(&id.to_string()), "{out}");
    }
    for out in in_both_formats("info", || log_prompt(true, &id, "ON_PROMPT")) {
        assert_eq!(out, "", "prompts are debug level");
    }
}

/// T-AUTH-07, at the subscriber: what an HTTP layer logs about these requests. The same must be
/// checked against the real server once 1.F has routes.
#[test]
fn logs_redact_query_tokens_on_ui_routes() {
    let targets = [
        "/ui/reset-password?token=SENTINEL_RESET_TOKEN",
        "/ui/signup?invite=mki_SENTINEL",
    ];
    for out in in_both_formats("debug", || {
        for target in targets {
            let _span = request_span(&RequestId::new_v7(), "GET", target).entered();
            tracing::debug!("started");
            // What a careless layer or handler could add.
            let referer = format!("https://manthan.test{target}");
            tracing::debug!(uri = target, %referer, "GET {target} HTTP/1.1");
            tracing::debug!(query = target.split_once('?').unwrap().1, "parsed");
        }
    }) {
        assert!(!out.contains("SENTINEL"), "{out}");
        assert_eq!(out.matches("started").count(), 2, "{out}");
        assert!(
            out.contains("/ui/reset-password") && out.contains("/ui/signup"),
            "{out}"
        );
    }
}

/// T-PRIV-05.
#[test]
fn log_level_override_clamps_dependency_targets() {
    macro_rules! at_every_level {
        ($($target:literal),+) => {$(
            tracing::trace!(target: $target, concat!("trace ", $target, ";"));
            tracing::debug!(target: $target, concat!("debug ", $target, ";"));
            tracing::info!(target: $target, concat!("info ", $target, ";"));
        )+};
    }
    let emit = || {
        let _span = tracing::info_span!("request").entered();
        at_every_level!(
            "hyper",
            "hyper::proto::h1",
            "hyper_util::client",
            "h2::codec",
            "reqwest::connect",
            "rustls::conn",
            "sqlx::query",
            "tower_http::trace",
            "manthan_router::queue"
        );
    };
    for level in [
        "trace",
        "hyper=trace,h2::codec=trace,sqlx=debug,trace",
        "[request]=trace",
    ] {
        // Both as the first level and as a live override.
        let (dispatch, telemetry, out) = capture(LogFormat::Json, level);
        with_default(&dispatch, emit);
        telemetry.set_log_level("error").unwrap();
        with_default(&dispatch, emit);
        telemetry.set_log_level(level).unwrap();
        with_default(&dispatch, emit);

        let messages: Vec<String> = out
            .json()
            .iter()
            .map(|line| line["message"].as_str().unwrap().to_owned())
            .collect();
        let verbose: Vec<_> = messages.iter().filter(|m| !m.starts_with("info")).collect();
        assert_eq!(
            verbose,
            [
                "trace manthan_router::queue;",
                "debug manthan_router::queue;",
                "trace manthan_router::queue;",
                "debug manthan_router::queue;"
            ],
            "{level}"
        );
        assert_eq!(messages.len(), 4 + 2 * 9, "info stays: {level}");
    }
}

#[test]
fn log_level_changes_live_and_bad_filters_change_nothing() {
    let (dispatch, telemetry, out) = capture(LogFormat::Json, "info");
    let emit = |n: u32| with_default(&dispatch, || tracing::debug!(n, "debug"));
    emit(1);
    telemetry
        .set_log_level("info,manthan_telemetry=debug")
        .unwrap();
    emit(2);
    let error = telemetry.set_log_level("info,manthan=verbose").unwrap_err();
    assert!(matches!(error, TelemetryError::Filter(_)), "{error}");
    emit(3);
    telemetry.set_log_level("warn").unwrap();
    emit(4);
    let seen: Vec<_> = out
        .json()
        .iter()
        .map(|l| l["fields"]["n"].clone())
        .collect();
    assert_eq!(seen, [2, 3]);
    assert!(Telemetry::build(&config(LogFormat::Json), "a=b=c", io::sink).is_err());
}

#[test]
fn json_lines_carry_level_target_fields_and_spans() {
    let (dispatch, _telemetry, out) = capture(LogFormat::Json, "info");
    with_default(&dispatch, || {
        let _a = tracing::info_span!("a", x = 1, y = Empty).entered();
        let b = tracing::info_span!("b");
        b.in_scope(|| tracing::warn!(ok = true, ratio = 0.5, "two\nlines"));
    });
    let mut line = out.json().remove(0);
    let time = line.as_object_mut().unwrap().remove("timestamp").unwrap();
    assert!(time.as_str().unwrap().ends_with('Z'), "{time}");
    assert_eq!(
        line,
        serde_json::json!({
            "level": "WARN",
            "target": "manthan_telemetry::telemetry::tests",
            "message": "two\nlines",
            "fields": {"ok": true, "ratio": 0.5},
            "spans": [{"name": "a", "x": 1}, {"name": "b"}],
        })
    );
}

/// The `log` bridge puts the origin of a record into fields.
#[test]
fn log_crate_records_keep_their_target() {
    let (dispatch, _telemetry, out) = capture(LogFormat::Json, "info");
    with_default(&dispatch, || {
        tracing::info!(
            log.target = "lettre::smtp",
            log.line = 7,
            log.file = "f",
            "sent"
        );
    });
    let line = &out.json()[0];
    assert_eq!(line["target"], "lettre::smtp");
    assert_eq!(line["fields"], serde_json::json!({}));
}

#[test]
fn pretty_lines_cannot_be_forged() {
    let (dispatch, _telemetry, out) = capture(LogFormat::Pretty, "info");
    with_default(&dispatch, || {
        let _a = tracing::info_span!("a", x = "1\n2").entered();
        tracing::info!(agent = "x\r\n2026 ERROR forged\x1b[2J\u{202e}", "hello");
    });
    let text = out.text();
    assert_eq!(text.lines().count(), 1, "{text}");
    assert!(
        text.ends_with(
            "tests: hello agent=x\\r\\n2026 ERROR forged\\u{1b}[2J\\u{202e} in a{x=1\\n2}\n"
        ),
        "{text}"
    );
}

#[test]
fn auto_format_follows_the_terminal() {
    assert_eq!(format(LogFormat::Auto, false), Format::Json);
    assert_eq!(
        format(LogFormat::Auto, true),
        Format::Pretty { colour: true }
    );
    assert_eq!(format(LogFormat::Json, true), Format::Json);
    assert_eq!(
        format(LogFormat::Pretty, false),
        Format::Pretty { colour: false }
    );
}

// --- trace export --------------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
struct InMemory(Arc<Mutex<Vec<SpanData>>>);

impl SpanExporter for InMemory {
    fn export(&self, batch: Vec<SpanData>) -> impl Future<Output = OTelSdkResult> + Send {
        self.0.lock().unwrap().extend(batch);
        std::future::ready(Ok(()))
    }
}

fn request_with_secrets() {
    let span = request_span(
        &RequestId::new_v7(),
        "POST",
        "/v1/chat/completions?x=SENTINEL",
    );
    let _span = span.entered();
    log_prompt(true, &RequestId::new_v7(), "SENTINEL");
    let _inner = tracing::info_span!(
        "generate",
        model = "tiny",
        prompt = "SENTINEL",
        request = r#"{"messages":[{"content":"SENTINEL"}]}"#,
        api_key = "SENTINEL",
        note = "mk_live_SENTINEL",
    )
    .entered();
    let error = Outer(Inner("prompt: SENTINEL".to_owned()));
    tracing::error!(
        error = &error as &dyn std::error::Error,
        "failed with token=SENTINEL"
    );
}

/// T-PRIV-03, also with `privacy.log_prompts` on: prompts go to the log, never to a collector.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn spans_have_no_prompt_attributes() {
    let exporter = InMemory::default();
    let provider = otlp::with_exporter(exporter.clone(), tokio::runtime::Handle::current(), "test");
    let config = config(LogFormat::Json);
    let (dispatch, telemetry) =
        Telemetry::assemble(&config, "trace", io::sink, Some(provider)).unwrap();
    with_default(&dispatch, request_with_secrets);
    telemetry.shutdown(Duration::from_secs(5)).await;

    let spans = exporter.0.lock().unwrap();
    let names: Vec<_> = spans.iter().map(|s| s.name.as_ref()).collect();
    assert_eq!(names, ["generate", "request"]);
    let all = format!("{spans:?}");
    assert!(!all.contains("SENTINEL"), "{all}");
    for kept in ["/v1/chat/completions", "tiny", "request failed", "req_"] {
        assert!(all.contains(kept), "{kept} is missing: {all}");
    }
}

/// Accepts one connection on loopback and returns what arrives until `enough`.
fn fake_collector(
    reply: &'static [u8],
    enough: fn(&[u8]) -> bool,
) -> (SocketAddr, std::thread::JoinHandle<Vec<u8>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let thread = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let (mut seen, mut buffer) = (Vec::new(), [0; 4096]);
        while !enough(&seen) {
            match stream.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(n) => seen.extend_from_slice(&buffer[..n]),
            }
        }
        let _ = stream.write_all(reply);
        seen
    });
    (address, thread)
}

/// Both spans are in the request.
fn has_spans(seen: &[u8]) -> bool {
    let seen = String::from_utf8_lossy(seen);
    seen.contains("generate") && seen.contains("/v1/chat/completions")
}

async fn exported(protocol: OtlpProtocol, reply: &'static [u8]) -> String {
    let (address, collector) = fake_collector(reply, has_spans);
    let mut config = config(LogFormat::Json);
    config.service_name = "manthan-under-test".to_owned();
    config.otlp = OtlpConfig {
        endpoint: format!("http://{address}"),
        protocol,
    };
    let (dispatch, telemetry) = Telemetry::build(&config, "trace", io::sink).unwrap();
    with_default(&dispatch, request_with_secrets);
    telemetry.shutdown(Duration::from_secs(5)).await;
    String::from_utf8_lossy(&collector.join().unwrap()).into_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn otlp_http_sends_clean_spans_to_the_configured_collector() {
    let reply = b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
    let seen = exported(OtlpProtocol::Http, reply).await;
    assert!(seen.starts_with("POST /v1/traces HTTP/1.1"), "{seen}");
    assert!(
        has_spans(seen.as_bytes()) && seen.contains("manthan-under-test"),
        "{seen}"
    );
    assert!(!seen.contains("SENTINEL"), "{seen}");
}

/// The collector speaks no HTTP/2, it only records the frames; protobuf strings are plain bytes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn otlp_grpc_sends_clean_spans_to_the_configured_collector() {
    let seen = exported(OtlpProtocol::Grpc, b"").await;
    assert!(seen.starts_with("PRI * HTTP/2.0"), "{seen}");
    assert!(
        has_spans(seen.as_bytes()) && seen.contains("manthan-under-test"),
        "{seen}"
    );
    assert!(!seen.contains("SENTINEL"), "{seen}");
}

/// ADR-0016: no collector by default. Without a provider there is no exporter and no client.
#[test]
fn otlp_is_off_without_an_endpoint() {
    let defaults = TelemetryConfig::default();
    assert_eq!(defaults.otlp.endpoint, "");
    for endpoint in ["", "  "] {
        for protocol in [OtlpProtocol::Grpc, OtlpProtocol::Http] {
            let otlp = OtlpConfig {
                endpoint: endpoint.to_owned(),
                protocol,
            };
            assert!(otlp::provider(&otlp, "x").unwrap().is_none());
        }
    }
    // Set, but outside a runtime: an error, not a panic.
    let otlp = OtlpConfig {
        endpoint: "http://127.0.0.1:1".to_owned(),
        ..OtlpConfig::default()
    };
    assert!(matches!(
        otlp::provider(&otlp, "x"),
        Err(TelemetryError::NoRuntime)
    ));
}

/// Request 60: an `https://` collector is accepted over both protocols (rustls with aws-lc and the
/// system's roots for gRPC). The channel connects lazily, so no collector is needed here.
#[tokio::test]
async fn otlp_accepts_https_endpoints() {
    for protocol in [OtlpProtocol::Grpc, OtlpProtocol::Http] {
        let otlp = OtlpConfig {
            endpoint: "https://127.0.0.1:1".to_owned(),
            protocol,
        };
        let provider = otlp::provider(&otlp, "x");
        assert!(
            matches!(provider, Ok(Some(_))),
            "{protocol:?}: {provider:?}"
        );
    }
}

/// A collector that is down costs neither the request nor a hanging shutdown.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreachable_collector_does_not_hang_shutdown() {
    let address = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap()
    };
    let mut config = config(LogFormat::Json);
    config.otlp.endpoint = format!("http://user:SENTINEL@{address}");
    let out = Captured::default();
    let writer = out.clone();
    let (dispatch, telemetry) = Telemetry::build(&config, "trace", move || writer.clone()).unwrap();
    let _guard = set_default(&dispatch);
    request_with_secrets();
    let start = Instant::now();
    telemetry.shutdown(Duration::from_secs(2)).await;
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "{:?}",
        start.elapsed()
    );
    let text = out.text();
    assert!(!text.contains("user:"), "{text}");
}
