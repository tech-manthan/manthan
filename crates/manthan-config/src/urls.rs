//! Everything derived from `exposure.public_url` (`docs/specs/config.md`). No other code builds an
//! externally visible URL.

use url::{Host, Url};

use crate::{BindAddr, ClientIpHeader, Config, ExposureProvider};

/// The externally visible URLs and the cookie rule, computed once at start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicUrls {
    origin: String,
    host: String,
    ui: String,
    cors_origins: Vec<String>,
    cookie_secure: bool,
}

impl PublicUrls {
    /// Derives the URLs from a configuration, or reports every problem as `(key, message)`.
    pub(crate) fn derive(config: &Config) -> Result<Self, Vec<(&'static str, String)>> {
        let mut problems = Vec::new();
        let mut cors_origins = Vec::new();
        let public = public_origin(config)
            .map_err(|m| problems.push(("exposure.public_url", m)))
            .ok();
        cors_origins.extend(public.as_ref().map(|u| u.origin().ascii_serialization()));
        for extra in &config.exposure.extra_origins {
            match parse_origin(extra) {
                Ok(url) => {
                    let origin = url.origin().ascii_serialization();
                    if !cors_origins.contains(&origin) {
                        cors_origins.push(origin);
                    }
                }
                Err(m) => problems.push(("exposure.extra_origins", m)),
            }
        }
        let Some(url) = public.filter(|_| problems.is_empty()) else {
            return Err(problems);
        };
        let origin = url.origin().ascii_serialization();
        Ok(Self {
            ui: format!("{origin}{}", config.ui.base_path),
            host: url.host_str().unwrap_or_default().to_owned(),
            // Plain http got this far only with a loopback host.
            cookie_secure: url.scheme() == "https",
            origin,
            cors_origins,
        })
    }

    /// Scheme, host and port, without a trailing slash.
    pub fn origin(&self) -> &str {
        &self.origin
    }

    /// JWT `iss`.
    pub fn issuer(&self) -> &str {
        &self.origin
    }

    /// Host of `public_url`, without the port: the passkey RP id and an allowed `Host`.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// Origins that may call the API from a browser: `public_url` first, then `extra_origins`.
    pub fn cors_origins(&self) -> &[String] {
        &self.cors_origins
    }

    /// Whether cookies carry `Secure`. Cookies never get a `Domain` attribute.
    pub const fn cookie_secure(&self) -> bool {
        self.cookie_secure
    }

    /// URL of a page of the web UI; `path` starts with `/`.
    pub fn ui(&self, path: &str) -> String {
        format!("{}{path}", self.ui)
    }

    /// Link in the verification mail. Secrets go in the fragment, which browsers do not send.
    pub fn verify_email_link(&self, token: &str) -> String {
        self.link("/verify-email", "token", token)
    }

    /// Link in the password reset mail.
    pub fn reset_password_link(&self, token: &str) -> String {
        self.link("/reset-password", "token", token)
    }

    /// Invite link.
    pub fn invite_link(&self, code: &str) -> String {
        self.link("/signup", "invite", code)
    }

    /// Device flow `verification_uri`.
    pub fn device_verification_uri(&self) -> String {
        self.ui("/device")
    }

    /// OAuth redirect URI of a provider (social sign-in, not built yet).
    pub fn oauth_redirect(&self, provider: &str) -> String {
        format!("{}/auth/callback/{provider}", self.origin)
    }

    fn link(&self, path: &str, name: &str, secret: &str) -> String {
        let secret: String = url::form_urlencoded::byte_serialize(secret.as_bytes()).collect();
        format!("{}#{name}={secret}", self.ui(path))
    }
}

/// `exposure.public_url`, or `http://<server.bind>` when it is empty.
fn public_origin(config: &Config) -> Result<Url, String> {
    let configured = &config.exposure.public_url;
    if configured.is_empty() {
        return match &config.server.bind {
            BindAddr::Tcp(addr) if addr.ip().is_loopback() => {
                parse_origin(&format!("http://{addr}"))
            }
            _ => Err("is required when server.bind is not a loopback address".into()),
        };
    }
    let url = parse_origin(configured)?;
    let tunnel = config.exposure.provider.is_tunnel();
    match url.scheme() {
        "http" if tunnel => Err("must be https with a tunnel provider".into()),
        "http" if !is_loopback(&url) => Err("http is allowed only for a loopback host".into()),
        _ => Ok(url),
    }
}

/// `http(s)://host[:port]` with nothing else.
pub(crate) fn parse_origin(text: &str) -> Result<Url, String> {
    let url = parse_http_url(text)?;
    if url.path() != "/" || url.query().is_some() || url.fragment().is_some() {
        return Err("must be only a scheme, host and port, without a path".into());
    }
    Ok(url)
}

/// An `http(s)` URL without credentials. The message never repeats the URL.
pub(crate) fn parse_http_url(text: &str) -> Result<Url, String> {
    let url = Url::parse(text).map_err(|e| format!("is not a valid URL: {e}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("must be an http or https URL".into());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("must not contain a user name or password".into());
    }
    Ok(url)
}

pub(crate) fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(d)) => is_localhost(d),
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

pub(crate) fn is_localhost(name: &str) -> bool {
    name.eq_ignore_ascii_case("localhost")
}

impl ExposureProvider {
    /// The provider is a tunnel that terminates TLS at its own edge.
    pub const fn is_tunnel(self) -> bool {
        matches!(self, Self::TailscaleFunnel | Self::CloudflareTunnel)
    }
}

impl Config {
    /// Where the JWT signing key is: the configured file, else the default inside `data.dir`.
    pub fn jwt_key_file(&self) -> std::path::PathBuf {
        self.auth
            .jwt
            .key_file
            .clone()
            .unwrap_or_else(|| self.data.dir.join("jwt-ed25519.pem"))
    }

    /// `server.client_ip_header` with `auto` resolved from the exposure provider.
    pub const fn client_ip_header(&self) -> ClientIpHeader {
        match (self.server.client_ip_header, self.exposure.provider) {
            (ClientIpHeader::Auto, ExposureProvider::None) => ClientIpHeader::None,
            (
                ClientIpHeader::Auto,
                ExposureProvider::TailscaleFunnel | ExposureProvider::ReverseProxy,
            ) => ClientIpHeader::XForwardedFor,
            (ClientIpHeader::Auto, ExposureProvider::CloudflareTunnel) => {
                ClientIpHeader::CfConnectingIp
            }
            (explicit, _) => explicit,
        }
    }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    fn with(public_url: &str, provider: ExposureProvider) -> Config {
        let mut c = Config::default();
        c.exposure.public_url = public_url.to_owned();
        c.exposure.provider = provider;
        c
    }

    #[test]
    fn links_are_derived_from_public_url() {
        let mut c = with("https://a.example/", ExposureProvider::ReverseProxy);
        c.ui.base_path = "/app".into();
        c.exposure.extra_origins = vec!["http://localhost:5173".into(), "https://a.example".into()];
        let u = PublicUrls::derive(&c).unwrap();
        assert_eq!(u.issuer(), "https://a.example");
        assert_eq!(u.host(), "a.example");
        assert_eq!(
            u.verify_email_link("t-_1"),
            "https://a.example/app/verify-email#token=t-_1"
        );
        assert_eq!(
            u.reset_password_link("a&b"),
            "https://a.example/app/reset-password#token=a%26b"
        );
        assert_eq!(u.invite_link("x"), "https://a.example/app/signup#invite=x");
        assert_eq!(u.device_verification_uri(), "https://a.example/app/device");
        assert_eq!(
            u.oauth_redirect("github"),
            "https://a.example/auth/callback/github"
        );
        assert_eq!(
            u.cors_origins(),
            ["https://a.example", "http://localhost:5173"]
        );
        assert!(u.cookie_secure());
    }

    #[test]
    fn cookie_secure_is_off_only_for_loopback_http() {
        for (url, secure) in [
            ("http://localhost:9000", false),
            ("http://127.8.0.1:9000", false),
            ("http://[::1]:9000", false),
            ("https://localhost:9000", true),
            ("https://a.example", true),
        ] {
            let u = PublicUrls::derive(&with(url, ExposureProvider::None)).unwrap();
            assert_eq!(u.cookie_secure(), secure, "{url}");
        }
    }

    #[test]
    fn scheme_rules() {
        use ExposureProvider::{CloudflareTunnel, None, ReverseProxy, TailscaleFunnel};
        for (url, provider) in [
            ("http://a.example", None),
            ("http://localhost.evil.example", None),
            ("http://a.example", ReverseProxy),
            ("http://localhost:1", TailscaleFunnel),
            ("http://localhost:1", CloudflareTunnel),
            ("ftp://a.example", None),
            ("https://a.example/path", None),
            ("https://a.example?x=1", None),
            ("https://u:p@a.example", None),
            ("a.example", None),
        ] {
            let (key, message) = PublicUrls::derive(&with(url, provider))
                .unwrap_err()
                .remove(0);
            assert_eq!(key, "exposure.public_url", "{url}");
            assert!(!message.contains("u:p"), "{message}");
        }
        assert!(PublicUrls::derive(&with("http://localhost:1", ReverseProxy)).is_ok());
        for bad in ["*", "null", "https://b.example/x"] {
            let mut c = with("https://a.example", None);
            c.exposure.extra_origins = vec![bad.into()];
            assert_eq!(
                PublicUrls::derive(&c).unwrap_err()[0].0,
                "exposure.extra_origins"
            );
        }
    }

    #[test]
    fn empty_public_url_falls_back_to_a_loopback_bind_only() {
        let mut c = Config::default();
        c.server.bind = BindAddr::Tcp(([127, 0, 0, 1], 9001).into());
        let u = PublicUrls::derive(&c).unwrap();
        assert_eq!(u.origin(), "http://127.0.0.1:9001");
        c.server.bind = BindAddr::Tcp(([0, 0, 0, 0], 9001).into());
        assert!(PublicUrls::derive(&c).is_err());
        c.server.bind = BindAddr::Unix("x.sock".into());
        assert!(PublicUrls::derive(&c).is_err());
    }

    #[test]
    fn auto_client_ip_header_follows_the_provider() {
        use ExposureProvider::{CloudflareTunnel, None, ReverseProxy, TailscaleFunnel};
        for (provider, header) in [
            (None, ClientIpHeader::None),
            (TailscaleFunnel, ClientIpHeader::XForwardedFor),
            (CloudflareTunnel, ClientIpHeader::CfConnectingIp),
            (ReverseProxy, ClientIpHeader::XForwardedFor),
        ] {
            assert_eq!(with("", provider).client_ip_header(), header);
        }
        let mut c = with("", ReverseProxy);
        c.server.client_ip_header = ClientIpHeader::None;
        assert_eq!(c.client_ip_header(), ClientIpHeader::None);
    }
}

/// One entry of `cluster.workers.allowed_base_urls`: the only addresses the server connects to
/// for registered workers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseUrlPattern {
    scheme: String,
    /// Lowercase; a leading `*.` matches any name under the rest (not the rest itself).
    host: String,
    port: Option<u16>,
    /// Ends with `/`.
    path: String,
}

impl BaseUrlPattern {
    /// Parses `http(s)://host[:port][/path]`; `None` for anything else: other schemes, user
    /// info, queries or fragments.
    #[must_use]
    pub fn parse(pattern: &str) -> Option<Self> {
        let (wild, text) = match pattern.split_once("://*.") {
            Some((scheme, rest)) => (true, format!("{scheme}://wildcard.{rest}")),
            None => (false, pattern.to_owned()),
        };
        let url = Url::parse(&text).ok()?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return None;
        }
        let mut host = url.host_str()?.to_ascii_lowercase();
        if wild {
            host = format!("*.{}", host.strip_prefix("wildcard.")?);
        }
        let mut path = url.path().to_owned();
        if !path.ends_with('/') {
            path.push('/');
        }
        Some(Self {
            scheme: url.scheme().to_owned(),
            host,
            port: url.port_or_known_default(),
            path,
        })
    }

    /// `http` or `https`.
    #[must_use]
    pub fn scheme(&self) -> &str {
        &self.scheme
    }

    /// The lowercase host; may start with `*.`. An IPv6 address keeps its brackets.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    /// Whether a worker's announced base URL is covered.
    #[must_use]
    pub fn matches(&self, url: &Url) -> bool {
        let Some(host) = url.host_str().map(str::to_ascii_lowercase) else {
            return false;
        };
        let host_ok = match self.host.strip_prefix("*.") {
            Some(domain) => host
                .strip_suffix(domain)
                .is_some_and(|sub| sub.len() > 1 && sub.ends_with('.')),
            None => host == self.host,
        };
        let mut path = url.path().to_owned();
        if !path.ends_with('/') {
            path.push('/');
        }
        url.scheme() == self.scheme
            && host_ok
            && url.port_or_known_default() == self.port
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && path.starts_with(&self.path)
    }
}

#[cfg(test)]
mod base_url_tests {
    use super::*;

    fn allowed(pattern: &str, url: &str) -> bool {
        let url: Url = url.parse().unwrap();
        BaseUrlPattern::parse(pattern).unwrap().matches(&url)
    }

    #[test]
    fn worker_urls_match_only_their_pattern() {
        assert!(allowed("http://10.0.0.5:8000", "http://10.0.0.5:8000/v1"));
        assert!(!allowed("http://10.0.0.5:8000", "http://10.0.0.5:8001/v1"));
        assert!(!allowed("http://10.0.0.5:8000", "https://10.0.0.5:8000/v1"));
        assert!(allowed(
            "http://*.example.ts.net:8000",
            "http://gpu-1.example.ts.net:8000/v1"
        ));
        assert!(!allowed(
            "http://*.example.ts.net:8000",
            "http://example.ts.net:8000/v1"
        ));
        assert!(!allowed(
            "http://*.example.ts.net:8000",
            "http://evilexample.ts.net:8000/"
        ));
        assert!(allowed(
            "https://gpu.example.com/pool/",
            "https://gpu.example.com/pool/a/v1"
        ));
        assert!(!allowed(
            "https://gpu.example.com/pool/",
            "https://gpu.example.com/other/v1"
        ));
        assert!(!allowed("http://h:1", "http://user@h:1/"));
        for bad in ["ftp://h", "http://h/?q=1", "not a url", "http://u:p@h"] {
            assert!(BaseUrlPattern::parse(bad).is_none(), "{bad}");
        }
    }
}
