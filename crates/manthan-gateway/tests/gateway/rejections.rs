//! Refused requests are counted per minute, not stored one row each, and every total still
//! counts each of them.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use http::StatusCode;
use manthan_auth::testing::{session, user};
use manthan_db::{
    NewUsageEvent, NewUser, Page, PageReq, RejectionCount, RepoError, UsageEventRow, UsageQuery,
    UsageRepo, UsageWriterOptions,
};
use manthan_gateway::testing::TestApp;
use manthan_protocol::manthan::admin::UsageBucket;
use manthan_protocol::manthan::{Role, SignupSource, TokenTotals};
use manthan_protocol::time::{Clock as _, UnixMillis};
use manthan_router::AdmissionError;
use manthan_telemetry::DbUsageSink;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::common::*;

const CALLER: &str = "jwt-flooder";

/// The usage repository of the app, remembering what reached it.
struct Watched {
    inner: Arc<dyn UsageRepo>,
    events: Mutex<usize>,
    /// Ids of the `usage_rejections` rows written to.
    rows: Mutex<BTreeSet<Uuid>>,
}

#[async_trait]
impl UsageRepo for Watched {
    async fn insert_batch(&self, events: Vec<NewUsageEvent>) -> Result<(), RepoError> {
        *self.events.lock().unwrap() += events.len();
        self.inner.insert_batch(events).await
    }
    async fn add_rejections(&self, counts: Vec<RejectionCount>) -> Result<(), RepoError> {
        let ids = counts.iter().map(|c| c.bucket.id());
        self.rows.lock().unwrap().extend(ids);
        self.inner.add_rejections(counts).await
    }
    async fn tokens_since(&self, u: Uuid, s: UnixMillis) -> Result<TokenTotals, RepoError> {
        self.inner.tokens_since(u, s).await
    }
    async fn aggregate(&self, q: UsageQuery) -> Result<Vec<UsageBucket>, RepoError> {
        self.inner.aggregate(q).await
    }
    async fn events(&self, q: UsageQuery, p: PageReq) -> Result<Page<UsageEventRow>, RepoError> {
        self.inner.events(q, p).await
    }
    async fn totals_since(&self, s: UnixMillis) -> Result<(u64, u64), RepoError> {
        self.inner.totals_since(s).await
    }
    async fn delete_before(&self, b: UnixMillis) -> Result<u64, RepoError> {
        self.inner.delete_before(b).await
    }
}

/// The test app with the real usage writer on its in-memory database, a caller that exists
/// there, and a router that refuses every request with `queue_full`.
async fn flooded() -> (TestApp, Arc<Watched>, Arc<DbUsageSink>, Uuid) {
    let mut app = app();
    let watched = Arc::new(Watched {
        inner: app.state.repos.usage.clone(),
        events: Mutex::default(),
        rows: Mutex::default(),
    });
    app.state.repos.usage = watched.clone();
    let sink = Arc::new(DbUsageSink::spawn(
        &app.state.repos,
        UsageWriterOptions::default(),
        app.state.metrics.clone(),
    ));
    app.state.usage = sink.clone();
    let caller = user(Role::Member);
    let now = app.clock.now();
    let new = NewUser {
        id: caller.id,
        email: caller.email.clone(),
        email_normalized: caller.email.clone(),
        display_name: "Flooder".to_owned(),
        role: Role::Member,
        plan_id: caller.plan.plan_id,
        signup_source: SignupSource::Admin,
        invited_by: None,
        email_verified_at: Some(now),
        created_at: now,
    };
    app.state.repos.users.create(new, None, None).await.unwrap();
    app.auth.insert(CALLER, session(caller.clone(), now));
    app.router.refuse_with(Some(AdmissionError::QueueFull {
        retry_after: Duration::from_secs(1),
    }));
    (app, watched, sink, caller.id)
}

async fn refused(app: &TestApp, n: usize) {
    for _ in 0..n {
        let body = chat_body(json!({}));
        let request = json_req("POST", "/v1/chat/completions", Some(CALLER), &body);
        let response = send(&app.state, request).await;
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    }
}

async fn admin_json(app: &TestApp, uri: &str) -> Value {
    let response = send(&app.state, get(uri, Some(ADMIN))).await;
    assert_eq!(response.status(), StatusCode::OK, "{uri}");
    json(response).await
}

#[tokio::test]
async fn five_thousand_refusals_take_a_handful_of_rows_and_still_count_5000() {
    let (app, watched, sink, caller) = flooded().await;
    refused(&app, 5_000).await;
    assert!(sink.shutdown(Duration::from_secs(10)).await);
    // Past the minute of the refusals: `/admin/usage` ends at now, exclusive.
    app.clock.advance(Duration::from_secs(1));

    assert_eq!(*watched.events.lock().unwrap(), 0, "no usage_events row");
    let rows = watched.rows.lock().unwrap().len();
    assert_eq!(
        rows, 1,
        "one caller, one model, one error, one minute: one row"
    );

    let by_user = admin_json(&app, "/admin/usage?group_by=user&status=rejected").await;
    let data = by_user["data"].as_array().unwrap();
    assert_eq!(data.len(), 1);
    assert_eq!(
        data[0]["bucket"],
        manthan_protocol::ids::UserId::from_uuid(caller).to_string()
    );
    assert_eq!(
        (data[0]["requests"].clone(), data[0]["rejected"].clone()),
        (json!(5_000), json!(5_000))
    );
    let by_day = admin_json(&app, "/admin/usage").await;
    assert_eq!(by_day["data"][0]["requests"], 5_000);
    assert_eq!(by_day["data"][0]["rejected"], 5_000);
    let ok_only = admin_json(&app, "/admin/usage?status=ok").await;
    assert_eq!(ok_only["data"], json!([]));
    let stats = admin_json(&app, "/admin/stats").await;
    assert_eq!(stats["requests_today"], 5_000);
    // Not listed one by one.
    let events = admin_json(&app, "/admin/usage/events?status=rejected").await;
    assert_eq!(events["data"], json!([]));
    // The metrics still count every request.
    let metrics = app.state.metrics.render();
    let line = metrics
        .lines()
        .find(|l| l.starts_with("manthan_requests_total{") && l.contains("status=\"rejected\""))
        .expect("a rejected requests line");
    assert!(line.ends_with(" 5000"), "{line}");
}

#[tokio::test]
async fn with_the_flag_off_each_refusal_is_a_row_as_before() {
    let (app, watched, sink, _) = flooded().await;
    app.flags.set("usage.rejections.aggregate", json!(false));
    refused(&app, 3).await;
    assert!(sink.shutdown(Duration::from_secs(10)).await);
    app.clock.advance(Duration::from_secs(1));
    // Stored one by one (the writer may retry a batch row by row, so count what is stored).
    assert_eq!(watched.inner.totals_since(UnixMillis(0)).await, Ok((3, 0)));
    assert!(watched.rows.lock().unwrap().is_empty());
    let events = admin_json(&app, "/admin/usage/events?status=rejected").await;
    assert_eq!(events["data"].as_array().unwrap().len(), 3);
    let by_day = admin_json(&app, "/admin/usage").await;
    assert_eq!(by_day["data"][0]["rejected"], 3);
}
