//! Fakes: the mock backend and a manager over a fixed set of backends.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use manthan_db::RepoError;
use manthan_protocol::manthan::admin::{ModelRuntime, ModelState};
use tokio::sync::watch;

pub use crate::mock::{MockBackend, MockBehaviour, MockFailure, MockToolCall};
use crate::{Backend, BackendError, ModelManager};

/// Serves a fixed set of backends. Models start unloaded.
pub struct StaticModelManager {
    backends: BTreeMap<String, Arc<dyn Backend>>,
    states: Mutex<BTreeMap<String, ModelState>>,
    load_delay: Duration,
    version: watch::Sender<u64>,
}

impl StaticModelManager {
    /// Serves these backends under their model names.
    pub fn new(backends: impl IntoIterator<Item = Arc<dyn Backend>>) -> Self {
        let named = backends.into_iter().map(|b| (b.model_name().to_owned(), b));
        Self {
            backends: named.collect(),
            states: Mutex::default(),
            load_delay: Duration::ZERO,
            version: watch::Sender::new(0),
        }
    }

    /// Serves one default [`MockBackend`] per name.
    pub fn mock(models: &[&str]) -> Self {
        Self::new(
            models
                .iter()
                .map(|name| Arc::new(MockBackend::new(*name)) as Arc<dyn Backend>),
        )
    }

    /// Makes loading an unloaded model take this long.
    #[must_use]
    pub fn with_load_delay(mut self, delay: Duration) -> Self {
        self.load_delay = delay;
        self
    }

    fn model_state(&self, model: &str) -> ModelState {
        let states = self.states.lock().unwrap_or_else(PoisonError::into_inner);
        states.get(model).copied().unwrap_or(ModelState::Unloaded)
    }

    fn set_state(&self, model: &str, state: ModelState) {
        self.states
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(model.to_owned(), state);
        self.version.send_modify(|v| *v += 1);
    }

    fn backend(&self, model: &str) -> Result<&Arc<dyn Backend>, BackendError> {
        self.backends
            .get(model)
            .ok_or_else(|| BackendError::unavailable(format!("unknown model {model}")))
    }
}

#[async_trait]
impl ModelManager for StaticModelManager {
    async fn ensure_loaded(&self, model: &str) -> Result<Arc<dyn Backend>, BackendError> {
        let backend = self.backend(model)?;
        if self.model_state(model) != ModelState::Ready {
            self.set_state(model, ModelState::Loading);
            if !self.load_delay.is_zero() {
                tokio::time::sleep(self.load_delay).await;
            }
            self.set_state(model, ModelState::Ready);
        }
        Ok(backend.clone())
    }

    async fn unload(&self, model: &str, _force: bool) -> Result<(), BackendError> {
        self.backend(model)?;
        self.set_state(model, ModelState::Unloaded);
        Ok(())
    }

    fn state(&self, model: &str) -> Option<ModelRuntime> {
        let capacity = self.backends.get(model)?.capacity();
        Some(ModelRuntime {
            state: self.model_state(model),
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

    async fn shutdown(&self) {
        for model in self.backends.keys() {
            self.set_state(model, ModelState::Unloaded);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn models_load_and_unload() {
        let manager = StaticModelManager::mock(&["m"]);
        let state = |m: &str| manager.state(m).map(|r| r.state);
        assert_eq!(state("m"), Some(ModelState::Unloaded));
        assert_eq!(state("x"), None);
        let changes = manager.subscribe();
        let backend = manager.ensure_loaded("m").await.unwrap();
        assert_eq!(backend.model_name(), "m");
        assert_eq!(state("m"), Some(ModelState::Ready));
        assert!(changes.has_changed().unwrap());
        assert!(manager.ensure_loaded("x").await.is_err());
        manager.shutdown().await;
        assert_eq!(state("m"), Some(ModelState::Unloaded));
    }
}
