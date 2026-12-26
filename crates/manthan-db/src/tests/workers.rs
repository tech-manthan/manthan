//! What every [`crate::WorkerRepo`] and [`crate::ResponseRepo`] must do, on the fake, SQLite and
//! Postgres.

use pretty_assertions::assert_eq;
use serde_json::json;
use uuid::Uuid;

use super::suite::{T0, at, hash, user};
use crate::chat::StoredResponseRow;
use crate::cluster::{WorkerEngine, WorkerRow, WorkerStatus};
use crate::{RepoError, Repos};

fn worker(name: &str, token: u32) -> WorkerRow {
    WorkerRow {
        id: Uuid::now_v7(),
        name: name.to_owned(),
        engine: WorkerEngine::Vllm,
        base_url: "http://gpu.example.test:8000/v1".to_owned(),
        models: vec!["qwen".to_owned()],
        status: WorkerStatus::Ready,
        capacity: json!({"max_concurrency": 8}),
        token_hash: hash(token),
        registered_at: T0,
        last_heartbeat_at: T0,
    }
}

pub async fn workers_register_beat_and_go_down_when_silent(r: Repos) {
    let a = r.workers.register(worker("gpu-a", 1)).await.unwrap();
    let b = r.workers.register(worker("gpu-b", 2)).await.unwrap();
    assert_eq!(r.workers.by_token(&hash(1)).await.unwrap(), a);
    assert_eq!(r.workers.by_token(&hash(9)).await, Err(RepoError::NotFound));
    // Another worker cannot take a token that is in use.
    assert_eq!(
        r.workers.register(worker("gpu-c", 1)).await,
        Err(RepoError::Conflict("token"))
    );
    // A restarted worker replaces its row.
    let again = r.workers.register(worker("gpu-a", 3)).await.unwrap();
    assert_ne!(again.id, a.id);
    assert_eq!(r.workers.by_token(&hash(1)).await, Err(RepoError::NotFound));

    let report = json!({"running": 2, "kv_cache_usage": 0.5, "loras": ["sql"]});
    let models = vec!["qwen".to_owned(), "qwen-sql".to_owned()];
    let beat = r
        .workers
        .heartbeat(
            again.id,
            WorkerStatus::Ready,
            models.clone(),
            report.clone(),
            at(10_000),
        )
        .await
        .unwrap();
    assert_eq!((beat.models, beat.capacity), (models, report));
    assert_eq!(
        r.workers
            .heartbeat(
                Uuid::now_v7(),
                WorkerStatus::Ready,
                vec![],
                json!({}),
                at(1)
            )
            .await,
        Err(RepoError::NotFound)
    );
    assert_eq!(r.workers.mark_silent_down(at(5_000)).await.unwrap(), 1);
    assert_eq!(r.workers.mark_silent_down(at(5_000)).await.unwrap(), 0);
    let list = r.workers.list().await.unwrap();
    let status: Vec<_> = list.iter().map(|w| (w.name.as_str(), w.status)).collect();
    assert_eq!(
        status,
        [
            ("gpu-a", WorkerStatus::Ready),
            ("gpu-b", WorkerStatus::Down)
        ]
    );
    r.workers.remove(b.id).await.unwrap();
    assert_eq!(r.workers.remove(b.id).await, Err(RepoError::NotFound));
    assert_eq!(r.workers.list().await.unwrap().len(), 1);
}

fn response(user_id: Uuid, previous: Option<Uuid>, expires: i64) -> StoredResponseRow {
    StoredResponseRow {
        id: Uuid::now_v7(),
        user_id,
        org_id: None,
        previous_id: previous,
        model: "qwen".to_owned(),
        body: json!({"output": [{"type": "message"}]}),
        created_at: T0,
        expires_at: at(expires),
    }
}

pub async fn stored_responses_belong_to_their_owner_and_expire(r: Repos) {
    let (ann, bob) = (
        user(&r, "ann@example.com").await,
        user(&r, "bob@example.com").await,
    );
    let first = r.responses.put(response(ann, None, 60_000)).await.unwrap();
    let second = r
        .responses
        .put(response(ann, Some(first.id), 60_000))
        .await
        .unwrap();
    assert_eq!(r.responses.get(ann, second.id, T0).await.unwrap(), second);
    assert_eq!(
        r.responses.get(bob, second.id, T0).await,
        Err(RepoError::NotFound)
    );
    // Bob cannot continue Ann's response.
    assert_eq!(
        r.responses.put(response(bob, Some(first.id), 60_000)).await,
        Err(RepoError::NotFound)
    );
    assert_eq!(
        r.responses.get(ann, first.id, at(60_000)).await,
        Err(RepoError::NotFound),
        "expired"
    );
    assert_eq!(
        r.responses.delete(bob, first.id).await,
        Err(RepoError::NotFound)
    );
    r.responses.delete(ann, first.id).await.unwrap();
    let kept = r.responses.get(ann, second.id, T0).await.unwrap();
    assert_eq!(kept.previous_id, None);
    r.responses.put(response(bob, None, 10)).await.unwrap();
    assert_eq!(r.responses.purge_expired(at(10)).await.unwrap(), 1);
    assert!(r.responses.get(ann, second.id, T0).await.is_ok());
}
