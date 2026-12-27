//! API keys (api.md `/v1/me/api-keys`).

use std::time::Duration;

use manthan_config::Secret;
use manthan_db::{ApiKeyGuard, ApiKeyRow, NewApiKey, Outcome, RepoError};
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::{ApiKeyId, UserId};
use manthan_protocol::manthan::me::{ApiKey, CreateApiKeyRequest, CreatedApiKey};
use manthan_protocol::manthan::{ApiKeyScope, Priority};
use manthan_protocol::time::UnixMillis;
use serde_json::json;
use uuid::Uuid;

use super::{Account, DAY, Inner, Session, ip_text, require_own_session, require_session};
use crate::secrets::{API_KEY_PREFIX, api_key_lookup, new_api_key, sha256_hex};
use crate::text::{free_text, utc};
use crate::{AuthError, Caller, Principal, RequestMeta};

const MAX_NAME: usize = 100;
/// A century; keeps expiry times inside what the database accepts.
const MAX_DAYS: u32 = 36_500;
const PREFIX_TRIES: u32 = 3;

/// The wire form of a key. The key itself is not in the row.
pub fn api_key_view(row: &ApiKeyRow) -> ApiKey {
    ApiKey {
        id: ApiKeyId::from_uuid(row.id),
        object: "api_key".to_owned(),
        name: row.name.clone(),
        prefix: format!("{API_KEY_PREFIX}{}", row.prefix),
        scopes: row.scopes.clone(),
        priority: row.priority,
        created_at: row.created_at.as_secs(),
        expires_at: row.expires_at.map(UnixMillis::as_secs),
        last_used_at: row.last_used_at.map(UnixMillis::as_secs),
        revoked_at: row.revoked_at.map(UnixMillis::as_secs),
        org_id: row.org_id.map(manthan_protocol::ids::OrgId::from_uuid),
    }
}

const fn rank(priority: Priority) -> u8 {
    match priority {
        Priority::Batch => 0,
        Priority::Agent => 1,
        Priority::Interactive => 2,
    }
}

fn invalid(param: &'static str) -> AuthError {
    AuthError::new(ErrorCode::InvalidBody).param(param)
}

fn scopes_of(requested: Option<Vec<ApiKeyScope>>) -> Result<Vec<ApiKeyScope>, AuthError> {
    use ApiKeyScope::{FlagsRead, Inference, MeRead};
    let all = [Inference, FlagsRead, MeRead];
    let Some(requested) = requested else {
        return Ok(all.to_vec());
    };
    // Drops duplicates.
    let scopes: Vec<_> = all.into_iter().filter(|s| requested.contains(s)).collect();
    if scopes.is_empty() {
        return Err(invalid("scopes"));
    }
    Ok(scopes)
}

impl Inner {
    /// Lifetime of a new key; `None` = never expires.
    fn key_lifetime(&self, days: Option<u32>) -> Result<Option<Duration>, AuthError> {
        let cx = EvalContext::default();
        let max = self.flags.auth_api_keys_max_expiry(&cx);
        let unlimited = max.is_zero();
        match days {
            None => {
                let default = self.flags.auth_api_keys_default_expiry(&cx);
                Ok(match (default.is_zero(), unlimited) {
                    (true, true) => None,
                    (true, false) => Some(max),
                    (false, true) => Some(default),
                    (false, false) => Some(default.min(max)),
                })
            }
            Some(0) if unlimited => Ok(None),
            Some(days) => {
                let lifetime = DAY * days.min(MAX_DAYS);
                if days == 0 || days > MAX_DAYS || (!unlimited && lifetime > max) {
                    return Err(invalid("expires_in_days"));
                }
                Ok(Some(lifetime))
            }
        }
    }

    /// Creating a key needs a password check that is recent, or one now.
    async fn recent_login(
        &self,
        id: Uuid,
        session: Session,
        password: Option<String>,
        meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        if let Some(password) = password {
            let password = Secret::new(password);
            self.check_current_password(id, password, meta).await?;
            return Ok(());
        }
        let window = self
            .flags
            .auth_session_reauth_window(&EvalContext::default());
        if self.now() >= session.auth_time.saturating_add(window) {
            return Err(ErrorCode::ReauthenticationRequired.into());
        }
        Ok(())
    }

    /// [`crate::Accounts::confirm_recent_login`].
    pub(super) async fn confirm_recent_login(
        &self,
        who: &Principal,
        password: Option<String>,
        meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        let session = require_own_session(who)?;
        self.recent_login(who.user.id, session, password, meta)
            .await
    }

    pub(super) async fn create_api_key(
        &self,
        caller: &Caller,
        owner: UserId,
        req: CreateApiKeyRequest,
        meta: &RequestMeta,
    ) -> Result<CreatedApiKey, AuthError> {
        let cx = EvalContext::default();
        let id = owner.uuid();
        let who = match caller {
            Caller::User(who) => Some((who, require_own_session(who)?)),
            Caller::Cli | Caller::System => None,
        };
        if who.is_some_and(|(who, _)| who.user.id != id) {
            return Err(ErrorCode::NotFound.into());
        }
        if !self.flags.auth_api_keys_enabled(&cx) {
            return Err(AuthError::disabled("auth.api_keys.enabled"));
        }
        let account = self.live_account(id).await?;
        if who.is_some()
            && account.row.email_verified_at.is_none()
            && self.flags.auth_email_verification_required(&cx)
        {
            return Err(ErrorCode::EmailNotVerified.into());
        }
        let name = free_text(&req.name, MAX_NAME, "name")?;
        if name.is_empty() {
            return Err(invalid("name"));
        }
        let scopes = scopes_of(req.scopes)?;
        let max = account.plan.priority_max;
        let priority = match req.priority {
            Some(p) if rank(p) > rank(max) => return Err(invalid("priority")),
            Some(p) => p,
            None => max,
        };
        let lifetime = self.key_lifetime(req.expires_in_days)?;
        if let Some((_, session)) = who {
            self.recent_login(id, session, req.current_password, meta)
                .await?;
        }

        let _user = self.user_locks.lock(id).await;
        let account = match who {
            Some((who, _)) => self.still_valid(who).await?,
            None => self.live_account(id).await?,
        };
        let now = self.now();
        let limit = self.flags.auth_api_keys_max_per_user(&account.context());
        // Cli and System callers have no session to check.
        let guard = ApiKeyGuard {
            session_family: who.map(|(_, session)| session.family),
            max_active: Some(u64::from(limit)),
        };
        // The gateway checks the membership in `org_id` before it calls this.
        let template = NewApiKey {
            org_id: req.org_id.map(|org| org.uuid()),
            id: Uuid::now_v7(),
            user_id: id,
            name,
            prefix: String::new(),
            key_hash: String::new(),
            scopes,
            priority,
            created_at: now,
            expires_at: lifetime.map(|l| now.saturating_add(l)),
        };
        let (row, key) = self.store_new_key(template, guard).await?;
        self.key_created(caller, &account, &row, meta).await?;
        Ok(CreatedApiKey {
            api_key: api_key_view(&row),
            key: key.into_inner(),
        })
    }

    async fn store_new_key(
        &self,
        template: NewApiKey,
        guard: ApiKeyGuard,
    ) -> Result<(ApiKeyRow, Secret<String>), AuthError> {
        let mut tries = 0;
        loop {
            let key = new_api_key();
            let new = NewApiKey {
                prefix: api_key_lookup(key.expose()).unwrap_or_default().to_owned(),
                key_hash: sha256_hex(key.expose()),
                ..template.clone()
            };
            tries += 1;
            match self.repos.api_keys.create(new, guard).await {
                Err(RepoError::Conflict("prefix")) if tries < PREFIX_TRIES => {}
                Err(RepoError::Conflict("key_limit")) => {
                    return Err(ErrorCode::ApiKeyLimitReached.into());
                }
                Err(RepoError::Conflict("session_revoked") | RepoError::NotFound) => {
                    return Err(ErrorCode::InvalidAccessToken.into());
                }
                other => return Ok((other?, key)),
            }
        }
    }

    async fn key_created(
        &self,
        caller: &Caller,
        owner: &Account,
        key: &ApiKeyRow,
        meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        let when = utc(key.created_at);
        let hint = format!("{API_KEY_PREFIX}{}...", key.prefix);
        let mail = self.letters().api_key_created(
            &owner.row.email,
            &key.name,
            &hint,
            &when,
            &ip_text(meta),
        );
        self.outbox.send(mail);
        self.record(
            meta,
            caller.actor(),
            "api_key.create",
            ("api_key", &ApiKeyId::from_uuid(key.id)),
            Outcome::Success,
            json!({
                "user_id": UserId::from_uuid(owner.row.id),
                "prefix": key.prefix,
                "scopes": key.scopes,
                "priority": key.priority,
                "expires_at": key.expires_at.map(UnixMillis::as_secs),
            }),
        )
        .await
    }

    pub(super) async fn revoke_api_key(
        &self,
        caller: &Caller,
        owner: Option<UserId>,
        id: ApiKeyId,
        meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        match (caller, owner) {
            (Caller::User(who), Some(owner)) if who.user.id == owner.uuid() => {
                require_session(who)?;
            }
            _ => self.require_operator(caller)?,
        }
        let owner = owner.map(|o| o.uuid());
        let keys = &self.repos.api_keys;
        keys.revoke(id.uuid(), owner, self.now()).await?;
        self.forget_keys();
        self.record(
            meta,
            caller.actor(),
            "api_key.revoke",
            ("api_key", &id),
            Outcome::Success,
            json!({}),
        )
        .await
    }
}
