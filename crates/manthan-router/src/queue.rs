//! [`QueueRouter`]: admission, one queue per model, and slots.
//!
//! All counts live in one [`State`] behind a short lock that is never held across an `await`. A
//! request is in exactly one place: waiting in its model's queue, or granted and owned by a
//! [`Held`]. Its [`Claim`] on the user's limits is released where it leaves the last of them.
//!
//! While a model has waiting requests, one task per model ([`Inner::dispatch`]) loads it and hands
//! out its slots, so a slow load never delays another model.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use arc_swap::ArcSwap;
use async_trait::async_trait;
use futures::FutureExt as _;
use manthan_backends::{Backend, BackendError, ModelManager};
use manthan_db::{ModelRepo, PlanLimits, RepoError, UsageGroupBy, UsageQuery, UsageRepo};
use manthan_flags::{EvalContext, Flags, FlagsExt as _};
use manthan_protocol::ExtraFields;
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::{ApiKeyId, UserId};
use manthan_protocol::manthan::Priority;
use manthan_protocol::manthan::admin::ModelState;
use manthan_protocol::openai::{Model, ModelExtension, ModelList};
use manthan_protocol::time::{Clock, UnixMillis};
use tokio::runtime::Handle;
use tokio::sync::{Notify, oneshot, watch};
use tokio::time::Instant;
use uuid::Uuid;

use crate::registry::{self, Registry};
use crate::schedule::Schedule;
use crate::{
    Admission, AdmissionError, Lease, LeaseGuard, ModelDetails, QueueStats, QueueStatus,
    QueueTicket, RateLimitSnapshot, RateLimitStore, ResolvedModel, Router,
};

const DAY: Duration = Duration::from_hours(24);
const MINUTE: Duration = Duration::from_mins(1);
/// `Retry-After` counts whole seconds.
const MIN_RETRY: Duration = Duration::from_secs(1);
/// How often to look at a backend that still works on an abandoned request. It sends no signal.
const BUSY_POLL: Duration = Duration::from_millis(25);

/// What a [`QueueRouter`] works with.
#[derive(Clone)]
pub struct RouterDeps {
    /// Models and aliases.
    pub models: Arc<dyn ModelRepo>,
    /// Today's tokens, read once at start.
    pub usage: Arc<dyn UsageRepo>,
    /// `ops.queue.*`, `limits.*`, `models.*`.
    pub flags: Arc<dyn Flags>,
    /// Loads the models.
    pub manager: Arc<dyn ModelManager>,
    /// Requests per minute and tokens per day.
    pub store: Arc<dyn RateLimitStore>,
    /// For the UTC day.
    pub clock: Arc<dyn Clock>,
}

/// The real [`Router`].
pub struct QueueRouter {
    inner: Arc<Inner>,
    /// Keeps a slow reload from overwriting a newer one.
    reloading: tokio::sync::Mutex<()>,
}

struct Inner {
    deps: RouterDeps,
    registry: ArcSwap<Registry>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    last_id: u64,
    /// Grows whenever a reservation may have become actual usage. Never reset: a count per user
    /// would start over when the user is idle, and an old value could match again.
    settled: u64,
    users: HashMap<UserId, UserLoad>,
    /// Requests in flight per API key.
    keys: HashMap<ApiKeyId, u32>,
    queues: HashMap<Arc<str>, Queue>,
}

/// A user's requests, queued and running.
#[derive(Default)]
struct UserLoad {
    requests: u32,
    /// Estimated tokens of those requests, not yet in the daily counter.
    reserved: u64,
}

/// What one request holds of its user's limits.
#[derive(Clone)]
struct Claim {
    user: UserId,
    key: Option<ApiKeyId>,
    tokens: u64,
    /// Its slots in the shared counts of a cluster; given back when the last copy is dropped.
    _shared: Option<Arc<SharedSlots>>,
}

/// A request's slots in the concurrency counts every replica shares
/// ([`RateLimitStore::slot_lease`]): renewed while held, given back when dropped. A replica that
/// dies cannot give them back; they come back when their lease runs out.
struct SharedSlots {
    store: Arc<dyn RateLimitStore>,
    holder: String,
    /// Each count's key and limit.
    slots: Vec<(String, u32)>,
    renew: tokio::task::JoinHandle<()>,
    runtime: Handle,
}

impl SharedSlots {
    /// Takes a slot of the user's (the plan's `concurrent_streams`) and of the API key's
    /// (`per_key`, 0 = none) counts. `Ok(None)` when the store does not share them.
    async fn take(
        store: &Arc<dyn RateLimitStore>,
        a: &Admission,
        per_key: u32,
    ) -> Result<Option<Arc<Self>>, AdmissionError> {
        let Some(lease) = store.slot_lease() else {
            return Ok(None);
        };
        let holder = Uuid::now_v7().simple().to_string();
        let mut wanted = vec![(user_slots_key(a.user_id), a.plan.concurrent_streams)];
        if let Some(key) = a.api_key_id.filter(|_| per_key > 0) {
            wanted.push((key_slots_key(key), per_key));
        }
        let mut slots: Vec<(String, u32)> = Vec::with_capacity(wanted.len());
        for (key, limit) in wanted {
            if !store.acquire_slot(&key, &holder, limit, lease).await {
                for (taken, _) in &slots {
                    store.release_slot(taken, &holder).await;
                }
                return Err(AdmissionError::Concurrency);
            }
            slots.push((key, limit));
        }
        let renew = {
            let (store, holder, slots) = (store.clone(), holder.clone(), slots.clone());
            tokio::spawn(async move {
                let every = (lease / 3).max(Duration::from_millis(100));
                loop {
                    tokio::time::sleep(every).await;
                    for (key, limit) in &slots {
                        // Its own slot is renewed whatever the count; one lost meanwhile (Valkey
                        // was down past the lease) is taken again if there is room.
                        store.acquire_slot(key, &holder, *limit, lease).await;
                    }
                }
            })
        };
        Ok(Some(Arc::new(Self {
            store: store.clone(),
            holder,
            slots,
            renew,
            runtime: Handle::current(),
        })))
    }
}

impl Drop for SharedSlots {
    fn drop(&mut self) {
        self.renew.abort();
        let store = self.store.clone();
        let holder = std::mem::take(&mut self.holder);
        let slots = std::mem::take(&mut self.slots);
        self.runtime.spawn(async move {
            for (key, _) in &slots {
                store.release_slot(key, &holder).await;
            }
        });
    }
}

fn user_slots_key(user: UserId) -> String {
    format!("streams:user:{user}")
}

fn key_slots_key(key: ApiKeyId) -> String {
    format!("streams:key:{key}")
}

#[derive(Default)]
struct Queue {
    schedule: Schedule,
    waiters: HashMap<u64, Waiter>,
    /// Leases out.
    active: u32,
    /// Of the backend, when it was last seen.
    slots: u32,
    /// Moving average of how long a lease is held.
    hold: Duration,
    /// A task is serving this queue.
    dispatching: bool,
    released: Arc<Notify>,
}

struct Waiter {
    claim: Claim,
    priority: Priority,
    since: Instant,
    status: watch::Sender<QueueStatus>,
    grant: oneshot::Sender<Result<Lease, AdmissionError>>,
}

/// The `who` of flags, as far as an [`Admission`] tells.
fn context(a: &Admission) -> EvalContext {
    EvalContext {
        user_id: Some(a.user_id),
        role: Some(a.role),
        plan: Some(a.plan.name.clone()),
    }
}

fn day_ms() -> i64 {
    i64::try_from(DAY.as_millis()).unwrap_or(i64::MAX)
}

fn daily_key(user: UserId, now: UnixMillis) -> String {
    format!("tokens:{user}:{}", now.0.div_euclid(day_ms()))
}

fn until_next_day(now: UnixMillis) -> Duration {
    let left = day_ms() - now.0.rem_euclid(day_ms());
    Duration::from_millis(u64::try_from(left).unwrap_or_default())
}

fn rpm_key(user: UserId) -> String {
    format!("rpm:{user}")
}

fn refill_per_sec(rpm: u32) -> f64 {
    f64::from(rpm) / MINUTE.as_secs_f64()
}

const fn class_name(priority: Priority) -> &'static str {
    match priority {
        Priority::Interactive => "interactive",
        Priority::Agent => "agent",
        Priority::Batch => "batch",
    }
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

impl QueueRouter {
    /// Reads the models and today's token usage. Call it once the usage of an earlier run is in
    /// the database.
    pub async fn start(deps: RouterDeps) -> Result<Self, RepoError> {
        seed_daily(&deps).await?;
        let registry = Registry::load(&*deps.models).await?;
        Ok(Self {
            inner: Arc::new(Inner {
                deps,
                registry: ArcSwap::from_pointee(registry),
                state: Mutex::default(),
            }),
            reloading: tokio::sync::Mutex::default(),
        })
    }
}

/// Puts today's usage into an empty store, so a restart does not refill the daily quota.
async fn seed_daily(deps: &RouterDeps) -> Result<(), RepoError> {
    let now = deps.clock.now();
    let from = UnixMillis(now.0 - now.0.rem_euclid(day_ms()));
    let today = UsageQuery {
        org_id: None,
        team_id: None,
        from,
        to: from.saturating_add(DAY),
        group_by: UsageGroupBy::User,
        user_id: None,
        model_name: None,
        status: None,
    };
    for bucket in deps.usage.aggregate(today).await? {
        let spent = bucket
            .prompt_tokens
            .saturating_add(bucket.completion_tokens);
        // Refused requests counted without a user spend no tokens.
        if spent == 0 {
            continue;
        }
        let Ok(user) = bucket.bucket.parse::<Uuid>() else {
            tracing::warn!("usage of an unreadable user id is not counted");
            continue;
        };
        let key = daily_key(UserId::from_uuid(user), now);
        // A shared store kept its counters.
        if spent > 0 && deps.store.get_daily(&key).await == 0 {
            deps.store.add_daily(&key, spent).await;
        }
    }
    Ok(())
}

#[async_trait]
impl Router for QueueRouter {
    async fn admit(&self, a: Admission) -> Result<QueueTicket, AdmissionError> {
        let Inner { deps, .. } = &*self.inner;
        // A request that passes here but not below still counts: it was made.
        let taken = deps
            .store
            .take(
                &rpm_key(a.user_id),
                1,
                a.plan.rpm,
                refill_per_sec(a.plan.rpm),
            )
            .await;
        if let Err(wait) = taken {
            // With `rpm = 0` nothing ever passes; a plan change can only help later.
            let retry_after = wait.min(DAY);
            return Err(AdmissionError::RateLimited { retry_after });
        }
        // In a cluster, the counts every replica shares come first; this process's count below
        // still holds (it is the only one on a single server).
        let per_key = deps.flags.limits_max_concurrent_per_key(&context(&a));
        let shared = SharedSlots::take(&deps.store, &a, per_key).await?;
        loop {
            let settled = self.inner.lock().settled;
            let key = daily_key(a.user_id, deps.clock.now());
            let spent = deps.store.get_daily(&key).await;
            // `None`: a request ended meanwhile, so `spent` may be old.
            if let Some(result) = self.inner.try_enqueue(&a, spent, settled, shared.as_ref()) {
                return result;
            }
        }
    }

    fn resolve_model(
        &self,
        requested: &str,
        who: &EvalContext,
        plan: &PlanLimits,
    ) -> Result<ResolvedModel, ErrorCode> {
        let registry = self.inner.registry.load();
        let flags = &*self.inner.deps.flags;
        let adapters = flags.routing_lora_adapters(&EvalContext::default());
        let model = registry
            .find(requested, adapters)
            .ok_or(ErrorCode::ModelNotFound)?;
        registry::check_access(flags, model, who, plan)?;
        Ok(ResolvedModel {
            model_id: model.id,
            name: model.name.clone(),
            requested: requested.to_owned(),
            capabilities: registry::capabilities(model),
            max_context: registry::max_context(flags, model, who, plan),
            max_output_tokens: registry::max_output_tokens(flags, model, who, plan),
        })
    }

    fn list_models(&self, who: &EvalContext, plan: &PlanLimits) -> ModelList {
        let registry = self.inner.registry.load();
        let flags = &*self.inner.deps.flags;
        let aliases = registry
            .aliases
            .iter()
            .filter(|_| flags.models_list_aliases(&EvalContext::default()))
            .filter_map(|(alias, name)| Some((alias, registry.models.get(name)?, true)));
        let models = registry.models.iter().map(|(name, m)| (name, m, false));
        let adapters = registry
            .adapters
            .iter()
            .filter(|_| flags.routing_lora_adapters(&EvalContext::default()))
            .filter_map(|(adapter, base)| Some((adapter, registry.models.get(base)?, true)));
        let mut data: Vec<Model> = models
            .chain(aliases)
            .chain(adapters)
            .filter(|(_, model, _)| registry::check_access(flags, model, who, plan).is_ok())
            .map(|(id, model, is_alias)| Model {
                id: id.clone(),
                object: "model".to_owned(),
                created: model.created_at.as_secs(),
                owned_by: model.owned_by.clone(),
                manthan: Some(ModelExtension {
                    alias_of: is_alias.then(|| model.name.clone()),
                    capabilities: model.capabilities.clone(),
                    max_context: Some(registry::max_context(flags, model, who, plan)),
                    state: self.inner.public_state(&model.name),
                }),
                extra: ExtraFields::new(),
            })
            .collect();
        data.sort_by(|a, b| a.id.cmp(&b.id));
        ModelList {
            object: "list".to_owned(),
            data,
        }
    }

    async fn limits(&self, user: UserId, plan: &PlanLimits) -> RateLimitSnapshot {
        let Inner { deps, .. } = &*self.inner;
        let refill = refill_per_sec(plan.rpm);
        let remaining = deps.store.take(&rpm_key(user), 0, plan.rpm, refill).await;
        let remaining = remaining.unwrap_or(0);
        let missing = f64::from(plan.rpm.saturating_sub(remaining));
        let now = deps.clock.now();
        let spent = deps.store.get_daily(&daily_key(user, now)).await;
        RateLimitSnapshot {
            limit_requests: plan.rpm,
            remaining_requests: remaining,
            reset_requests: Duration::try_from_secs_f64(missing / refill).unwrap_or_default(),
            limit_tokens: plan.tokens_per_day,
            remaining_tokens: plan.tokens_per_day.saturating_sub(spent),
            reset_tokens: until_next_day(now),
        }
    }

    fn queue_stats(&self, model: &str) -> QueueStats {
        let state = self.inner.lock();
        state
            .queues
            .get(model)
            .map_or_else(QueueStats::default, |q| QueueStats {
                queued: count(q.schedule.len()),
                active: q.active,
            })
    }

    fn details(&self, resolved: &ResolvedModel) -> ModelDetails {
        let registry = self.inner.registry.load();
        let Some(model) = registry.models.get(&resolved.name) else {
            return ModelDetails::default();
        };
        let adapter = (resolved.requested != model.name
            && model.settings.lora_adapters.contains(&resolved.requested))
        .then(|| resolved.requested.clone());
        let fallbacks = model
            .settings
            .fallbacks
            .iter()
            .filter_map(|f| registry.name_of(f))
            .filter(|f| *f != model.name)
            .map(str::to_owned)
            .collect();
        ModelDetails {
            adapter,
            fallbacks,
            tool_call_format: model.settings.tool_call_format,
            engine: model.settings.engine,
            openai_compat: model.backend
                == manthan_protocol::manthan::admin::BackendKind::OpenaiCompat,
        }
    }

    async fn reload_models(&self) -> Result<(), RepoError> {
        let _one_at_a_time = self.reloading.lock().await;
        let registry = Registry::load(&*self.inner.deps.models).await?;
        self.inner.lock().queues.retain(|name, q| {
            let idle = q.active == 0 && q.waiters.is_empty() && !q.dispatching;
            !idle || registry.models.contains_key(&**name)
        });
        self.inner.registry.store(Arc::new(registry));
        Ok(())
    }
}

impl State {
    fn release(&mut self, claim: &Claim) {
        self.settled += 1;
        if let Some(user) = self.users.get_mut(&claim.user) {
            user.requests -= 1;
            user.reserved -= claim.tokens;
            if user.requests == 0 {
                self.users.remove(&claim.user);
            }
        }
        let Some(key) = claim.key else { return };
        if let Some(requests) = self.keys.get_mut(&key) {
            *requests -= 1;
            if *requests == 0 {
                self.keys.remove(&key);
            }
        }
    }
}

impl Queue {
    /// Tells everybody whose place changed.
    fn publish(&self, model: &Arc<str>, fair: bool) {
        for (position, id) in (0..).zip(self.schedule.order(fair)) {
            let Some(waiter) = self.waiters.get(&id) else {
                continue;
            };
            waiter.status.send_if_modified(|status| {
                let moved = status.position != position;
                if moved {
                    *status = QueueStatus {
                        position,
                        waited: waiter.since.elapsed(),
                    };
                }
                moved
            });
        }
        let depth = f64::from(count(self.schedule.len()));
        metrics::gauge!("manthan_queue_depth", "model" => model.clone()).set(depth);
    }

    /// When a place in a full queue should be free: the next time a slot changes hands.
    fn retry_after(&self, slots: u32, max_wait: Duration) -> Duration {
        (self.hold / slots).min(max_wait).max(MIN_RETRY)
    }
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn fair(&self) -> bool {
        self.deps
            .flags
            .ops_queue_fair_share(&EvalContext::default())
    }

    /// `state` of `GET /v1/models`.
    fn public_state(&self, model: &str) -> Option<String> {
        let state = match self.deps.manager.state(model)?.state {
            ModelState::Ready => "ready",
            ModelState::Loading => "loading",
            ModelState::Error => "error",
            ModelState::Unloaded | ModelState::Unloading | ModelState::Disabled => "unloaded",
        };
        Some(state.to_owned())
    }

    /// The limits that depend on what is in flight, and the enqueueing, in one step.
    fn try_enqueue(
        self: &Arc<Self>,
        a: &Admission,
        spent: u64,
        settled: u64,
        shared: Option<&Arc<SharedSlots>>,
    ) -> Option<Result<QueueTicket, AdmissionError>> {
        let (flags, global) = (&self.deps.flags, EvalContext::default());
        let per_key = flags.limits_max_concurrent_per_key(&context(a));
        let max_depth = flags.ops_queue_max_depth(&global);
        let max_wait = flags.ops_queue_max_wait(&global);
        let runtime = self.deps.manager.state(&a.model);
        let slots = runtime.map_or(1, |r| r.slots_total.max(1));
        let fair = self.fair();

        let mut state = self.lock();
        if state.settled != settled {
            return None;
        }
        let user = state.users.get(&a.user_id);
        let (requests, reserved) = user.map_or((0, 0), |u| (u.requests, u.reserved));
        // Even an empty request needs a token to be left.
        let wanted = u64::from(a.estimated_tokens).max(1);
        if spent.saturating_add(reserved).saturating_add(wanted) > a.plan.tokens_per_day {
            let retry_after = until_next_day(self.deps.clock.now());
            return Some(Err(AdmissionError::TokensPerDay { retry_after }));
        }
        let by_key = a.api_key_id.and_then(|k| state.keys.get(&k)).copied();
        let key_full = per_key > 0 && by_key.unwrap_or(0) >= per_key;
        if requests >= a.plan.concurrent_streams || key_full {
            return Some(Err(AdmissionError::Concurrency));
        }
        if let Some(queue) = state.queues.get(a.model.as_str()) {
            // Requests that a free slot is about to take are not waiting.
            let taken = queue.active.saturating_add(count(queue.schedule.len()));
            if taken >= slots.saturating_add(max_depth) {
                let retry_after = queue.retry_after(slots, max_wait);
                return Some(Err(AdmissionError::QueueFull { retry_after }));
            }
        }

        let claim = Claim {
            user: a.user_id,
            key: a.api_key_id,
            tokens: wanted,
            _shared: shared.cloned(),
        };
        let user = state.users.entry(claim.user).or_default();
        user.requests += 1;
        user.reserved += claim.tokens;
        if let Some(key) = claim.key {
            *state.keys.entry(key).or_default() += 1;
        }
        state.last_id += 1;
        let id = state.last_id;
        let model: Arc<str> = a.model.as_str().into();
        let queue = state.queues.entry(model.clone()).or_default();
        let (grant, granted) = oneshot::channel();
        let status = watch::Sender::new(QueueStatus::default());
        let since = Instant::now();
        queue.schedule.push(id, a.priority, a.user_id);
        queue.waiters.insert(
            id,
            Waiter {
                claim,
                priority: a.priority,
                since,
                status: status.clone(),
                grant,
            },
        );
        queue.publish(&model, fair);
        if !std::mem::replace(&mut queue.dispatching, true) {
            tokio::spawn(self.clone().dispatch(model.clone()));
        }
        drop(state);

        let place = Place {
            inner: self.clone(),
            model,
            id,
        };
        let ready = async move {
            let _place = place;
            match tokio::time::timeout_at(since + max_wait, granted).await {
                Ok(Ok(result)) => result,
                // The dispatcher died.
                Ok(Err(_)) => Err(AdmissionError::Backend(BackendError::unavailable(
                    "the queue was closed".to_owned(),
                ))),
                Err(_) => Err(AdmissionError::QueueTimeout),
            }
        };
        Some(Ok(QueueTicket::new(status.subscribe(), ready.boxed())))
    }

    /// Serves the queue of one model until it is empty.
    async fn dispatch(self: Arc<Self>, model: Arc<str>) {
        let mut service = Service {
            inner: self.clone(),
            model: model.clone(),
            done: false,
        };
        loop {
            let full = {
                let mut state = self.lock();
                let Some(queue) = state.queues.get_mut(&model) else {
                    break;
                };
                if queue.waiters.is_empty() {
                    queue.dispatching = false;
                    service.done = true;
                    break;
                }
                // With no lease out, only a look at the backend can tell.
                let full = queue.active > 0 && queue.active >= queue.slots;
                full.then(|| queue.released.clone())
            };
            if let Some(released) = full {
                released.notified().await;
                continue;
            }
            // Asked for every lease: the manager protects a model it has just given out. Not
            // abandoned when the queue empties, because a started load should finish.
            match self.deps.manager.ensure_loaded(&model).await {
                Ok(backend) => {
                    if !self.grant(&model, backend) {
                        tokio::time::sleep(BUSY_POLL).await;
                    }
                }
                Err(error) => {
                    tracing::warn!(model = &*model, %error, "cannot serve the waiting requests");
                    self.refuse_all(&model, &error, false);
                }
            }
        }
    }

    /// Gives a slot of `backend` to the next request. `false` = the backend is still busy.
    fn grant(self: &Arc<Self>, model: &Arc<str>, backend: Arc<dyn Backend>) -> bool {
        let fair = self.fair();
        let capacity = backend.capacity();
        let slots = capacity.slots_total.max(1);
        let mut state = self.lock();
        let Some(queue) = state.queues.get_mut(model) else {
            return true;
        };
        queue.slots = slots;
        if queue.active >= slots {
            return true; // the dispatcher waits for a release
        }
        if capacity.slots_busy >= slots {
            return false;
        }
        let next = queue.schedule.pop(fair);
        let Some(waiter) = next.and_then(|id| queue.waiters.remove(&id)) else {
            return true;
        };
        queue.active += 1;
        queue.publish(model, fair);
        drop(state);

        metrics::histogram!(
            "manthan_queue_wait_seconds",
            "model" => model.clone(),
            "priority" => class_name(waiter.priority),
        )
        .record(waiter.since.elapsed().as_secs_f64());
        let held = Held {
            inner: self.clone(),
            model: model.clone(),
            claim: waiter.claim,
            since: Instant::now(),
            runtime: Handle::current(),
        };
        // If nobody waits any more, the lease comes back and is dropped here.
        let _ = waiter
            .grant
            .send(Ok(Lease::new(backend, Some(Box::new(held)))));
        true
    }

    /// `stopped` = the dispatcher ends too, and the next request starts another one.
    fn refuse_all(&self, model: &Arc<str>, error: &BackendError, stopped: bool) {
        let mut state = self.lock();
        let Some(queue) = state.queues.get_mut(model) else {
            return;
        };
        queue.dispatching = !stopped;
        queue.schedule = Schedule::default();
        let waiters = std::mem::take(&mut queue.waiters);
        queue.publish(model, true);
        for waiter in waiters.values() {
            state.release(&waiter.claim);
        }
        drop(state);
        for waiter in waiters.into_values() {
            let _ = waiter.grant.send(Err(error.clone().into()));
        }
    }
}

/// A running dispatcher. If it dies (a panic in the manager, or the runtime stops), its queue must
/// not wait for it.
struct Service {
    inner: Arc<Inner>,
    model: Arc<str>,
    done: bool,
}

impl Drop for Service {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        let error = BackendError::unavailable("the dispatcher stopped".to_owned());
        self.inner.refuse_all(&self.model, &error, true);
    }
}

/// A request's place in the queue, owned by its ticket.
struct Place {
    inner: Arc<Inner>,
    model: Arc<str>,
    id: u64,
}

impl Drop for Place {
    fn drop(&mut self) {
        let fair = self.inner.fair();
        let mut state = self.inner.lock();
        let Some(queue) = state.queues.get_mut(&self.model) else {
            return;
        };
        // Once granted or refused, it is no longer here.
        let Some(waiter) = queue.waiters.remove(&self.id) else {
            return;
        };
        queue.schedule.remove(self.id);
        queue.publish(&self.model, fair);
        state.release(&waiter.claim);
    }
}

/// A slot in use.
struct Held {
    inner: Arc<Inner>,
    model: Arc<str>,
    claim: Claim,
    since: Instant,
    runtime: Handle,
}

impl LeaseGuard for Held {
    fn finish(self: Box<Self>, prompt_tokens: u32, completion_tokens: u32) {
        let runtime = self.runtime.clone();
        let mut record = async move {
            let Inner { deps, .. } = &*self.inner;
            let key = daily_key(self.claim.user, deps.clock.now());
            let tokens = u64::from(prompt_tokens) + u64::from(completion_tokens);
            deps.store.add_daily(&key, tokens).await;
            // Only now: until the usage is counted, the reservation stands for it.
            drop(self);
        }
        .boxed();
        // In memory this is done at once; a remote store needs a task.
        if (&mut record).now_or_never().is_none() {
            runtime.spawn(record);
        }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let mut state = self.inner.lock();
        state.release(&self.claim);
        if let Some(queue) = state.queues.get_mut(&self.model) {
            queue.active -= 1;
            let held = self.since.elapsed();
            queue.hold = if queue.hold.is_zero() {
                held
            } else {
                (queue.hold * 3 + held) / 4
            };
            queue.released.notify_one();
        }
    }
}

#[cfg(test)]
mod context_tests {
    use std::sync::Arc;

    use manthan_db::PlanLimits;
    use manthan_protocol::ids::{RequestId, UserId};
    use manthan_protocol::manthan::{Priority, Role};

    use super::{Admission, context};

    /// Row 50: rules with `roles` (e.g. on `limits.max_concurrent_per_key`) see the caller's role.
    #[test]
    fn the_flag_context_carries_the_role() {
        let user_id = UserId::new_v7();
        let admission = Admission {
            request_id: RequestId::new_v7(),
            user_id,
            api_key_id: None,
            role: Role::Admin,
            plan: Arc::new(PlanLimits {
                tokens_per_month: 0,
                plan_id: uuid::Uuid::nil(),
                name: "free".to_owned(),
                rpm: 1,
                tokens_per_day: 1,
                concurrent_streams: 1,
                max_context: 1,
                max_output_tokens: 1,
                allowed_models: vec![],
                priority_max: Priority::Interactive,
            }),
            model: "m".to_owned(),
            priority: Priority::Interactive,
            estimated_tokens: 1,
        };
        let who = context(&admission);
        assert_eq!(who.role, Some(Role::Admin));
        assert_eq!(who.user_id, Some(user_id));
        assert_eq!(who.plan.as_deref(), Some("free"));
    }
}
