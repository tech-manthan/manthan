//! LDAP and Active Directory sign-in: bind as the service account, find the person with the
//! configured filter, bind as them with the password they typed, read their address and groups.
//!
//! The connection is `ldaps://`, or `ldap://` with StartTLS; plain `ldap://` only to a loopback
//! host (a local test directory). `tls_ca_pem` adds a private CA. Passwords are never logged and
//! an empty password is refused before any bind (an empty simple bind is anonymous).

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use ldap3::{LdapConnAsync, LdapConnSettings, Scope, SearchEntry, ldap_escape};
use manthan_config::Secret;
use manthan_db::IdpKind;
use serde_json::Value;
use url::Url;

use crate::identity::{
    AuthorizationStart, CallbackParams, ExternalIdentity, IdentityError, IdentityProvider,
    PendingLogin,
};

const TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_FILTER: &str = "(&(objectClass=person)(uid={username}))";

type Result<T> = std::result::Result<T, IdentityError>;

fn misconfigured(what: &str) -> IdentityError {
    IdentityError::Misconfigured(what.to_owned())
}

/// `identity_providers.settings` of an LDAP provider.
#[derive(Clone, Debug)]
pub struct LdapSettings {
    /// `ldaps://host[:port]` or `ldap://host[:port]`.
    pub url: Url,
    /// StartTLS on an `ldap://` URL (default on).
    pub starttls: bool,
    /// The service account that searches.
    pub bind_dn: String,
    /// Where people are searched.
    pub search_base: String,
    /// With `{username}`, replaced by the escaped user name.
    pub user_filter: String,
    /// `mail` by default.
    pub email_attribute: String,
    /// `displayName` by default.
    pub name_attribute: String,
    /// `memberOf` by default.
    pub group_attribute: String,
    /// A stable id: `entryUUID` (OpenLDAP) or `objectGUID` (AD); the DN if neither is there.
    pub id_attribute: Option<String>,
    /// Extra CA certificates, PEM.
    pub tls_ca_pem: Option<String>,
    /// The directory's addresses count as verified (default on: the directory is the admin's).
    pub trust_email: bool,
}

/// Non-special schemes such as `ldap` keep IP addresses as text.
fn loopback(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(d)) => {
            d == "localhost"
                || d.trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        }
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

impl LdapSettings {
    /// Reads and checks the settings.
    pub fn parse(settings: &Value) -> Result<Self> {
        let s = |k: &str| {
            settings[k]
                .as_str()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
        };
        let url = s("url").ok_or_else(|| misconfigured("url is required"))?;
        let url = Url::parse(&url).map_err(|_| misconfigured("url is not a URL"))?;
        let starttls = settings["starttls"].as_bool().unwrap_or(true);
        match url.scheme() {
            "ldaps" => {}
            "ldap" if starttls || loopback(&url) => {}
            "ldap" => return Err(misconfigured("ldap:// needs StartTLS")),
            _ => return Err(misconfigured("url must start with ldaps:// or ldap://")),
        }
        let filter = s("user_filter").unwrap_or_else(|| DEFAULT_FILTER.to_owned());
        if !filter.contains("{username}") {
            return Err(misconfigured("user_filter must contain {username}"));
        }
        Ok(Self {
            url,
            starttls,
            bind_dn: s("bind_dn").unwrap_or_default(),
            search_base: s("search_base")
                .ok_or_else(|| misconfigured("search_base is required"))?,
            user_filter: filter,
            email_attribute: s("email_attribute").unwrap_or_else(|| "mail".to_owned()),
            name_attribute: s("name_attribute").unwrap_or_else(|| "displayName".to_owned()),
            group_attribute: s("group_attribute").unwrap_or_else(|| "memberOf".to_owned()),
            id_attribute: s("id_attribute"),
            tls_ca_pem: s("tls_ca_pem"),
            trust_email: settings["trust_email"].as_bool().unwrap_or(true),
        })
    }

    /// The filter for one user name.
    #[must_use]
    pub fn filter_for(&self, username: &str) -> String {
        self.user_filter
            .replace("{username}", &ldap_escape(username))
    }
}

/// The group names a member-of value stands for: the DN itself and its first `CN`.
#[must_use]
pub fn group_names(dn: &str) -> Vec<String> {
    let mut out = vec![dn.to_owned()];
    if let Some(first) = dn.split(',').next()
        && let Some((key, value)) = first.split_once('=')
        && key.trim().eq_ignore_ascii_case("cn")
    {
        out.push(value.trim().to_owned());
    }
    out
}

/// One LDAP directory.
pub struct LdapProvider {
    slug: String,
    settings: LdapSettings,
    bind_password: Option<Secret<String>>,
}

impl std::fmt::Debug for LdapProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LdapProvider")
            .field("slug", &self.slug)
            .field("url", &self.settings.url.as_str())
            .finish_non_exhaustive()
    }
}

fn unavailable(e: &ldap3::LdapError) -> IdentityError {
    IdentityError::Unavailable(format!("directory: {e}"))
}

impl LdapProvider {
    /// A provider; nothing connects until a sign-in.
    pub fn new(slug: &str, settings: LdapSettings, bind_password: Option<Secret<String>>) -> Self {
        Self {
            slug: slug.to_owned(),
            settings,
            bind_password,
        }
    }

    fn connection_settings(&self) -> Result<LdapConnSettings> {
        let s = &self.settings;
        let mut conn = LdapConnSettings::new()
            .set_conn_timeout(TIMEOUT)
            .set_starttls(s.url.scheme() == "ldap" && s.starttls);
        if let Some(pem) = &s.tls_ca_pem {
            use rustls::pki_types::CertificateDer;
            use rustls::pki_types::pem::PemObject as _;
            let mut roots = rustls::RootCertStore::empty();
            for cert in CertificateDer::pem_slice_iter(pem.as_bytes()) {
                let cert = cert.map_err(|_| misconfigured("tls_ca_pem is not PEM"))?;
                roots
                    .add(cert)
                    .map_err(|_| misconfigured("tls_ca_pem has a bad certificate"))?;
            }
            let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
            let config = rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .map_err(|_| misconfigured("TLS"))?
                .with_root_certificates(roots)
                .with_no_client_auth();
            conn = conn.set_config(Arc::new(config));
        }
        Ok(conn)
    }
}

#[async_trait]
impl IdentityProvider for LdapProvider {
    fn slug(&self) -> &str {
        &self.slug
    }

    fn kind(&self) -> IdpKind {
        IdpKind::Ldap
    }

    async fn start(&self, _redirect_uri: &Url) -> Result<AuthorizationStart> {
        Err(IdentityError::Unsupported)
    }

    async fn finish(
        &self,
        _redirect_uri: &Url,
        _pending: &PendingLogin,
        _callback: &CallbackParams,
    ) -> Result<ExternalIdentity> {
        Err(IdentityError::Unsupported)
    }

    async fn authenticate_password(
        &self,
        username: &str,
        password: &Secret<String>,
    ) -> Result<ExternalIdentity> {
        let username = username.trim();
        if username.is_empty() || username.len() > 256 || password.expose().is_empty() {
            return Err(IdentityError::InvalidCredentials);
        }
        let s = &self.settings;
        let (conn, mut ldap) =
            LdapConnAsync::with_settings(self.connection_settings()?, s.url.as_str())
                .await
                .map_err(|e| unavailable(&e))?;
        ldap3::drive!(conn);
        ldap.with_timeout(TIMEOUT);
        if !s.bind_dn.is_empty() {
            let pw = self
                .bind_password
                .as_ref()
                .map_or("", |p| p.expose().as_str());
            ldap.simple_bind(&s.bind_dn, pw)
                .await
                .and_then(ldap3::LdapResult::success)
                .map_err(|_| misconfigured("the service account bind failed"))?;
        }
        let mut attrs = vec![
            s.email_attribute.as_str(),
            s.name_attribute.as_str(),
            s.group_attribute.as_str(),
            "entryUUID",
            "objectGUID",
        ];
        if let Some(id) = &s.id_attribute {
            attrs.push(id);
        }
        ldap.with_timeout(TIMEOUT);
        let (entries, _) = ldap
            .search(
                &s.search_base,
                Scope::Subtree,
                &s.filter_for(username),
                attrs,
            )
            .await
            .and_then(ldap3::SearchResult::success)
            .map_err(|e| unavailable(&e))?;
        // Unknown or ambiguous: the same answer as a wrong password.
        let [entry] = entries.as_slice() else {
            let _ = ldap.unbind().await;
            return Err(IdentityError::InvalidCredentials);
        };
        let entry = SearchEntry::construct(entry.clone());
        ldap.with_timeout(TIMEOUT);
        let bound = ldap
            .simple_bind(&entry.dn, password.expose())
            .await
            .map_err(|e| unavailable(&e))?;
        let _ = ldap.unbind().await;
        if bound.rc != 0 {
            return Err(IdentityError::InvalidCredentials);
        }
        let first = |name: &str| {
            entry
                .attrs
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .and_then(|(_, v)| v.first().cloned())
        };
        let binary = |name: &str| {
            entry
                .bin_attrs
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .and_then(|(_, v)| v.first())
                .map(|b| b.iter().map(|x| format!("{x:02x}")).collect::<String>())
        };
        let subject = s
            .id_attribute
            .as_deref()
            .and_then(|a| first(a).or_else(|| binary(a)))
            .or_else(|| first("entryUUID"))
            .or_else(|| binary("objectGUID"))
            .unwrap_or_else(|| entry.dn.clone());
        let email = first(&s.email_attribute).unwrap_or_default();
        let groups = entry
            .attrs
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(&s.group_attribute))
            .flat_map(|(_, v)| v.iter())
            .take(500)
            .flat_map(|dn| group_names(dn))
            .collect();
        Ok(ExternalIdentity {
            subject,
            email_verified: s.trust_email && !email.is_empty(),
            email,
            display_name: first(&s.name_attribute).unwrap_or_default(),
            groups,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn settings_need_tls_except_on_loopback() {
        let ok = json!({"url": "ldaps://dir.example.test", "search_base": "dc=example"});
        let s = LdapSettings::parse(&ok).unwrap();
        assert_eq!(s.user_filter, DEFAULT_FILTER);
        assert!(s.trust_email);
        let starttls = json!({"url": "ldap://dir.example.test", "search_base": "dc=x"});
        assert!(LdapSettings::parse(&starttls).unwrap().starttls);
        let plain = json!({"url": "ldap://dir.example.test", "search_base": "dc=x",
            "starttls": false});
        assert!(LdapSettings::parse(&plain).is_err());
        let local = json!({"url": "ldap://127.0.0.1:3389", "search_base": "dc=x",
            "starttls": false});
        assert!(!LdapSettings::parse(&local).unwrap().starttls);
        for bad in [
            json!({"search_base": "dc=x"}),
            json!({"url": "https://x", "search_base": "dc=x"}),
            json!({"url": "ldaps://x"}),
            json!({"url": "ldaps://x", "search_base": "dc=x", "user_filter": "(uid=*)"}),
        ] {
            assert!(LdapSettings::parse(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn user_names_are_escaped_in_the_filter() {
        let s = LdapSettings::parse(&json!({"url": "ldaps://x", "search_base": "dc=x"})).unwrap();
        assert_eq!(
            s.filter_for("a*)(uid=*"),
            "(&(objectClass=person)(uid=a\\2a\\29\\28uid=\\2a))"
        );
    }

    #[test]
    fn groups_are_named_by_dn_and_cn() {
        assert_eq!(
            group_names("CN=Devs,OU=Groups,DC=corp"),
            ["CN=Devs,OU=Groups,DC=corp", "Devs"]
        );
        assert_eq!(group_names("ou=x"), ["ou=x"]);
    }
}
