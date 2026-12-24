//! Checks that look outward: the exposure provider's state (read only), the public URL with DNS
//! and TLS, and one SSE stream end to end through it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use manthan_config::{BindAddr, ExposureProvider, Loaded};
use serde_json::{Value, json};
use url::Url;

use super::local::{State, run_program, which};
use super::{DoctorOptions, Report};

/// The exposure provider's state, read only: nothing is enabled or changed.
pub async fn exposure(
    report: &mut Report,
    loaded: &Loaded,
    options: &DoctorOptions,
    env: &BTreeMap<String, String>,
) {
    let config = &loaded.config;
    match config.exposure.provider {
        ExposureProvider::None => {
            let detail = if config.exposure.public_url.is_empty() {
                "provider none: local only".to_owned()
            } else {
                format!(
                    "provider none; {} is served by something doctor does not manage",
                    config.exposure.public_url
                )
            };
            report.ok("exposure", detail);
        }
        ExposureProvider::ReverseProxy => {
            if loaded.proxy_secret.is_some() {
                report.ok(
                    "exposure",
                    "reverse-proxy with server.proxy_secret_file (the proxy's own state is not read)",
                );
            } else {
                report.warn(
                    "exposure",
                    "reverse-proxy without server.proxy_secret_file",
                    "set server.proxy_secret_file and have the proxy send x-manthan-proxy-secret",
                );
            }
        }
        ExposureProvider::TailscaleFunnel => tailscale(report, loaded, options, env).await,
        ExposureProvider::CloudflareTunnel => cloudflare(report, loaded, options, env).await,
    }
}

fn find_client(name: &str, extra: &[&str], env: &BTreeMap<String, String>) -> Option<PathBuf> {
    which(Path::new(name), env).or_else(|| extra.iter().map(PathBuf::from).find(|p| p.is_file()))
}

/// Where the clients install outside `PATH`.
#[cfg(target_os = "macos")]
const TAILSCALE_EXTRA: &[&str] = &["/Applications/Tailscale.app/Contents/MacOS/Tailscale"];
#[cfg(windows)]
const TAILSCALE_EXTRA: &[&str] = &[r"C:\Program Files\Tailscale\tailscale.exe"];
#[cfg(not(any(target_os = "macos", windows)))]
const TAILSCALE_EXTRA: &[&str] = &[];

#[cfg(windows)]
const CLOUDFLARED_EXTRA: &[&str] = &[r"C:\Program Files (x86)\cloudflared\cloudflared.exe"];
#[cfg(not(windows))]
const CLOUDFLARED_EXTRA: &[&str] = &[];

/// The origin a tunnel should forward to, as the exposure scripts set it.
fn origin_target(bind: &BindAddr) -> String {
    match bind {
        BindAddr::Tcp(addr) => format!("http://{addr}"),
        BindAddr::Unix(path) => format!("unix:{}", path.display()),
    }
}

/// `http://localhost:8080` and `http://127.0.0.1:8080` are the same origin here.
fn same_target(found: &str, bind: &BindAddr) -> bool {
    let norm = |t: &str| t.trim_end_matches('/').replace("localhost", "127.0.0.1");
    norm(found) == norm(&origin_target(bind))
}

async fn json_of(program: &Path, args: &[&str], timeout: Duration) -> Result<Value, String> {
    let (ok, out) = run_program(program, args, timeout).await?;
    if !ok {
        let first = out.lines().next().unwrap_or_default().to_owned();
        return Err(format!("`{}` failed: {first}", args.join(" ")));
    }
    let start = out.find('{').ok_or("no JSON in the output")?;
    serde_json::from_str(&out[start..]).map_err(|e| e.to_string())
}

/// The findings for `tailscale status --json` and `tailscale funnel status --json`.
#[must_use]
pub fn tailscale_findings(
    status: &Value,
    funnel: &Value,
    public: Option<&Url>,
    bind: &BindAddr,
) -> Vec<(bool, String, &'static str)> {
    let mut out = Vec::new();
    let state = status["BackendState"].as_str().unwrap_or("unknown");
    if state != "Running" {
        out.push((
            false,
            format!("tailscale is {state}, not Running"),
            "start Tailscale and log in (`tailscale up`)",
        ));
        return out;
    }
    let dns = status["Self"]["DNSName"]
        .as_str()
        .unwrap_or_default()
        .trim_end_matches('.')
        .to_owned();
    let Some(public) = public else {
        out.push((
            false,
            format!("node {dns} is up, but exposure.public_url is empty"),
            "set exposure.public_url = https://<the node's DNS name>",
        ));
        return out;
    };
    let host = public.host_str().unwrap_or_default();
    if !host.eq_ignore_ascii_case(&dns) {
        out.push((
            false,
            format!("exposure.public_url host {host} is not this node ({dns})"),
            "set exposure.public_url to https://<this node's DNS name>",
        ));
        return out;
    }
    let port = public.port_or_known_default().unwrap_or(443);
    let key = format!("{dns}:{port}");
    let proxy = funnel["Web"][&key]["Handlers"]["/"]["Proxy"].as_str();
    let Some(proxy) = proxy else {
        out.push((
            false,
            format!("no serve/funnel handler for {key}"),
            "run scripts/expose-tailscale.sh (a dry run first) to set it up",
        ));
        return out;
    };
    if !same_target(proxy, bind) {
        out.push((
            false,
            format!(
                "{key} forwards to {proxy}, server.bind is {}",
                origin_target(bind)
            ),
            "rerun scripts/expose-tailscale.sh so the target matches server.bind",
        ));
        return out;
    }
    if funnel["AllowFunnel"][&key].as_bool() != Some(true) {
        out.push((
            false,
            format!("{key} -> {proxy} is tailnet-only (Funnel is off)"),
            "enable Funnel with scripts/expose-tailscale.sh --yes-expose-publicly",
        ));
        return out;
    }
    out.push((
        true,
        format!("funnel {key} -> {proxy}; node {dns} running"),
        "",
    ));
    out
}

async fn tailscale(
    report: &mut Report,
    loaded: &Loaded,
    options: &DoctorOptions,
    env: &BTreeMap<String, String>,
) {
    let Some(bin) = find_client("tailscale", TAILSCALE_EXTRA, env) else {
        report.fail(
            "exposure",
            "tailscale-funnel, but the tailscale command is not found",
            "install Tailscale, or set exposure.provider",
        );
        return;
    };
    let status = json_of(&bin, &["status", "--json"], options.timeout).await;
    let funnel = json_of(&bin, &["funnel", "status", "--json"], options.timeout).await;
    let (status, funnel) = match (status, funnel) {
        (Ok(s), Ok(f)) => (s, f),
        (Err(e), _) | (_, Err(e)) => {
            report.fail(
                "exposure",
                format!("{}: {e}", bin.display()),
                "start Tailscale and log in (`tailscale up`)",
            );
            return;
        }
    };
    let public = public_url(loaded);
    for (ok, detail, hint) in tailscale_findings(
        &status,
        &funnel,
        public.as_ref(),
        &loaded.config.server.bind,
    ) {
        if ok {
            report.ok("exposure", detail);
        } else {
            report.fail("exposure", detail, hint);
        }
    }
}

/// The checks on a cloudflared config written by `scripts/expose-cloudflare.sh`.
pub fn cloudflare_config_ok(text: &str, host: &str, bind: &BindAddr) -> Result<(), String> {
    let mut lines = text.lines().map(str::trim);
    let found = lines.any(|l| {
        l.trim_start_matches("- ")
            .strip_prefix("hostname:")
            .is_some_and(|h| h.trim().trim_matches('"').eq_ignore_ascii_case(host))
    });
    if !found {
        return Err(format!("no ingress rule for {host}"));
    }
    let service = lines
        .find_map(|l| l.strip_prefix("service:"))
        .map(|s| s.trim().trim_matches('"').to_owned())
        .unwrap_or_default();
    if same_target(&service, bind) {
        Ok(())
    } else {
        Err(format!(
            "{host} forwards to {service}, server.bind is {}",
            origin_target(bind)
        ))
    }
}

async fn cloudflare(
    report: &mut Report,
    loaded: &Loaded,
    options: &DoctorOptions,
    env: &BTreeMap<String, String>,
) {
    let Some(bin) = find_client("cloudflared", CLOUDFLARED_EXTRA, env) else {
        report.fail(
            "exposure",
            "cloudflare-tunnel, but cloudflared is not found",
            "install cloudflared, or set exposure.provider",
        );
        return;
    };
    match run_program(&bin, &["--version"], options.timeout).await {
        Ok((true, out)) => report.ok(
            "exposure",
            format!(
                "{}: {}",
                bin.display(),
                out.lines().next().unwrap_or_default()
            ),
        ),
        Ok((false, _)) | Err(_) => report.warn(
            "exposure",
            format!("{} --version failed", bin.display()),
            "reinstall cloudflared",
        ),
    }
    let home = env
        .get("HOME")
        .or_else(|| env.get("USERPROFILE"))
        .map(PathBuf::from);
    let dir = env
        .get("CLOUDFLARED_DIR")
        .map(PathBuf::from)
        .or_else(|| home.map(|h| h.join(".cloudflared")));
    let Some(file) = dir.map(|d| d.join("manthan.yml")) else {
        report.skip(
            "exposure",
            "no home directory to look for the cloudflared config",
        );
        return;
    };
    let host = public_url(loaded)
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_default();
    match std::fs::read_to_string(&file) {
        Err(_) => report.warn(
            "exposure",
            format!(
                "{} not found (a tunnel set up by hand is not read)",
                file.display()
            ),
            "run scripts/expose-cloudflare.sh --hostname <host> (a dry run first)",
        ),
        Ok(text) => match cloudflare_config_ok(&text, &host, &loaded.config.server.bind) {
            Ok(()) => report.ok(
                "exposure",
                format!(
                    "{}: {host} -> {}",
                    file.display(),
                    origin_target(&loaded.config.server.bind)
                ),
            ),
            Err(e) => report.fail(
                "exposure",
                format!("{}: {e}", file.display()),
                "rerun scripts/expose-cloudflare.sh so it matches exposure.public_url and \
                 server.bind",
            ),
        },
    }
}

fn public_url(loaded: &Loaded) -> Option<Url> {
    let text = &loaded.config.exposure.public_url;
    if text.is_empty() {
        return None;
    }
    Url::parse(text).ok()
}

fn client(timeout: Duration) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(timeout)
        .connect_timeout(timeout)
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("manthan-server-doctor/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())
}

/// The error and its causes on one line.
fn chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(e) = source {
        let next = e.to_string();
        if !text.contains(&next) {
            text.push_str(": ");
            text.push_str(&next);
        }
        source = e.source();
    }
    text
}

pub(super) fn network_skip(
    report: &mut Report,
    check: &'static str,
    options: &DoctorOptions,
) -> bool {
    if options.offline {
        report.skip(check, "--offline");
        return true;
    }
    false
}

/// `public_url` resolves, its TLS certificate is valid, and `/healthz` answers through it.
pub async fn public_url_check(report: &mut Report, loaded: &Loaded, options: &DoctorOptions) {
    if network_skip(report, "public-url", options) {
        return;
    }
    let Some(url) = public_url(loaded) else {
        report.skip("public-url", "exposure.public_url is empty");
        return;
    };
    let host = url.host_str().unwrap_or_default().to_owned();
    let port = url.port_or_known_default().unwrap_or(443);
    if !resolves(report, &host, port, options.timeout).await {
        return;
    }
    let https = url.scheme() == "https";
    healthz(report, loaded, &host, https, options.timeout).await;
    let loopback = match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        Some(url::Host::Domain(d)) => d == "localhost",
        None => false,
    };
    if !https && !loopback {
        report.warn(
            "public-url",
            format!("{} is plain http", url.as_str()),
            "use an https public_url",
        );
    }
}

async fn resolves(report: &mut Report, host: &str, port: u16, timeout: Duration) -> bool {
    let lookup = tokio::time::timeout(timeout, tokio::net::lookup_host((host, port)));
    match lookup.await {
        Ok(Ok(addrs)) => {
            let mut ips: Vec<String> = addrs.map(|a| a.ip().to_string()).collect();
            ips.dedup();
            report.ok(
                "public-url",
                format!("{host} resolves to {}", ips.join(", ")),
            );
            true
        }
        Ok(Err(e)) => {
            report.fail(
                "public-url",
                format!("{host} does not resolve: {e}"),
                "check the DNS name (MagicDNS for Funnel, `route dns` for Cloudflare)",
            );
            false
        }
        Err(_) => {
            report.fail(
                "public-url",
                format!("resolving {host} timed out"),
                "check this machine's DNS",
            );
            false
        }
    }
}

async fn healthz(report: &mut Report, loaded: &Loaded, host: &str, https: bool, timeout: Duration) {
    let health = format!("{}/healthz", loaded.urls.origin());
    let client = match client(timeout) {
        Ok(c) => c,
        Err(e) => {
            report.fail("public-url", format!("HTTP client: {e}"), "report a bug");
            return;
        }
    };
    let started = Instant::now();
    let error = match client.get(&health).send().await {
        Ok(response) => {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            let ms = started.elapsed().as_millis();
            if https {
                report.ok("public-url", format!("TLS certificate for {host} is valid"));
            }
            if status.is_success() && body.contains("\"status\":\"ok\"") {
                report.ok("public-url", format!("GET {health}: 200 ok in {ms} ms"));
            } else {
                report.fail(
                    "public-url",
                    format!("GET {health}: HTTP {status}"),
                    "the URL reaches something that is not this server: check the tunnel target",
                );
            }
            return;
        }
        Err(e) => e,
    };
    let text = chain(&error);
    let lower = text.to_lowercase();
    let tls = https
        && ["certificate", "tls", "handshake"]
            .iter()
            .any(|w| lower.contains(w));
    if tls {
        report.fail(
            "public-url",
            format!("TLS for {host} is not valid: {text}"),
            "Funnel: wait for the certificate or enable HTTPS in the tailnet; others: fix the \
             certificate",
        );
    } else if error.is_timeout() {
        report.fail(
            "public-url",
            format!("GET {health}: no answer in {}s", timeout.as_secs()),
            "is the tunnel running and the server up?",
        );
    } else {
        report.fail(
            "public-url",
            format!("GET {health}: {text}"),
            "is the tunnel running and the server up?",
        );
    }
}

/// What an SSE body held.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SseSummary {
    /// `data:` events with JSON chunks.
    pub chunks: usize,
    /// The stream ended with `data: [DONE]`.
    pub done: bool,
    /// An `error` object came in the stream.
    pub error: Option<String>,
}

/// Reads complete SSE events from `buffer`, leaving a partial one there.
pub fn read_events(buffer: &mut String, summary: &mut SseSummary) {
    let buffer_norm = buffer.replace("\r\n", "\n");
    *buffer = buffer_norm;
    while let Some(end) = buffer.find("\n\n") {
        let event: String = buffer.drain(..end + 2).collect();
        for line in event.lines() {
            let Some(data) = line.strip_prefix("data:") else {
                continue;
            };
            let data = data.trim();
            if data == "[DONE]" {
                summary.done = true;
            } else if let Ok(value) = serde_json::from_str::<Value>(data) {
                if let Some(error) = value.get("error") {
                    let code = error["code"].as_str().or_else(|| error["type"].as_str());
                    summary.error = Some(code.unwrap_or("error").to_owned());
                } else if value.get("choices").is_some() {
                    summary.chunks += 1;
                }
            }
        }
    }
}

fn sse_hint(status: u16) -> &'static str {
    match status {
        401 => "the API key is wrong, expired or revoked",
        403 => "the key's plan or scopes do not allow this model",
        404 => "the model is unknown: pass --model or check [[models]]",
        429 => "rate limited: wait and run doctor again",
        502..=504 => "the tunnel or the model backend failed: check the server log",
        _ => "check the server log for the request id",
    }
}

/// One small streaming chat completion through `public_url`, with the key from the environment or
/// a file. The key is sent only as the bearer token and never printed.
pub async fn sse(report: &mut Report, loaded: &Loaded, state: &State, options: &DoctorOptions) {
    if network_skip(report, "sse", options) {
        return;
    }
    if public_url(loaded).is_none() {
        report.skip("sse", "exposure.public_url is empty");
        return;
    }
    let Some(key) = &options.api_key else {
        report.skip(
            "sse",
            format!(
                "no API key in {}; set it or pass --api-key-file (the key is never printed)",
                options.api_key_source
            ),
        );
        return;
    };
    let model = options.model.clone().or_else(|| {
        state
            .models
            .iter()
            .find(|m| m.enabled && m.capabilities.iter().any(|c| c == "chat"))
            .map(|m| m.name.clone())
    });
    let Some(model) = model else {
        report.skip("sse", "no enabled chat model; pass --model");
        return;
    };
    let started = Instant::now();
    let origin = loaded.urls.origin();
    let Some((response, request_id)) = open_stream(report, origin, key, &model, options).await
    else {
        return;
    };
    read_stream(report, response, started, &request_id, &model, origin).await;
}

/// Sends the request; reports and returns `None` unless an event stream started.
async fn open_stream(
    report: &mut Report,
    origin: &str,
    key: &manthan_config::Secret<String>,
    model: &str,
    options: &DoctorOptions,
) -> Option<(reqwest::Response, String)> {
    let url = format!("{origin}/v1/chat/completions");
    let client = match client(options.sse_timeout) {
        Ok(c) => c,
        Err(e) => {
            report.fail("sse", format!("HTTP client: {e}"), "report a bug");
            return None;
        }
    };
    let body = json!({
        "model": model,
        "messages": [{"role": "user", "content": "Reply with the word OK."}],
        "stream": true,
        "max_tokens": 8,
    });
    let response = client
        .post(&url)
        .bearer_auth(key.expose())
        .header("accept", "text/event-stream")
        .json(&body)
        .send()
        .await;
    let response = match response {
        Ok(r) => r,
        Err(e) => {
            report.fail(
                "sse",
                format!("POST {url}: {}", chain(&e)),
                "is the tunnel running and the server up?",
            );
            return None;
        }
    };
    let status = response.status();
    let request_id = response
        .headers()
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .map(|v| format!(" (request {v})"))
        .unwrap_or_default();
    if !status.is_success() {
        let text = response.text().await.unwrap_or_default();
        let code = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v["error"]["code"].as_str().map(str::to_owned))
            .unwrap_or_default();
        report.fail(
            "sse",
            format!("POST {url}: HTTP {status} {code}{request_id}"),
            sse_hint(status.as_u16()),
        );
        return None;
    }
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    if !content_type.starts_with("text/event-stream") {
        report.fail(
            "sse",
            format!("POST {url}: content-type {content_type}, not text/event-stream{request_id}"),
            "something between the client and the server rewrites the response",
        );
        return None;
    }
    Some((response, request_id))
}

/// Reads the stream to its end and reports what it held.
async fn read_stream(
    report: &mut Report,
    mut response: reqwest::Response,
    started: Instant,
    request_id: &str,
    model: &str,
    origin: &str,
) {
    let mut buffer = String::new();
    let mut summary = SseSummary::default();
    let mut first: Option<u128> = None;
    loop {
        match response.chunk().await {
            Ok(Some(bytes)) => {
                buffer.push_str(&String::from_utf8_lossy(&bytes));
                read_events(&mut buffer, &mut summary);
                if first.is_none() && summary.chunks > 0 {
                    first = Some(started.elapsed().as_millis());
                }
            }
            Ok(None) => break,
            Err(e) => {
                report.fail(
                    "sse",
                    format!(
                        "stream broke after {} chunk(s): {}{request_id}",
                        summary.chunks,
                        chain(&e)
                    ),
                    "a proxy may cut long responses: check the tunnel and server.shutdown_grace",
                );
                return;
            }
        }
    }
    let total = started.elapsed().as_millis();
    match (&summary.error, summary.done) {
        (Some(code), _) => report.fail(
            "sse",
            format!("the stream carried an error: {code}{request_id}"),
            "check the model and the server log",
        ),
        (None, false) => report.fail(
            "sse",
            format!(
                "stream ended after {} chunk(s) without [DONE]{request_id}",
                summary.chunks
            ),
            "a proxy may buffer or cut SSE: check the tunnel",
        ),
        (None, true) => report.ok(
            "sse",
            format!(
                "{model}: {} chunk(s) and [DONE] through {origin}, first chunk {} ms, total \
                 {total} ms",
                summary.chunks,
                first.unwrap_or(total)
            ),
        ),
    }
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use super::*;

    fn tcp(addr: &str) -> BindAddr {
        BindAddr::Tcp(addr.parse::<SocketAddr>().unwrap())
    }

    #[test]
    fn sse_events_are_counted_across_chunk_boundaries() {
        let mut summary = SseSummary::default();
        let mut buffer = String::from("data: {\"choices\":[]}\n\ndata: {\"cho");
        read_events(&mut buffer, &mut summary);
        assert_eq!(summary.chunks, 1);
        buffer.push_str("ices\":[]}\r\n\r\n: keepalive\n\ndata: [DONE]\n\n");
        read_events(&mut buffer, &mut summary);
        assert_eq!(
            summary,
            SseSummary {
                chunks: 2,
                done: true,
                error: None
            }
        );
        let mut buffer = String::from("data: {\"error\":{\"code\":\"model_unavailable\"}}\n\n");
        read_events(&mut buffer, &mut summary);
        assert_eq!(summary.error.as_deref(), Some("model_unavailable"));
    }

    #[test]
    fn tailscale_state_is_read_from_both_json_documents() {
        let status = json!({"BackendState": "Running", "Self": {"DNSName": "box.tail1.ts.net."}});
        let funnel = json!({
            "Web": {"box.tail1.ts.net:443": {"Handlers": {"/": {"Proxy": "http://127.0.0.1:8080"}}}},
            "AllowFunnel": {"box.tail1.ts.net:443": true}
        });
        let url = Url::parse("https://box.tail1.ts.net").unwrap();
        let bind = tcp("127.0.0.1:8080");
        let ok = tailscale_findings(&status, &funnel, Some(&url), &bind);
        assert!(ok[0].0, "{ok:?}");

        let other_port = tailscale_findings(&status, &funnel, Some(&url), &tcp("127.0.0.1:9090"));
        assert!(!other_port[0].0 && other_port[0].1.contains("forwards to"));

        let private = json!({"Web": funnel["Web"].clone(), "AllowFunnel": {}});
        let off = tailscale_findings(&status, &private, Some(&url), &bind);
        assert!(!off[0].0 && off[0].1.contains("tailnet-only"));

        let wrong = Url::parse("https://other.tail1.ts.net").unwrap();
        assert!(!tailscale_findings(&status, &funnel, Some(&wrong), &bind)[0].0);

        let stopped = json!({"BackendState": "Stopped"});
        assert!(
            tailscale_findings(&stopped, &funnel, Some(&url), &bind)[0]
                .1
                .contains("Stopped")
        );
    }

    #[test]
    fn cloudflare_configs_must_match_host_and_bind() {
        let text = "tunnel: manthan\ningress:\n  - hostname: llm.example.test\n    service: \
                    http://127.0.0.1:8080\n  - service: http_status:404\n";
        let bind = tcp("127.0.0.1:8080");
        assert!(cloudflare_config_ok(text, "llm.example.test", &bind).is_ok());
        assert!(cloudflare_config_ok(text, "other.example.test", &bind).is_err());
        assert!(cloudflare_config_ok(text, "llm.example.test", &tcp("127.0.0.1:1")).is_err());
        let unix = "ingress:\n  - hostname: h.test\n    service: unix:/run/m.sock\n";
        assert!(
            cloudflare_config_ok(unix, "h.test", &BindAddr::Unix("/run/m.sock".into())).is_ok()
        );
    }
}
