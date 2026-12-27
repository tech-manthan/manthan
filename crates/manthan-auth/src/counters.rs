//! The account counters this crate emits through the `metrics` macros: refused sign-ins, new
//! accounts and CAPTCHA checks. `manthan-telemetry` describes them.
//!
//! Every label value is a fixed name from this file: never an email, an id, a provider slug or
//! anything else a client sends.

use manthan_protocol::error::ErrorCode;
use manthan_protocol::manthan::SignupSource;

use crate::AuthError;

/// How someone tried to sign in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LoginMethod {
    /// Email and password.
    Password,
    /// The second step: a TOTP code or a recovery code.
    Totp,
    /// A passkey.
    Passkey,
    /// A code sent by email.
    EmailCode,
    /// A link sent by email.
    MagicLink,
    /// A directory (LDAP) password.
    Ldap,
    /// The callback of an OIDC, OAuth or SAML provider.
    Sso,
}

impl LoginMethod {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::Totp => "totp",
            Self::Passkey => "passkey",
            Self::EmailCode => "email_code",
            Self::MagicLink => "magic_link",
            Self::Ldap => "ldap",
            Self::Sso => "sso",
        }
    }
}

/// The `reason` label of a refused sign-in: a small fixed set, so that a client cannot grow
/// the series and wrong passwords stay apart from bad requests.
pub(crate) fn login_reason(code: ErrorCode) -> &'static str {
    match code {
        ErrorCode::InvalidCredentials => "invalid_credentials",
        ErrorCode::TooManyAttempts => "rate_limited",
        ErrorCode::CaptchaFailed => "captcha",
        ErrorCode::InvalidToken => "invalid_token",
        ErrorCode::FeatureDisabled | ErrorCode::NotFound => "disabled",
        ErrorCode::SignupClosed | ErrorCode::EmailDomainNotAllowed | ErrorCode::EmailTaken => {
            "not_allowed"
        }
        ErrorCode::UpstreamError => "provider_unavailable",
        code if code.status() >= 500 => "server_error",
        code if code.status() >= 400 && code.status() < 500 => "bad_request",
        _ => "other",
    }
}

/// Counts `result` in `manthan_login_failures_total` when it is an error, and hands it back.
pub(crate) fn login_result<T>(
    method: LoginMethod,
    result: Result<T, AuthError>,
) -> Result<T, AuthError> {
    if let Err(error) = &result {
        metrics::counter!(
            "manthan_login_failures_total",
            "method" => method.as_str(),
            "reason" => login_reason(error.code),
        )
        .increment(1);
    }
    result
}

/// How a new account came to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SignupMethod {
    /// Made by the sign-up form, a redeemed invite or an approved waitlist entry.
    Source(SignupSource),
    /// Made at the first sign-in through an identity provider.
    Sso,
}

impl SignupMethod {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Sso => "sso",
            Self::Source(source) => match source {
                SignupSource::Open => "open",
                SignupSource::Invite => "invite",
                SignupSource::Waitlist => "waitlist",
                SignupSource::Admin => "admin",
                SignupSource::Cli => "cli",
            },
        }
    }
}

/// One new account in `manthan_signups_total`.
pub(crate) fn signup(method: SignupMethod) {
    metrics::counter!("manthan_signups_total", "method" => method.as_str()).increment(1);
}

/// How a CAPTCHA check came out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CaptchaResult {
    /// The provider accepted the token.
    Passed,
    /// The provider refused the token.
    Failed,
    /// The request had no token.
    Missing,
    /// The provider could not be asked, or the configured provider is not available.
    Unavailable,
}

impl CaptchaResult {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::Missing => "missing",
            Self::Unavailable => "unavailable",
        }
    }
}

/// One CAPTCHA check in `manthan_captcha_checks_total`.
pub(crate) fn captcha(result: CaptchaResult) {
    metrics::counter!("manthan_captcha_checks_total", "result" => result.as_str()).increment(1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reasons_are_a_small_fixed_set() {
        let cases = [
            (ErrorCode::InvalidCredentials, "invalid_credentials"),
            (ErrorCode::TooManyAttempts, "rate_limited"),
            (ErrorCode::CaptchaFailed, "captcha"),
            (ErrorCode::InvalidToken, "invalid_token"),
            (ErrorCode::FeatureDisabled, "disabled"),
            (ErrorCode::SignupClosed, "not_allowed"),
            (ErrorCode::UpstreamError, "provider_unavailable"),
            (ErrorCode::InternalError, "server_error"),
            (ErrorCode::InvalidBody, "bad_request"),
        ];
        for (code, reason) in cases {
            assert_eq!(login_reason(code), reason, "{code:?}");
        }
    }

    #[test]
    fn method_names() {
        assert_eq!(LoginMethod::EmailCode.as_str(), "email_code");
        assert_eq!(SignupMethod::Sso.as_str(), "sso");
        assert_eq!(
            SignupMethod::Source(SignupSource::Invite).as_str(),
            "invite"
        );
        assert_eq!(CaptchaResult::Unavailable.as_str(), "unavailable");
    }
}
