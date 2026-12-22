//! The client IP per `docs/specs/config.md` § Client IP (GAP-03, R4-5).

use std::net::{IpAddr, SocketAddr};

use http::HeaderMap;
use ipnet::IpNet;
use manthan_config::{ClientIpHeader, Config, ExposureProvider, Secret};
use subtle::ConstantTimeEq as _;

/// Header a trusted proxy sends to prove it is the proxy (R4-5). Removed before handling.
pub const PROXY_SECRET_HEADER: &str = "x-manthan-proxy-secret";

/// How the connection reached the server; set by the listener as a request extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Peer {
    /// TCP from this address.
    Tcp(SocketAddr),
    /// The Unix socket: only the proxy can connect.
    Unix,
}

/// Which header to believe, from where.
#[derive(Debug, Clone)]
pub struct ClientIpRule {
    header: Option<&'static str>,
    trusted: Vec<IpNet>,
    secret: Option<Secret<String>>,
    trust_loopback: bool,
}

impl ClientIpRule {
    /// The rule of a configuration. `secret` is the content of `server.proxy_secret_file`.
    #[must_use]
    pub fn new(config: &Config, secret: Option<Secret<String>>) -> Self {
        let header = match config.server.client_ip_header {
            ClientIpHeader::None => None,
            ClientIpHeader::XForwardedFor => Some("x-forwarded-for"),
            ClientIpHeader::CfConnectingIp => Some("cf-connecting-ip"),
            ClientIpHeader::Auto => match config.exposure.provider {
                ExposureProvider::None => None,
                ExposureProvider::TailscaleFunnel | ExposureProvider::ReverseProxy => {
                    Some("x-forwarded-for")
                }
                ExposureProvider::CloudflareTunnel => Some("cf-connecting-ip"),
            },
        };
        Self {
            header,
            trusted: config.server.trusted_proxies.clone(),
            secret,
            trust_loopback: config.server.trust_loopback_proxy,
        }
    }

    /// The client IP of a request. Forwarding headers count only from a trusted peer that is the
    /// proxy: the Unix socket, or a request with the right proxy secret when one is configured.
    #[must_use]
    pub fn resolve(&self, peer: Option<Peer>, headers: &HeaderMap) -> Option<IpAddr> {
        let peer_ip = match peer? {
            Peer::Tcp(addr) => Some(addr.ip()),
            Peer::Unix => None,
        };
        let Some(header) = self.header else {
            return peer_ip;
        };
        let believed = match (peer?, peer_ip) {
            (Peer::Unix, _) => true,
            (Peer::Tcp(_), Some(ip)) => {
                self.is_trusted(ip)
                    && (self.secret_ok(headers)
                        || (self.trust_loopback && canonical(ip).is_loopback()))
            }
            (Peer::Tcp(_), None) => false,
        };
        if !believed {
            return peer_ip;
        }
        let forwarded = headers.get(header).and_then(|v| v.to_str().ok());
        let from_header = match header {
            "x-forwarded-for" => forwarded.and_then(|v| self.rightmost_untrusted(v)),
            _ => forwarded.and_then(|v| v.trim().parse().ok()),
        };
        if from_header.is_none() {
            static WARNED: std::sync::Once = std::sync::Once::new();
            WARNED.call_once(|| tracing::warn!(header, "a trusted proxy sent no client-IP header"));
        }
        from_header.or(peer_ip)
    }

    fn is_trusted(&self, ip: IpAddr) -> bool {
        let ip = canonical(ip);
        self.trusted.iter().any(|net| net.contains(&ip))
    }

    fn secret_ok(&self, headers: &HeaderMap) -> bool {
        let Some(secret) = &self.secret else {
            return true;
        };
        let sent = headers
            .get(PROXY_SECRET_HEADER)
            .map(http::HeaderValue::as_bytes);
        sent.is_some_and(|s| bool::from(s.ct_eq(secret.expose().as_bytes())))
    }

    fn rightmost_untrusted(&self, value: &str) -> Option<IpAddr> {
        let ips: Vec<IpAddr> = value
            .split(',')
            .filter_map(|part| part.trim().parse().ok())
            .collect();
        ips.iter()
            .rev()
            .find(|ip| !self.is_trusted(**ip))
            .or_else(|| ips.first())
            .copied()
            .map(canonical)
    }
}

fn canonical(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        IpAddr::V4(_) => ip,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(header: ClientIpHeader) -> ClientIpRule {
        let mut config = Config::default();
        config.server.client_ip_header = header;
        ClientIpRule::new(&config, None)
    }

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (k, v) in pairs {
            map.insert(*k, v.parse().unwrap());
        }
        map
    }

    #[allow(clippy::unnecessary_wraps)]
    fn tcp(ip: &str) -> Option<Peer> {
        Some(Peer::Tcp(SocketAddr::new(ip.parse().unwrap(), 5000)))
    }

    /// T-NET-03.
    #[test]
    fn client_ip_ignores_xff_from_untrusted_peer() {
        let rule = rule(ClientIpHeader::XForwardedFor);
        let h = headers(&[("x-forwarded-for", "1.2.3.4")]);
        assert_eq!(
            rule.resolve(tcp("203.0.113.9"), &h),
            Some("203.0.113.9".parse().unwrap())
        );
    }

    /// T-NET-03.
    #[test]
    fn client_ip_uses_rightmost_untrusted_xff_entry() {
        let rule = rule(ClientIpHeader::XForwardedFor);
        let h = headers(&[("x-forwarded-for", "6.6.6.6, 198.51.100.7")]);
        assert_eq!(
            rule.resolve(tcp("127.0.0.1"), &h),
            Some("198.51.100.7".parse().unwrap())
        );
        let h = headers(&[("x-forwarded-for", "6.6.6.6, 198.51.100.7, 127.0.0.1")]);
        assert_eq!(
            rule.resolve(tcp("127.0.0.1"), &h),
            Some("198.51.100.7".parse().unwrap())
        );
    }

    /// T-NET-03.
    #[test]
    fn client_ip_cf_connecting_ip_only_when_configured() {
        let rule = rule(ClientIpHeader::XForwardedFor);
        let h = headers(&[("cf-connecting-ip", "6.6.6.6")]);
        assert_eq!(
            rule.resolve(tcp("127.0.0.1"), &h),
            Some("127.0.0.1".parse().unwrap())
        );
        let rule = super::tests::rule(ClientIpHeader::CfConnectingIp);
        assert_eq!(
            rule.resolve(tcp("127.0.0.1"), &h),
            Some("6.6.6.6".parse().unwrap())
        );
    }

    /// Request 77: with `server.trust_loopback_proxy`, a loopback peer's forwarding header counts
    /// without the secret; other trusted peers still need it.
    #[test]
    fn trust_loopback_proxy_believes_loopback_without_the_secret() {
        let mut config = Config::default();
        config.server.client_ip_header = ClientIpHeader::XForwardedFor;
        config.server.trust_loopback_proxy = true;
        config
            .server
            .trusted_proxies
            .push("10.0.0.0/8".parse().unwrap());
        let rule = ClientIpRule::new(&config, Some(Secret::new("s3cret".to_owned())));
        let h = headers(&[("x-forwarded-for", "198.51.100.7")]);
        let client = Some("198.51.100.7".parse().unwrap());
        assert_eq!(rule.resolve(tcp("127.0.0.1"), &h), client);
        assert_eq!(rule.resolve(tcp("::1"), &h), client);
        assert_eq!(
            rule.resolve(tcp("10.1.2.3"), &h),
            Some("10.1.2.3".parse().unwrap())
        );
        config.server.trust_loopback_proxy = false;
        let rule = ClientIpRule::new(&config, Some(Secret::new("s3cret".to_owned())));
        assert_eq!(
            rule.resolve(tcp("127.0.0.1"), &h),
            Some("127.0.0.1".parse().unwrap())
        );
    }

    /// R4-5: with a proxy secret, a local process without it is a direct connection.
    #[test]
    fn forwarded_header_ignored_without_proxy_secret() {
        let mut config = Config::default();
        config.server.client_ip_header = ClientIpHeader::XForwardedFor;
        let rule = ClientIpRule::new(&config, Some(Secret::new("s3cret".to_owned())));
        let h = headers(&[("x-forwarded-for", "198.51.100.7")]);
        assert_eq!(
            rule.resolve(tcp("127.0.0.1"), &h),
            Some("127.0.0.1".parse().unwrap())
        );
        let h = headers(&[
            ("x-forwarded-for", "198.51.100.7"),
            (PROXY_SECRET_HEADER, "wrong"),
        ]);
        assert_eq!(
            rule.resolve(tcp("127.0.0.1"), &h),
            Some("127.0.0.1".parse().unwrap())
        );
        let h = headers(&[
            ("x-forwarded-for", "198.51.100.7"),
            (PROXY_SECRET_HEADER, "s3cret"),
        ]);
        assert_eq!(
            rule.resolve(tcp("127.0.0.1"), &h),
            Some("198.51.100.7".parse().unwrap())
        );
        assert_eq!(
            rule.resolve(Some(Peer::Unix), &h),
            Some("198.51.100.7".parse().unwrap())
        );
    }
}
