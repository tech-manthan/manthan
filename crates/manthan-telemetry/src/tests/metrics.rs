use std::collections::BTreeMap;

use manthan_db::UsageEndpoint;
use manthan_protocol::ids::RequestId;
use manthan_protocol::manthan::Priority;
use manthan_protocol::time::UnixMillis;
use pretty_assertions::assert_eq;
use uuid::Uuid;

use super::*;

/// A finished chat request: 12 tokens in, 34 out.
pub(crate) fn event(model: &str, status: UsageStatus, code: Option<ErrorCode>) -> NewUsageEvent {
    NewUsageEvent {
        org_id: None,
        team_id: None,
        id: Uuid::now_v7(),
        request_id: RequestId::new_v7(),
        user_id: Uuid::now_v7(),
        api_key_id: None,
        model_id: None,
        model_name: model.to_owned(),
        requested_model: "evil\"} 1\nuser@x.test".to_owned(),
        endpoint: UsageEndpoint::Chat,
        stream: true,
        priority: Priority::Interactive,
        status,
        error_code: code,
        prompt_tokens: 12,
        completion_tokens: 34,
        cached_tokens: 0,
        queue_ms: 40,
        ttft_ms: Some(250),
        duration_ms: 2000,
        created_at: UnixMillis(0),
    }
}

fn metrics() -> Metrics {
    let metrics = Metrics::new(["/v1/models", "/admin/users/{user_id}"]);
    metrics.set_models(["tiny"]);
    metrics
}

#[track_caller]
fn shows(metrics: &Metrics, lines: &[&str]) {
    let text = metrics.render();
    for line in lines {
        assert!(
            text.lines().any(|l| l == *line),
            "{line:?} is not in:\n{text}"
        );
    }
}

/// What `manthan-router` and `manthan-backends` emit themselves.
fn other_crates(metrics: &Metrics, wait: f64) {
    ::metrics::with_local_recorder(&metrics.registry.0, || {
        ::metrics::gauge!("manthan_queue_depth", "model" => "tiny").set(3);
        ::metrics::histogram!(
            "manthan_queue_wait_seconds", "model" => "tiny", "priority" => "agent"
        )
        .record(wait);
        ::metrics::histogram!("manthan_cancel_seconds", "model" => "tiny").record(0.02);
        // manthan-auth's outbox.
        ::metrics::counter!("manthan_mail_sent_total").increment(1);
        ::metrics::counter!("manthan_mail_failed_total", "reason" => "auth").increment(1);
        // manthan-auth's sign-in, sign-up and CAPTCHA counters.
        ::metrics::counter!(
            "manthan_login_failures_total", "method" => "password", "reason" => "invalid_credentials"
        )
        .increment(1);
        ::metrics::counter!("manthan_signups_total", "method" => "open").increment(1);
        ::metrics::counter!("manthan_captcha_checks_total", "result" => "failed").increment(1);
    });
}

/// Every metric once, with input a client controls wherever one could get in.
fn everything(metrics: &Metrics) {
    const HOSTILE: &str = "user@x.test";
    metrics.http_request(HOSTILE, HOSTILE, 9999, Duration::ZERO);
    metrics.http_request("GET", "/v1/models", 200, Duration::ZERO);
    metrics.rate_limited(ErrorCode::TooManyAttempts);
    metrics.auth_failure(ErrorCode::InvalidApiKey);
    metrics.audit_failure();
    metrics.set_usage_dropped(1);
    metrics.set_ready("database", true);
    metrics.worker_auth_failure("invalid");
    metrics.usage(&event(
        HOSTILE,
        UsageStatus::Rejected,
        Some(ErrorCode::QueueFull),
    ));
    metrics.usage(&event("tiny", UsageStatus::Ok, None));
    other_crates(metrics, 1.0);
    for model in [HOSTILE, "tiny"] {
        let model = metrics.model(model);
        let mut stream = model.stream();
        stream.chunk();
        stream.chunk();
        model.disconnected(DisconnectPhase::Queued);
        model.set_state(ModelState::Ready);
        model.restarted();
        model.loaded_after(Duration::ZERO);
    }
}

/// `name{a="x",b="y"} 1` → name, labels.
fn parse(line: &str) -> (&str, BTreeMap<&str, &str>) {
    let Some((name, rest)) = line.split_once('{') else {
        return (line.split(' ').next().unwrap(), BTreeMap::new());
    };
    let (labels, _) = rest.rsplit_once('}').unwrap();
    let labels = labels.split(',').map(|label| {
        let (key, value) = label.split_once('=').unwrap();
        (key, value.trim_matches('"'))
    });
    (name, labels.collect())
}

/// T-EXPO-01.
#[test]
fn metrics_have_no_user_identifying_labels() {
    let metrics = metrics();
    everything(&metrics);
    let text = metrics.render();
    let allowed = [
        "model", "route", "method", "status", "endpoint", "code", "state", "phase", "priority",
        "reason", "le", "check", "version", "result",
    ];
    let mut names = BTreeSet::new();
    for line in text
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        let (name, labels) = parse(line);
        names.insert(name);
        for (label, value) in labels {
            assert!(allowed.contains(&label), "label {label} in {line}");
            if label == "model" {
                assert!(["tiny", "other", "none"].contains(&value), "{line}");
            }
        }
    }
    for hidden in ["x.test", "evil"] {
        assert!(!text.contains(hidden), "{text}");
    }
    // The check above saw every metric there is, and every metric has a help text.
    let declared = (HISTOGRAMS.iter().map(|h| h.0))
        .chain(COUNTERS.iter().map(|c| c.0))
        .chain(GAUGES.iter().map(|g| g.0));
    for name in declared {
        assert!(
            names.iter().any(|n| n.starts_with(name)),
            "{name} was not exercised"
        );
        assert!(
            text.contains(&format!("# HELP {name} ")),
            "{name} has no help"
        );
    }
    for name in names {
        let base = ["_bucket", "_sum", "_count"]
            .iter()
            .find_map(|s| name.strip_suffix(s))
            .unwrap_or(name);
        assert!(
            text.contains(&format!("# HELP {base} ")),
            "{name} is not declared"
        );
    }
}

#[test]
fn client_names_cannot_grow_the_series() {
    let metrics = metrics();
    let count = |m: &Metrics| m.render().lines().count();
    metrics.http_request("X", "/nope", 404, Duration::ZERO);
    metrics.usage(&event("nope", UsageStatus::Error, None));
    let before = count(&metrics);
    for n in 0..500 {
        metrics.http_request(&format!("M{n}"), &format!("/p/{n}"), 404, Duration::ZERO);
        metrics.usage(&event(&format!("m{n}"), UsageStatus::Error, None));
    }
    assert_eq!(count(&metrics), before);
    shows(
        &metrics,
        &[r#"manthan_http_requests_total{method="other",route="other",status="404"} 501"#],
    );

    metrics.set_models((0..MAX_MODELS + 10).map(|n| format!("m{n}")));
    assert_eq!(metrics.model("m0").name(), "m0");
    assert_eq!(metrics.model(&format!("m{MAX_MODELS}")).name(), OTHER);
}

#[test]
fn usage_events_feed_the_model_metrics() {
    let metrics = metrics();
    metrics.usage(&event("tiny", UsageStatus::Ok, None));
    metrics.usage(&event("tiny", UsageStatus::Ok, None));
    let rejected = NewUsageEvent {
        prompt_tokens: 0,
        completion_tokens: 0,
        ttft_ms: None,
        ..event("tiny", UsageStatus::Rejected, Some(ErrorCode::QueueFull))
    };
    metrics.usage(&rejected);
    metrics.usage(&event(
        "tiny",
        UsageStatus::Error,
        Some(ErrorCode::QueueTimeout),
    ));
    shows(
        &metrics,
        &[
            r#"manthan_requests_total{model="tiny",endpoint="chat",status="ok"} 2"#,
            r#"manthan_requests_total{model="tiny",endpoint="chat",status="rejected"} 1"#,
            r#"manthan_tokens_in_total{model="tiny"} 36"#,
            r#"manthan_tokens_out_total{model="tiny"} 102"#,
            r#"manthan_ttft_seconds_count{model="tiny"} 3"#,
            r#"manthan_ttft_seconds_sum{model="tiny"} 0.75"#,
            r#"manthan_ttft_seconds_bucket{model="tiny",le="0.1"} 0"#,
            r#"manthan_ttft_seconds_bucket{model="tiny",le="0.25"} 3"#,
            r#"manthan_request_duration_seconds_sum{model="tiny"} 6"#,
            r#"manthan_rate_limited_total{model="tiny",code="queue_full"} 1"#,
        ],
    );
    assert!(
        !metrics.render().contains("queue_timeout"),
        "504 is not a 429"
    );
}

#[test]
fn streams_count_while_open_and_time_their_chunks() {
    let metrics = metrics();
    let model = metrics.model("tiny");
    let (mut a, b) = (model.stream(), model.stream());
    let start = Instant::now();
    for ms in [100, 120, 170] {
        a.chunk_at(start + Duration::from_millis(ms));
    }
    shows(
        &metrics,
        &[
            r#"manthan_active_streams{model="tiny"} 2"#,
            r#"manthan_inter_token_seconds_count{model="tiny"} 2"#,
            r#"manthan_inter_token_seconds_bucket{model="tiny",le="0.03"} 1"#,
            r#"manthan_inter_token_seconds_bucket{model="tiny",le="0.075"} 2"#,
        ],
    );
    drop((a, b));
    shows(&metrics, &[r#"manthan_active_streams{model="tiny"} 0"#]);
}

#[test]
fn backend_state_and_disconnects() {
    let metrics = metrics();
    let model = metrics.model("tiny");
    model.set_state(ModelState::Loading);
    model.disconnected(DisconnectPhase::Running);
    model.disconnected(DisconnectPhase::Queued);
    model.restarted();
    // Read at scrape time, and a collector may use everything, even add another.
    metrics.on_render(|m| {
        m.model("tiny").set_state(ModelState::Ready);
        m.on_render(|_| {});
    });
    shows(
        &metrics,
        &[
            r#"manthan_backend_up{model="tiny"} 1"#,
            r#"manthan_backend_state{model="tiny",state="loading"} 0"#,
            r#"manthan_backend_state{model="tiny",state="ready"} 1"#,
            r#"manthan_stream_disconnects_total{model="tiny",phase="running"} 1"#,
            r#"manthan_stream_disconnects_total{model="tiny",phase="queued"} 1"#,
            r#"manthan_backend_restarts_total{model="tiny"} 1"#,
        ],
    );
}

#[test]
fn removed_models_go_quiet_and_kept_ones_keep_counting() {
    let metrics = metrics();
    metrics.set_models(["tiny", "big"]);
    metrics.usage(&event("tiny", UsageStatus::Ok, None));
    metrics.model("big").set_state(ModelState::Ready);
    metrics.set_models(["tiny"]);
    metrics.usage(&event("tiny", UsageStatus::Ok, None));
    shows(
        &metrics,
        &[
            r#"manthan_backend_up{model="big"} 0"#,
            r#"manthan_tokens_in_total{model="tiny"} 24"#,
        ],
    );
    assert_eq!(metrics.model("big").name(), OTHER);
}

#[test]
fn metrics_of_other_crates_are_described_and_waits_up_to_an_hour_have_buckets() {
    let metrics = metrics();
    other_crates(&metrics, 3599.0);
    // A usage event must not count the wait again.
    metrics.usage(&event("tiny", UsageStatus::Ok, None));
    shows(
        &metrics,
        &[
            "# TYPE manthan_queue_wait_seconds histogram",
            r#"manthan_queue_depth{model="tiny"} 3"#,
            r#"manthan_queue_wait_seconds_bucket{model="tiny",priority="agent",le="1800"} 0"#,
            r#"manthan_queue_wait_seconds_bucket{model="tiny",priority="agent",le="3600"} 1"#,
            r#"manthan_cancel_seconds_bucket{model="tiny",le="0.025"} 1"#,
        ],
    );
    let text = metrics.render();
    let series = |l: &&str| l.starts_with("manthan_queue_wait_seconds_count");
    assert_eq!(text.lines().filter(series).count(), 1, "{text}");
}

#[test]
fn build_info_start_time_and_readiness_are_shown() {
    let metrics = metrics();
    metrics.set_ready("database", true);
    metrics.set_ready("models", false);
    shows(
        &metrics,
        &[
            &format!(r#"manthan_build_info{{version="{VERSION}"}} 1"#),
            r#"manthan_ready{check="database"} 1"#,
            r#"manthan_ready{check="models"} 0"#,
        ],
    );
    let text = metrics.render();
    let start = text
        .lines()
        .find_map(|l| l.strip_prefix("manthan_process_start_time_seconds "))
        .expect("a start time");
    let start: f64 = start.parse().unwrap();
    // Some time after 2024 and not in the future.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64();
    assert!(start > 1.7e9 && start <= now, "{start}");
    metrics.set_ready("models", true);
    shows(&metrics, &[r#"manthan_ready{check="models"} 1"#]);
}

#[test]
fn refused_worker_calls_are_counted_by_reason() {
    let metrics = metrics();
    metrics.worker_auth_failure("invalid");
    metrics.worker_auth_failure("invalid");
    metrics.worker_auth_failure("network");
    shows(
        &metrics,
        &[
            r#"manthan_worker_auth_failures_total{reason="invalid"} 2"#,
            r#"manthan_worker_auth_failures_total{reason="network"} 1"#,
        ],
    );
}
