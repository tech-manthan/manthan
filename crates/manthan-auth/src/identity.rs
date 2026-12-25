//! External sign-in (`docs/specs/server-v1.md` § Sign-in methods, ADR-0021): one
//! [`IdentityProvider`] per configured provider, whatever protocol it speaks.
//!
//! Redirect protocols (OIDC, plain OAuth 2.0 for GitHub-style social logins, SAML 2.0) use
//! [`IdentityProvider::start`] and [`IdentityProvider::finish`]; LDAP uses
//! [`IdentityProvider::authenticate_password`]. Every provider ends in the same
//! [`ExternalIdentity`], which the account layer links to a user (by `(provider, subject)`, or by
//! a verified email when linking is on), provisions just in time, and maps groups to org roles.
//! Providers never touch the database; the state between `start` and `finish` is a
//! [`PendingLogin`] that the caller keeps in an `auth_challenges` row with its secrets sealed.

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use manthan_config::Secret;
use manthan_db::{IdpKind, OrgRole};
use serde::{Deserialize, Serialize};
use url::Url;

/// Where the browser goes to sign in, and what must be remembered until it comes back.
#[derive(Clone, Debug)]
pub struct AuthorizationStart {
    /// The provider's sign-in page (OIDC/OAuth authorize URL, SAML redirect binding URL).
    pub redirect_to: Url,
    /// Kept until the callback; its secrets are sealed before they are stored.
    pub pending: PendingLogin,
}

/// State between `start` and `finish`. `state` is also what the callback carries back.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PendingLogin {
    /// OAuth `state` or SAML `RelayState`: random, single use.
    pub state: String,
    /// OIDC `nonce`.
    #[serde(default)]
    pub nonce: Option<String>,
    /// PKCE code verifier (secret; stored sealed).
    #[serde(default)]
    pub pkce_verifier: Option<String>,
    /// SAML `AuthnRequest` id, checked against `InResponseTo`.
    #[serde(default)]
    pub request_id: Option<String>,
}

/// What the provider sent back to `/auth/callback/{provider}`: the query string (OIDC, OAuth)
/// or the form body (SAML POST binding), as name → value.
#[derive(Clone, Debug, Default)]
pub struct CallbackParams(pub BTreeMap<String, String>);

/// A person as the provider describes them, after every signature and claim check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalIdentity {
    /// Stable id at the provider: OIDC `sub`, SAML `NameID` (persistent), LDAP DN or
    /// `objectGUID`, the numeric id of a GitHub account. Never the email.
    pub subject: String,
    /// May be empty (some GitHub accounts).
    pub email: String,
    /// The provider vouches for the address (`email_verified`, a verified GitHub email, or an
    /// admin setting that trusts the provider's addresses).
    pub email_verified: bool,
    /// Name to show; may be empty.
    pub display_name: String,
    /// Group names or ids, for group → role mapping.
    pub groups: Vec<String>,
}

/// Why a sign-in through a provider failed. Messages are safe to log: no tokens, passwords or
/// assertion bodies.
#[derive(thiserror::Error, Debug, Clone, PartialEq, Eq)]
pub enum IdentityError {
    /// The provider or its flag is off.
    #[error("sign-in method disabled")]
    Disabled,
    /// The provider cannot do this (LDAP has no redirect; OIDC has no password check).
    #[error("not supported by this provider")]
    Unsupported,
    /// Settings incomplete or wrong (missing client id, unreadable certificate, ...).
    #[error("provider misconfigured: {0}")]
    Misconfigured(String),
    /// The callback does not belong to the pending login, or a signature, audience, issuer,
    /// nonce or time check failed. Names the check.
    #[error("invalid response from the provider: {0}")]
    InvalidResponse(&'static str),
    /// The user cancelled or the provider refused (`error=access_denied`).
    #[error("the provider refused the sign-in")]
    Denied,
    /// LDAP: wrong user name or password.
    #[error("invalid credentials")]
    InvalidCredentials,
    /// The provider could not be reached or answered with an error.
    #[error("provider unavailable: {0}")]
    Unavailable(String),
}

/// One configured sign-in provider. Implementations: OIDC (covers Google, Microsoft, Apple,
/// GitLab, Keycloak, Zitadel, Authentik, Entra and any other OIDC issuer), OAuth 2.0 (GitHub),
/// SAML 2.0 service provider, LDAP bind. Tests use `testing::FakeIdentityProvider`.
#[async_trait]
pub trait IdentityProvider: Send + Sync + 'static {
    /// The provider's slug, used in `/auth/sso/{slug}` and `/auth/callback/{slug}`.
    fn slug(&self) -> &str;
    /// The protocol it speaks.
    fn kind(&self) -> IdpKind;
    /// Begins a redirect sign-in. `redirect_uri` is `{public_url}/auth/callback/{slug}`, built
    /// by the caller from config, never from the request's `Host`.
    async fn start(&self, redirect_uri: &Url) -> Result<AuthorizationStart, IdentityError>;
    /// Completes it: exchanges the code or checks the assertion, and verifies everything that
    /// `pending` promised (state, nonce, PKCE, `InResponseTo`).
    async fn finish(
        &self,
        redirect_uri: &Url,
        pending: &PendingLogin,
        callback: &CallbackParams,
    ) -> Result<ExternalIdentity, IdentityError>;
    /// LDAP: binds as the user (after a search with the service account) and reads their groups.
    async fn authenticate_password(
        &self,
        username: &str,
        password: &Secret<String>,
    ) -> Result<ExternalIdentity, IdentityError>;
    /// SAML service-provider metadata XML (`GET /auth/saml/{slug}/metadata`); `None` otherwise.
    fn saml_metadata(&self, _acs_url: &Url) -> Option<String> {
        None
    }
}

/// The providers in use, rebuilt when an admin changes one.
pub trait IdentityProviders: Send + Sync + 'static {
    /// An enabled provider by slug.
    fn get(&self, slug: &str) -> Option<Arc<dyn IdentityProvider>>;
    /// Every enabled provider, for the sign-in page.
    fn list(&self) -> Vec<Arc<dyn IdentityProvider>>;
}

/// One rule of a provider's `settings.group_roles`: members of `group` get `role` in `org`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupRoleRule {
    /// Group name or id as the provider sends it.
    pub group: String,
    /// Org slug.
    pub org: String,
    /// Role given in that org.
    pub role: OrgRole,
}

/// The strongest role each org gets from `groups` under `rules` (org slug → role).
#[must_use]
pub fn roles_from_groups(rules: &[GroupRoleRule], groups: &[String]) -> BTreeMap<String, OrgRole> {
    let mut out: BTreeMap<String, OrgRole> = BTreeMap::new();
    for rule in rules.iter().filter(|r| groups.contains(&r.group)) {
        let keep = out.get(&rule.org).is_some_and(|r| r.at_least(rule.role));
        if !keep {
            out.insert(rule.org.clone(), rule.role);
        }
    }
    out
}

/// Seals secrets that must be read back (provider client secrets, LDAP bind passwords, TOTP
/// keys, PKCE verifiers) with a key from config, so a database copy alone reveals nothing.
/// `context` (for example `"totp:<user id>"`) is bound into the seal: a sealed value moved to
/// another row does not open.
pub trait SecretSealer: Send + Sync + 'static {
    /// Text safe to store (`*_sealed` columns): versioned, includes the key id.
    fn seal(&self, plain: &[u8], context: &str) -> Result<String, SealError>;
    /// Opens what [`Self::seal`] made with the same context.
    fn open(&self, sealed: &str, context: &str) -> Result<Secret<Vec<u8>>, SealError>;
}

/// Why sealing or opening failed.
#[derive(thiserror::Error, Debug, Clone, PartialEq, Eq)]
pub enum SealError {
    /// No sealing key in config: features that need one stay off.
    #[error("no secret sealing key is configured")]
    NoKey,
    /// Tampered, wrong context, or sealed with a key that is gone.
    #[error("sealed value does not open")]
    Invalid,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_strongest_mapped_role_wins() {
        let rule = |group: &str, org: &str, role| GroupRoleRule {
            group: group.into(),
            org: org.into(),
            role,
        };
        let rules = [
            rule("devs", "acme", OrgRole::Member),
            rule("leads", "acme", OrgRole::Admin),
            rule("devs", "beta", OrgRole::Viewer),
        ];
        let groups = ["devs".to_owned(), "leads".to_owned()];
        let mapped = roles_from_groups(&rules, &groups);
        assert_eq!(mapped["acme"], OrgRole::Admin);
        assert_eq!(mapped["beta"], OrgRole::Viewer);
        assert!(roles_from_groups(&rules, &[]).is_empty());
    }
}
