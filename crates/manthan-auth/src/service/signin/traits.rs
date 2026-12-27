//! [`SignIn`] for [`AuthService`]: each call runs to its end in its own task, like the other
//! account operations.

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use manthan_config::IdentityProviderConfig;
use manthan_protocol::ids::{IdentityId, IdpId, PasskeyId};
use manthan_protocol::manthan::auth::LoginRequest;
use manthan_protocol::manthan::signin::{
    CreateIdentityProvider, EmailLoginFinish, EmailLoginStart, EmailLoginStarted,
    IdentityProvider as IdentityProviderView, LdapLoginRequest, LinkedIdentity, MfaVerifyRequest,
    Passkey, PasskeyLoginFinish, PasskeyLoginStart, PasskeyOptions, PasskeyRegisterFinish,
    RecoveryCodes, RenamePasskey, SignInMethods, TotpCodeRequest, TotpDisableRequest, TotpSetup,
    TotpSetupRequest, UpdateIdentityProvider,
};
use url::Url;

use super::super::AuthService;
use super::super::traits::finish;
use crate::counters::{LoginMethod, login_result};
use crate::identity::CallbackParams;
use crate::signin::{SignIn, SignedIn};
use crate::{AuthError, Principal, RequestMeta};

type Result<T, E = AuthError> = std::result::Result<T, E>;

/// Clones what a detached call needs.
macro_rules! detached {
    ($self:ident, $meta:ident, |$inner:ident, $m:ident| $body:expr) => {{
        let $inner = Arc::clone(&$self.0);
        let $m = $meta.clone();
        finish(async move { $body }).await
    }};
}

impl AuthService {
    /// Writes the providers of `[auth.identity_providers]` to the database (at start).
    pub async fn sync_identity_providers(
        &self,
        config: &BTreeMap<String, IdentityProviderConfig>,
    ) -> Result<usize> {
        self.0.sync_config_providers(config).await
    }
}

#[async_trait]
impl SignIn for AuthService {
    async fn methods(&self) -> Result<SignInMethods> {
        self.0.methods().await
    }

    async fn password_login(&self, req: LoginRequest, meta: &RequestMeta) -> Result<SignedIn> {
        let done = detached!(self, meta, |inner, m| inner.login(req, &m).await);
        login_result(LoginMethod::Password, done)
    }

    async fn mfa_verify(&self, req: MfaVerifyRequest, meta: &RequestMeta) -> Result<SignedIn> {
        let done = detached!(self, meta, |inner, m| inner.mfa_verify(req, &m).await);
        login_result(LoginMethod::Totp, done)
    }

    async fn totp_setup(
        &self,
        who: Option<&Principal>,
        req: TotpSetupRequest,
        _meta: &RequestMeta,
    ) -> Result<TotpSetup> {
        let who = who.cloned();
        let inner = Arc::clone(&self.0);
        finish(async move { inner.totp_setup(who.as_ref(), req).await }).await
    }

    async fn totp_enable(
        &self,
        who: Option<&Principal>,
        req: TotpCodeRequest,
        meta: &RequestMeta,
    ) -> Result<RecoveryCodes> {
        let who = who.cloned();
        detached!(self, meta, |inner, m| inner
            .totp_enable(who.as_ref(), req, &m)
            .await)
    }

    async fn totp_disable(
        &self,
        who: &Principal,
        req: TotpDisableRequest,
        meta: &RequestMeta,
    ) -> Result<()> {
        let who = who.clone();
        detached!(self, meta, |inner, m| inner
            .totp_disable(&who, req, &m)
            .await)
    }

    async fn regenerate_recovery_codes(
        &self,
        who: &Principal,
        req: TotpCodeRequest,
        meta: &RequestMeta,
    ) -> Result<RecoveryCodes> {
        let who = who.clone();
        detached!(self, meta, |inner, m| inner
            .regenerate_recovery_codes(&who, req, &m)
            .await)
    }

    async fn passkey_register_start(
        &self,
        who: &Principal,
        meta: &RequestMeta,
    ) -> Result<PasskeyOptions> {
        let who = who.clone();
        detached!(self, meta, |inner, m| inner
            .passkey_register_start(&who, &m)
            .await)
    }

    async fn passkey_register_finish(
        &self,
        who: &Principal,
        req: PasskeyRegisterFinish,
        meta: &RequestMeta,
    ) -> Result<Passkey> {
        let who = who.clone();
        detached!(self, meta, |inner, m| inner
            .passkey_register_finish(&who, req, &m)
            .await)
    }

    async fn passkey_login_start(
        &self,
        req: PasskeyLoginStart,
        meta: &RequestMeta,
    ) -> Result<PasskeyOptions> {
        detached!(self, meta, |inner, m| inner
            .passkey_login_start(req, &m)
            .await)
    }

    async fn passkey_login_finish(
        &self,
        req: PasskeyLoginFinish,
        meta: &RequestMeta,
    ) -> Result<SignedIn> {
        let done = detached!(self, meta, |inner, m| inner
            .passkey_login_finish(req, &m)
            .await);
        login_result(LoginMethod::Passkey, done)
    }

    async fn passkeys(&self, who: &Principal) -> Result<Vec<Passkey>> {
        self.0.passkeys(who).await
    }

    async fn rename_passkey(
        &self,
        who: &Principal,
        id: PasskeyId,
        req: RenamePasskey,
    ) -> Result<Passkey> {
        self.0.rename_passkey(who, id, req).await
    }

    async fn delete_passkey(
        &self,
        who: &Principal,
        id: PasskeyId,
        meta: &RequestMeta,
    ) -> Result<()> {
        let who = who.clone();
        detached!(self, meta, |inner, m| inner
            .delete_passkey(&who, id, &m)
            .await)
    }

    async fn email_login_start(
        &self,
        req: EmailLoginStart,
        meta: &RequestMeta,
    ) -> Result<EmailLoginStarted> {
        detached!(self, meta, |inner, m| inner
            .email_login_start(req, &m)
            .await)
    }

    async fn email_login_finish(
        &self,
        req: EmailLoginFinish,
        meta: &RequestMeta,
    ) -> Result<SignedIn> {
        let method = if req.token.is_some() {
            LoginMethod::MagicLink
        } else {
            LoginMethod::EmailCode
        };
        let done = detached!(self, meta, |inner, m| inner
            .email_login_finish(req, &m)
            .await);
        login_result(method, done)
    }

    async fn sso_start(&self, slug: &str, meta: &RequestMeta) -> Result<Url> {
        let slug = slug.to_owned();
        detached!(self, meta, |inner, m| inner.sso_start(&slug, &m).await)
    }

    async fn sso_finish(
        &self,
        slug: &str,
        callback: CallbackParams,
        meta: &RequestMeta,
    ) -> Result<SignedIn> {
        let slug = slug.to_owned();
        let done = detached!(self, meta, |inner, m| inner
            .sso_finish(&slug, callback, &m)
            .await);
        login_result(LoginMethod::Sso, done)
    }

    async fn ldap_login(
        &self,
        slug: &str,
        req: LdapLoginRequest,
        meta: &RequestMeta,
    ) -> Result<SignedIn> {
        let slug = slug.to_owned();
        let done = detached!(self, meta, |inner, m| inner
            .ldap_login(&slug, req, &m)
            .await);
        login_result(LoginMethod::Ldap, done)
    }

    async fn identities(&self, who: &Principal) -> Result<Vec<LinkedIdentity>> {
        self.0.identities(who).await
    }

    async fn unlink_identity(
        &self,
        who: &Principal,
        id: IdentityId,
        meta: &RequestMeta,
    ) -> Result<()> {
        let who = who.clone();
        detached!(self, meta, |inner, m| inner
            .unlink_identity(&who, id, &m)
            .await)
    }

    async fn admin_providers(&self, who: &Principal) -> Result<Vec<IdentityProviderView>> {
        self.0.admin_providers(who).await
    }

    async fn admin_provider(&self, who: &Principal, id: IdpId) -> Result<IdentityProviderView> {
        self.0.admin_provider(who, id).await
    }

    async fn create_provider(
        &self,
        who: &Principal,
        req: CreateIdentityProvider,
        meta: &RequestMeta,
    ) -> Result<IdentityProviderView> {
        let who = who.clone();
        detached!(self, meta, |inner, m| inner
            .create_provider(&who, req, &m)
            .await)
    }

    async fn update_provider(
        &self,
        who: &Principal,
        id: IdpId,
        req: UpdateIdentityProvider,
        meta: &RequestMeta,
    ) -> Result<IdentityProviderView> {
        let who = who.clone();
        detached!(self, meta, |inner, m| inner
            .update_provider(&who, id, req, &m)
            .await)
    }

    async fn delete_provider(&self, who: &Principal, id: IdpId, meta: &RequestMeta) -> Result<()> {
        let who = who.clone();
        detached!(self, meta, |inner, m| inner
            .delete_provider(&who, id, &m)
            .await)
    }
}
