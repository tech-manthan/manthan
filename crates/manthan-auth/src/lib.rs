//! Passwords, sessions, access/refresh tokens, API keys, invites and sign-up policy.
//!
//! The traits are the contract of `docs/specs/interfaces.md` (Auth, Mailer, CaptchaVerifier,
//! AttemptLimiter, Credential cache) plus [`Accounts`]. Workstream 1.C implements them. Fakes are
//! in `testing` (feature `test-util`).

mod accounts;
mod auth;
mod cache;
mod captcha;
mod credentials;
mod limiter;
mod mail;
#[cfg(feature = "test-util")]
pub mod testing;

pub use accounts::{Accounts, Caller};
pub use auth::{
    ApiKeyAuth, Auth, AuthError, AuthMethod, IssuedTokens, Principal, RequestMeta, SignupOutcome,
    UserAuth,
};
pub use cache::CredentialCache;
pub use captcha::{CaptchaError, CaptchaVerifier};
pub use credentials::{AccessClaims, PasswordCheck, PasswordHasher, TokenService};
pub use limiter::{AttemptDecision, AttemptKey, AttemptLimiter, AttemptPolicy, ip_key};
pub use mail::{EmailKind, EmailMessage, MailError, Mailer};
