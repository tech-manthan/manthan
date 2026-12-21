//! The device authorization flow for the CLI (RFC 8628).

use std::time::Duration;

use manthan_db::{
    Actor, ClientKind, DeviceCodeRow, DeviceStatus, NewDeviceCode, Outcome, RepoError,
};
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::error::{DeviceTokenError, DeviceTokenErrorCode, ErrorCode};
use manthan_protocol::ids::{DeviceId, UserId};
use manthan_protocol::manthan::auth::{
    DEVICE_CODE_GRANT_TYPE, DeviceApproveRequest, DeviceApproveResponse, DeviceCodeRequest,
    DeviceCodeResponse, DeviceDecision, DeviceLookupResponse, DeviceTokenRequest,
};
use manthan_protocol::time::UnixMillis;
use serde_json::json;
use uuid::Uuid;

use super::{Inner, ip_subject, optional, require_own_session, require_session};
use crate::secrets::{new_token, new_user_code, parse_user_code, sha256_hex, show_user_code};
use crate::{AttemptKey, AttemptPolicy, AuthError, IssuedTokens, Principal, RequestMeta};

const HOUR: Duration = Duration::from_hours(1);
// api.md § device/approve fixes these; they have no flag.
const WRONG_CODES: Duration = Duration::from_mins(10);
const WRONG_CODES_PER_USER: u32 = 10;
const WRONG_CODES_PER_IP: u32 = 30;
/// RFC 8628 §3.5.
const SLOW_DOWN_SECS: u32 = 5;
const USER_CODE_TRIES: u32 = 5;

fn refuse(error: DeviceTokenErrorCode, description: &str) -> DeviceTokenError {
    DeviceTokenError {
        error,
        error_description: Some(description.to_owned()),
    }
}

/// The RFC has no code for a server error. The client should simply poll again; the cause is in
/// the log.
fn poll_again(error: &AuthError) -> DeviceTokenError {
    tracing::error!(%error, "a device token request failed");
    refuse(
        DeviceTokenErrorCode::SlowDown,
        "Temporary problem. Try again later.",
    )
}

impl Inner {
    fn device_flow_enabled(&self) -> Result<(), AuthError> {
        if self.flags.auth_device_flow_enabled(&EvalContext::default()) {
            Ok(())
        } else {
            Err(AuthError::disabled("auth.device_flow.enabled"))
        }
    }

    pub(super) async fn device_start(
        &self,
        req: DeviceCodeRequest,
        meta: &RequestMeta,
    ) -> Result<DeviceCodeResponse, AuthError> {
        self.device_flow_enabled()?;
        if !self.settings.device_client_ids.contains(&req.client_id) {
            return Err(AuthError::new(ErrorCode::InvalidBody).param("client_id"));
        }
        let cx = EvalContext::default();
        // Stored and shown as the /64 for IPv6, so that the cap on pending codes counts the same
        // client as every other limit (R4-4).
        let ip = ip_subject(meta);
        let calls = self.flags.auth_device_flow_per_ip_limit(&cx);
        self.attempt("device_code_ip", ip.clone(), calls, HOUR)?;

        let _one_at_a_time = self.login_turns.lock(format!("device {ip}")).await;
        let now = self.now();
        let codes = &self.repos.device_codes;
        // Also frees the user codes of forgotten requests.
        codes.expire_before(now).await?;
        let ttl = self.flags.auth_device_flow_code_ttl(&cx);
        let pending = codes.count_pending_for_ip(&ip, now).await?;
        if pending >= u64::from(self.flags.auth_device_flow_max_pending_per_ip(&cx)) {
            return Err(AuthError::too_many(ttl));
        }
        let interval = self.flags.auth_device_flow_poll_interval(&cx).as_secs();
        let device_code = new_token();
        let template = NewDeviceCode {
            id: Uuid::now_v7(),
            device_code_hash: sha256_hex(device_code.expose()),
            user_code: String::new(),
            client_id: req.client_id,
            scopes: Vec::new(), // Phase 1 ignores `scope`.
            interval_secs: u32::try_from(interval).unwrap_or(u32::MAX).max(1),
            ip,
            created_at: now,
            expires_at: now.saturating_add(ttl),
        };
        let row = self.store_device_code(template).await?;
        let user_code = show_user_code(&row.user_code);
        let page = self.link("/device");
        Ok(DeviceCodeResponse {
            device_code: device_code.into_inner(),
            verification_uri_complete: format!("{page}?user_code={user_code}"),
            verification_uri: page,
            user_code,
            expires_in: ttl.as_secs(),
            interval: u64::from(row.interval_secs),
        })
    }

    async fn store_device_code(&self, template: NewDeviceCode) -> Result<DeviceCodeRow, AuthError> {
        let mut tries = 0;
        loop {
            let new = NewDeviceCode {
                user_code: new_user_code(),
                ..template.clone()
            };
            tries += 1;
            match self.repos.device_codes.create(new).await {
                Err(RepoError::Conflict("user_code")) if tries < USER_CODE_TRIES => {}
                other => return Ok(other?),
            }
        }
    }

    /// The pending request behind a typed code. Wrong codes count, per user and per IP, over both
    /// endpoints (GAP-07).
    async fn pending_device(
        &self,
        who: &Principal,
        typed: &str,
        meta: &RequestMeta,
    ) -> Result<DeviceCodeRow, AuthError> {
        let limits = [
            ("device_user", who.user.id.to_string(), WRONG_CODES_PER_USER),
            ("device_ip", ip_subject(meta), WRONG_CODES_PER_IP),
        ]
        .map(|(scope, subject, max)| {
            let window = WRONG_CODES;
            let policy = AttemptPolicy::Window { max, window };
            (AttemptKey { scope, subject }, policy)
        });
        // One guess at a time, or parallel guesses would all pass the check.
        let _turn = self
            .login_turns
            .lock(format!("user code {}", who.user.id))
            .await;
        for (key, policy) in &limits {
            self.allowed(key, policy)?;
        }
        let found = match parse_user_code(typed) {
            Some(code) => {
                let codes = &self.repos.device_codes;
                optional(codes.find_pending_by_user_code(&code, self.now()).await)?
            }
            None => None,
        };
        found.ok_or_else(|| {
            for (key, policy) in &limits {
                self.attempts.record_failure(key, policy);
            }
            AuthError::new(ErrorCode::InvalidUserCode).param("user_code")
        })
    }

    pub(super) async fn device_lookup(
        &self,
        who: &Principal,
        user_code: &str,
        meta: &RequestMeta,
    ) -> Result<DeviceLookupResponse, AuthError> {
        require_session(who)?;
        self.device_flow_enabled()?;
        let row = self.pending_device(who, user_code, meta).await?;
        Ok(DeviceLookupResponse {
            user_code: show_user_code(&row.user_code),
            client_id: row.client_id,
            status: row.status.as_str().to_owned(),
            ip: row.ip,
            created_at: row.created_at.as_secs(),
            expires_at: row.expires_at.as_secs(),
        })
    }

    pub(super) async fn device_decide(
        &self,
        who: &Principal,
        req: &DeviceApproveRequest,
        meta: &RequestMeta,
    ) -> Result<DeviceApproveResponse, AuthError> {
        let session = require_own_session(who)?;
        self.device_flow_enabled()?;
        let row = self.pending_device(who, &req.user_code, meta).await?;
        let (approve, action) = match req.decision {
            DeviceDecision::Approve => (true, "device.approve"),
            DeviceDecision::Deny => (false, "device.deny"),
        };
        let _user = self.user_locks.lock(who.user.id).await;
        self.still_valid(who).await?;
        let codes = &self.repos.device_codes;
        let family = Some(session.family);
        let decided = codes.decide(row.id, who.user.id, approve, family, self.now());
        let decided = decided.await;
        let row = match decided {
            Err(RepoError::Conflict("decided")) => return Err(ErrorCode::AlreadyDecided.into()),
            other => other?,
        };
        self.record(
            meta,
            who.actor(),
            action,
            ("device_code", &DeviceId::from_uuid(row.id)),
            Outcome::Success,
            json!({"client_id": row.client_id, "device_ip": row.ip}),
        )
        .await?;
        Ok(DeviceApproveResponse {
            status: row.status.as_str().to_owned(),
        })
    }

    pub(super) async fn device_token(
        &self,
        req: &DeviceTokenRequest,
        meta: &RequestMeta,
    ) -> Result<IssuedTokens, DeviceTokenError> {
        use DeviceTokenErrorCode as E;
        if req.device_code.is_empty() || req.client_id.is_empty() {
            let text = "device_code and client_id are required.";
            return Err(refuse(E::InvalidRequest, text));
        }
        if req.grant_type != DEVICE_CODE_GRANT_TYPE {
            return Err(refuse(E::UnsupportedGrantType, "Unsupported grant_type."));
        }
        if !self.settings.device_client_ids.contains(&req.client_id) {
            return Err(refuse(E::InvalidClient, "Unknown client_id."));
        }
        if self.device_flow_enabled().is_err() {
            return Err(refuse(E::AccessDenied, "Device login is turned off."));
        }
        let unknown = || refuse(E::InvalidGrant, "Unknown or already used device_code.");
        let hash = sha256_hex(&req.device_code);
        let find = async || {
            let found = self.repos.device_codes.find_by_device_hash(&hash).await;
            let found = optional(found).map_err(|e| poll_again(&e))?;
            found
                .filter(|row| row.client_id == req.client_id)
                .ok_or_else(unknown)
        };
        let id = find().await?.id;
        // One poll at a time per code, then look again.
        let _poll = self.family_locks.lock(id).await;
        let row = find().await?;
        let now = self.now();
        match row.status {
            DeviceStatus::Consumed => Err(unknown()),
            DeviceStatus::Denied => Err(refuse(E::AccessDenied, "The request was denied.")),
            DeviceStatus::Expired => Err(refuse(E::ExpiredToken, "The device_code has expired.")),
            _ if now >= row.expires_at => {
                Err(refuse(E::ExpiredToken, "The device_code has expired."))
            }
            DeviceStatus::Pending => Err(self.still_pending(&row, now).await),
            DeviceStatus::Approved => self.device_session(&row, meta).await,
        }
    }

    async fn still_pending(&self, row: &DeviceCodeRow, now: UnixMillis) -> DeviceTokenError {
        let wait = Duration::from_secs(u64::from(row.interval_secs));
        let too_fast = row
            .last_polled_at
            .is_some_and(|t| t.saturating_add(wait) > now);
        let interval = too_fast.then(|| row.interval_secs.saturating_add(SLOW_DOWN_SECS));
        let codes = &self.repos.device_codes;
        if let Err(error) = codes.record_poll(row.id, now, interval).await {
            return poll_again(&error.into());
        }
        if too_fast {
            refuse(DeviceTokenErrorCode::SlowDown, "Poll less often.")
        } else {
            let text = "The user has not decided yet.";
            refuse(DeviceTokenErrorCode::AuthorizationPending, text)
        }
    }

    /// Exchanges an approved code for tokens, once.
    async fn device_session(
        &self,
        row: &DeviceCodeRow,
        meta: &RequestMeta,
    ) -> Result<IssuedTokens, DeviceTokenError> {
        let denied = || {
            let text = "The approval is no longer valid.";
            refuse(DeviceTokenErrorCode::AccessDenied, text)
        };
        let (Some(user), Some(decided_at)) = (row.user_id, row.decided_at) else {
            return Err(denied());
        };
        let _user = self.user_locks.lock(user).await;
        // After the wait: the code may have expired meanwhile.
        let now = self.now();
        // Approved with a session that has been revoked since, e.g. by a password reset. The
        // database checks again, for revocations by another process or before a restart.
        if self.sessions.revoked_since(user, decided_at) {
            return Err(denied());
        }
        match self.repos.device_codes.consume(row.id, now).await {
            Ok(_) => {}
            // The approving family, or a session of the user, was revoked since; or the user is
            // not active.
            Err(RepoError::Conflict("approval_revoked") | RepoError::NotFound) => {
                return Err(denied());
            }
            Err(RepoError::Conflict(_)) if row.expires_at <= now => {
                let text = "The device_code has expired.";
                return Err(refuse(DeviceTokenErrorCode::ExpiredToken, text));
            }
            Err(RepoError::Conflict(_)) => {
                let text = "Unknown or already used device_code.";
                return Err(refuse(DeviceTokenErrorCode::InvalidGrant, text));
            }
            Err(other) => return Err(poll_again(&other.into())),
        }
        let issued = async {
            let account = self.account(user).await?;
            // Nobody typed a password on this device, so this session never counts as a recent
            // login.
            let never = UnixMillis(0);
            let kind = ClientKind::Device;
            let tokens = self
                .open_session(&account, kind, never, meta, now, None)
                .await?;
            self.record(
                meta,
                Actor::User(user),
                "device.token_issued",
                ("device_code", &DeviceId::from_uuid(row.id)),
                Outcome::Success,
                json!({"client_id": row.client_id, "user_id": UserId::from_uuid(user)}),
            )
            .await?;
            Ok(tokens)
        };
        issued.await.map_err(|e: AuthError| match e.code {
            // The user went inactive between consume and the new session.
            ErrorCode::InvalidCredentials => denied(),
            _ => poll_again(&e),
        })
    }
}
