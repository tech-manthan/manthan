//! Fakes: a router without limits and a plain in-memory counter store.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use futures::FutureExt as _;
use manthan_backends::ModelManager;
use manthan_db::{PlanLimits, RepoError};
use manthan_flags::EvalContext;
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::UserId;
use manthan_protocol::openai::{Model, ModelList};
use manthan_protocol::time::{Clock, UnixMillis};
use tokio::sync::watch;
use uuid::Uuid;

use crate::{
    Admission, AdmissionError, Lease, LeaseGuard, ModelDetails, QueueStats, QueueStatus, QueueTicket,
    RateLimitSnapshot, RateLimitStore, ResolvedModel, Router,
};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Grants every request at once, or refuses with the error set by [`AdmitAll::refuse_with`].
/// Plans and flags are ignored. The ticket becomes ready when the model is loaded.
pub struct AdmitAll {
    manager: Arc<dyn ModelManager>,
    models: Vec<ResolvedModel>,
    refusal: Mutex<Option<AdmissionError>>,
    active: Arc<AtomicU32>,
    finished: Arc<Mutex<Vec<(u32, u32)>>>,
    details: Vec<(String, ModelDetails)>,
}

impl AdmitAll {
    /// Knows no models yet.
    pub fn new(manager: Arc<dyn ModelManager>) -> Self {
        Self {
            manager,
            models: Vec::new(),
            refusal: Mutex::default(),
            active: Arc::default(),
            finished: Arc::default(),
            details: Vec::new(),
        }
    }

    /// The [`Router::details`] of requests for `requested`.
    #[must_use]
    pub fn with_details(mut self, requested: &str, details: ModelDetails) -> Self {
        self.details.push((requested.to_owned(), details));
        self
    }

    /// Adds a chat, completions and tools model with an 8192-token context.
    #[must_use]
    pub fn with_model(self, name: &str) -> Self {
        self.with_resolved(ResolvedModel {
            model_id: Uuid::now_v7(),
            name: name.to_owned(),
            requested: name.to_owned(),
            capabilities: ["chat", "completions", "tools"].map(str::to_owned).to_vec(),
            max_context: 8192,
            max_output_tokens: 1024,
        })
    }

    /// Adds the answer to resolving `model.requested`, which may be an alias of `model.name`.
    #[must_use]
    pub fn with_resolved(mut self, model: ResolvedModel) -> Self {
        self.models.push(model);
        self
    }

    /// Refuses every admission (`None` = admit again).
    pub fn refuse_with(&self, error: Option<AdmissionError>) {
        *lock(&self.refusal) = error;
    }

    /// `(prompt, completion)` tokens of every finished lease, oldest first.
    pub fn finished(&self) -> Vec<(u32, u32)> {
        lock(&self.finished).clone()
    }
}

struct Guard {
    active: Arc<AtomicU32>,
    finished: Arc<Mutex<Vec<(u32, u32)>>>,
}

impl LeaseGuard for Guard {
    fn finish(self: Box<Self>, prompt_tokens: u32, completion_tokens: u32) {
        lock(&self.finished).push((prompt_tokens, completion_tokens));
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::SeqCst);
    }
}

#[async_trait]
impl Router for AdmitAll {
    async fn admit(&self, a: Admission) -> Result<QueueTicket, AdmissionError> {
        if let Some(error) = lock(&self.refusal).clone() {
            return Err(error);
        }
        let manager = self.manager.clone();
        let (active, finished) = (self.active.clone(), self.finished.clone());
        let ready = async move {
            let backend = manager.ensure_loaded(&a.model).await?;
            active.fetch_add(1, Ordering::SeqCst);
            let guard = Guard { active, finished };
            Ok(Lease::new(backend, Some(Box::new(guard))))
        };
        let (_, position) = watch::channel(QueueStatus::default());
        Ok(QueueTicket::new(position, ready.boxed()))
    }

    fn resolve_model(
        &self,
        requested: &str,
        _who: &EvalContext,
        _plan: &PlanLimits,
    ) -> Result<ResolvedModel, ErrorCode> {
        let model = self.models.iter().find(|m| m.requested == requested);
        model.cloned().ok_or(ErrorCode::ModelNotFound)
    }

    fn details(&self, resolved: &ResolvedModel) -> ModelDetails {
        self.details
            .iter()
            .find(|(r, _)| *r == resolved.requested)
            .map(|(_, d)| d.clone())
            .unwrap_or_default()
    }

    fn list_models(&self, _who: &EvalContext, _plan: &PlanLimits) -> ModelList {
        let mut data: Vec<Model> = self
            .models
            .iter()
            .map(|m| Model {
                id: m.requested.clone(),
                object: "model".to_owned(),
                created: 0,
                owned_by: "manthan".to_owned(),
                manthan: None,
                extra: manthan_protocol::ExtraFields::new(),
            })
            .collect();
        data.sort_by(|a, b| a.id.cmp(&b.id));
        ModelList {
            object: "list".to_owned(),
            data,
        }
    }

    /// Always the full budget.
    async fn limits(&self, _user: UserId, plan: &PlanLimits) -> RateLimitSnapshot {
        RateLimitSnapshot {
            limit_requests: plan.rpm,
            remaining_requests: plan.rpm,
            reset_requests: Duration::ZERO,
            limit_tokens: plan.tokens_per_day,
            remaining_tokens: plan.tokens_per_day,
            reset_tokens: Duration::ZERO,
        }
    }

    /// `active` counts the leases of all models together.
    fn queue_stats(&self, _model: &str) -> QueueStats {
        QueueStats {
            queued: 0,
            active: self.active.load(Ordering::SeqCst),
        }
    }

    async fn reload_models(&self) -> Result<(), RepoError> {
        Ok(())
    }
}

/// Token buckets and daily counters in unbounded maps, for tests only.
pub struct SimpleRateLimitStore {
    clock: Arc<dyn Clock>,
    /// Tokens left, and when that was true.
    buckets: Mutex<HashMap<String, (f64, UnixMillis)>>,
    daily: Mutex<HashMap<String, u64>>,
}

impl SimpleRateLimitStore {
    /// Refills by this clock.
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            clock,
            buckets: Mutex::default(),
            daily: Mutex::default(),
        }
    }
}

#[async_trait]
impl RateLimitStore for SimpleRateLimitStore {
    async fn take(
        &self,
        key: &str,
        cost: u32,
        capacity: u32,
        refill_per_sec: f64,
    ) -> Result<u32, Duration> {
        let now = self.clock.now();
        let (cost, capacity) = (f64::from(cost), f64::from(capacity));
        let mut buckets = lock(&self.buckets);
        let (left, since) = buckets.entry(key.to_owned()).or_insert((capacity, now));
        let elapsed = u64::try_from(now.0 - since.0).unwrap_or(0);
        let refill = Duration::from_millis(elapsed).as_secs_f64() * refill_per_sec;
        *left = (*left + refill).min(capacity);
        *since = now;
        if *left < cost {
            let wait = (cost - *left) / refill_per_sec;
            return Err(Duration::try_from_secs_f64(wait).unwrap_or(Duration::MAX));
        }
        *left -= cost;
        // Between 0 and `capacity`, which is a u32.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        Ok(*left as u32)
    }

    async fn add_daily(&self, key: &str, amount: u64) -> u64 {
        let mut daily = lock(&self.daily);
        let total = daily.entry(key.to_owned()).or_default();
        *total = total.saturating_add(amount);
        *total
    }

    async fn get_daily(&self, key: &str) -> u64 {
        lock(&self.daily).get(key).copied().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use manthan_backends::testing::StaticModelManager;
    use manthan_db::testing::PLAN_MEMBER;
    use manthan_protocol::ids::RequestId;
    use manthan_protocol::manthan::{Priority, Role};
    use manthan_protocol::time::FakeClock;

    use super::*;

    fn admission(model: &str) -> Admission {
        Admission {
            request_id: RequestId::new_v7(),
            user_id: UserId::new_v7(),
            api_key_id: None,
            role: Role::Member,
            plan: Arc::new(PlanLimits {
                tokens_per_month: 0,
                plan_id: PLAN_MEMBER,
                name: "member".to_owned(),
                rpm: 1,
                tokens_per_day: 1,
                concurrent_streams: 1,
                max_context: 1,
                max_output_tokens: 1,
                allowed_models: vec![],
                priority_max: Priority::Interactive,
            }),
            model: model.to_owned(),
            priority: Priority::Interactive,
            estimated_tokens: 1,
        }
    }

    #[tokio::test]
    async fn leases_release_on_finish_and_on_drop() {
        let router = AdmitAll::new(Arc::new(StaticModelManager::mock(&["m"]))).with_model("m");
        let active = || router.queue_stats("m").active;
        let ticket = router.admit(admission("m")).await.unwrap();
        assert_eq!(ticket.position().borrow().position, 0);
        let lease = ticket.ready().await.unwrap();
        assert_eq!((lease.backend.model_name(), active()), ("m", 1));
        lease.finish(3, 4);
        assert_eq!((router.finished(), active()), (vec![(3, 4)], 0));

        let lease = router.admit(admission("m")).await.unwrap().ready().await;
        assert_eq!(active(), 1);
        drop(lease);
        assert_eq!((router.finished().len(), active()), (1, 0));

        let unknown = router.admit(admission("x")).await.unwrap().ready().await;
        assert!(matches!(unknown, Err(AdmissionError::Backend(_))));
        router.refuse_with(Some(AdmissionError::Concurrency));
        let refused = router.admit(admission("m")).await;
        assert_eq!(refused.unwrap_err(), AdmissionError::Concurrency);
    }

    #[tokio::test]
    async fn buckets_refill_with_the_clock() {
        let clock = Arc::new(FakeClock::new(UnixMillis(0)));
        let store = SimpleRateLimitStore::new(clock.clone());
        assert_eq!(store.take("k", 1, 2, 0.5).await, Ok(1));
        assert_eq!(store.take("k", 1, 2, 0.5).await, Ok(0));
        let wait = store.take("k", 1, 2, 0.5).await;
        assert_eq!(wait, Err(Duration::from_secs(2)));
        clock.advance(Duration::from_secs(2));
        assert_eq!(store.take("k", 1, 2, 0.5).await, Ok(0));
        assert_eq!(store.take("z", 3, 2, 0.0).await, Err(Duration::MAX));

        assert_eq!(store.add_daily("d", 5).await, 5);
        assert_eq!(store.add_daily("d", 5).await, 10);
        assert_eq!(store.get_daily("other").await, 0);
    }
}
