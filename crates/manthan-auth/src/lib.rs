//! Passwords, sessions, access/refresh tokens, API keys, invites and sign-up policy.
//!
//! The traits are the contract of `docs/specs/interfaces.md` (Auth, Mailer, CaptchaVerifier,
//! AttemptLimiter, Credential cache) plus [`Accounts`]. Workstream 1.C implements them. Fakes are
//! in `testing` (feature `test-util`).

mod accounts;
mod auth;
mod bounded;
mod breached;
mod cache;
mod captcha;
mod credentials;
mod emails;
mod jwt;
mod limiter;
mod mail;
mod outbox;
mod password;
mod secrets;
mod service;
mod sessions;
mod smtp;
#[cfg(any(test, feature = "test-util"))]
pub mod testing;
mod text;

pub use accounts::{Accounts, Caller};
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
pub use sessions::{FamilyState, SessionRegistry};
pub use smtp::SmtpMailer;
