//! Bearer authentication and the life of a session family.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use manthan_config::Secret;
use manthan_db::{Actor, ClientKind, NewSession, Outcome, RepoError, RevokeReason, SessionRow};
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::{SessionId, UserId};
use manthan_protocol::manthan::UserStatus;
use manthan_protocol::time::UnixMillis;
use serde_json::json;
use uuid::Uuid;

use super::{Account, Inner, MAX_USER_AGENT, ip_subject, ip_text, optional};
use crate::bounded::{BoundedMap, lock};
use crate::secrets::{api_key_lookup, ct_eq, new_token, sha256_hex};
use crate::text::clip;
use crate::{
    ApiKeyAuth, AuthError, AuthMethod, FamilyState, IssuedTokens, Principal, RequestMeta, UserAuth,
};

/// How stale the list of families revoked by another process (the CLI) may be.
const SYNC_EVERY: Duration = Duration::from_secs(5);
/// Looked back at on the first sync: no access token is older.
const FIRST_SYNC: Duration = Duration::from_mins(30);
const SYNC_OVERLAP: Duration = Duration::from_secs(10);
/// `last_used_at` is written at most this often per key.
const KEY_USE_EVERY: Duration = Duration::from_mins(1);
/// Uses are collected this long and written together.
const KEY_USE_BATCH: Duration = Duration::from_secs(1);

/// What makes two refresh requests come from "the same client".
#[derive(PartialEq, Eq)]
struct Client {
    kind: ClientKind,
    user_agent: String,
    ip: String,
}

/// The answer to a refresh, kept for a client that did not receive it. Only in memory.
pub(super) struct Replay {
    client: Client,
    /// The successor's `token_hash`.
    successor: String,
    tokens: IssuedTokens,
    at: UnixMillis,
}

/// When each key's use was last written, and uses not written yet.
pub(super) struct KeyUses {
    written: BoundedMap<Uuid, UnixMillis>,
    waiting: HashMap<Uuid, (UnixMillis, String)>,
}

impl KeyUses {
    pub(super) fn new(cap: usize) -> Self {
        Self {
            written: BoundedMap::new(cap),
            waiting: HashMap::new(),
        }
    }
}

/// `t − d`, not before 1970.
pub(super) fn before(t: UnixMillis, d: Duration) -> UnixMillis {
    let ms = i64::try_from(d.as_millis()).unwrap_or(i64::MAX);
    UnixMillis(t.0.saturating_sub(ms).max(0))
}

impl Inner {
    pub(super) async fn authenticate(
        self: &Arc<Self>,
        bearer: &str,
        meta: &RequestMeta,
    ) -> Result<Principal, AuthError> {
        if bearer.is_empty() {
            Err(ErrorCode::MissingCredentials.into())
        } else if bearer.starts_with("mk_") {
            self.authenticate_key(bearer, meta).await
        } else {
            self.authenticate_jwt(bearer).await
        }
    }

    async fn authenticate_jwt(&self, jwt: &str) -> Result<Principal, AuthError> {
        let claims = self.tokens.verify_access(jwt, self.now())?;
        self.sync_if_due().await?;
        let client_kind = match self.sessions.state(claims.session_family) {
            FamilyState::Live(kind) => kind,
            FamilyState::Revoked => return Err(ErrorCode::InvalidAccessToken.into()),
            // Issued before a restart, or by another replica: the family's row tells.
            FamilyState::Unknown => self.family_from_db(claims.session_family).await?,
        };
        let user = self.user(claims.user_id, ErrorCode::InvalidAccessToken);
        Ok(Principal {
            user: user.await?,
            via: AuthMethod::AccessToken {
                session_family: claims.session_family,
                expires_at: claims.expires_at,
                client_kind,
                auth_time: claims.auth_time,
            },
        })
    }

    /// The kind of a family this process did not issue, from the database. A revoked family is
    /// remembered as revoked; a family that cannot be read makes the client refresh, as before.
    async fn family_from_db(&self, family: Uuid) -> Result<ClientKind, AuthError> {
        let now = self.now();
        match self.repos.sessions.family(family).await {
            Ok((_, true)) => {
                self.sessions.mark_revoked(family, now);
                Err(ErrorCode::InvalidAccessToken.into())
            }
            Ok((kind, false)) => {
                self.sessions.issued(family, kind, now);
                // A revocation that raced with this read wins.
                match self.sessions.state(family) {
                    FamilyState::Live(kind) => Ok(kind),
                    _ => Err(ErrorCode::InvalidAccessToken.into()),
                }
            }
            Err(RepoError::NotFound) => Err(ErrorCode::AccessTokenExpired.into()),
            Err(error) => Err(error.into()),
        }
    }

    async fn authenticate_key(
        self: &Arc<Self>,
        key: &str,
        meta: &RequestMeta,
    ) -> Result<Principal, AuthError> {
        let invalid = || AuthError::from(ErrorCode::InvalidApiKey);
        // Read on every request, so the kill switch needs no cache invalidation.
        if !self.flags.auth_api_keys_enabled(&EvalContext::default()) {
            return Err(invalid());
        }
        let prefix = api_key_lookup(key).ok_or_else(invalid)?;
        let found = match self.cache.get_api_key(prefix) {
            Some(found) => found,
            None => self.load_key(prefix).await?.ok_or_else(invalid)?,
        };
        let now = self.now();
        let live = found.revoked_at.is_none() && found.expires_at.is_none_or(|t| t > now);
        if !ct_eq(&found.key_hash, &sha256_hex(key)) || !live {
            return Err(invalid());
        }
        let user = self.user(found.user_id, ErrorCode::InvalidApiKey).await?;
        self.key_used(found.id, now, meta);
        Ok(Principal {
            user,
            via: AuthMethod::ApiKey(found),
        })
    }

    async fn load_key(&self, prefix: &str) -> Result<Option<Arc<ApiKeyAuth>>, AuthError> {
        let epoch = self.cache_epoch.load(Ordering::SeqCst);
        let Some(row) = optional(self.repos.api_keys.find_by_prefix(prefix).await)? else {
            return Ok(None);
        };
        let key = Arc::new(ApiKeyAuth {
            id: row.id,
            user_id: row.user_id,
            prefix: row.prefix,
            key_hash: row.key_hash,
            scopes: row.scopes,
            priority: row.priority,
            expires_at: row.expires_at,
            revoked_at: row.revoked_at,
            org_id: row.org_id,
        });
        self.cache.put_api_key(prefix, Arc::clone(&key));
        // Something was revoked while we read: what we stored may be older than that.
        if self.cache_epoch.load(Ordering::SeqCst) != epoch {
            self.cache.invalidate_api_key(prefix);
        }
        Ok(Some(key))
    }

    /// The authorisation source: role, status and plan from the database, at most 5 seconds old.
    async fn user(&self, id: Uuid, unknown: ErrorCode) -> Result<Arc<UserAuth>, AuthError> {
        let user = if let Some(user) = self.cache.get_user(id) {
            user
        } else {
            let epoch = self.cache_epoch.load(Ordering::SeqCst);
            let account = match self.live_account(id).await {
                Err(e) if e.code == ErrorCode::NotFound => return Err(unknown.into()),
                other => other?,
            };
            let user = Arc::new(account.user_auth(&*self.flags));
            self.cache.put_user(id, Arc::clone(&user));
            if self.cache_epoch.load(Ordering::SeqCst) != epoch {
                self.cache.invalidate_user(id);
            }
            user
        };
        match user.status {
            UserStatus::Active => Ok(user),
            UserStatus::Disabled => Err(ErrorCode::AccountDisabled.into()),
        }
    }

    fn key_used(self: &Arc<Self>, id: Uuid, now: UnixMillis, meta: &RequestMeta) {
        let first = {
            let mut uses = lock(&self.key_uses);
            let last = uses.written.get(&id).copied();
            if last.is_some_and(|t| t.saturating_add(KEY_USE_EVERY) > now) {
                return;
            }
            uses.written.insert(id, now, now.0);
            uses.waiting.insert(id, (now, ip_text(meta)));
            uses.waiting.len() == 1
        };
        if first {
            let inner = Arc::clone(self);
            tokio::spawn(async move {
                tokio::time::sleep(KEY_USE_BATCH).await;
                let waiting = std::mem::take(&mut lock(&inner.key_uses).waiting);
                let batch = waiting.into_iter().map(|(id, (at, ip))| (id, at, ip));
                let written = inner.repos.api_keys.touch_last_used(batch.collect()).await;
                if let Err(error) = written {
                    tracing::warn!(%error, "could not store when API keys were last used");
                }
            });
        }
    }

    /// Picks up families that another process revoked.
    async fn sync_if_due(&self) -> Result<(), AuthError> {
        let now = self.now();
        let last = self.last_sync.load(Ordering::SeqCst);
        let never = last == i64::MIN;
        if !never && UnixMillis(last).saturating_add(SYNC_EVERY) > now {
            return Ok(());
        }
        let claimed =
            self.last_sync
                .compare_exchange(last, now.0, Ordering::SeqCst, Ordering::SeqCst);
        if claimed.is_err() {
            return Ok(()); // Another request is doing it.
        }
        let since = if never {
            before(now, FIRST_SYNC)
        } else {
            before(UnixMillis(last), SYNC_OVERLAP)
        };
        let synced = self.sync_revoked(since, false).await;
        if synced.is_err() {
            self.last_sync.store(last, Ordering::SeqCst);
        }
        synced
    }

    /// Starts a family. The caller holds the user lock and has checked that the user is active.
    pub(super) async fn open_session(
        &self,
        account: &Account,
        kind: ClientKind,
        auth_time: UnixMillis,
        meta: &RequestMeta,
        now: UnixMillis,
        verified_phc: Option<&str>,
    ) -> Result<IssuedTokens, AuthError> {
        let cx = EvalContext::default();
        let end = now.saturating_add(self.flags.auth_session_refresh_max_lifetime(&cx));
        let id = Uuid::now_v7();
        let refresh = new_token();
        let session = NewSession {
            id,
            family_id: id,
            user_id: account.row.id,
            token_hash: sha256_hex(refresh.expose()),
            parent_id: None,
            client_kind: kind,
            user_agent: clip(&meta.user_agent, MAX_USER_AGENT),
            ip: ip_text(meta),
            auth_time,
            created_at: now,
            expires_at: self.idle_end(now).min(end),
            family_expires_at: end,
        };
        // The repo refuses if the user went inactive or the password changed since it was checked.
        let session = match self.repos.sessions.create(session, verified_phc).await {
            Err(RepoError::NotFound | RepoError::Conflict("credentials_changed")) => {
                return Err(ErrorCode::InvalidCredentials.into());
            }
            other => other?,
        };
        self.issue(account, &session, refresh, now).await
    }

    fn idle_end(&self, now: UnixMillis) -> UnixMillis {
        let cx = EvalContext::default();
        now.saturating_add(self.flags.auth_session_refresh_idle_ttl(&cx))
    }

    async fn issue(
        &self,
        account: &Account,
        session: &SessionRow,
        refresh_token: Secret<String>,
        now: UnixMillis,
    ) -> Result<IssuedTokens, AuthError> {
        let (family, kind) = (session.family_id, session.client_kind);
        let tokens = self
            .prepare(account, family, kind, session.auth_time, refresh_token, now)
            .await?;
        self.sessions.issued(family, kind, now);
        Ok(tokens)
    }

    /// Everything fallible about an answer, so a refresh can do it before it rotates.
    async fn prepare(
        &self,
        account: &Account,
        family: Uuid,
        kind: ClientKind,
        auth_time: UnixMillis,
        refresh_token: Secret<String>,
        now: UnixMillis,
    ) -> Result<IssuedTokens, AuthError> {
        let user = self.user_view_of(account).await?;
        let claims = account.user_auth(&*self.flags);
        let issued = self.tokens.issue_access(&claims, family, auth_time, now);
        let (access_token, expires) = issued?;
        let left = u64::try_from(expires.0.saturating_sub(now.0)).unwrap_or(0);
        Ok(IssuedTokens {
            access_token,
            access_expires_in: Duration::from_millis(left),
            refresh_token,
            csrf_token: (kind == ClientKind::Browser).then(new_token),
            user,
        })
    }

    pub(super) async fn refresh(
        &self,
        token: &Secret<String>,
        meta: &RequestMeta,
    ) -> Result<IssuedTokens, AuthError> {
        let invalid = || AuthError::from(ErrorCode::InvalidRefreshToken);
        let hash = sha256_hex(token.expose());
        let found = optional(self.repos.sessions.find_by_hash(&hash).await)?;
        let found = found.ok_or_else(invalid)?;
        let _family = self.family_locks.lock(found.family_id).await;
        let _user = self.user_locks.lock(found.user_id).await;
        // Again: another request may have rotated or revoked it while we waited.
        let old = optional(self.repos.sessions.find_by_hash(&hash).await)?;
        let old = old.ok_or_else(invalid)?;
        let now = self.now();
        if old.revoked_at.is_some() || now >= old.expires_at || now >= old.family_expires_at {
            return Err(invalid());
        }
        let client = Client {
            kind: old.client_kind,
            user_agent: clip(&meta.user_agent, MAX_USER_AGENT),
            ip: ip_subject(meta),
        };
        if old.rotated_at.is_some() {
            if let Some(tokens) = self.replay(&old, &client, now).await? {
                return Ok(tokens);
            }
            self.refuse_reuse(&old, meta, now).await?;
            return Err(invalid());
        }

        let account = self.live_account(old.user_id).await?;
        let refresh = new_token();
        let successor = sha256_hex(refresh.expose());
        let new = NewSession {
            id: Uuid::now_v7(),
            family_id: old.family_id,
            user_id: old.user_id,
            token_hash: successor.clone(),
            parent_id: Some(old.id),
            client_kind: old.client_kind,
            user_agent: client.user_agent.clone(),
            ip: ip_text(meta),
            auth_time: old.auth_time,
            created_at: now,
            expires_at: self.idle_end(now).min(old.family_expires_at),
            family_expires_at: old.family_expires_at,
        };
        // Built before the rotation commits: a failure after it would answer 5xx without a
        // replay, and the client's retry would then look like reuse.
        let (family, kind) = (old.family_id, old.client_kind);
        let tokens = self
            .prepare(&account, family, kind, old.auth_time, refresh, now)
            .await?;
        match self.repos.sessions.rotate(old.id, new, now).await {
            Err(RepoError::Conflict("reused")) => {
                self.refuse_reuse(&old, meta, now).await?;
                return Err(invalid());
            }
            other => other?,
        };
        self.sessions.issued(family, kind, now);
        self.remember(old.id, client, successor, &tokens, now);
        Ok(tokens)
    }

    fn replay_window(&self) -> Duration {
        self.flags
            .auth_session_refresh_replay_window(&EvalContext::default())
    }

    fn remember(
        &self,
        old: Uuid,
        client: Client,
        successor: String,
        tokens: &IssuedTokens,
        now: UnixMillis,
    ) {
        let window = self.replay_window();
        let mut replays = lock(&self.replays);
        replays.retain(|r| r.at.saturating_add(window) > now);
        if !window.is_zero() {
            let replay = Replay {
                client,
                successor,
                tokens: tokens.clone(),
                at: now,
            };
            replays.insert(old, replay, now.0);
        }
    }

    /// The same pair again, if this is a retry of the request that rotated `old`.
    async fn replay(
        &self,
        old: &SessionRow,
        client: &Client,
        now: UnixMillis,
    ) -> Result<Option<IssuedTokens>, AuthError> {
        let window = self.replay_window();
        let remembered = lock(&self.replays)
            .get(&old.id)
            .filter(|r| r.client == *client && r.at.saturating_add(window) > now)
            .map(|r| (r.successor.clone(), r.tokens.clone()));
        let Some((successor, tokens)) = remembered else {
            return Ok(None);
        };
        let successor = optional(self.repos.sessions.find_by_hash(&successor).await)?;
        let unused = successor.is_some_and(|s| s.rotated_at.is_none() && s.revoked_at.is_none());
        Ok(unused.then_some(tokens))
    }

    async fn refuse_reuse(
        &self,
        old: &SessionRow,
        meta: &RequestMeta,
        now: UnixMillis,
    ) -> Result<(), AuthError> {
        self.close_family(old.family_id, RevokeReason::ReuseDetected, now)
            .await?;
        let family = SessionId::from_uuid(old.family_id);
        tracing::warn!(%family, "a rotated refresh token was used again; revoked the session");
        self.record(
            meta,
            Actor::Anonymous,
            "auth.refresh.reuse_detected",
            ("session", &family),
            Outcome::Failure,
            json!({"user_id": UserId::from_uuid(old.user_id)}),
        )
        .await
    }

    async fn close_family(
        &self,
        family: Uuid,
        reason: RevokeReason,
        now: UnixMillis,
    ) -> Result<(), AuthError> {
        // First in memory: if the database fails, the access token is dead anyway.
        self.sessions.revoke(family, now);
        let sessions = &self.repos.sessions;
        sessions.revoke_family(family, reason, now).await?;
        Ok(())
    }

    /// Succeeds for unknown and already revoked tokens too.
    pub(super) async fn logout(
        &self,
        token: &Secret<String>,
        meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        let hash = sha256_hex(token.expose());
        let Some(session) = optional(self.repos.sessions.find_by_hash(&hash).await)? else {
            return Ok(());
        };
        let _family = self.family_locks.lock(session.family_id).await;
        if session.revoked_at.is_some() {
            return Ok(());
        }
        self.close_family(session.family_id, RevokeReason::Logout, self.now())
            .await?;
        self.record(
            meta,
            Actor::User(session.user_id),
            "auth.logout",
            ("session", &SessionId::from_uuid(session.family_id)),
            Outcome::Success,
            json!({}),
        )
        .await
    }
}
