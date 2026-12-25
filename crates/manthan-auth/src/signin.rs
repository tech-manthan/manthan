//! Sign-in methods beyond the password (`docs/specs/server-v1.md` § Sign-in methods): the second
//! step (authenticator app, recovery codes, passkeys), passkey sign-in, email links and codes,
//! company and social providers, LDAP, linked identities and the admin's identity providers.
//!
//! [`SignIn`] is implemented by [`crate::AuthService`]; every route that signs someone in ends in
//! [`SignedIn`]: the usual tokens, or a pending second step.

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use manthan_config::Secret;
use manthan_db::{IdentityProviderRow, IdpKind, IdpPreset, OrgRepo};
use manthan_protocol::ids::{IdentityId, IdpId, PasskeyId};
use manthan_protocol::manthan::auth::LoginRequest;
use manthan_protocol::manthan::signin::{
    CreateIdentityProvider, EmailLoginFinish, EmailLoginStart, EmailLoginStarted,
    IdentityProvider as IdentityProviderView, LdapLoginRequest, LinkedIdentity, MfaRequired,
    MfaVerifyRequest, Passkey, PasskeyLoginFinish, PasskeyLoginStart, PasskeyOptions,
    PasskeyRegisterFinish, RecoveryCodes, RenamePasskey, SignInMethods, TotpCodeRequest,
    TotpDisableRequest, TotpSetup, TotpSetupRequest, UpdateIdentityProvider,
};
use manthan_protocol::time::Clock;
use url::Url;

use crate::identity::{CallbackParams, IdentityError, IdentityProvider, SecretSealer};
use crate::ldap::{LdapProvider, LdapSettings};
use crate::oidc::{GitHubProvider, OidcFlavor, OidcProvider, OidcSettings};
use crate::sealer::NoSealer;
use crate::{AuthError, IssuedTokens, Principal, RequestMeta};

/// The end of a sign-in step.
#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)] // One short-lived value per sign-in.
pub enum SignedIn {
    /// Signed in.
    Tokens(IssuedTokens),
    /// 202: a second step is due (or must be set up first).
    SecondStep(MfaRequired),
}

/// Builds the protocol object of a provider row. The server uses [`StandardProviders`]; tests
/// put fakes in.
pub trait ProviderFactory: Send + Sync + 'static {
    /// `secret` is the opened client secret or bind password, if there is one.
    fn build(
        &self,
        row: &IdentityProviderRow,
        secret: Option<Secret<String>>,
    ) -> Result<Arc<dyn IdentityProvider>, IdentityError>;
}

/// OIDC for every OIDC preset, GitHub OAuth, LDAP. SAML waits for an XML-signature library
/// that passes the licence and advisory checks, so it is refused as misconfigured.
pub struct StandardProviders {
    http: reqwest::Client,
    clock: Arc<dyn Clock>,
}

impl std::fmt::Debug for StandardProviders {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StandardProviders").finish_non_exhaustive()
    }
}

impl StandardProviders {
    /// With its own HTTP client: no redirects (a provider endpoint never needs one), short
    /// timeouts.
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(std::time::Duration::from_secs(5))
            .timeout(std::time::Duration::from_secs(15))
            .build()
            .unwrap_or_default();
        Self { http, clock }
    }
}

/// The OIDC flavour of a preset.
#[must_use]
pub fn oidc_flavor(preset: Option<IdpPreset>) -> OidcFlavor {
    match preset {
        Some(IdpPreset::Google) => OidcFlavor::Google,
        Some(IdpPreset::Microsoft | IdpPreset::Entra) => OidcFlavor::Microsoft,
        Some(IdpPreset::Apple) => OidcFlavor::Apple,
        Some(IdpPreset::GitLab) => OidcFlavor::GitLab,
        _ => OidcFlavor::Generic,
    }
}

impl ProviderFactory for StandardProviders {
    fn build(
        &self,
        row: &IdentityProviderRow,
        secret: Option<Secret<String>>,
    ) -> Result<Arc<dyn IdentityProvider>, IdentityError> {
        Ok(match row.kind {
            IdpKind::Oidc => {
                // Entra is one tenant: its id is required.
                if row.preset == Some(IdpPreset::Entra)
                    && row.settings["tenant"].as_str().is_none()
                    && row.settings["issuer"].as_str().is_none()
                {
                    return Err(IdentityError::Misconfigured("tenant is required".into()));
                }
                let settings = OidcSettings::parse(&row.settings, oidc_flavor(row.preset))?;
                Arc::new(OidcProvider::new(
                    &row.slug,
                    settings,
                    secret,
                    self.http.clone(),
                    Arc::clone(&self.clock),
                ))
            }
            IdpKind::OAuth => Arc::new(GitHubProvider::new(
                &row.slug,
                &row.settings,
                secret,
                self.http.clone(),
            )?),
            IdpKind::Ldap => Arc::new(LdapProvider::new(
                &row.slug,
                LdapSettings::parse(&row.settings)?,
                secret,
            )),
            IdpKind::Saml => {
                return Err(IdentityError::Misconfigured(
                    "SAML sign-in is not available in this version".into(),
                ));
            }
        })
    }
}

/// What the sign-in methods need beyond [`crate::AuthDeps`].
pub struct SignInDeps {
    /// Seals TOTP keys, provider secrets and PKCE verifiers. [`NoSealer`] keeps those off.
    pub sealer: Arc<dyn SecretSealer>,
    /// Organisations, for an org's MFA rule and group → role mapping. `None` until they exist.
    pub orgs: Option<Arc<dyn OrgRepo>>,
    /// Builds providers from their rows.
    pub providers: Arc<dyn ProviderFactory>,
    /// Secrets of the config providers, by slug (`client_secret` or `bind_password`).
    pub config_secrets: BTreeMap<String, Secret<String>>,
}

impl std::fmt::Debug for SignInDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignInDeps")
            .field("orgs", &self.orgs.is_some())
            .field(
                "config_secrets",
                &self.config_secrets.keys().collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}

impl SignInDeps {
    /// No sealing key, the standard providers; organisations from `Repos` once built.
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            sealer: Arc::new(NoSealer),
            orgs: None,
            providers: Arc::new(StandardProviders::new(clock)),
            config_secrets: BTreeMap::new(),
        }
    }
}

/// The sign-in methods of `docs/specs/api.md` rows 93–119.
#[async_trait]
pub trait SignIn: Send + Sync + 'static {
    /// `GET /auth/providers`.
    async fn methods(&self) -> Result<SignInMethods, AuthError>;
    /// `POST /auth/login`: the password, then maybe a second step.
    async fn password_login(
        &self,
        req: LoginRequest,
        meta: &RequestMeta,
    ) -> Result<SignedIn, AuthError>;
    /// `POST /auth/mfa/verify`.
    async fn mfa_verify(
        &self,
        req: MfaVerifyRequest,
        meta: &RequestMeta,
    ) -> Result<SignedIn, AuthError>;

    /// `POST /auth/totp/setup`, with an access token or a pending sign-in that must set up.
    async fn totp_setup(
        &self,
        who: Option<&Principal>,
        req: TotpSetupRequest,
        meta: &RequestMeta,
    ) -> Result<TotpSetup, AuthError>;
    /// `POST /auth/totp/enable`.
    async fn totp_enable(
        &self,
        who: Option<&Principal>,
        req: TotpCodeRequest,
        meta: &RequestMeta,
    ) -> Result<RecoveryCodes, AuthError>;
    /// `POST /auth/totp/disable`.
    async fn totp_disable(
        &self,
        who: &Principal,
        req: TotpDisableRequest,
        meta: &RequestMeta,
    ) -> Result<(), AuthError>;
    /// `POST /auth/recovery-codes/regenerate`.
    async fn regenerate_recovery_codes(
        &self,
        who: &Principal,
        req: TotpCodeRequest,
        meta: &RequestMeta,
    ) -> Result<RecoveryCodes, AuthError>;

    /// `POST /auth/passkeys/register/start`.
    async fn passkey_register_start(
        &self,
        who: &Principal,
        meta: &RequestMeta,
    ) -> Result<PasskeyOptions, AuthError>;
    /// `POST /auth/passkeys/register/finish`.
    async fn passkey_register_finish(
        &self,
        who: &Principal,
        req: PasskeyRegisterFinish,
        meta: &RequestMeta,
    ) -> Result<Passkey, AuthError>;
    /// `POST /auth/passkeys/login/start`.
    async fn passkey_login_start(
        &self,
        req: PasskeyLoginStart,
        meta: &RequestMeta,
    ) -> Result<PasskeyOptions, AuthError>;
    /// `POST /auth/passkeys/login/finish`.
    async fn passkey_login_finish(
        &self,
        req: PasskeyLoginFinish,
        meta: &RequestMeta,
    ) -> Result<SignedIn, AuthError>;
    /// `GET /v1/me/passkeys`.
    async fn passkeys(&self, who: &Principal) -> Result<Vec<Passkey>, AuthError>;
    /// `PATCH /v1/me/passkeys/{passkey_id}`.
    async fn rename_passkey(
        &self,
        who: &Principal,
        id: PasskeyId,
        req: RenamePasskey,
    ) -> Result<Passkey, AuthError>;
    /// `DELETE /v1/me/passkeys/{passkey_id}`.
    async fn delete_passkey(
        &self,
        who: &Principal,
        id: PasskeyId,
        meta: &RequestMeta,
    ) -> Result<(), AuthError>;

    /// `POST /auth/email-login/start`.
    async fn email_login_start(
        &self,
        req: EmailLoginStart,
        meta: &RequestMeta,
    ) -> Result<EmailLoginStarted, AuthError>;
    /// `POST /auth/email-login/finish`.
    async fn email_login_finish(
        &self,
        req: EmailLoginFinish,
        meta: &RequestMeta,
    ) -> Result<SignedIn, AuthError>;

    /// `GET /auth/sso/{provider}/start`: where to send the browser.
    async fn sso_start(&self, slug: &str, meta: &RequestMeta) -> Result<Url, AuthError>;
    /// `GET|POST /auth/callback/{provider}`. Always a browser session.
    async fn sso_finish(
        &self,
        slug: &str,
        callback: CallbackParams,
        meta: &RequestMeta,
    ) -> Result<SignedIn, AuthError>;
    /// `POST /auth/ldap/{provider}/login`.
    async fn ldap_login(
        &self,
        slug: &str,
        req: LdapLoginRequest,
        meta: &RequestMeta,
    ) -> Result<SignedIn, AuthError>;

    /// `GET /v1/me/identities`.
    async fn identities(&self, who: &Principal) -> Result<Vec<LinkedIdentity>, AuthError>;
    /// `DELETE /v1/me/identities/{identity_id}`.
    async fn unlink_identity(
        &self,
        who: &Principal,
        id: IdentityId,
        meta: &RequestMeta,
    ) -> Result<(), AuthError>;

    /// `GET /admin/identity-providers`.
    async fn admin_providers(
        &self,
        who: &Principal,
    ) -> Result<Vec<IdentityProviderView>, AuthError>;
    /// `GET /admin/identity-providers/{idp_id}`.
    async fn admin_provider(
        &self,
        who: &Principal,
        id: IdpId,
    ) -> Result<IdentityProviderView, AuthError>;
    /// `POST /admin/identity-providers`.
    async fn create_provider(
        &self,
        who: &Principal,
        req: CreateIdentityProvider,
        meta: &RequestMeta,
    ) -> Result<IdentityProviderView, AuthError>;
    /// `PATCH /admin/identity-providers/{idp_id}`.
    async fn update_provider(
        &self,
        who: &Principal,
        id: IdpId,
        req: UpdateIdentityProvider,
        meta: &RequestMeta,
    ) -> Result<IdentityProviderView, AuthError>;
    /// `DELETE /admin/identity-providers/{idp_id}`.
    async fn delete_provider(
        &self,
        who: &Principal,
        id: IdpId,
        meta: &RequestMeta,
    ) -> Result<(), AuthError>;
}
