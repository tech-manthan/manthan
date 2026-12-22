//! Who is calling, and what the route allows (`docs/specs/api.md` § Authentication).
//!
//! No extractor here reads cookies: only `/auth/refresh` and `/auth/logout` do, in their
//! handlers (T-CSRF-02).

use std::net::IpAddr;

use axum::extract::FromRequestParts;
use http::request::Parts;
use http::{HeaderMap, header};
use manthan_auth::{AuthMethod, Principal, RequestMeta};
use manthan_db::ClientKind;
use manthan_flags::EvalContext;
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::{RequestId, UserId};
use manthan_protocol::manthan::ApiKeyScope;

use crate::AppState;
use crate::error::ApiError;

/// The client IP resolved by the edge middleware.
#[derive(Debug, Clone, Copy)]
pub struct ClientIp(pub Option<IpAddr>);

/// The facts about a request that auth needs. Never fails.
#[derive(Debug, Clone)]
pub struct Meta(pub RequestMeta);

impl Meta {
    pub(crate) fn from_parts(parts: &Parts) -> Self {
        let request_id = parts
            .extensions
            .get::<RequestId>()
            .copied()
            .unwrap_or_else(RequestId::new_v7);
        let ip = parts.extensions.get::<ClientIp>().and_then(|c| c.0);
        Self(RequestMeta {
            request_id,
            ip,
            user_agent: header_text(&parts.headers, header::USER_AGENT.as_str())
                .chars()
                .take(512)
                .collect(),
            origin: parts
                .headers
                .get(header::ORIGIN)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned),
        })
    }
}

pub(crate) fn header_text<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
}

impl<S: Send + Sync> FromRequestParts<S> for Meta {
    type Rejection = std::convert::Infallible;

    fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> impl Future<Output = Result<Self, Self::Rejection>> + Send {
        std::future::ready(Ok(Self::from_parts(parts)))
    }
}

/// An authenticated caller: `Authorization: Bearer` (JWT or `mk_live_…`).
#[derive(Debug, Clone)]
pub struct Caller {
    /// The account and credential.
    pub principal: Principal,
    /// Request facts.
    pub meta: RequestMeta,
}

/// The flag context of the authenticated caller, left in the request extensions.
#[derive(Clone, Debug)]
pub struct CallerContext(pub EvalContext);

impl FromRequestParts<AppState> for Caller {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let Meta(meta) = Meta::from_parts(parts);
        let value = header_text(&parts.headers, header::AUTHORIZATION.as_str());
        // The scheme is case-insensitive (RFC 9110 § 11.1).
        let bearer = value
            .get(..7)
            .filter(|scheme| scheme.eq_ignore_ascii_case("bearer "))
            .map(|_| value[7..].trim())
            .filter(|b| !b.is_empty());
        let Some(bearer) = bearer else {
            state.metrics.auth_failure(ErrorCode::MissingCredentials);
            return Err(ApiError::new(ErrorCode::MissingCredentials));
        };
        match state.auth.authenticate_bearer(bearer, &meta).await {
            Ok(principal) => {
                let caller = Self { principal, meta };
                // The body limit of model routes is evaluated for this caller (L2).
                parts.extensions.insert(CallerContext(caller.who()));
                Ok(caller)
            }
            Err(error) => {
                state.metrics.auth_failure(error.code);
                Err(error.into())
            }
        }
    }
}

impl Caller {
    /// The public id of the user.
    #[must_use]
    pub fn user_id(&self) -> UserId {
        UserId::from_uuid(self.principal.user.id)
    }

    /// The flag context of the caller: user, current role (from the DB) and plan.
    #[must_use]
    pub fn who(&self) -> EvalContext {
        EvalContext {
            user_id: Some(self.user_id()),
            role: Some(self.principal.user.role),
            plan: Some(self.principal.user.plan.name.clone()),
        }
    }

    /// `key[scope]|jwt`.
    ///
    /// # Errors
    /// `insufficient_scope` for a key without the scope.
    pub fn key_or_jwt(&self, scope: ApiKeyScope) -> Result<(), ApiError> {
        match &self.principal.via {
            AuthMethod::ApiKey(key) if !key.scopes.contains(&scope) => {
                Err(ApiError::new(ErrorCode::InsufficientScope))
            }
            _ => Ok(()),
        }
    }

    /// `jwt` only.
    ///
    /// # Errors
    /// `api_key_not_allowed` for an API key.
    pub fn jwt(&self) -> Result<(), ApiError> {
        match self.principal.via {
            AuthMethod::ApiKey(_) => Err(ApiError::new(ErrorCode::ApiKeyNotAllowed)),
            AuthMethod::AccessToken { .. } => Ok(()),
        }
    }

    /// Whether the session came from the device flow.
    #[must_use]
    pub fn is_device(&self) -> bool {
        matches!(
            self.principal.via,
            AuthMethod::AccessToken {
                client_kind: ClientKind::Device,
                ..
            }
        )
    }

    /// `jwt` from a session that is not a device-flow session (R4-2).
    ///
    /// # Errors
    /// `api_key_not_allowed` or `device_session_not_allowed`.
    pub fn jwt_not_device(&self) -> Result<(), ApiError> {
        self.jwt()?;
        if self.is_device() {
            return Err(ApiError::new(ErrorCode::DeviceSessionNotAllowed));
        }
        Ok(())
    }

    /// `admin`: a JWT whose user is an admin with a verified email (R4-3), not from the device
    /// flow unless `auth.device_flow.allow_admin` (R4-2). The role is the DB's (GAP-06).
    ///
    /// # Errors
    /// `api_key_not_allowed`, `admin_required`, `email_not_verified`, `device_session_not_allowed`.
    pub fn admin(&self, state: &AppState) -> Result<(), ApiError> {
        manthan_auth::require_admin(&self.principal, state.flags.as_ref()).map_err(ApiError::from)
    }
}
