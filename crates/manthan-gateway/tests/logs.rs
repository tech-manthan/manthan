//! What reaches the log (its own test binary: the thread-local log capture must not share a
//! process with tests that log without it, as tracing caches callsite interest per process): generic 500s with the cause under the request id, no proxy secret, no
//! query tokens (T-EXPO-04, T-LOCAL-03, GAP-08).

use std::io;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use http::StatusCode;
use manthan_config::{ClientIpHeader, LogFormat, Secret, TelemetryConfig};
use manthan_db::{NewPlan, PlanPatch, PlanRepo, PlanRow, RepoError};
use manthan_gateway::client_ip::ClientIpRule;
use manthan_protocol::time::UnixMillis;
use manthan_telemetry::Telemetry;
use uuid::Uuid;

#[path = "gateway/common.rs"]
mod common;

use common::*;

/// Captured log output.
#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl io::Write for Captured {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Captured {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

/// JSON logs at `debug` into a buffer, for this thread (current-thread runtime).
fn capture() -> (Captured, tracing::dispatcher::DefaultGuard) {
    let out = Captured::default();
    let writer = out.clone();
    let config = TelemetryConfig {
        log_format: LogFormat::Json,
        ..TelemetryConfig::default()
    };
    let (dispatch, _telemetry) =
        Telemetry::build(&config, "debug", move || writer.clone()).unwrap();
    (out, tracing::dispatcher::set_default(&dispatch))
}

const SQL: &str = "SELECT secret_column FROM plans WHERE x = 'SENTINEL_SQL': syntax error";

/// A plan repository whose list fails like a broken query.
struct BrokenPlans;

#[async_trait]
impl PlanRepo for BrokenPlans {
    async fn list(&self) -> Result<Vec<PlanRow>, RepoError> {
        Err(RepoError::Database(SQL.to_owned()))
    }
    async fn get(&self, _: Uuid) -> Result<PlanRow, RepoError> {
        Err(RepoError::NotFound)
    }
    async fn get_by_name(&self, _: &str) -> Result<PlanRow, RepoError> {
        Err(RepoError::NotFound)
    }
    async fn create(&self, _: NewPlan) -> Result<PlanRow, RepoError> {
        Err(RepoError::NotFound)
    }
    async fn update(&self, _: Uuid, _: PlanPatch, _: UnixMillis) -> Result<PlanRow, RepoError> {
        Err(RepoError::NotFound)
    }
    async fn count_users(&self, _: Uuid) -> Result<u64, RepoError> {
        Ok(0)
    }
    async fn soft_delete(&self, _: Uuid, _: UnixMillis) -> Result<(), RepoError> {
        Err(RepoError::NotFound)
    }
}

/// T-EXPO-04: a repository SQL error → 500 `internal_error` with the generic text and the
/// request id; the SQL appears only in the log, under that request id.
#[tokio::test]
async fn internal_error_message_is_generic_with_request_id() {
    let (logs, _guard) = capture();
    let mut app = app();
    app.state.repos.plans = Arc::new(BrokenPlans);
    let response = send(&app.state, get("/admin/plans", Some(ADMIN))).await;
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let id = response.headers()["x-request-id"]
        .to_str()
        .unwrap()
        .to_owned();
    let body = json(response).await;
    assert_eq!(body["error"]["code"], "internal_error");
    let message = body["error"]["message"].as_str().unwrap();
    assert!(message.starts_with("Internal error."), "{message}");
    assert!(
        message.contains(&id),
        "the message names the request id: {message}"
    );
    assert!(!body.to_string().contains("SENTINEL_SQL"), "{body}");

    let text = logs.text();
    let line = text
        .lines()
        .find(|l| l.contains("SENTINEL_SQL"))
        .unwrap_or_else(|| panic!("the cause is logged: {text}"));
    assert!(line.contains(&id), "under the request id: {line}");
}

/// R4-5: the proxy secret never reaches the log, right or wrong.
#[tokio::test]
async fn proxy_secret_header_never_logged() {
    let (logs, _guard) = capture();
    let mut app = app();
    let mut config = (*app.state.config).clone();
    config.server.client_ip_header = ClientIpHeader::XForwardedFor;
    let secret = Secret::new("SENTINEL_PROXY_SECRET".to_owned());
    app.state.client_ip = Arc::new(ClientIpRule::new(&config, Some(secret)));
    for sent in ["SENTINEL_PROXY_SECRET", "SENTINEL_WRONG_SECRET"] {
        let mut request = get("/v1/models?x=1", Some(KEY));
        let headers = request.headers_mut();
        headers.insert("x-manthan-proxy-secret", sent.parse().unwrap());
        headers.insert("x-forwarded-for", "198.51.100.7".parse().unwrap());
        assert_eq!(send(&app.state, request).await.status(), StatusCode::OK);
        let bad = get("/v1/nope", None);
        let mut bad = bad;
        bad.headers_mut()
            .insert("x-manthan-proxy-secret", sent.parse().unwrap());
        send(&app.state, bad).await;
    }
    let text = logs.text();
    assert!(text.contains("request"), "requests are logged: {text}");
    assert!(!text.contains("SENTINEL"), "{text}");
}

/// GAP-08 (row 61d): query strings on SPA routes never reach the log.
#[tokio::test]
async fn logs_redact_query_tokens_on_ui_routes() {
    let (logs, _guard) = capture();
    let app = app();
    for uri in [
        "/ui/reset-password?token=SENTINEL_RESET_TOKEN",
        "/ui/signup?invite=mki_SENTINEL",
        "/ui/verify-email?token=SENTINEL_VERIFY",
        "/ui/device?user_code=SENTINEL-CODE",
    ] {
        let response = send(&app.state, get(uri, None)).await;
        assert_eq!(response.status(), StatusCode::OK, "{uri}");
    }
    let text = logs.text();
    assert!(
        text.contains("/ui/reset-password"),
        "the path is logged: {text}"
    );
    assert!(!text.contains("SENTINEL"), "{text}");
}

/// M2: an error in the middle of a stream names the request id, and what the stream task logs
/// carries it too (the task keeps the request's task-local and span).
#[tokio::test]
async fn mid_stream_error_event_and_log_carry_the_request_id() {
    use manthan_backends::BackendError;
    use manthan_backends::testing::{MockBehaviour, MockFailure};
    let (logs, _guard) = capture();
    let mut app = app();
    let spy = Spy::new(MockBehaviour {
        failure: Some(MockFailure {
            after_tokens: 2,
            error: BackendError::Upstream {
                status: 500,
                message: "SENTINEL_MID_STREAM".to_owned(),
            },
        }),
        ..MockBehaviour::default()
    });
    with_spy(&mut app, &spy);
    let body = chat_body(serde_json::json!({"stream": true}));
    let response = send(
        &app.state,
        json_req("POST", "/v1/chat/completions", Some(KEY), &body),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let id = response.headers()["x-request-id"]
        .to_str()
        .unwrap()
        .to_owned();
    let stream = text(response).await;
    let event = stream
        .lines()
        .find(|l| l.contains("backend_error"))
        .unwrap_or_else(|| panic!("an error event: {stream}"));
    assert!(event.contains(&format!("(request id: {id})")), "{event}");
    let text = logs.text();
    let line = text
        .lines()
        .find(|l| l.contains("SENTINEL_MID_STREAM"))
        .unwrap_or_else(|| panic!("the cause is logged: {text}"));
    assert!(line.contains(&id), "under the request id: {line}");
}

/// An audit sink that fails its first `failures` writes.
struct FlakyAudit {
    failures: std::sync::atomic::AtomicU32,
    rows: Mutex<Vec<&'static str>>,
}

#[async_trait]
impl manthan_telemetry::AuditSink for FlakyAudit {
    async fn record(&self, event: manthan_telemetry::AuditEvent) -> Result<(), RepoError> {
        let left = self.failures.load(std::sync::atomic::Ordering::SeqCst);
        if left > 0 {
            self.failures
                .store(left - 1, std::sync::atomic::Ordering::SeqCst);
            return Err(RepoError::Database("audit down".to_owned()));
        }
        self.rows.lock().unwrap().push(event.action);
        Ok(())
    }
}

/// L10: an action that is not a repository write (here an unload) cannot share a transaction
/// with its entry. Once it is done, an audit failure neither fails the request (the client would
/// repeat it) nor loses the entry silently: one retry, then the error log.
#[tokio::test]
async fn audit_failure_after_an_action_is_retried_then_logged() {
    let (logs, _guard) = capture();
    for (failures, rows, lost) in [(1, 1, false), (2, 0, true)] {
        let mut app = app();
        let body = serde_json::json!({
            "name": "added", "backend": "mock", "capabilities": ["chat"],
            "ctx_size": 4096, "max_output_tokens": 512
        });
        let created = send(
            &app.state,
            json_req("POST", "/admin/models", Some(ADMIN), &body),
        )
        .await;
        assert_eq!(created.status(), StatusCode::CREATED);
        let id = serde_json::from_str::<serde_json::Value>(&text(created).await).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let sink = Arc::new(FlakyAudit {
            failures: std::sync::atomic::AtomicU32::new(failures),
            rows: Mutex::default(),
        });
        app.state.audit = sink.clone();
        let path = format!("/admin/models/{id}/unload");
        let request = json_req("POST", &path, Some(ADMIN), &serde_json::json!({}));
        let response = send(&app.state, request).await;
        let status = response.status();
        let answer = text(response).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{failures}: {answer}");
        assert_eq!(sink.rows.lock().unwrap().len(), rows, "{failures}");
        let text = logs.text();
        let lost_line = text.lines().find(|l| l.contains("audit entry lost"));
        assert_eq!(lost_line.is_some(), lost, "{text}");
        if let Some(line) = lost_line {
            assert!(
                line.contains("model.unload") && line.contains(&id),
                "{line}"
            );
        }
    }
}

/// Units of work whose audit insert fails, to show that the write goes with it (request 83).
struct AuditDown(Arc<dyn manthan_db::AtomicRepo>);

struct AuditDownWork(Box<dyn manthan_db::UnitOfWork>);

#[async_trait]
impl manthan_db::AtomicRepo for AuditDown {
    async fn begin(&self) -> Result<Box<dyn manthan_db::UnitOfWork>, RepoError> {
        Ok(Box::new(AuditDownWork(self.0.begin().await?)))
    }
}

#[async_trait]
impl manthan_db::UnitOfWork for AuditDownWork {
    async fn create_plan(&mut self, new: NewPlan) -> Result<PlanRow, RepoError> {
        self.0.create_plan(new).await
    }

    async fn update_plan(
        &mut self,
        id: Uuid,
        patch: PlanPatch,
        now: UnixMillis,
    ) -> Result<PlanRow, RepoError> {
        self.0.update_plan(id, patch, now).await
    }

    async fn delete_plan(&mut self, id: Uuid, now: UnixMillis) -> Result<(), RepoError> {
        self.0.delete_plan(id, now).await
    }

    async fn create_model(
        &mut self,
        new: manthan_db::NewModel,
    ) -> Result<manthan_db::ModelRow, RepoError> {
        self.0.create_model(new).await
    }

    async fn update_model(
        &mut self,
        id: Uuid,
        patch: manthan_db::ModelPatch,
        now: UnixMillis,
    ) -> Result<manthan_db::ModelRow, RepoError> {
        self.0.update_model(id, patch, now).await
    }

    async fn delete_model(&mut self, id: Uuid, now: UnixMillis) -> Result<(), RepoError> {
        self.0.delete_model(id, now).await
    }

    async fn set_alias(
        &mut self,
        alias: &str,
        model_id: Uuid,
        now: UnixMillis,
    ) -> Result<manthan_db::AliasRow, RepoError> {
        self.0.set_alias(alias, model_id, now).await
    }

    async fn delete_alias(&mut self, alias: &str) -> Result<(), RepoError> {
        self.0.delete_alias(alias).await
    }

    async fn set_override(
        &mut self,
        key: &str,
        value: &serde_json::Value,
        note: &str,
        by: Option<Uuid>,
        now: UnixMillis,
    ) -> Result<Option<serde_json::Value>, RepoError> {
        self.0.set_override(key, value, note, by, now).await
    }

    async fn clear_override(&mut self, key: &str) -> Result<Option<serde_json::Value>, RepoError> {
        self.0.clear_override(key).await
    }

    async fn create_rule(
        &mut self,
        new: manthan_db::NewFlagRule,
    ) -> Result<manthan_db::FlagRuleRow, RepoError> {
        self.0.create_rule(new).await
    }

    async fn update_rule(
        &mut self,
        id: Uuid,
        patch: manthan_db::FlagRulePatch,
        now: UnixMillis,
    ) -> Result<(manthan_db::FlagRuleRow, manthan_db::FlagRuleRow), RepoError> {
        self.0.update_rule(id, patch, now).await
    }

    async fn delete_rule(&mut self, id: Uuid) -> Result<manthan_db::FlagRuleRow, RepoError> {
        self.0.delete_rule(id).await
    }

    async fn anonymise_user(&mut self, id: Uuid, now: UnixMillis) -> Result<(), RepoError> {
        self.0.anonymise_user(id, now).await
    }

    async fn audit(&mut self, _row: manthan_db::NewAuditRow) -> Result<(), RepoError> {
        Err(RepoError::Database("audit down".to_owned()))
    }

    async fn commit(self: Box<Self>) -> Result<(), RepoError> {
        self.0.commit().await
    }
}

/// Request 83: an admin write and its audit row are one unit, so when the row cannot be
/// written the change is not made either, and the client gets the error (and may retry).
#[tokio::test]
async fn an_admin_write_whose_audit_row_fails_changes_nothing() {
    let (_logs, _guard) = capture();
    let mut app = app();
    let flags = app.state.repos.flags.clone();
    flags
        .set_override("auth.signup.mode", &"open".into(), "", None, UnixMillis(1))
        .await
        .unwrap();
    app.state.repos.atomic = Arc::new(AuditDown(app.state.repos.atomic.clone()));
    let request = req("DELETE", "/admin/flags/auth.signup.mode/override")
        .header("authorization", format!("Bearer {ADMIN}"))
        .body(axum::body::Body::empty())
        .unwrap();
    let response = send(&app.state, request).await;
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let rows = flags.overrides().await.unwrap().rows;
    assert_eq!(rows.len(), 1, "the override is still there");

    let body = serde_json::json!({
        "name": "added", "backend": "mock", "capabilities": ["chat"],
        "ctx_size": 4096, "max_output_tokens": 512
    });
    let created = send(
        &app.state,
        json_req("POST", "/admin/models", Some(ADMIN), &body),
    )
    .await;
    assert_eq!(created.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let models = app.state.repos.models.list(true).await.unwrap();
    assert_eq!(models.len(), 0, "no model without its entry");
}
