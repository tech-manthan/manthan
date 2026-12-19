use std::sync::Arc;

use async_trait::async_trait;
use manthan_db::RepoError;
use manthan_protocol::manthan::admin::ModelRuntime;
use tokio::sync::watch;

use crate::{Backend, BackendError};

/// Owns sidecar lifecycles and the memory budget.
#[async_trait]
pub trait ModelManager: Send + Sync + 'static {
    /// Returns a ready backend, loading it (and evicting least recently used `on_demand` models)
    /// if needed. This can take minutes; the gateway sends keep-alives meanwhile.
    async fn ensure_loaded(&self, model: &str) -> Result<Arc<dyn Backend>, BackendError>;

    /// Stops a model. Without `force` it waits for running requests.
    async fn unload(&self, model: &str, force: bool) -> Result<(), BackendError>;

    /// `None` = unknown model.
    fn state(&self, model: &str) -> Option<ModelRuntime>;

    /// Fires on any state change (for stats, metrics and readiness).
    fn subscribe(&self) -> watch::Receiver<u64>;

    /// Re-reads the model rows after they changed; stops models that are gone.
    async fn reload(&self) -> Result<(), RepoError>;

    /// Stops every sidecar. Returns when the processes are gone.
    async fn shutdown(&self);
}
