//! Company and social providers (OIDC, GitHub OAuth) and LDAP: the redirect flow, password
//! sign-in against a directory, finding or making the account, groups to organisation roles, and
//! the caller's linked identities.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use manthan_config::Secret;
use manthan_db::{
    Actor, ChallengePurpose, IdentityProviderRow, IdpKind, IdpSource, MembershipSource,
    NewMembership, NewUser, Outcome, RepoError, UserIdentityRow,
};
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::{IdentityId, UserId};
use manthan_protocol::manthan::signin::{LdapLoginRequest, LinkedIdentity};
use manthan_protocol::manthan::{Role, SignupMode, SignupSource};
use manthan_protocol::time::UnixMillis;
use serde_json::{Value, json};
use url::Url;
use uuid::Uuid;

use super::super::login::client_kind;
use super::super::{Account, Inner, MAX_DISPLAY_NAME, ip_subject, optional, require_own_session};
use super::{method_flag, provider_kind, sealing_off};
use crate::identity::{
    CallbackParams, ExternalIdentity, GroupRoleRule, IdentityError, IdentityProvider, PendingLogin,
    roles_from_groups,
};
use crate::secrets::sha256_hex;
use crate::signin::SignedIn;
use crate::text::{Email, free_text};
use crate::{AttemptKey, AttemptPolicy, AuthError, Principal, RequestMeta};

/// How long a redirect to a provider may take.
const SSO_TTL: Duration = Duration::from_mins(10);
/// Failed directory sign-ins per user name and per client address.
const LDAP_FAILURES: u32 = 10;
const LDAP_WINDOW: Duration = Duration::from_mins(15);

/// The context a provider's stored secret is sealed with.
pub(super) fn secret_context(id: Uuid) -> String {
    format!("idp:{id}")
}

fn sso_context(challenge: Uuid) -> String {
    format!("sso:{challenge}")
}

/// What a provider failure tells the client. Details go to the log only.
fn provider_error(slug: &str, error: &IdentityError) -> AuthError {
    match error {
        IdentityError::Denied => AuthError::new(ErrorCode::InvalidCredentials)
            .message("The provider refused the sign-in."),
        IdentityError::InvalidCredentials => ErrorCode::InvalidCredentials.into(),
        IdentityError::InvalidResponse(check) => {
            tracing::info!(provider = slug, check, "a provider answer failed a check");
            AuthError::new(ErrorCode::InvalidToken)
                .message("The answer from the provider could not be checked. Try again.")
        }
        IdentityError::Unavailable(why) => {
            tracing::warn!(provider = slug, why, "a provider could not be reached");
            AuthError::new(ErrorCode::UpstreamError)
                .message("The sign-in provider could not be reached. Try again later.")
        }
        IdentityError::Misconfigured(why) => {
            tracing::error!(provider = slug, why, "a provider is misconfigured");
            AuthError::new(ErrorCode::InternalError)
                .message("This sign-in method is not set up correctly. Tell an administrator.")
        }
        IdentityError::Disabled | IdentityError::Unsupported => ErrorCode::NotFound.into(),
    }
}

/// The rules in `settings.group_roles`; bad entries are skipped (they were checked when saved).
fn group_rules(settings: &Value) -> Vec<GroupRoleRule> {
    settings["group_roles"]
        .as_array()
        .map(|rules| {
            rules
                .iter()
                .filter_map(|r| serde_json::from_value(r.clone()).ok())
                .collect()
        })
        .unwrap_or_default()
}

impl Inner {
    /// A live, enabled provider whose kind's flag is on, and its protocol object.
    pub(super) async fn provider(
        &self,
        slug: &str,
    ) -> Result<(IdentityProviderRow, Arc<dyn IdentityProvider>), AuthError> {
        let row = match self.repos.identity.provider_by_slug(slug).await {
            Err(RepoError::NotFound) => return Err(ErrorCode::NotFound.into()),
            other => other?,
        };
        let flag = method_flag(row.kind, row.preset);
        if !self.method_enabled(flag) {
            return Err(AuthError::disabled(flag));
        }
        if !row.enabled || row.deleted_at.is_some() {
            return Err(ErrorCode::NotFound.into());
        }
        let built = self.build_provider(&row)?;
        Ok((row, built))
    }

    pub(super) fn build_provider(
        &self,
        row: &IdentityProviderRow,
    ) -> Result<Arc<dyn IdentityProvider>, AuthError> {
        let secret = match (&row.source, &row.secret_sealed) {
            (IdpSource::Config, _) => self.signin.config_secrets.get(&row.slug).cloned(),
            (IdpSource::Admin, Some(sealed)) => {
                let plain = self
                    .sealer()
                    .open(sealed, &secret_context(row.id))
                    .map_err(sealing_off)?;
                let text = String::from_utf8(plain.expose().clone())
                    .map_err(|_| AuthError::from(ErrorCode::InternalError))?;
                Some(Secret::new(text))
            }
            (IdpSource::Admin, None) => None,
        };
        self.signin
            .providers
            .build(row, secret)
            .map_err(|e| provider_error(&row.slug, &e))
    }

    /// `{public_url}/auth/callback/{slug}`.
    fn redirect_uri(&self, slug: &str) -> Result<Url, AuthError> {
        let base = self.settings.public_url.as_str().trim_end_matches('/');
        Url::parse(&format!("{base}/auth/callback/{slug}"))
            .map_err(|_| ErrorCode::InternalError.into())
    }

    pub(in crate::service) async fn sso_start(
        &self,
        slug: &str,
        meta: &RequestMeta,
    ) -> Result<Url, AuthError> {
        let (row, provider) = self.provider(slug).await?;
        if row.kind == IdpKind::Ldap {
            return Err(ErrorCode::NotFound.into());
        }
        let redirect = self.redirect_uri(slug)?;
        let start = provider
            .start(&redirect)
            .await
            .map_err(|e| provider_error(slug, &e))?;
        let pending = start.pending;
        let id = super::random_id();
        let secret = json!({
            "nonce": pending.nonce,
            "pkce_verifier": pending.pkce_verifier,
            "request_id": pending.request_id,
        });
        let sealed = self
            .sealer()
            .seal(secret.to_string().as_bytes(), &sso_context(id))
            .map_err(sealing_off)?;
        let data = json!({"provider": row.id.to_string(), "sealed": sealed});
        self.new_challenge(
            id,
            ChallengePurpose::Sso,
            Some(sha256_hex(&pending.state)),
            None,
            None,
            data,
            SSO_TTL,
            meta,
        )
        .await?;
        Ok(start.redirect_to)
    }

    pub(in crate::service) async fn sso_finish(
        &self,
        slug: &str,
        callback: CallbackParams,
        meta: &RequestMeta,
    ) -> Result<SignedIn, AuthError> {
        let (row, provider) = self.provider(slug).await?;
        let gone = || {
            AuthError::new(ErrorCode::InvalidToken)
                .param("state")
                .message("This sign-in has expired or was already used. Start again.")
        };
        let state = callback.0.get("state").cloned().ok_or_else(gone)?;
        let challenge = match self
            .repos
            .identity
            .consume_challenge(ChallengePurpose::Sso, &sha256_hex(&state), self.now())
            .await
        {
            Err(RepoError::NotFound) => return Err(gone()),
            other => other?,
        };
        if challenge.data["provider"].as_str() != Some(row.id.to_string().as_str()) {
            return Err(gone());
        }
        let sealed = challenge.data["sealed"].as_str().ok_or_else(gone)?;
        let opened = self
            .sealer()
            .open(sealed, &sso_context(challenge.id))
            .map_err(sealing_off)?;
        let secret: Value = serde_json::from_slice(opened.expose()).map_err(|_| gone())?;
        let text = |k: &str| secret[k].as_str().map(str::to_owned);
        let pending = PendingLogin {
            state,
            nonce: text("nonce"),
            pkce_verifier: text("pkce_verifier"),
            request_id: text("request_id"),
        };
        let redirect = self.redirect_uri(slug)?;
        let found = provider.finish(&redirect, &pending, &callback).await;
        let external = match found {
            Ok(found) => found,
            Err(error) => {
                self.record_external_failure(&row, &error, meta).await?;
                return Err(provider_error(slug, &error));
            }
        };
        self.external_signed_in(&row, external, manthan_db::ClientKind::Browser, meta)
            .await
    }

    pub(in crate::service) async fn ldap_login(
        &self,
        slug: &str,
        req: LdapLoginRequest,
        meta: &RequestMeta,
    ) -> Result<SignedIn, AuthError> {
        let (row, provider) = self.provider(slug).await?;
        if row.kind != IdpKind::Ldap {
            return Err(ErrorCode::NotFound.into());
        }
        let name = req.username.trim().to_lowercase();
        let policy = AttemptPolicy::Window {
            max: LDAP_FAILURES,
            window: LDAP_WINDOW,
        };
        let keys = [
            AttemptKey {
                scope: "ldap_user",
                subject: sha256_hex(&format!("{}:{name}", row.id)),
            },
            AttemptKey {
                scope: "ldap_ip",
                subject: ip_subject(meta),
            },
        ];
        for key in &keys {
            self.allowed(key, &policy)?;
        }
        let password = Secret::new(req.password);
        let external = match provider.authenticate_password(&name, &password).await {
            Ok(found) => found,
            Err(error) => {
                if error == IdentityError::InvalidCredentials {
                    for key in &keys {
                        self.attempts.record_failure(key, &policy);
                    }
                }
                self.record_external_failure(&row, &error, meta).await?;
                return Err(provider_error(slug, &error));
            }
        };
        self.attempts.reset(&keys[0]);
        self.external_signed_in(&row, external, client_kind(req.token_delivery), meta)
            .await
    }

    async fn record_external_failure(
        &self,
        row: &IdentityProviderRow,
        error: &IdentityError,
        meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        let reason = match error {
            IdentityError::Denied => "denied",
            IdentityError::InvalidCredentials => "invalid_credentials",
            IdentityError::InvalidResponse(_) => "invalid_response",
            IdentityError::Unavailable(_) => "unavailable",
            IdentityError::Misconfigured(_) => "misconfigured",
            IdentityError::Disabled | IdentityError::Unsupported => "unsupported",
        };
        self.record(
            meta,
            Actor::Anonymous,
            "auth.login.failure",
            ("identity_provider", &row.slug),
            Outcome::Failure,
            json!({"method": provider_kind(row.kind), "reason": reason}),
        )
        .await
    }

    /// Finds the account of an external identity (linked, or linked now by verified email, or
    /// made now), applies the group rules and goes on to the second step.
    async fn external_signed_in(
        &self,
        row: &IdentityProviderRow,
        external: ExternalIdentity,
        kind: manthan_db::ClientKind,
        meta: &RequestMeta,
    ) -> Result<SignedIn, AuthError> {
        let now = self.now();
        let user = match self
            .repos
            .identity
            .identity(row.id, &external.subject)
            .await
        {
            Ok(linked) => {
                self.repos
                    .identity
                    .touch_identity(
                        linked.id,
                        &external.email,
                        external.email_verified,
                        external.groups.clone(),
                        now,
                    )
                    .await?;
                linked.user_id
            }
            Err(RepoError::NotFound) => self.link_or_create(row, &external, meta).await?,
            Err(other) => return Err(other.into()),
        };
        let _lock = self.user_locks.lock(user).await;
        let account = self.account(user).await?;
        if !account.is_active() {
            return Err(ErrorCode::InvalidCredentials.into());
        }
        self.apply_group_roles(row, &account, &external.groups, meta)
            .await?;
        let method = match row.kind {
            IdpKind::Ldap => "ldap",
            _ => "sso",
        };
        self.first_step_done(account, kind, method, false, None, meta)
            .await
    }

    async fn link_or_create(
        &self,
        row: &IdentityProviderRow,
        external: &ExternalIdentity,
        meta: &RequestMeta,
    ) -> Result<Uuid, AuthError> {
        let cx = EvalContext::default();
        let not_linked = || {
            AuthError::new(ErrorCode::SignupClosed).message(
                "No account here is linked to this sign-in. Sign in another way, or ask an \
                 administrator.",
            )
        };
        let email = Email::parse(&external.email).ok();
        let existing = match &email {
            Some(email) => optional(self.repos.users.get_by_email(&email.normalized).await)?,
            None => None,
        };
        let user = match existing {
            Some(owner)
                if self.flags.auth_account_linking_by_verified_email(&cx)
                    && external.email_verified
                    && owner.email_verified_at.is_some() =>
            {
                owner.id
            }
            // The address belongs to someone who has not proven it here, or linking is off.
            Some(_) => return Err(not_linked()),
            None => {
                let jit = self.flags.auth_sso_jit_provisioning(&cx) && row.jit_provisioning;
                let Some(email) = email.filter(|_| jit) else {
                    return Err(not_linked());
                };
                self.create_external_account(row, external, &email, meta)
                    .await?
            }
        };
        let identity = UserIdentityRow {
            id: Uuid::now_v7(),
            user_id: user,
            provider_id: row.id,
            subject: external.subject.clone(),
            email: external.email.clone(),
            email_verified: external.email_verified,
            groups: external.groups.clone(),
            created_at: self.now(),
            last_login_at: Some(self.now()),
        };
        let linked = match self.repos.identity.link_identity(identity).await {
            // Linked by a parallel sign-in of the same person.
            Err(RepoError::Conflict(_)) => {
                self.repos
                    .identity
                    .identity(row.id, &external.subject)
                    .await?
            }
            other => other?,
        };
        self.record(
            meta,
            Actor::User(linked.user_id),
            "auth.identity.link",
            ("identity", &IdentityId::from_uuid(linked.id)),
            Outcome::Success,
            json!({"provider": row.slug}),
        )
        .await?;
        Ok(linked.user_id)
    }

    /// A just-in-time account. Sign-up mode, the email domain lists and the per-IP sign-up
    /// limit apply, except for a provider bound to an organisation, whose admins decide who it
    /// lets in.
    async fn create_external_account(
        &self,
        row: &IdentityProviderRow,
        external: &ExternalIdentity,
        email: &Email,
        meta: &RequestMeta,
    ) -> Result<Uuid, AuthError> {
        let cx = EvalContext::default();
        if row.org_id.is_none() {
            if self.flags.auth_signup_mode(&cx) != SignupMode::Open {
                return Err(ErrorCode::SignupClosed.into());
            }
            // The same counter as password sign-up, so social accounts cannot be farmed
            // from one address faster than the sign-up form allows.
            let max = self.flags.auth_signup_per_ip_limit(&cx);
            if max > 0 {
                let window = self.flags.auth_signup_per_ip_window(&cx);
                self.attempt("signup_ip", ip_subject(meta), max, window)?;
            }
            let listed = |list: Vec<String>| list.iter().any(|d| d == email.domain());
            let allow = self.flags.auth_signup_email_domains_allow(&cx);
            if (!allow.is_empty() && !listed(allow))
                || listed(self.flags.auth_signup_email_domains_deny(&cx))
            {
                return Err(AuthError::new(ErrorCode::EmailDomainNotAllowed).param("email"));
            }
        }
        let name = self.flags.plans_open_signup(&cx);
        let plan = self.flagged_plan("plans.open_signup", &name).await?;
        let display =
            free_text(&external.display_name, MAX_DISPLAY_NAME, "display_name").unwrap_or_default();
        let now = self.now();
        let id = Uuid::now_v7();
        let new = NewUser {
            id,
            email: email.shown.clone(),
            email_normalized: email.normalized.clone(),
            display_name: display,
            role: Role::Member,
            plan_id: plan.id,
            signup_source: SignupSource::Open,
            invited_by: None,
            email_verified_at: external.email_verified.then_some(now),
            created_at: now,
        };
        match self.repos.users.create(new, None, None).await {
            Err(RepoError::Conflict(_)) => return Err(ErrorCode::EmailTaken.into()),
            other => other?,
        };
        crate::counters::signup(crate::counters::SignupMethod::Sso);
        self.record(
            meta,
            Actor::User(id),
            "user.signup",
            ("user", &UserId::from_uuid(id)),
            Outcome::Success,
            json!({"source": "sso", "provider": row.slug}),
        )
        .await?;
        Ok(id)
    }

    /// The strongest matching role per org; memberships this provider made that no longer match
    /// are removed. Manual memberships stay as they are.
    async fn apply_group_roles(
        &self,
        row: &IdentityProviderRow,
        account: &Account,
        groups: &[String],
        meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        let Some(orgs) = &self.signin.orgs else {
            return Ok(());
        };
        let rules = group_rules(&row.settings);
        if rules.is_empty() {
            return Ok(());
        }
        let user = account.row.id;
        let now = self.now();
        let wanted = roles_from_groups(&rules, groups);
        let mentioned: BTreeSet<&str> = rules.iter().map(|r| r.org.as_str()).collect();
        for slug in mentioned {
            let org = match orgs.get_by_slug(slug).await {
                Ok(org) => org,
                Err(RepoError::NotFound) => continue,
                Err(other) => return Err(other.into()),
            };
            // An org's own provider only makes memberships of that org.
            if row.org_id.is_some_and(|o| o != org.id) {
                continue;
            }
            let current = match orgs.membership(org.id, user).await {
                Ok(m) => Some(m),
                Err(RepoError::NotFound) => None,
                Err(other) => return Err(other.into()),
            };
            let result = match (current, wanted.get(slug)) {
                (None, Some(&role)) => orgs
                    .add_member(NewMembership {
                        id: Uuid::now_v7(),
                        org_id: org.id,
                        user_id: user,
                        role,
                        source: MembershipSource::Sso,
                        created_at: now,
                    })
                    .await
                    .map(drop),
                (Some(m), Some(&role)) if m.source == MembershipSource::Sso && m.role != role => {
                    orgs.set_role(org.id, user, role, now).await.map(drop)
                }
                (Some(m), None) if m.source == MembershipSource::Sso => {
                    orgs.remove_member(org.id, user, now).await
                }
                _ => Ok(()),
            };
            match result {
                // The last owner stays; a parallel sign-in already added the membership.
                Ok(()) | Err(RepoError::Conflict(_)) => {}
                Err(other) => return Err(other.into()),
            }
        }
        let _ = meta;
        Ok(())
    }

    pub(in crate::service) async fn identities(
        &self,
        who: &Principal,
    ) -> Result<Vec<LinkedIdentity>, AuthError> {
        require_own_session(who)?;
        let rows = self.repos.identity.identities_of(who.user.id).await?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let provider = match self.repos.identity.provider(row.provider_id).await {
                Ok(p) => p,
                Err(RepoError::NotFound) => continue,
                Err(other) => return Err(other.into()),
            };
            out.push(LinkedIdentity {
                id: IdentityId::from_uuid(row.id),
                object: "identity".to_owned(),
                provider: provider.slug,
                provider_name: provider.display_name,
                kind: provider_kind(provider.kind),
                email: row.email,
                created_at: row.created_at.as_secs(),
                last_login_at: row.last_login_at.map(UnixMillis::as_secs),
            });
        }
        Ok(out)
    }

    pub(in crate::service) async fn unlink_identity(
        &self,
        who: &Principal,
        id: IdentityId,
        meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        require_own_session(who)?;
        let user = who.user.id;
        match self.repos.identity.unlink_identity(user, id.uuid()).await {
            Err(RepoError::Conflict(_)) => return Err(ErrorCode::LastSignInMethod.into()),
            other => other?,
        }
        self.record(
            meta,
            Actor::User(user),
            "auth.identity.unlink",
            ("identity", &id),
            Outcome::Success,
            json!({}),
        )
        .await
    }
}
