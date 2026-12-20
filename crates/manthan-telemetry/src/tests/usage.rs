use manthan_db::testing::{MemoryDb, PLAN_MEMBER};
use manthan_db::{NewUser, UsageRepo, UsageStatus};
use manthan_protocol::manthan::{Role, SignupSource};
use manthan_protocol::time::UnixMillis;
use uuid::Uuid;

use super::*;
use crate::metrics::tests::event;

fn start(repos: &Repos, options: UsageWriterOptions) -> (DbUsageSink, Arc<Metrics>) {
    let metrics = Arc::new(Metrics::new([]));
    metrics.set_models(["tiny"]);
    (DbUsageSink::spawn(repos, options, metrics.clone()), metrics)
}

async fn stored(usage: &Arc<dyn UsageRepo>) -> u64 {
    usage.totals_since(UnixMillis(0)).await.unwrap().0
}

/// Events must name a user that exists.
async fn user(repos: &Repos) -> Uuid {
    let user = NewUser {
        id: Uuid::now_v7(),
        email: "a@x.test".to_owned(),
        email_normalized: "a@x.test".to_owned(),
        display_name: String::new(),
        role: Role::Member,
        plan_id: PLAN_MEMBER,
        signup_source: SignupSource::Cli,
        invited_by: None,
        email_verified_at: None,
        created_at: UnixMillis(0),
    };
    repos.users.create(user, None, None).await.unwrap().id
}

#[tokio::test(start_paused = true)]
async fn shutdown_writes_what_is_queued() {
    let repos = MemoryDb::repos();
    let (sink, metrics) = start(&repos, UsageWriterOptions::default());
    let user_id = user(&repos).await;
    for _ in 0..3 {
        sink.record(NewUsageEvent {
            user_id,
            ..event("tiny", UsageStatus::Ok, None)
        });
    }
    assert_eq!(stored(&repos.usage).await, 0);
    assert!(sink.shutdown(Duration::from_secs(5)).await);
    assert_eq!(stored(&repos.usage).await, 3);
    sink.record(event("tiny", UsageStatus::Ok, None)); // too late
    let text = metrics.render();
    for line in [
        "manthan_usage_events_dropped_total 1",
        r#"manthan_tokens_out_total{model="tiny"} 136"#,
    ] {
        assert!(text.contains(line), "{text}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_full_queue_drops_and_counts_but_never_waits() {
    let repos = MemoryDb::repos();
    let options = UsageWriterOptions {
        capacity: 2,
        ..UsageWriterOptions::default()
    };
    let (sink, metrics) = start(&repos, options);
    assert!(
        metrics
            .render()
            .contains("manthan_usage_events_dropped_total 0")
    );
    // The writer task has not run yet, so the queue keeps two of them.
    for _ in 0..5 {
        sink.record(event("tiny", UsageStatus::Ok, None));
    }
    let text = metrics.render();
    assert!(
        text.contains("manthan_usage_events_dropped_total 3"),
        "{text}"
    );
    assert!(
        text.contains(r#"status="ok"} 5"#),
        "metrics count them all: {text}"
    );
}
