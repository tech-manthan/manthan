use async_trait::async_trait;
use manthan_config::Secret;
use manthan_protocol::time::UnixMillis;
use uuid::Uuid;

use crate::{AuthError, UserAuth};

/// EdDSA access JWTs (ADR-0007): `iss` = `public_url`, `aud` = `auth.jwt.audience`, 15 minutes.
pub trait TokenService: Send + Sync + 'static {
    /// Returns the JWT and its expiry. `auth_time` is the family's last password check.
    fn issue_access(
        &self,
        user: &UserAuth,
        session_family: Uuid,
        auth_time: UnixMillis,
        now: UnixMillis,
    ) -> Result<(Secret<String>, UnixMillis), AuthError>;

    /// Checks signature, `alg`, `kid`, `iss`, `aud`, `exp` (with leeway) and the set of revoked
    /// families.
    fn verify_access(&self, jwt: &str, now: UnixMillis) -> Result<AccessClaims, AuthError>;
}

/// What a valid access token says. Role, status and plan are deliberately not in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessClaims {
    /// `sub`.
    pub user_id: Uuid,
    /// `sid`.
    pub session_family: Uuid,
    /// Last password check.
    pub auth_time: UnixMillis,
    /// `exp`.
    pub expires_at: UnixMillis,
    /// Unique token id.
    pub jti: String,
}

/// Argon2id (ADR-0008). Runs on `spawn_blocking`, bounded by `auth.password.max_concurrent_hashes`.
#[async_trait]
pub trait PasswordHasher: Send + Sync + 'static {
    /// Returns a PHC string.
    async fn hash(&self, password: Secret<String>) -> Result<String, AuthError>;

    /// Compares with a stored PHC string.
    async fn verify(&self, password: Secret<String>, phc: &str)
    -> Result<PasswordCheck, AuthError>;

    /// Costs the same as `verify`, for unknown accounts (no timing oracle).
    async fn verify_dummy(&self, password: Secret<String>);
}

/// Result of [`PasswordHasher::verify`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PasswordCheck {
    /// The password matches.
    pub ok: bool,
    /// The stored parameters are weaker than the configuration.
    pub needs_rehash: bool,
}
