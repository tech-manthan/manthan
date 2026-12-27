//! What the listener derives from `exposure.public_url`: allowed hosts, CORS origins,
//! cookie attributes and HSTS. Nothing here reads the request's `Host` to build a URL.

use manthan_config::Config;
use url::{Host, Url};

/// The public face of the server, computed once from config.
#[derive(Debug, Clone)]
pub struct Site {
    /// `public_url` origin, no trailing slash.
    pub origin: String,
    /// Lowercase host of `public_url`.
    pub host: String,
    /// Hosts of `exposure.extra_origins`.
    pub extra_hosts: Vec<String>,
    /// `server.internal_hosts`, lowercase: names that only reach the listener (probes, workers).
    pub internal_hosts: Vec<String>,
    /// Origin of `public_url` first, then `extra_origins`.
    pub cors_origins: Vec<String>,
    /// `public_url` is https: HSTS and `Secure` cookies.
    pub https: bool,
    /// `ui.base_path`, e.g. `/ui`.
    pub ui_base: String,
    /// Origin of the captcha widget when a captcha is configured (`auth.turnstile.script_origin`).
    pub captcha_origin: Option<String>,
    /// The CSP of SPA responses: [`crate::edge::SPA_CSP`], plus the captcha origin when there is one.
    pub spa_csp: String,
}

impl Site {
    /// Derives the site from the effective public URL and the config.
    #[must_use]
    pub fn new(public_url: &Url, config: &Config) -> Self {
        let origin = public_url.origin().ascii_serialization();
        let turnstile = &config.auth.turnstile;
        let captcha_origin = turnstile
            .configured()
            .then(|| Url::parse(&turnstile.script_origin).ok())
            .flatten()
            .map(|u| u.origin().ascii_serialization());
        let mut cors_origins = vec![origin.clone()];
        let mut extra_hosts = Vec::new();
        for extra in &config.exposure.extra_origins {
            if let Ok(url) = Url::parse(extra) {
                let o = url.origin().ascii_serialization();
                if !cors_origins.contains(&o) {
                    cors_origins.push(o);
                }
                if let Some(h) = url.host_str() {
                    extra_hosts.push(h.to_ascii_lowercase());
                }
            }
        }
        Self {
            origin,
            host: public_url
                .host_str()
                .unwrap_or_default()
                .to_ascii_lowercase(),
            extra_hosts,
            internal_hosts: config
                .server
                .internal_hosts
                .iter()
                .filter_map(|h| host_of(h))
                .collect(),
            cors_origins,
            https: public_url.scheme() == "https",
            ui_base: config.ui.base_path.trim_end_matches('/').to_owned(),
            spa_csp: crate::edge::spa_csp(captcha_origin.as_deref()),
            captcha_origin,
        }
    }

    /// Whether a `Host` / `:authority` value is on the allow-list: the host of `public_url`, a
    /// loopback name or address (any port), a host of `extra_origins`, or one of
    /// `server.internal_hosts`.
    #[must_use]
    pub fn host_allowed(&self, authority: &str) -> bool {
        let Some(host) = host_of(authority) else {
            return false;
        };
        if host == self.host
            || self.extra_hosts.contains(&host)
            || self.internal_hosts.contains(&host)
        {
            return true;
        }
        is_loopback_host(&host)
    }

    /// Whether `origin` may call with credentials.
    #[must_use]
    pub fn origin_allowed(&self, origin: &str) -> bool {
        self.cors_origins.iter().any(|o| o == origin)
    }

    /// The CSRF cookie name: `__Host-manthan_csrf`, or `manthan_csrf` without `Secure`.
    #[must_use]
    pub const fn csrf_cookie(&self) -> &'static str {
        if self.https {
            "__Host-manthan_csrf"
        } else {
            "manthan_csrf"
        }
    }
}

/// The lowercase host of an authority (`host[:port]`, `[v6]:port`), or `None` if malformed.
fn host_of(authority: &str) -> Option<String> {
    let authority = authority.trim();
    if authority.is_empty() || authority.contains(['/', '@', ' ']) {
        return None;
    }
    let url = Url::parse(&format!("http://{authority}/")).ok()?;
    let host = match url.host()? {
        Host::Domain(d) => d.to_ascii_lowercase(),
        Host::Ipv4(ip) => ip.to_string(),
        Host::Ipv6(ip) => format!("[{ip}]"),
    };
    Some(host)
}

/// `localhost`, `127.0.0.0/8` or `[::1]`.
pub(crate) fn is_loopback_host(host: &str) -> bool {
    if host == "localhost" || host == "[::1]" {
        return true;
    }
    host.parse::<std::net::Ipv4Addr>()
        .is_ok_and(|ip| ip.is_loopback())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site(url: &str, extra: &[&str]) -> Site {
        let mut config = Config::default();
        config.exposure.extra_origins = extra.iter().map(|s| (*s).to_owned()).collect();
        Site::new(&url.parse().unwrap(), &config)
    }

    #[test]
    fn internal_hosts_are_allowed_and_nothing_else() {
        let mut config = Config::default();
        config.server.internal_hosts = vec!["Manthan".into(), "manthan.default.svc".into()];
        let site = Site::new(&"https://manthan.test".parse().unwrap(), &config);
        for ok in [
            "manthan",
            "MANTHAN:8080",
            "manthan.default.svc:80",
            "manthan.test",
        ] {
            assert!(site.host_allowed(ok), "{ok}");
        }
        for bad in ["manthan.evil.example", "other", "default.svc"] {
            assert!(!site.host_allowed(bad), "{bad}");
        }
        // Without the key, the service name is refused as before.
        let plain = Site::new(&"https://manthan.test".parse().unwrap(), &Config::default());
        assert!(!plain.host_allowed("manthan:8080"));
    }

    #[test]
    fn allowed_hosts() {
        let site = site(
            "https://manthan.test",
            &["http://localhost:5173", "https://other.test"],
        );
        for ok in [
            "manthan.test",
            "MANTHAN.test:443",
            "127.0.0.1:8080",
            "localhost",
            "[::1]:9",
            "other.test",
        ] {
            assert!(site.host_allowed(ok), "{ok}");
        }
        for bad in [
            "evil.example",
            "manthan.test.evil.example",
            "",
            "a@manthan.test",
            "10.0.0.1",
        ] {
            assert!(!site.host_allowed(bad), "{bad}");
        }
        assert_eq!(
            site.cors_origins,
            [
                "https://manthan.test",
                "http://localhost:5173",
                "https://other.test"
            ]
        );
    }
}
