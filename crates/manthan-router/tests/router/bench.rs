//! A router with everything around it under the test's control.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use manthan_backends::{Backend, BackendError, MockBackend, MockBehaviour, ModelManager};
use manthan_db::testing::{MemoryDb, PLAN_MEMBER};
use manthan_db::{ModelSettings, ModelSource, NewModel, PlanLimits, RepoError, Repos};
use manthan_flags::testing::StaticFlags;
use manthan_protocol::ids::{RequestId, UserId};
use manthan_protocol::manthan::admin::{BackendKind, LoadMode, ModelRuntime, ModelState};
use manthan_protocol::manthan::{Priority, Role};
use manthan_protocol::time::{FakeClock, UnixMillis};
use manthan_router::{
    Admission, AdmissionError, Lease, MemoryRateLimitStore, QueueRouter, QueueStats, QueueTicket,
    Router as _, RouterDeps,
};
use tokio::sync::watch;
use uuid::Uuid;

/// 2026-12-19 00:00 UTC.
pub const MIDNIGHT: UnixMillis = UnixMillis(1_797_638_400_000);

/// What the next load of a model does.
#[derive(Clone, Copy)]
pub enum Load {
    Takes(Duration),
    Fails,
    Panics,
}

/// Mock backends that load as told; at once by default.
#[derive(Default)]
pub struct TestManager {
    pub backends: BTreeMap<String, Arc<MockBackend>>,
    pub loads: Mutex<HashMap<String, Load>>,
    /// Finished slow loads.
    pub loaded: AtomicU32,
    version: watch::Sender<u64>,
}

#[async_trait]
impl ModelManager for TestManager {
    async fn ensure_loaded(&self, model: &str) -> Result<Arc<dyn Backend>, BackendError> {
        let unknown = || BackendError::unavailable("unknown model".to_owned());
        let backend = self.backends.get(model).ok_or_else(unknown)?.clone();
        let load = self.loads.lock().unwrap().get(model).copied();
        match load {
            None => {}
            Some(Load::Takes(time)) => {
                tokio::time::sleep(time).await;
                self.loads.lock().unwrap().remove(model);
                self.loaded.fetch_add(1, Ordering::SeqCst);
            }
            Some(Load::Fails) => return Err(BackendError::unavailable("no memory".to_owned())),
            Some(Load::Panics) => panic!("a bug in the manager"),
        }
        Ok(backend)
    }

    async fn unload(&self, _: &str, _: bool) -> Result<(), BackendError> {
        Ok(())
    }

    fn state(&self, model: &str) -> Option<ModelRuntime> {
        let capacity = self.backends.get(model)?.capacity();
        let loading = self.loads.lock().unwrap().contains_key(model);
        Some(ModelRuntime {
            state: if loading {
                ModelState::Loading
            } else {
                ModelState::Ready
            },
            slots_total: capacity.slots_total,
            slots_busy: capacity.slots_busy,
            queue_depth: 0,
            loaded_at: None,
            last_error: None,
        })
    }

    fn subscribe(&self) -> watch::Receiver<u64> {
        self.version.subscribe()
    }

    async fn reload(&self) -> Result<(), RepoError> {
        Ok(())
    }

    async fn shutdown(&self) {}
}

pub struct Bench {
    pub router: Arc<QueueRouter>,
    pub manager: Arc<TestManager>,
    pub flags: Arc<StaticFlags>,
    pub clock: Arc<FakeClock>,
    pub repos: Repos,
}

impl Bench {
    /// Models `a` and `b` with this many slots each. The clock stands at midnight UTC.
    pub async fn new(slots: u32) -> Self {
        let backends = ["a", "b"].map(|name| {
            let behaviour = MockBehaviour {
                slots,
                ..MockBehaviour::default()
            };
            (
                name.to_owned(),
                Arc::new(MockBackend::with(name, behaviour)),
            )
        });
        let manager = Arc::new(TestManager {
            backends: backends.into(),
            ..TestManager::default()
        });
        let (flags, clock) = (Arc::default(), Arc::new(FakeClock::new(MIDNIGHT)));
        let repos = MemoryDb::repos();
        let deps = deps(&repos, &manager, &flags, &clock);
        Self {
            router: Arc::new(QueueRouter::start(deps).await.unwrap()),
            manager,
            flags,
            clock,
            repos,
        }
    }

    pub fn deps(&self) -> RouterDeps {
        deps(&self.repos, &self.manager, &self.flags, &self.clock)
    }

    /// The error code and `Retry-After` of a refusal.
    pub async fn refusal(&self, a: Admission) -> (&'static str, u16, Duration) {
        let error = self.router.admit(a).await.expect_err("admitted");
        let retry_after = error.retry_after().expect("every 429 has Retry-After");
        (error.code().as_str(), error.code().status(), retry_after)
    }

    pub async fn admit(&self, a: Admission) -> QueueTicket {
        self.router.admit(a).await.unwrap()
    }

    pub async fn lease(&self, a: Admission) -> Lease {
        self.admit(a).await.ready().await.unwrap()
    }

    /// `(queued, active)`.
    pub fn stats(&self, model: &str) -> (u32, u32) {
        let QueueStats { queued, active } = self.router.queue_stats(model);
        (queued, active)
    }
}

fn deps(
    repos: &Repos,
    manager: &Arc<TestManager>,
    flags: &Arc<StaticFlags>,
    clock: &Arc<FakeClock>,
) -> RouterDeps {
    RouterDeps {
        models: repos.models.clone(),
        usage: repos.usage.clone(),
        flags: flags.clone(),
        manager: manager.clone(),
        store: Arc::new(MemoryRateLimitStore::new(clock.clone())),
        clock: clock.clone(),
    }
}

/// Large limits.
pub fn plan() -> PlanLimits {
    PlanLimits {
        tokens_per_month: 0,
        plan_id: PLAN_MEMBER,
        name: "member".to_owned(),
        rpm: 1_000_000,
        tokens_per_day: 1_000_000_000,
        concurrent_streams: 1000,
        max_context: 8192,
        max_output_tokens: 1024,
        allowed_models: vec!["*".to_owned()],
        priority_max: Priority::Interactive,
    }
}

/// An interactive request of 10 tokens for model `a`.
pub fn request(user: UserId, plan: &PlanLimits) -> Admission {
    Admission {
        request_id: RequestId::new_v7(),
        user_id: user,
        api_key_id: None,
        role: Role::Member,
        plan: Arc::new(plan.clone()),
        model: "a".to_owned(),
        priority: Priority::Interactive,
        estimated_tokens: 10,
    }
}

pub fn model(name: &str) -> NewModel {
    NewModel {
        id: Uuid::now_v7(),
        name: name.to_owned(),
        display_name: name.to_owned(),
        source: ModelSource::Config,
        backend: BackendKind::Mock,
        capabilities: vec!["chat".to_owned()],
        path: None,
        sha256: None,
        mmproj_path: None,
        mmproj_sha256: None,
        url: None,
        settings: ModelSettings {
            parallel: 2,
            ..ModelSettings::default()
        },
        ctx_size: 8192,
        max_context: 4096,
        max_output_tokens: 2048,
        load_mode: LoadMode::OnDemand,
        idle_unload_ms: 0,
        memory_estimate_mb: 0,
        allowed_plans: vec!["*".to_owned()],
        enabled: true,
        owned_by: "manthan".to_owned(),
        created_at: MIDNIGHT,
    }
}

/// Lets every spawned task run until it waits.
pub async fn settle() {
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
}

pub fn code(result: Result<Lease, AdmissionError>) -> &'static str {
    result.map_or_else(|e| e.code().as_str(), |_| "lease")
}
