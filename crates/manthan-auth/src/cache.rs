use std::sync::Arc;

use uuid::Uuid;

use crate::{ApiKeyAuth, UserAuth};

/// Short-lived cache of API-key and user lookups. Entries live at most 5 seconds.
///
/// The `invalidate_*` methods run before the call that made them necessary returns: key revoke,
/// user disable, delete or role change, and session revoke.
pub trait CredentialCache: Send + Sync + 'static {
    /// Found keys only; misses are not cached.
    fn get_api_key(&self, prefix: &str) -> Option<Arc<ApiKeyAuth>>;
    /// Stores a key under its prefix.
    fn put_api_key(&self, prefix: &str, value: Arc<ApiKeyAuth>);
    /// Role, status and plan: the authorisation source.
    fn get_user(&self, id: Uuid) -> Option<Arc<UserAuth>>;
    /// Stores a user.
    fn put_user(&self, id: Uuid, value: Arc<UserAuth>);
    /// Forgets one key.
    fn invalidate_api_key(&self, prefix: &str);
    /// Forgets one user.
    fn invalidate_user(&self, id: Uuid);
    /// Forgets every key, when `auth.api_keys.enabled` changes.
    fn clear_api_keys(&self);
}
