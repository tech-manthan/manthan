use std::net::IpAddr;

use async_trait::async_trait;

/// Checks CAPTCHA tokens with the provider.
#[async_trait]
pub trait CaptchaVerifier: Send + Sync + 'static {
    /// `Ok(true)` = human. The caller treats `Err` as a failed check (fail closed).
    async fn verify(&self, token: &str, client_ip: Option<IpAddr>) -> Result<bool, CaptchaError>;
}

/// Why a token could not be checked. The client always gets `captcha_failed`.
#[derive(thiserror::Error, Clone, Debug, PartialEq, Eq)]
pub enum CaptchaError {
    /// Network error or timeout talking to the provider.
    #[error("transport: {0}")]
    Transport(String),
    /// Not JSON, or an unexpected body.
    #[error("bad response: {0}")]
    BadResponse(String),
    /// CAPTCHA is on but there is no secret; startup should have refused.
    #[error("not configured")]
    NotConfigured,
}
