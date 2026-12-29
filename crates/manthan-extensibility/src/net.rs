//! Outgoing HTTP of HTTP hooks and URL marketplaces, guarded like the agent's `web_fetch`:
//! `https` only (plain `http` only to a loopback address), no user name or password in the
//! URL, no redirects, and host names that resolve to a private, link-local or otherwise
//! non-public address are refused (`manthan_tools::web_fetch::check_resolved`), so a hook URL
//! cannot reach `169.254.169.254` or the office network by a name.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use manthan_tools::web_fetch::{check_resolved, is_non_public};
use reqwest::Url;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};

/// Checks `raw` and returns it parsed. `Err` says why it is refused.
pub fn check_url(raw: &str) -> Result<Url, String> {
    let url = Url::parse(raw.trim()).map_err(|e| format!("invalid URL {raw:?}: {e}"))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(format!(
            "{raw}: a URL with a user name or password is refused"
        ));
    }
    let loopback = is_loopback_host(&url);
    match url.scheme() {
        "https" => {}
        "http" if loopback => {}
        "http" => {
            return Err(format!(
                "{raw}: plain http is allowed only to a loopback address; use https"
            ));
        }
        other => return Err(format!("{raw}: scheme {other} is not allowed; use https")),
    }
    if let Some(ip) = literal_ip(&url)
        && is_non_public(ip)
        && !ip.is_loopback()
    {
        return Err(format!(
            "{raw}: {ip} is a private or link-local address, which is refused"
        ));
    }
    Ok(url)
}

/// `true` for `localhost` and loopback addresses written in the URL.
fn is_loopback_host(url: &Url) -> bool {
    match url.host_str() {
        Some(h) => {
            let h = h.trim_end_matches('.').to_ascii_lowercase();
            h == "localhost"
                || h.ends_with(".localhost")
                || literal_ip(url).is_some_and(|ip| ip.is_loopback())
        }
        None => false,
    }
}

fn literal_ip(url: &Url) -> Option<IpAddr> {
    match url.host()? {
        url::Host::Ipv4(v4) => Some(IpAddr::V4(v4)),
        url::Host::Ipv6(v6) => Some(IpAddr::V6(v6)),
        url::Host::Domain(_) => None,
    }
}

struct PublicOnly;

impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        let name = name.as_str().to_owned();
        Box::pin(async move {
            let addrs: Vec<SocketAddr> =
                tokio::net::lookup_host((name.as_str(), 0)).await?.collect();
            let addrs = check_resolved(&name, addrs)?;
            Ok(Box::new(addrs.into_iter()) as Addrs)
        })
    }
}

/// The guarded client: no redirects, the public-only resolver, the system proxy settings off
/// (a hook payload never goes through a proxy the user did not choose for it).
pub fn client(connect_timeout: Duration) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .dns_resolver(Arc::new(PublicOnly))
        .no_proxy()
        .connect_timeout(connect_timeout)
        .user_agent(concat!("manthan-agent/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("cannot build the HTTP client: {e}"))
}

/// Reads at most `max` bytes of a response body. `Err` when it is longer, or the read fails.
pub async fn read_capped(mut response: reqwest::Response, max: u64) -> Result<Vec<u8>, String> {
    let max = usize::try_from(max).unwrap_or(usize::MAX);
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| format!("reading the answer failed: {e}"))?
    {
        if body.len() + chunk.len() > max {
            return Err(format!("the answer is longer than {max} bytes"));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_are_checked() {
        assert!(check_url("https://hooks.example.org/x").is_ok());
        assert!(check_url("http://127.0.0.1:9000/x").is_ok());
        assert!(check_url("http://[::1]:9000/x").is_ok());
        assert!(check_url("http://localhost:9000/x").is_ok());
        for bad in [
            "http://hooks.example.org/x",
            "ftp://hooks.example.org/x",
            "https://user:pw@hooks.example.org/x",
            "https://10.0.0.1/x",
            "https://169.254.169.254/latest",
            "http://192.168.1.1/x",
            "not a url",
        ] {
            assert!(check_url(bad).is_err(), "{bad}");
        }
    }
}
