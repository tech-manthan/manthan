//! Sign-in methods beyond the password: two-step sign-in (authenticator app, recovery codes),
//! passkeys, email links and codes, company and social sign-in, LDAP, linked identities and the
//! admin's identity providers (`docs/specs/server-v1.md` § Sign-in methods).
//!
//! Every route that signs someone in answers with the existing `TokenResponse`, or with
//! [`MfaRequired`] (202) when a second step is due.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::auth::TokenDelivery;
use crate::ids::{ChallengeId, IdentityId, IdpId, OrgId, PasskeyId};

wire_enum! {
    /// The protocol of an external sign-in provider.
    pub enum ProviderKind {
        /// OpenID Connect.
        Oidc,
        /// Plain OAuth 2.0 with a profile call (GitHub).
        Oauth,
        /// SAML 2.0.
        Saml,
        /// LDAP or Active Directory bind.
        Ldap,
    }
}

wire_enum! {
    /// Known provider presets: they fill in issuer, scopes and claim names.
    pub enum ProviderPreset {
        /// Google.
        Google,
        /// GitHub.
        Github,
        /// Microsoft accounts.
        Microsoft,
        /// Sign in with Apple.
        Apple,
        /// GitLab (gitlab.com or self-managed).
        Gitlab,
        /// Keycloak.
        Keycloak,
        /// Zitadel.
        Zitadel,
        /// Authentik.
        Authentik,
        /// Microsoft Entra ID.
        Entra,
    }
}

wire_enum! {
    /// A second sign-in step.
    pub enum MfaMethod {
        /// A 6-digit code from an authenticator app.
        Totp,
        /// A single-use recovery code.
        RecoveryCode,
        /// A passkey.
        Passkey,
    }
}

wire_enum! {
    /// How an email sign-in is delivered.
    pub enum EmailLoginMethod {
        /// A link that signs in when opened.
        Link,
        /// A short code typed on the sign-in page.
        Code,
    }
}

/// One enabled external provider, for the sign-in page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SignInProvider {
    /// Used in `/auth/sso/{slug}/start` and `/auth/ldap/{slug}/login`.
    pub slug: String,
    /// Protocol.
    pub kind: ProviderKind,
    /// Button text.
    pub display_name: String,
    /// Preset, for the button icon.
    #[serde(default)]
    pub preset: Option<ProviderPreset>,
}

/// `GET /auth/providers`: the sign-in methods that are on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[allow(clippy::struct_excessive_bools)]
pub struct SignInMethods {
    /// Always `sign_in_methods`.
    pub object: String,
    /// Email and password.
    pub password: bool,
    /// Passkeys.
    pub passkey: bool,
    /// Email links.
    pub magic_link: bool,
    /// Email codes.
    pub email_code: bool,
    /// External providers, in display order.
    pub providers: Vec<SignInProvider>,
}

/// 202 from any sign-in route when a second step is due. Finish with `POST /auth/mfa/verify`
/// (or a passkey login naming this challenge).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MfaRequired {
    /// Always `mfa_required`.
    pub status: String,
    /// The pending sign-in.
    pub challenge_id: ChallengeId,
    /// Steps this account can use.
    pub methods: Vec<MfaMethod>,
    /// Unix seconds; after that, sign in again.
    pub expires_at: i64,
    /// `true` when the account must set up a second step before it can go on
    /// (`auth.mfa.required` or the organisation's rule); the access token then only reaches the
    /// setup routes.
    #[serde(default)]
    pub setup_required: bool,
}

/// `POST /auth/mfa/verify`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MfaVerifyRequest {
    /// From [`MfaRequired`].
    pub challenge_id: ChallengeId,
    /// Authenticator app code.
    #[serde(default)]
    pub code: Option<String>,
    /// Or a recovery code (used up).
    #[serde(default)]
    pub recovery_code: Option<String>,
    /// Token delivery.
    #[serde(default)]
    pub token_delivery: TokenDelivery,
}
redacted_debug!(MfaVerifyRequest { challenge_id, token_delivery } secret { code, recovery_code });

/// `POST /auth/totp/setup`: a new, not yet active authenticator secret.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TotpSetup {
    /// Base32 secret, for typing in by hand.
    pub secret: String,
    /// `otpauth://totp/...` for a QR code; the issuer is the product name from the theme.
    pub otpauth_uri: String,
    /// Code length (6).
    pub digits: u8,
    /// Seconds per code (30).
    pub period: u32,
}
redacted_debug!(TotpSetup { digits, period } secret { secret, otpauth_uri });

/// `POST /auth/totp/setup`: empty with an access token. Without one, the pending sign-in of a
/// 202 `mfa_required` with `setup_required: true`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TotpSetupRequest {
    /// The pending sign-in that must set up a second step first.
    #[serde(default)]
    pub challenge_id: Option<ChallengeId>,
}

/// `POST /auth/totp/enable` and `POST /auth/recovery-codes/regenerate`: a current code.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TotpCodeRequest {
    /// Authenticator app code.
    pub code: String,
    /// `enable` only, without an access token: the pending sign-in of the setup. After it,
    /// `POST /auth/mfa/verify` with this `challenge_id` (and no code) finishes the sign-in.
    #[serde(default)]
    pub challenge_id: Option<ChallengeId>,
}
redacted_debug!(TotpCodeRequest { challenge_id } secret { code });

/// `POST /auth/totp/disable`: a current code or the password.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TotpDisableRequest {
    /// Authenticator app code.
    #[serde(default)]
    pub code: Option<String>,
    /// Or the current password.
    #[serde(default)]
    pub current_password: Option<String>,
}
redacted_debug!(TotpDisableRequest {} secret { code, current_password });

/// New recovery codes, shown once. Earlier codes stop working.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RecoveryCodes {
    /// Codes like `abcd-efgh-ijkl`, each usable once.
    pub codes: Vec<String>,
}
redacted_debug!(RecoveryCodes {} secret { codes });

/// WebAuthn options for the browser (`navigator.credentials.create` or `.get`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PasskeyOptions {
    /// Send back with the result.
    pub challenge_id: ChallengeId,
    /// `PublicKeyCredentialCreationOptions` or `PublicKeyCredentialRequestOptions` as JSON
    /// (WebAuthn Level 3). The relying party id is the host of `public_url`.
    pub public_key: Value,
}

/// `POST /auth/passkeys/register/finish`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PasskeyRegisterFinish {
    /// From the start call.
    pub challenge_id: ChallengeId,
    /// A name to recognise it by; default from the authenticator.
    #[serde(default)]
    pub name: Option<String>,
    /// `PublicKeyCredential.toJSON()`.
    pub credential: Value,
}

/// `POST /auth/passkeys/login/start`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PasskeyLoginStart {
    /// Optional: limits the allowed credentials to this account's. Without it the browser offers
    /// discoverable passkeys.
    #[serde(default)]
    pub email: Option<String>,
    /// A pending second step to complete with a passkey instead of a code.
    #[serde(default)]
    pub mfa_challenge_id: Option<ChallengeId>,
}

/// `POST /auth/passkeys/login/finish`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PasskeyLoginFinish {
    /// From the start call.
    pub challenge_id: ChallengeId,
    /// `PublicKeyCredential.toJSON()`.
    pub credential: Value,
    /// Token delivery.
    #[serde(default)]
    pub token_delivery: TokenDelivery,
}

/// A registered passkey (`GET /v1/me/passkeys`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Passkey {
    /// `pky_…`.
    pub id: PasskeyId,
    /// Always `passkey`.
    pub object: String,
    /// Name.
    pub name: String,
    /// Synced passkey (backup eligible).
    pub backup_eligible: bool,
    /// Transports the authenticator reported (`internal`, `hybrid`, `usb`, ...).
    pub transports: Vec<String>,
    /// Unix seconds.
    pub created_at: i64,
    /// Unix seconds.
    #[serde(default)]
    pub last_used_at: Option<i64>,
    /// Registered while `public_url` had another host: it no longer works here. Add a new
    /// passkey and remove this one.
    #[serde(default)]
    pub outdated: bool,
}

/// `PATCH /v1/me/passkeys/{passkey_id}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RenamePasskey {
    /// 1–60 characters.
    pub name: String,
}

/// `POST /auth/email-login/start`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct EmailLoginStart {
    /// Address to send to.
    pub email: String,
    /// Link or code.
    pub method: EmailLoginMethod,
    /// CAPTCHA token when `auth.signup.captcha` is on.
    #[serde(default)]
    pub captcha_token: Option<String>,
}
redacted_debug!(EmailLoginStart { email, method } secret { captcha_token });

/// 202 from `POST /auth/email-login/start`, whether or not the address has an account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct EmailLoginStarted {
    /// Always `sent`.
    pub status: String,
    /// For `method = code`: send back with the code. Present even when nothing was sent.
    #[serde(default)]
    pub challenge_id: Option<ChallengeId>,
}

/// `POST /auth/email-login/finish`: the token from the link, or the challenge and code.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct EmailLoginFinish {
    /// Link token.
    #[serde(default)]
    pub token: Option<String>,
    /// With `code`.
    #[serde(default)]
    pub challenge_id: Option<ChallengeId>,
    /// The emailed code.
    #[serde(default)]
    pub code: Option<String>,
    /// Token delivery.
    #[serde(default)]
    pub token_delivery: TokenDelivery,
}
redacted_debug!(EmailLoginFinish { challenge_id, token_delivery } secret { token, code });

/// `POST /auth/ldap/{provider}/login`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LdapLoginRequest {
    /// Directory user name (or email, as the provider is set up).
    pub username: String,
    /// Directory password; sent only to the directory over TLS.
    pub password: String,
    /// Token delivery.
    #[serde(default)]
    pub token_delivery: TokenDelivery,
}
redacted_debug!(LdapLoginRequest { username, token_delivery } secret { password });

/// An external sign-in linked to the caller (`GET /v1/me/identities`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LinkedIdentity {
    /// `idn_…`.
    pub id: IdentityId,
    /// Always `identity`.
    pub object: String,
    /// Provider slug.
    pub provider: String,
    /// Provider display name.
    pub provider_name: String,
    /// Protocol.
    pub kind: ProviderKind,
    /// Email the provider gave, may be empty.
    pub email: String,
    /// Unix seconds.
    pub created_at: i64,
    /// Unix seconds.
    #[serde(default)]
    pub last_login_at: Option<i64>,
}

/// An identity provider as admins see it (`/admin/identity-providers`). Never carries the secret.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[allow(clippy::struct_excessive_bools)]
pub struct IdentityProvider {
    /// `idp_…`.
    pub id: IdpId,
    /// Always `identity_provider`.
    pub object: String,
    /// Lowercase slug, used in sign-in paths.
    pub slug: String,
    /// Protocol.
    pub kind: ProviderKind,
    /// Preset.
    #[serde(default)]
    pub preset: Option<ProviderPreset>,
    /// Button text.
    pub display_name: String,
    /// Set for an organisation's own SSO: only that org's members sign in through it, and its
    /// group mapping only gives roles in that org.
    #[serde(default)]
    pub org_id: Option<OrgId>,
    /// Offered on the sign-in page (also needs the method's flag).
    pub enabled: bool,
    /// `config` (read-only except `enabled`) or `admin`.
    pub source: String,
    /// Protocol settings: issuer, client id, scopes, claim names, SAML metadata, LDAP server and
    /// search base, `group_roles`, allowed email domains (server-v1.md § Provider settings).
    pub settings: Value,
    /// A client secret or bind password is stored (sealed).
    pub has_secret: bool,
    /// Accounts are created at the first sign-in (also needs `auth.sso.jit_provisioning`).
    pub jit_provisioning: bool,
    /// Unix seconds.
    pub created_at: i64,
    /// Unix seconds.
    pub updated_at: i64,
}

/// `POST /admin/identity-providers`.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CreateIdentityProvider {
    /// Lowercase slug.
    pub slug: String,
    /// Protocol.
    pub kind: ProviderKind,
    /// Preset.
    #[serde(default)]
    pub preset: Option<ProviderPreset>,
    /// Button text.
    pub display_name: String,
    /// An organisation's own SSO.
    #[serde(default)]
    pub org_id: Option<OrgId>,
    /// Protocol settings.
    #[serde(default)]
    pub settings: Value,
    /// Client secret or bind password; stored sealed, never returned.
    #[serde(default)]
    pub secret: Option<String>,
    /// Default `false`.
    #[serde(default)]
    pub enabled: bool,
    /// Default `false`.
    #[serde(default)]
    pub jit_provisioning: bool,
}
redacted_debug!(CreateIdentityProvider { slug, kind, preset, display_name, org_id, settings, enabled, jit_provisioning } secret { secret });

/// `PATCH /admin/identity-providers/{idp_id}`: fields to change.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UpdateIdentityProvider {
    /// Button text.
    #[serde(default)]
    pub display_name: Option<String>,
    /// On or off.
    #[serde(default)]
    pub enabled: Option<bool>,
    /// Replaces the settings.
    #[serde(default)]
    pub settings: Option<Value>,
    /// Replaces the secret.
    #[serde(default)]
    pub secret: Option<String>,
    /// Removes the secret.
    #[serde(default)]
    pub clear_secret: bool,
    /// Just-in-time accounts.
    #[serde(default)]
    pub jit_provisioning: Option<bool>,
}
redacted_debug!(UpdateIdentityProvider { display_name, enabled, settings, clear_secret, jit_provisioning } secret { secret });

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_never_reach_debug() {
        let request = LdapLoginRequest {
            username: "ada".into(),
            password: "hunter2".into(),
            token_delivery: TokenDelivery::default(),
        };
        let text = format!("{request:?}");
        assert!(text.contains("ada") && !text.contains("hunter2"), "{text}");
        let setup = TotpSetup {
            secret: "JBSWY3DPEHPK3PXP".into(),
            otpauth_uri: "otpauth://totp/x?secret=JBSWY3DPEHPK3PXP".into(),
            digits: 6,
            period: 30,
        };
        assert!(!format!("{setup:?}").contains("JBSWY3DP"));
    }
}
