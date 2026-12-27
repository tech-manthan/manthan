//! Rules between keys and ranges that types cannot express (`docs/specs/config.md`).
//!
//! Reserved `llama-server` arguments are checked by `manthan-backends`, which owns that list.

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::{Component, Path};
use std::time::Duration;

use manthan_protocol::manthan::admin::BackendKind;
use url::Url;

use crate::urls::{is_localhost, parse_http_url};
use crate::{
    BindAddr, ClientIpHeader, Config, ExposureProvider, MailerKind, ModelConfig, ModelEngine,
    SmtpTls,
};

/// Problems and warnings as `(key, message)`.
#[derive(Default)]
pub struct Findings {
    pub errors: Vec<(String, String)>,
    pub warnings: Vec<(String, String)>,
}

impl Findings {
    pub fn error(&mut self, key: impl Into<String>, message: impl Into<String>) {
        self.errors.push((key.into(), message.into()));
    }

    fn warn(&mut self, key: impl Into<String>, message: impl Into<String>) {
        self.warnings.push((key.into(), message.into()));
    }

    fn require(&mut self, ok: bool, key: &str, message: &str) {
        if !ok {
            self.error(key, message);
        }
    }
}

/// Routes of the API; the UI may not be mounted on or under them (`ui.base_path`).
const RESERVED_PATHS: [&str; 8] = [
    "/v1",
    "/docs",
    "/auth",
    "/admin",
    "/healthz",
    "/readyz",
    "/metrics",
    "/openapi.json",
];
const CAPABILITIES: [&str; 9] = [
    "chat",
    "completions",
    "embeddings",
    "tools",
    "vision",
    "json_schema",
    "rerank",
    "transcription",
    "reasoning",
];
/// OWASP minimum for Argon2id with two iterations (ADR-0008).
const ARGON2_MIN_KIB: u32 = 19_456;
/// Expired access tokens stay valid this much longer, so it must stay a clock-skew allowance.
const MAX_JWT_LEEWAY: Duration = Duration::from_mins(5);
/// Largest value of the INTEGER and duration columns a model is stored in (`db-schema.md`).
const MAX_DB_INT: u32 = i32::MAX as u32;
const MAX_DB_MILLIS: u128 = 1_000_000_000_000;

pub fn check(c: &Config, env: &BTreeMap<String, String>, f: &mut Findings) {
    check_ranges(c, f);
    check_server(c, f);
    check_ui(c, f);
    check_database(c, f);
    check_auth(c, f);
    check_email(c, f);
    check_telemetry(c, f);
    check_backends(c, f);
    check_models(c, env, f);
    check_fallbacks(c, f);
    check_workers(c, f);
    check_internal_hosts(c, f);
    check_catalog(c, f);
    check_cluster(c, f);
    check_files(c, f);
    check_moderation(c, env, f);
}

fn check_ranges(c: &Config, f: &mut Findings) {
    let llama = &c.backends.llama_server;
    for (key, value) in [
        ("server.header_read_timeout", c.server.header_read_timeout),
        ("server.body_read_timeout", c.server.body_read_timeout),
        ("database.acquire_timeout", c.database.acquire_timeout),
        (
            "auth.password.hash_queue_timeout",
            c.auth.password.hash_queue_timeout,
        ),
        ("email.smtp.timeout", c.email.smtp.timeout),
        ("email.send_timeout", c.email.send_timeout),
        ("email.retry.initial_backoff", c.email.retry.initial_backoff),
        (
            "backends.llama_server.startup_timeout",
            llama.startup_timeout,
        ),
        (
            "backends.llama_server.health_interval",
            llama.health_interval,
        ),
        (
            "backends.llama_server.restart_backoff_max",
            llama.restart_backoff_max,
        ),
        (
            "backends.whisper.startup_timeout",
            c.backends.whisper.startup_timeout,
        ),
        ("images.fetch_timeout", c.images.fetch_timeout),
        ("chat.fetch_timeout", c.chat.fetch_timeout),
        ("web_search.searxng.timeout", c.web_search.searxng.timeout),
        ("abuse.moderation.timeout", c.abuse.moderation.timeout),
    ] {
        f.require(value > Duration::ZERO, key, "must be longer than 0s");
    }
    for (key, value) in [
        ("server.max_connections", c.server.max_connections),
        (
            "server.http2_max_concurrent_streams",
            c.server.http2_max_concurrent_streams,
        ),
        ("database.max_connections", c.database.max_connections),
        ("auth.password.argon2_t", c.auth.password.argon2_t),
        ("auth.password.argon2_p", c.auth.password.argon2_p),
        (
            "auth.password.max_concurrent_hashes",
            c.auth.password.max_concurrent_hashes,
        ),
    ] {
        f.require(value >= 1, key, "must be at least 1");
    }
}

/// `unix:<path>` needs Unix sockets; tokio (and so the server) has them only on Unix.
fn check_bind_supported(bind: &BindAddr, unix_sockets: bool, f: &mut Findings) {
    if matches!(bind, BindAddr::Unix(_)) && !unix_sockets {
        f.error(
            "server.bind",
            "unix:<path> needs Unix sockets, which this OS does not offer; use a loopback \
             <ip>:<port> such as 127.0.0.1:8080 (behind a proxy, with server.proxy_secret_file)",
        );
    }
}

fn check_server(c: &Config, f: &mut Findings) {
    check_bind_supported(&c.server.bind, cfg!(unix), f);
    let provider = c.exposure.provider;
    if let BindAddr::Tcp(addr) = &c.server.bind {
        if provider.is_tunnel() && !addr.ip().is_loopback() {
            f.error(
                "server.bind",
                "must be a loopback address or unix:<path> with a tunnel provider",
            );
        }
        let trusts_header = c.client_ip_header() != ClientIpHeader::None;
        if c.server.trust_loopback_proxy && (provider != ExposureProvider::None || trusts_header) {
            f.warn(
                "server.trust_loopback_proxy",
                "is on: any local process can set its client IP through forwarding headers; \
                 server.bind = \"unix:<path>\" or server.proxy_secret_file is safer",
            );
        }
        if (provider != ExposureProvider::None || trusts_header)
            && c.server.proxy_secret_file.is_none()
            && !c.server.trust_loopback_proxy
        {
            f.error(
                if provider == ExposureProvider::None {
                    "server.client_ip_header"
                } else {
                    "exposure.provider"
                },
                "needs server.bind = \"unix:<path>\" or server.proxy_secret_file, \
                 so that other local processes cannot pose as the proxy \
                 (or, accepting that risk, server.trust_loopback_proxy = true)",
            );
        }
    }
    if c.exposure.public_url.is_empty() {
        f.warn(
            "exposure.public_url",
            "is empty; links use http://<server.bind> and work only on this machine",
        );
    }
}

fn path_shape(path: &str) -> bool {
    path.strip_prefix('/').is_some_and(|rest| {
        rest.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        })
    })
}

/// `a` is `b` or under it.
fn under(a: &str, b: &str) -> bool {
    a.strip_prefix(b)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

fn check_chat_path(c: &Config, f: &mut Findings) {
    let chat = c.ui.chat_base_path.as_str();
    f.require(
        path_shape(chat),
        "ui.chat_base_path",
        "must look like `/chat`: start with `/`, no trailing `/`, only letters, digits, `-`, `_`, `.`",
    );
    let reserved = RESERVED_PATHS
        .iter()
        .chain(&["/public", "/scim", "/internal"])
        .any(|r| under(chat, r));
    f.require(!reserved, "ui.chat_base_path", "is a path of the API");
    let ui = c.ui.base_path.as_str();
    f.require(
        !under(chat, ui) && !under(ui, chat),
        "ui.chat_base_path",
        "must not be ui.base_path, under it, or above it",
    );
}

fn check_ui(c: &Config, f: &mut Findings) {
    check_chat_path(c, f);
    check_url(
        &c.web_search.searxng.base_url,
        "web_search.searxng.base_url",
        f,
    );
    let path = c.ui.base_path.as_str();
    let shape = path.strip_prefix('/').is_some_and(|rest| {
        rest.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        })
    });
    let reserved = RESERVED_PATHS.iter().any(|r| {
        path.strip_prefix(r)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    });
    f.require(
        shape,
        "ui.base_path",
        "must look like `/ui`: start with `/`, no trailing `/`, only letters, digits, `-`, `_`, `.`",
    );
    f.require(!reserved, "ui.base_path", "is a path of the API");
    check_url(&c.ui.dev_proxy, "ui.dev_proxy", f);
    if !c.ui.dev_proxy.is_empty() {
        // Deferred: the Vite dev server proxies the API instead.
        f.warn(
            "ui.dev_proxy",
            "is not implemented yet and is ignored; run `npm run dev` in web/admin with \
             MANTHAN_DEV_API set to this server's URL instead",
        );
    }
}

fn check_url(text: &str, key: &str, f: &mut Findings) {
    if !text.is_empty()
        && let Err(message) = parse_http_url(text)
    {
        f.error(key, message);
    }
}

/// True if a database URL carries a password, or if that cannot be ruled out.
pub fn holds_password(url: &str) -> bool {
    match Url::parse(url) {
        Ok(u) => u.password().is_some() || u.query_pairs().any(|(k, _)| k == "password"),
        Err(_) => url.contains('@') || url.contains("password"),
    }
}

fn check_database(c: &Config, f: &mut Findings) {
    let url = c.database.url.expose();
    let scheme = url.split(':').next().unwrap_or_default();
    f.require(
        url.contains(':') && matches!(scheme, "sqlite" | "postgres" | "postgresql"),
        "database.url",
        "must start with sqlite:// or postgres://",
    );
    f.require(
        c.database.min_connections <= c.database.max_connections,
        "database.min_connections",
        "must not be more than database.max_connections",
    );
}

fn check_cluster(c: &Config, f: &mut Findings) {
    let cluster = &c.cluster;
    for (key, value) in [
        ("cluster.valkey_timeout", cluster.valkey_timeout),
        ("cluster.leader_lease", cluster.leader_lease),
        ("cluster.job_interval", cluster.job_interval),
        ("cluster.flags_poll_interval", cluster.flags_poll_interval),
    ] {
        f.require(value > Duration::ZERO, key, "must be longer than 0s");
    }
    f.require(
        cluster.leader_lease >= Duration::from_secs(2),
        "cluster.leader_lease",
        "must be at least 2s",
    );
    f.require(
        cluster.stream_slot_lease >= Duration::from_secs(2),
        "cluster.stream_slot_lease",
        "must be at least 2s",
    );
    f.require(
        !cluster.key_prefix.is_empty()
            && cluster
                .key_prefix
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, ':' | '_' | '-' | '.')),
        "cluster.key_prefix",
        "must be letters, digits and `:_-.`",
    );
    f.require(
        cluster.node_id.len() <= 64
            && cluster
                .node_id
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.')),
        "cluster.node_id",
        "must be at most 64 letters, digits and `_-.`",
    );
    if let Some(url) = &cluster.valkey_url {
        let ok = Url::parse(url.expose())
            .is_ok_and(|u| matches!(u.scheme(), "redis" | "rediss" | "valkey" | "valkeys"));
        f.require(
            ok,
            "cluster.valkey_url",
            "must be a redis://, rediss://, valkey:// or valkeys:// URL",
        );
    }
    if !cluster.is_cluster() {
        return;
    }
    f.require(
        cluster.valkey_url.is_some(),
        "cluster.valkey_url",
        "is required with cluster.mode = \"cluster\"",
    );
    let url = c.database.url.expose();
    f.require(
        url.starts_with("postgres:") || url.starts_with("postgresql:"),
        "database.url",
        "must be a postgres:// URL with cluster.mode = \"cluster\": every replica needs the same database",
    );
    f.require(
        c.auth.jwt.key_file.is_some(),
        "auth.jwt.key_file",
        "must be set with cluster.mode = \"cluster\": every replica signs with the same key",
    );
    if c.files.store == crate::schema::FileStoreKind::Local {
        f.warn(
            "files.store",
            "`local` keeps uploads on one replica; use `s3`, or a folder every replica shares",
        );
    }
    if c.secrets.sealing_key.is_none() {
        f.warn(
            "secrets.sealing_key",
            "not set: sign-in methods that store secrets stay off; every replica needs the same key",
        );
    }
}

fn check_files(c: &Config, f: &mut Findings) {
    if c.files.store != crate::schema::FileStoreKind::S3 {
        return;
    }
    let s3 = &c.files.s3;
    let bucket_ok = (3..=63).contains(&s3.bucket.len())
        && s3
            .bucket
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, '-' | '.'));
    f.require(
        bucket_ok,
        "files.s3.bucket",
        "must be a bucket name: 3–63 lowercase letters, digits, `-` and `.`",
    );
    f.require(
        !s3.region.is_empty(),
        "files.s3.region",
        "must be set (`auto` for Cloudflare R2)",
    );
    f.require(
        s3.timeout > Duration::ZERO,
        "files.s3.timeout",
        "must be longer than 0s",
    );
    if !s3.endpoint.is_empty() {
        let ok = Url::parse(&s3.endpoint).is_ok_and(|u| {
            let local = crate::urls::is_loopback(&u);
            (u.scheme() == "https" || (u.scheme() == "http" && local))
                && u.path().trim_end_matches('/').is_empty()
                && u.query().is_none()
        });
        f.require(
            ok,
            "files.s3.endpoint",
            "must be an https:// URL without a path (http only for a loopback host)",
        );
    }
    f.require(
        !s3.prefix.starts_with('/') && !s3.prefix.contains(".."),
        "files.s3.prefix",
        "must not start with `/` or contain `..`",
    );
}

fn check_auth(c: &Config, f: &mut Findings) {
    let (jwt, password) = (&c.auth.jwt, &c.auth.password);
    f.require(
        !jwt.audience.is_empty(),
        "auth.jwt.audience",
        "must not be empty",
    );
    f.require(
        jwt.leeway <= MAX_JWT_LEEWAY,
        "auth.jwt.leeway",
        "must be at most 5m",
    );
    if let Some(path) = &jwt.key_file {
        require_file(path, "auth.jwt.key_file", f);
    }
    for path in &jwt.previous_key_files {
        require_file(path, "auth.jwt.previous_key_files", f);
    }
    f.require(
        password.argon2_m_kib >= ARGON2_MIN_KIB,
        "auth.password.argon2_m_kib",
        &format!("must be at least {ARGON2_MIN_KIB}"),
    );
    f.require(
        password.argon2_m_kib / 8 >= password.argon2_p,
        "auth.password.argon2_p",
        "must be at most argon2_m_kib / 8",
    );
    f.require(
        c.auth
            .device_flow
            .client_ids
            .iter()
            .all(|id| !id.is_empty()),
        "auth.device_flow.client_ids",
        "must not contain an empty id",
    );
    let origin = &c.auth.turnstile.script_origin;
    match crate::urls::parse_origin(origin) {
        Ok(url) if url.scheme() == "https" => {}
        Ok(_) => f.error("auth.turnstile.script_origin", "must be https"),
        Err(message) => f.error("auth.turnstile.script_origin", message),
    }
    for (slug, p) in &c.auth.identity_providers {
        let key = |field: &str| format!("auth.identity_providers.{slug}.{field}");
        if !is_provider_slug(slug) {
            f.error(
                format!("auth.identity_providers.{slug}"),
                "the name must be 1-40 lowercase letters, digits, - or _",
            );
        }
        if p.kind.is_none() {
            f.error(key("kind"), "is required: oidc, oauth, saml or ldap");
        }
    }
}

/// Lowercase letters, digits, `-` and `_`; starts with a letter; at most 40 characters.
#[must_use]
pub fn is_provider_slug(slug: &str) -> bool {
    slug.len() <= 40
        && slug.starts_with(|c: char| c.is_ascii_lowercase())
        && slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

fn require_file(path: &Path, key: &str, f: &mut Findings) {
    if !path.is_file() {
        f.error(key, format!("file {} does not exist", path.display()));
    }
}

/// `Name <local@domain>` or `local@domain`: the address part, if the text is one.
#[must_use]
pub fn mailbox_address(text: &str) -> Option<&str> {
    let text = text.trim();
    let address = match text.rsplit_once('<') {
        Some((name, rest)) => {
            let address = rest.strip_suffix('>')?;
            // Quotes and angle brackets in the name would need RFC 5322 quoting.
            if name.contains(['<', '>', '"']) {
                return None;
            }
            address
        }
        None => text,
    };
    let (local, domain) = address.rsplit_once('@')?;
    let atom = |b: u8| b.is_ascii_alphanumeric() || b"!#$%&'*+-/=?^_`{|}~.".contains(&b);
    let label = |l: &str| {
        !l.is_empty()
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    };
    let valid = !local.is_empty()
        && local.len() <= 64
        && local.bytes().all(atom)
        && domain.contains('.')
        && domain.split('.').all(label);
    valid.then_some(address)
}

/// `#rrggbb`.
fn is_hex_colour(text: &str) -> bool {
    text.len() == 7 && text.starts_with('#') && text[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

fn check_email(c: &Config, f: &mut Findings) {
    let (email, smtp) = (&c.email, &c.email.smtp);
    f.require(
        !email.from.chars().any(char::is_control),
        "email.from",
        "must not contain control characters",
    );
    f.require(
        email.from.is_empty() || mailbox_address(&email.from).is_some(),
        "email.from",
        "must be `Name <address>` or an address, e.g. `Manthan <no-reply@example.com>`",
    );
    f.require(
        email.reply_to.is_empty()
            || (!email.reply_to.chars().any(char::is_control)
                && mailbox_address(&email.reply_to).is_some()),
        "email.reply_to",
        "must be `Name <address>` or an address",
    );
    let name = email.product_name.trim();
    f.require(
        !name.is_empty() && name.chars().count() <= 60 && !name.chars().any(char::is_control),
        "email.product_name",
        "must be 1-60 characters without control characters",
    );
    f.require(
        is_hex_colour(&email.accent),
        "email.accent",
        "must be a colour like `#FF5B1F`",
    );
    let retry = &email.retry;
    f.require(
        (1..=10).contains(&retry.attempts),
        "email.retry.attempts",
        "must be between 1 and 10",
    );
    f.require(
        retry.max_backoff >= retry.initial_backoff,
        "email.retry.max_backoff",
        "must not be shorter than email.retry.initial_backoff",
    );
    let loopback = is_localhost(&smtp.host)
        || smtp
            .host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    f.require(
        smtp.tls != SmtpTls::None || smtp.host.is_empty() || loopback,
        "email.smtp.tls",
        "`none` is allowed only for a loopback email.smtp.host",
    );
    if email.mailer == MailerKind::Smtp {
        f.require(
            !email.from.is_empty(),
            "email.from",
            "is required for smtp: `Name <addr>`",
        );
        f.require(
            !smtp.host.is_empty(),
            "email.smtp.host",
            "is required for smtp",
        );
        f.require(smtp.port != 0, "email.smtp.port", "must not be 0");
        f.require(
            smtp.username.is_empty() || smtp.password.is_some(),
            "email.smtp.password",
            "is required when email.smtp.username is set",
        );
    }
}

fn check_telemetry(c: &Config, f: &mut Findings) {
    let t = &c.telemetry;
    check_url(&t.otlp.endpoint, "telemetry.otlp.endpoint", f);
    f.require(
        !t.service_name.is_empty(),
        "telemetry.service_name",
        "must not be empty",
    );
    if t.metrics.bind.is_empty() {
        return;
    }
    let key = "telemetry.metrics.bind";
    match t.metrics.bind.parse::<SocketAddr>() {
        Err(_) => f.error(key, "must be <ip>:<port>"),
        Ok(addr) => {
            f.require(
                addr.ip().is_loopback() || t.metrics.token.is_some(),
                key,
                "must be a loopback address unless telemetry.metrics.token is set",
            );
            f.require(
                addr.port() == 0 || c.server.bind != BindAddr::Tcp(addr),
                key,
                "must differ from server.bind",
            );
        }
    }
}

fn check_backends(c: &Config, f: &mut Findings) {
    let llama = &c.backends.llama_server;
    f.require(
        llama.host.is_loopback(),
        "backends.llama_server.host",
        "must be a loopback address",
    );
    f.require(
        llama.port_range.is_empty() || parse_port_range(&llama.port_range).is_some(),
        "backends.llama_server.port_range",
        "must be \"lo-hi\" with 1 <= lo <= hi <= 65535",
    );
    for name in &llama.env_passthrough {
        let upper = name.to_ascii_uppercase();
        let key = "backends.llama_server.env_passthrough";
        if !is_env_name(name) {
            // Perhaps `NAME=value`, so it is not repeated.
            f.error(key, "must hold only names of variables");
        } else if upper.starts_with("LLAMA_") || upper.starts_with("MANTHAN_") {
            f.error(
                key,
                format!("`{name}`: LLAMA_* and MANTHAN_* cannot be passed on"),
            );
        }
    }
}

/// Parses `backends.llama_server.port_range` (`"lo-hi"`, inclusive).
pub fn parse_port_range(text: &str) -> Option<(u16, u16)> {
    let (lo, hi) = text.split_once('-')?;
    let (lo, hi) = (lo.trim().parse().ok()?, hi.trim().parse().ok()?);
    (lo >= 1 && lo <= hi).then_some((lo, hi))
}

fn check_moderation(c: &Config, env: &BTreeMap<String, String>, f: &mut Findings) {
    let m = &c.abuse.moderation;
    check_url(&m.url, "abuse.moderation.url", f);
    if let Some(name) = &m.api_key_env {
        if !is_env_name(name) {
            f.error(
                "abuse.moderation.api_key_env",
                "must be the name of an environment variable",
            );
        } else if env.get(name).is_none_or(String::is_empty) {
            f.warn(
                "abuse.moderation.api_key_env",
                format!("environment variable {name} is not set"),
            );
        }
    }
}

fn is_env_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// `^[a-z0-9][a-z0-9._-]{0,63}$`
fn is_model_name(name: &str) -> bool {
    name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b".-_".contains(&b))
}

fn check_models(c: &Config, env: &BTreeMap<String, String>, f: &mut Findings) {
    let mut names = BTreeSet::new();
    for (index, model) in c.models.iter().enumerate() {
        let key = |field: &str| format!("models[{index}].{field}");
        check_model(model, env, &key, f);
        for (field, name) in std::iter::once(("name", &model.name))
            .chain(model.aliases.iter().map(|a| ("aliases", a)))
            .chain(model.lora_adapters.iter().map(|a| ("lora_adapters", a)))
        {
            if !is_model_name(name) {
                f.error(
                    key(field),
                    format!("`{name}` must match ^[a-z0-9][a-z0-9._-]{{0,63}}$"),
                );
            } else if crate::schema::RESERVED_MODEL_NAMES.contains(&name.as_str()) {
                f.error(
                    key(field),
                    format!("`{name}` is reserved (flags models.{name}.*)"),
                );
            } else if !names.insert(name.as_str()) {
                f.error(key(field), format!("`{name}` is already a model or alias"));
            }
        }
    }
}

fn check_model(
    m: &ModelConfig,
    env: &BTreeMap<String, String>,
    key: &impl Fn(&str) -> String,
    f: &mut Findings,
) {
    check_capabilities(m, key, f);
    check_model_files(m, key, f);
    check_upstream(m, env, key, f);
    let mut require = |ok: bool, field: &str, message: &str| f.require(ok, &key(field), message);
    for (field, value) in [
        ("ctx_size", m.ctx_size),
        ("parallel", m.parallel),
        ("max_output_tokens", m.max_output_tokens),
        ("max_context", m.max_context.unwrap_or(1)),
    ] {
        let ok = (1..=MAX_DB_INT).contains(&value);
        require(ok, field, "must be between 1 and 2147483647");
    }
    require(
        m.parallel <= m.ctx_size,
        "parallel",
        "must be at most ctx_size",
    );
    require(
        m.memory_estimate_mb.is_none_or(|mb| mb <= MAX_DB_INT),
        "memory_estimate_mb",
        "is too large",
    );
    require(
        m.idle_unload.as_millis() <= MAX_DB_MILLIS,
        "idle_unload",
        "is too long",
    );
    for (field, value) in [
        ("cache_type_k", &m.cache_type_k),
        ("cache_type_v", &m.cache_type_v),
    ] {
        let ok = value.as_ref().is_none_or(|v| {
            !v.is_empty() && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        });
        require(ok, field, "must be a type name such as q8_0");
    }
    let plain = |s: &str| s.chars().count() <= 100 && !s.chars().any(is_unprintable);
    require(
        m.display_name.as_deref().is_none_or(plain),
        "display_name",
        "must be at most 100 characters without control characters",
    );
    require(
        plain(&m.owned_by),
        "owned_by",
        "must be at most 100 characters without control characters",
    );
}

fn check_model_files(m: &ModelConfig, key: &impl Fn(&str) -> String, f: &mut Findings) {
    let mut require = |ok: bool, field: &str, message: &str| f.require(ok, &key(field), message);
    match m.backend {
        BackendKind::LlamaServer => {
            require(
                m.path.is_some(),
                "path",
                "is required for backend llama_server",
            );
        }
        BackendKind::OpenaiCompat => {
            require(
                m.url.is_some() || m.engine.is_some(),
                "url",
                "is required for backend openai_compat unless `engine` says how it is served",
            );
            let managed = matches!(m.engine, Some(ModelEngine::Vllm | ModelEngine::Sglang));
            require(
                m.path.is_none() || (managed && m.url.is_none()),
                "path",
                "is only for an engine started here: engine vllm or sglang, without url",
            );
        }
        BackendKind::Mock => {}
    }
    if m.backend != BackendKind::OpenaiCompat {
        require(
            m.engine.is_none() || m.engine == Some(ModelEngine::LlamaServer),
            "engine",
            "is only for backend openai_compat",
        );
        require(
            m.lora_adapters.is_empty(),
            "lora_adapters",
            "need an engine that serves adapters (backend openai_compat, engine vllm or sglang)",
        );
    }
    for (field, path) in [("path", &m.path), ("mmproj_path", &m.mmproj_path)] {
        let inside = path.as_ref().is_none_or(|p| {
            p.components().all(|c| matches!(c, Component::Normal(_)))
                && p.components().next().is_some()
        });
        require(
            inside,
            field,
            "must be relative to backends.models_dir and stay inside it",
        );
    }
    for (field, sum, file) in [
        ("sha256", &m.sha256, &m.path),
        ("mmproj_sha256", &m.mmproj_sha256, &m.mmproj_path),
    ] {
        if let Some(sum) = sum {
            let hex = sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit());
            require(hex, field, "must be 64 hex digits");
            require(file.is_some(), field, "needs the path of the file");
        }
    }
}

fn check_upstream(
    m: &ModelConfig,
    env: &BTreeMap<String, String>,
    key: &impl Fn(&str) -> String,
    f: &mut Findings,
) {
    if let Some(url) = &m.url
        && let Err(message) = parse_http_url(url.as_str())
    {
        f.error(key("url"), message);
    }
    if let Some(name) = &m.api_key_env {
        if !is_env_name(name) {
            f.error(
                key("api_key_env"),
                "must be the name of an environment variable",
            );
        } else if m.backend != BackendKind::OpenaiCompat {
            f.error(key("api_key_env"), "is only for backend openai_compat");
        } else if env.get(name).is_none_or(String::is_empty) {
            f.warn(
                key("api_key_env"),
                format!("environment variable {name} is not set"),
            );
        }
    }
}

fn check_capabilities(m: &ModelConfig, key: &impl Fn(&str) -> String, f: &mut Findings) {
    let has = |name: &str| m.capabilities.iter().any(|c| c == name);
    for c in &m.capabilities {
        if !CAPABILITIES.contains(&c.as_str()) {
            f.error(key("capabilities"), format!("unknown capability `{c}`"));
        }
    }
    f.require(
        !m.capabilities.is_empty(),
        &key("capabilities"),
        "must not be empty",
    );
    let embeds = has("embeddings");
    f.require(
        !embeds || !(has("chat") || has("completions")),
        &key("capabilities"),
        "`embeddings` cannot be combined with `chat` or `completions`",
    );
    f.require(
        !has("rerank") || m.capabilities.len() == 1,
        &key("capabilities"),
        "`rerank` cannot be combined with another capability",
    );
    f.require(
        !has("transcription") || m.capabilities.len() == 1,
        &key("capabilities"),
        "`transcription` cannot be combined with another capability",
    );
    if has("rerank") {
        f.require(
            matches!(m.pooling, None | Some(crate::schema::Pooling::Rank)),
            &key("pooling"),
            "must be `rank` or unset for a rerank model",
        );
        return;
    }
    if embeds {
        f.require(
            m.pooling.is_some() || m.backend != BackendKind::LlamaServer,
            &key("pooling"),
            "is required for an embedding model",
        );
    } else {
        f.require(
            m.pooling.is_none(),
            &key("pooling"),
            "is only for embedding models",
        );
    }
}

/// Every fallback names another model or alias of the config.
fn check_fallbacks(c: &Config, f: &mut Findings) {
    let known: BTreeSet<&str> = c
        .models
        .iter()
        .flat_map(|m| std::iter::once(&m.name).chain(&m.aliases))
        .map(String::as_str)
        .collect();
    for (index, model) in c.models.iter().enumerate() {
        let key = format!("models[{index}].fallbacks");
        let own: BTreeSet<&str> = std::iter::once(&model.name)
            .chain(&model.aliases)
            .map(String::as_str)
            .collect();
        for name in &model.fallbacks {
            if own.contains(name.as_str()) {
                f.error(&key, format!("`{name}` is this model itself"));
            } else if !known.contains(name.as_str()) {
                f.error(
                    &key,
                    format!("`{name}` is not a model or alias of this config"),
                );
            }
        }
        if model.fallbacks.len() > 8 {
            f.error(&key, "may list at most 8 models");
        }
    }
}

/// `cluster.workers.allowed_base_urls`: each a valid pattern.
fn check_workers(c: &Config, f: &mut Findings) {
    for (index, entry) in c.cluster.workers.allowed_base_urls.iter().enumerate() {
        if crate::urls::BaseUrlPattern::parse(entry).is_none() {
            f.error(
                format!("cluster.workers.allowed_base_urls[{index}]"),
                "must be http(s)://host[:port][/path], the host may start with `*.`",
            );
        }
    }
    let tokens = c.cluster.workers.token_list();
    if tokens.iter().any(|t| t.len() < 32) {
        f.error(
            "cluster.workers.tokens",
            "each token must be at least 32 characters",
        );
    }
}

/// `server.internal_hosts`: plain host names or IP addresses, without a port or a wildcard.
fn check_internal_hosts(c: &Config, f: &mut Findings) {
    for (index, host) in c.server.internal_hosts.iter().enumerate() {
        if !is_plain_host(host) {
            f.error(
                format!("server.internal_hosts[{index}]"),
                "must be a host name or an IP address, without scheme, port or `*`",
            );
        }
    }
}

/// `name`, `a.b-c.d`, `10.0.0.1` or `::1`: what a `Host` header holds without its port.
fn is_plain_host(host: &str) -> bool {
    if host.parse::<std::net::IpAddr>().is_ok() {
        return true;
    }
    let labels_ok = host.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    });
    !host.is_empty() && host.len() <= 253 && labels_ok
}

/// Control characters and bidi controls.
fn is_unprintable(c: char) -> bool {
    c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// A `catalog.hf.download_hosts` entry: a lowercase host name, or `*.` and one.
#[must_use]
pub fn is_host_pattern(pattern: &str) -> bool {
    let host = pattern.strip_prefix("*.").unwrap_or(pattern);
    !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

fn check_catalog(c: &Config, f: &mut Findings) {
    let cat = &c.catalog;
    let url = &cat.hf.base_url;
    let plain = url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && matches!(url.path(), "" | "/");
    if url.scheme() != "https" || url.host_str().is_none() || !plain {
        f.error(
            "catalog.hf.base_url",
            "must be an https URL without path, query or user info",
        );
    }
    if !cat.hf.download_hosts.iter().all(|h| is_host_pattern(h)) {
        f.error(
            "catalog.hf.download_hosts",
            "must hold lowercase host names, optionally starting with `*.`",
        );
    }
    if cat.max_redirects > 10 {
        f.error("catalog.max_redirects", "must be at most 10");
    }
    if !(1..=4).contains(&cat.max_concurrent_downloads) {
        f.error("catalog.max_concurrent_downloads", "must be 1 to 4");
    }
    if cat.job_lease < Duration::from_secs(3) {
        f.error("catalog.job_lease", "must be at least 3s");
    }
    for (key, value) in [
        ("catalog.api_timeout", cat.api_timeout),
        ("catalog.connect_timeout", cat.connect_timeout),
        ("catalog.read_timeout", cat.read_timeout),
        ("catalog.job_lease", cat.job_lease),
    ] {
        if value.is_zero() || value > Duration::from_hours(1) {
            f.error(key, "must be between 1ms and 1h");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    /// Windows: `unix:<path>` is a config error, not a failure at bind time.
    #[test]
    fn unix_binds_need_unix_sockets() {
        let unix = BindAddr::Unix(PathBuf::from("run/m.sock"));
        let tcp = BindAddr::Tcp("127.0.0.1:8080".parse().unwrap());
        let errors = |bind: &BindAddr, supported| {
            let mut f = Findings::default();
            check_bind_supported(bind, supported, &mut f);
            f.errors
        };
        assert_eq!(errors(&unix, true), []);
        assert_eq!(errors(&tcp, false), []);
        let refused = errors(&unix, false);
        assert_eq!(refused.len(), 1);
        assert_eq!(refused[0].0, "server.bind");
        assert!(refused[0].1.contains("Unix sockets"), "{}", refused[0].1);
    }
}
