//! Passwords, sessions, access/refresh tokens, API keys, invites and sign-up policy.
//!
//! The traits are the contract of `docs/specs/interfaces.md` (Auth, Mailer, CaptchaVerifier,
//! AttemptLimiter, Credential cache) plus [`Accounts`]. This crate implements them. Fakes are
//! in `testing` (feature `test-util`).
//!
//! [`identity`] holds the contract of external sign-in (OIDC, social OAuth, SAML, LDAP) and of
//! the secret sealer; [`org_authz`] the organisation role table (`docs/specs/server-v1.md`).

mod accounts;
mod auth;
mod bounded;
mod breached;
mod cache;
mod captcha;
mod counters;
mod credentials;
mod emails;
pub mod identity;
mod jwt;
pub mod ldap;
mod limiter;
mod mail;
pub mod oidc;
pub mod org_authz;
mod outbox;
mod password;
pub mod sealer;
mod secrets;
mod service;
mod sessions;
pub mod signin;
mod smtp;
#[cfg(any(test, feature = "test-util"))]
pub mod testing;
mod text;
pub mod totp;
pub mod webauthn;

pub use accounts::{Accounts, BudgetAlertMail, Caller};
pub use auth::{
    ApiKeyAuth, Auth, AuthError, AuthMethod, IssuedTokens, Principal, RequestMeta, SignupOutcome,
    UserAuth,
};
pub use cache::{CredentialCache, TtlCredentialCache};
pub use captcha::{CaptchaError, CaptchaVerifier, TurnstileVerifier};
pub use credentials::{AccessClaims, PasswordCheck, PasswordHasher, TokenService};
pub use emails::Brand;
pub use jwt::{JwtService, SetupError};
pub use limiter::{
    AttemptDecision, AttemptKey, AttemptLimiter, AttemptPolicy, MemoryAttemptLimiter, ip_key,
};
pub use mail::{EmailKind, EmailMessage, LogMailer, MailError, Mailer, class_hint, class_label};
pub use outbox::{Delivery, MailHealth};
pub use password::Argon2Hasher;
pub use secrets::ct_eq;
pub use service::{
    AuthDeps, AuthService, AuthSettings, MailSettings, api_key_view, invite_view, require_admin,
    waitlist_view,
};
pub use sessions::{FamilyState, RevocationPeer, SessionRegistry};
pub use signin::{ProviderFactory, SignIn, SignInDeps, SignedIn, StandardProviders};
pub use smtp::SmtpMailer;
