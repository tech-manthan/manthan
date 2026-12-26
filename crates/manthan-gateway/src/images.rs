//! http(s) image URLs in chat requests (flag `features.vision_remote_urls`, config `[images]`).
//!
//! The server fetches each image once and hands the model a `data:` URL, so the engine never
//! fetches anything. Every address is checked before connecting: loopback, private, link-local,
//! shared, multicast, documentation and reserved ranges are refused unless config allows the
//! network. The connection goes to the checked address only (no second lookup, so a name cannot
//! rebind), without proxy or credentials, and each redirect is checked again.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use base64::Engine as _;
use futures::StreamExt as _;
use manthan_config::ImagesConfig;
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::openai::{
    ChatCompletionRequest, ChatMessage, ContentPart, KnownContentPart, MessageContent,
};

use crate::AppState;
use crate::error::ApiError;

/// Image MIME types the server accepts, as for `data:` URLs.
const TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/webp", "image/gif"];

/// Whether `url` is one the server would fetch (syntax only; the address is checked later).
pub(crate) fn is_remote(url: &str) -> bool {
    let lower = url.get(..8).unwrap_or(url).to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

fn refuse(message: impl Into<String>) -> ApiError {
    ApiError::new(ErrorCode::UnsupportedContentPart).message(message.into())
}

/// Replaces every http(s) image URL of the request with the fetched image as a `data:` URL.
///
/// # Errors
/// 400 `unsupported_content_part` (with `param`) when an image cannot be fetched or is refused.
pub(crate) async fn inline_remote(
    state: &AppState,
    who: &EvalContext,
    req: &mut ChatCompletionRequest,
) -> Result<(), ApiError> {
    let max = usize::try_from(state.flags.limits_max_image_bytes(who)).unwrap_or(usize::MAX);
    for (i, message) in req.messages.iter_mut().enumerate() {
        let content = match message {
            ChatMessage::System(m) | ChatMessage::Developer(m) => Some(&mut m.content),
            ChatMessage::User(m) => Some(&mut m.content),
            ChatMessage::Assistant(m) => m.content.as_mut(),
            ChatMessage::Tool(m) => Some(&mut m.content),
        };
        let Some(MessageContent::Parts(parts)) = content else {
            continue;
        };
        for (j, part) in parts.iter_mut().enumerate() {
            if let ContentPart::Known(KnownContentPart::ImageUrl { image_url }) = part
                && is_remote(&image_url.url)
            {
                let param = format!("messages[{i}].content[{j}].image_url.url");
                image_url.url = fetch(&state.config.images, &image_url.url, max)
                    .await
                    .map_err(|e| e.param(param))?;
            }
        }
    }
    Ok(())
}

/// Fetches one image and returns it as a `data:` URL.
///
/// # Errors
/// 400 `unsupported_content_part` with a message that says why, without upstream details.
pub(crate) async fn fetch(
    config: &ImagesConfig,
    url: &str,
    max: usize,
) -> Result<String, ApiError> {
    let work = async {
        let mut url: url::Url = url
            .parse()
            .map_err(|_| refuse("The image URL is not valid."))?;
        for _ in 0..=config.fetch_max_redirects {
            let response = get(config, &url).await?;
            let status = response.status();
            if status.is_redirection() {
                let next = response
                    .headers()
                    .get(http::header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|l| url.join(l).ok())
                    .ok_or_else(|| refuse("The image URL redirects nowhere."))?;
                url = next;
                continue;
            }
            if status != reqwest::StatusCode::OK {
                return Err(refuse(format!(
                    "The image could not be fetched (HTTP {}).",
                    status.as_u16()
                )));
            }
            return read(response, max).await;
        }
        Err(refuse("The image URL redirects too often."))
    };
    tokio::time::timeout(config.fetch_timeout, work)
        .await
        .map_err(|_| refuse("The image took too long to fetch."))?
}

async fn get(config: &ImagesConfig, url: &url::Url) -> Result<reqwest::Response, ApiError> {
    guarded_get(
        &config.fetch_allowed_networks,
        url,
        &TYPES.join(", "),
        "image",
    )
    .await
    .map_err(refuse)
}

/// One GET to a public address (or one in `networks`), checked before connecting: no proxy,
/// no credentials, no redirects followed (the caller checks each target again), and the
/// connection goes to the checked address only. `what` names the thing in error messages.
///
/// # Errors
/// A message for the person, without upstream details.
pub(crate) async fn guarded_get(
    networks: &[ipnet::IpNet],
    url: &url::Url,
    accept: &str,
    what: &str,
) -> Result<reqwest::Response, String> {
    guarded_client(networks, url, what)
        .await?
        .get(url.clone())
        .header(http::header::ACCEPT, accept)
        .send()
        .await
        .map_err(|_| format!("The {what} could not be fetched."))
}

/// A client for requests to `url` only, after the checks of [`guarded_get`]: the host's
/// addresses are resolved and checked here, and the client connects to the checked address.
///
/// # Errors
/// A message for the person, without upstream details.
pub(crate) async fn guarded_client(
    networks: &[ipnet::IpNet],
    url: &url::Url,
    what: &str,
) -> Result<reqwest::Client, String> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!("The {what} URL must be http or https."));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(format!("The {what} URL may not hold credentials."));
    }
    let host = url
        .host()
        .ok_or_else(|| format!("The {what} URL has no host."))?;
    let port = url
        .port_or_known_default()
        .ok_or_else(|| format!("The {what} URL has no port."))?;
    let mut builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .connect_timeout(Duration::from_secs(5))
        .user_agent(concat!("Manthan/", env!("CARGO_PKG_VERSION")));
    let check = |ip: IpAddr| {
        if allowed(networks, ip) {
            Ok(())
        } else {
            Err(format!(
                "The {what} URL points to a private or local address."
            ))
        }
    };
    match host {
        url::Host::Ipv4(ip) => check(IpAddr::V4(ip))?,
        url::Host::Ipv6(ip) => check(IpAddr::V6(ip))?,
        url::Host::Domain(name) => {
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((name, port))
                .await
                .map_err(|_| format!("The {what} host could not be found."))?
                .collect();
            // Every answer must be allowed, so a name cannot mix a public and a private address.
            let first = *addrs
                .first()
                .ok_or_else(|| format!("The {what} host could not be found."))?;
            for addr in &addrs {
                check(addr.ip())?;
            }
            builder = builder.resolve(name, first);
        }
    }
    builder
        .build()
        .map_err(|_| format!("The {what} could not be reached."))
}

fn allowed(networks: &[ipnet::IpNet], ip: IpAddr) -> bool {
    let ip = canonical(ip);
    is_public(ip) || networks.iter().any(|n| n.contains(&ip))
}

/// An IPv4 address written as IPv6 (mapped, NAT64, 6to4) is checked as IPv4.
fn canonical(ip: IpAddr) -> IpAddr {
    let IpAddr::V6(v6) = ip else {
        return ip;
    };
    if let Some(v4) = v6.to_ipv4_mapped() {
        return IpAddr::V4(v4);
    }
    let s = v6.segments();
    let embedded = |hi: u16, lo: u16| {
        let (high, low) = (hi.to_be_bytes(), lo.to_be_bytes());
        IpAddr::V4(Ipv4Addr::new(high[0], high[1], low[0], low[1]))
    };
    if s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        return embedded(s[6], s[7]);
    }
    if s[0] == 0x2002 {
        return embedded(s[1], s[2]);
    }
    ip
}

/// A globally routable unicast address.
pub(crate) fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => public_v4(v4),
        IpAddr::V6(v6) => public_v6(v6),
    }
}

fn public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
        || ip.is_documentation()
        || a == 0
        || a >= 240
        || (a == 100 && (64..128).contains(&b))
        || (a == 192 && b == 0 && c == 0)
        || (a == 198 && (b == 18 || b == 19))
        || (a == 192 && b == 88 && c == 99))
}

fn public_v6(ip: Ipv6Addr) -> bool {
    let s = ip.segments();
    // Global unicast is 2000::/3; within it, refuse documentation, Teredo, ORCHID and benchmark.
    (s[0] & 0xe000) == 0x2000
        && !(s[0] == 0x2001 && s[1] == 0x0db8)
        && !(s[0] == 0x2001 && s[1] == 0)
        && !(s[0] == 0x2001 && (s[1] & 0xfff0) == 0x0010)
        && !(s[0] == 0x2001 && s[1] == 2 && s[2] == 0)
        && !(s[0] == 0x3fff && s[1] < 0x1000)
}

async fn read(response: reqwest::Response, max: usize) -> Result<String, ApiError> {
    let kind = response
        .headers()
        .get(http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(|v| v.trim().to_ascii_lowercase())
        .unwrap_or_default();
    if !TYPES.contains(&kind.as_str()) {
        return Err(refuse("Images must be PNG, JPEG, WebP or GIF."));
    }
    if response.content_length().is_some_and(|n| n > max as u64) {
        return Err(refuse("The image is too large."));
    }
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| refuse("The image could not be fetched."))?;
        if body.len() + chunk.len() > max {
            return Err(refuse("The image is too large."));
        }
        body.extend_from_slice(&chunk);
    }
    if crate::upload::sniff(&body) != Some(kind.as_str()) {
        return Err(refuse("The image content does not match its type."));
    }
    let data = base64::engine::general_purpose::STANDARD.encode(&body);
    Ok(format!("data:{kind};base64,{data}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_public_addresses_pass() {
        let refused = [
            "0.0.0.0",
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "100.100.100.100",
            "192.0.0.1",
            "192.0.2.1",
            "198.18.0.1",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "255.255.255.255",
            "240.0.0.1",
            "::",
            "::1",
            "fc00::1",
            "fd12::1",
            "fe80::1",
            "ff02::1",
            "2001:db8::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "64:ff9b::a00:1",
            "2002:7f00:1::",
            "2001::1",
            "fec0::1",
        ];
        for ip in refused {
            let ip: IpAddr = ip.parse().unwrap();
            assert!(!is_public(canonical(ip)), "{ip}");
        }
        for ip in [
            "1.1.1.1",
            "8.8.8.8",
            "2606:4700::1111",
            "::ffff:1.1.1.1",
            "64:ff9b::808:808",
        ] {
            let ip: IpAddr = ip.parse().unwrap();
            assert!(is_public(canonical(ip)), "{ip}");
        }
    }

    #[test]
    fn config_can_allow_a_network() {
        let mut config = ImagesConfig::default();
        let lan: IpAddr = "192.168.1.20".parse().unwrap();
        assert!(!allowed(&config.fetch_allowed_networks, lan));
        config.fetch_allowed_networks = vec!["192.168.1.0/24".parse().unwrap()];
        assert!(allowed(&config.fetch_allowed_networks, lan));
        assert!(!allowed(
            &config.fetch_allowed_networks,
            "127.0.0.1".parse().unwrap()
        ));
    }

    #[test]
    fn remote_urls_are_recognised() {
        assert!(is_remote("https://example.org/a.png"));
        assert!(is_remote("HTTP://example.org/a.png"));
        assert!(!is_remote("data:image/png;base64,AAAA"));
        assert!(!is_remote("file:///etc/passwd"));
    }
}
