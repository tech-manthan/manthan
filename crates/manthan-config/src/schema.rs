//! The typed config tree, with the defaults of `docs/specs/config.md` (the key reference, so
//! fields are not documented twice here). Defaults are the only place hosts and ports appear.

#![allow(missing_docs)]

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::time::Duration;

use ipnet::IpNet;
use manthan_protocol::manthan::admin::{BackendKind, LoadMode};
use manthan_protocol::manthan::signin::{ProviderKind, ProviderPreset};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::Secret;

/// The merged configuration. `flags` is the raw `[flags]` table, interpreted by `manthan-flags`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub server: ServerConfig,
    pub exposure: ExposureConfig,
    pub ui: UiConfig,
    pub database: DatabaseConfig,
    pub data: DataConfig,
    pub auth: AuthConfig,
    pub email: EmailConfig,
    pub backends: BackendsConfig,
    pub models: Vec<ModelConfig>,
    pub files: FilesConfig,
    pub images: ImagesConfig,
    pub chat: ChatConfig,
    pub web_search: WebSearchConfig,
    pub catalog: CatalogConfig,
    pub telemetry: TelemetryConfig,
    pub secrets: SecretsConfig,
    pub cluster: ClusterConfig,
    pub abuse: AbuseConfig,
    pub flags: BTreeMap<String, serde_json::Value>,
}

/// `[cluster]`: several replicas on one Postgres and one Valkey.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ClusterConfig {
    pub mode: ClusterMode,
    /// Empty = a random id per process.
    pub node_id: String,
    pub valkey_url: Option<Secret<String>>,
    pub valkey_url_file: Option<PathBuf>,
    /// Put before every Valkey key and channel, so several installations can share one Valkey.
    pub key_prefix: String,
    /// What the shared rate limits do while Valkey cannot be reached.
    pub rate_limit_unavailable: FailMode,
    #[serde(with = "crate::duration")]
    pub valkey_timeout: Duration,
    #[serde(with = "crate::duration")]
    pub leader_lease: Duration,
    #[serde(with = "crate::duration")]
    pub job_interval: Duration,
    #[serde(with = "crate::duration")]
    pub flags_poll_interval: Duration,
    /// How long a request's place in the shared concurrency counts lasts without renewal (it is
    /// renewed every third of it while the request runs): the longest the streams of a replica
    /// that died still count.
    #[serde(with = "crate::duration")]
    pub stream_slot_lease: Duration,
    /// `[cluster.workers]`: inference workers that register themselves.
    pub workers: WorkersConfig,
}

impl Default for ClusterConfig {
    fn default() -> Self {
        Self {
            mode: ClusterMode::Single,
            node_id: String::new(),
            valkey_url: None,
            valkey_url_file: None,
            key_prefix: "manthan:".to_owned(),
            rate_limit_unavailable: FailMode::Closed,
            valkey_timeout: Duration::from_secs(2),
            leader_lease: Duration::from_secs(30),
            job_interval: Duration::from_mins(5),
            flags_poll_interval: Duration::from_secs(2),
            stream_slot_lease: Duration::from_secs(60),
            workers: WorkersConfig::default(),
        }
    }
}

impl ClusterConfig {
    /// `cluster.mode = "cluster"`.
    #[must_use]
    pub fn is_cluster(&self) -> bool {
        self.mode == ClusterMode::Cluster
    }
}

/// `cluster.mode`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClusterMode {
    #[default]
    Single,
    Cluster,
}

/// `cluster.rate_limit_unavailable`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailMode {
    /// Refuse (429 with a short retry) while the shared store is down.
    #[default]
    Closed,
    /// Let requests through while the shared store is down.
    Open,
}

/// `[cluster.workers]`: who may register as an inference worker, and where the server may reach
/// one.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WorkersConfig {
    /// Worker tokens, separated by commas or spaces; one per worker. Secret.
    pub tokens: Option<Secret<String>>,
    /// A file holding `tokens`.
    pub tokens_file: Option<PathBuf>,
    /// The bearer key the server sends to worker engines (vLLM `--api-key`, SGLang `--api-key`).
    /// Secret. Unset = no key.
    pub engine_key: Option<Secret<String>>,
    /// A file holding `engine_key`.
    pub engine_key_file: Option<PathBuf>,
    /// Base URLs a worker may announce: `scheme://host:port` with an optional path prefix; the
    /// host may start with `*.` for any name under a domain. Empty = no worker may register.
    pub allowed_base_urls: Vec<String>,
    /// Client networks that may call `/internal/workers/*`. Empty = any (the token decides).
    pub allowed_networks: Vec<IpNet>,
}

impl WorkersConfig {
    /// The configured tokens, in order, without empty entries.
    #[must_use]
    pub fn token_list(&self) -> Vec<String> {
        self.tokens.as_ref().map_or_else(Vec::new, |t| {
            t.expose()
                .split(|c: char| c == ',' || c.is_whitespace())
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        })
    }
}

/// `[secrets]`: keys that protect stored secrets.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SecretsConfig {
    /// One or more base64 keys of 32 bytes, separated by commas or spaces. The first seals; the
    /// others still open what they sealed (rotation).
    pub sealing_key: Option<Secret<String>>,
    pub sealing_key_file: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ServerConfig {
    pub bind: BindAddr,
    /// Secret the proxy sends as `x-manthan-proxy-secret`.
    pub proxy_secret_file: Option<PathBuf>,
    /// Believe forwarding headers from a loopback peer in `trusted_proxies` without the proxy
    /// secret, for tunnel clients that cannot send it. Any local process can then
    /// set its client IP; a Unix-socket bind is the safer choice.
    pub trust_loopback_proxy: bool,
    #[serde(with = "crate::duration")]
    pub shutdown_grace: Duration,
    pub trusted_proxies: Vec<IpNet>,
    pub client_ip_header: ClientIpHeader,
    #[serde(with = "crate::duration")]
    pub header_read_timeout: Duration,
    #[serde(with = "crate::duration")]
    pub body_read_timeout: Duration,
    pub max_connections: u32,
    pub http2_max_concurrent_streams: u32,
    pub http2: bool,
    /// Extra `Host` names the listener answers besides the public URL's host and loopback, e.g.
    /// the pod or service name that probes and in-cluster workers call. Empty = none.
    pub internal_hosts: Vec<String>,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind: BindAddr::Tcp(SocketAddr::from((Ipv4Addr::LOCALHOST, 8080))),
            proxy_secret_file: None,
            trust_loopback_proxy: false,
            shutdown_grace: Duration::from_secs(30),
            trusted_proxies: vec![
                IpNet::from(IpAddr::from(Ipv4Addr::LOCALHOST)),
                IpNet::from(IpAddr::from(std::net::Ipv6Addr::LOCALHOST)),
            ],
            client_ip_header: ClientIpHeader::Auto,
            header_read_timeout: Duration::from_secs(10),
            body_read_timeout: Duration::from_secs(60),
            max_connections: 512,
            http2_max_concurrent_streams: 32,
            http2: true,
            internal_hosts: Vec::new(),
        }
    }
}

/// `server.bind`: a socket address, or `unix:<path>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum BindAddr {
    Tcp(SocketAddr),
    Unix(PathBuf),
}

impl TryFrom<String> for BindAddr {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        match text.strip_prefix("unix:") {
            Some(path) if !path.is_empty() => Ok(Self::Unix(PathBuf::from(path))),
            _ => text
                .parse()
                .map(Self::Tcp)
                .map_err(|_| "must be `<ip>:<port>` or `unix:<path>`".to_owned()),
        }
    }
}

impl From<BindAddr> for String {
    fn from(bind: BindAddr) -> Self {
        match bind {
            BindAddr::Tcp(addr) => addr.to_string(),
            BindAddr::Unix(path) => format!("unix:{}", path.display()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ClientIpHeader {
    Auto,
    None,
    XForwardedFor,
    CfConnectingIp,
}

/// `public_url` and `extra_origins` stay text here: an empty string is allowed and the loader reports
/// every URL problem together.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ExposureConfig {
    pub provider: ExposureProvider,
    pub public_url: String,
    pub extra_origins: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExposureProvider {
    #[default]
    None,
    TailscaleFunnel,
    CloudflareTunnel,
    ReverseProxy,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UiConfig {
    pub base_path: String,
    /// Where the web chat is mounted (flag `features.web_chat_ui`).
    pub chat_base_path: String,
    pub dev_proxy: String,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            base_path: "/ui".to_owned(),
            chat_base_path: "/chat".to_owned(),
            dev_proxy: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DatabaseConfig {
    pub url: Secret<String>,
    pub url_file: Option<PathBuf>,
    pub max_connections: u32,
    pub min_connections: u32,
    #[serde(with = "crate::duration")]
    pub acquire_timeout: Duration,
    /// Zero = never closed for being idle.
    #[serde(with = "crate::duration")]
    pub idle_timeout: Duration,
    /// Zero = never closed for being old.
    #[serde(with = "crate::duration")]
    pub max_lifetime: Duration,
    #[serde(with = "crate::duration")]
    pub sqlite_busy_timeout: Duration,
    pub auto_migrate: bool,
}

impl Default for DatabaseConfig {
    fn default() -> Self {
        Self {
            url: Secret::new("sqlite://data/manthan.db?mode=rwc".to_owned()),
            url_file: None,
            max_connections: 8,
            min_connections: 0,
            acquire_timeout: Duration::from_secs(5),
            idle_timeout: Duration::from_mins(10),
            max_lifetime: Duration::from_mins(30),
            sqlite_busy_timeout: Duration::from_secs(5),
            auto_migrate: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DataConfig {
    pub dir: PathBuf,
}

impl Default for DataConfig {
    fn default() -> Self {
        Self {
            dir: PathBuf::from("data"),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AuthConfig {
    pub jwt: JwtConfig,
    pub password: PasswordConfig,
    pub turnstile: TurnstileConfig,
    pub device_flow: DeviceFlowConfig,
    /// `[auth.identity_providers.<slug>]`: sign-in providers defined in config (read-only in the
    /// admin API except `enabled`).
    pub identity_providers: BTreeMap<String, IdentityProviderConfig>,
}

/// One `[auth.identity_providers.<slug>]` table. Every field has a default so that the loader
/// can check each key on its own; `kind` is required by validation.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct IdentityProviderConfig {
    pub kind: Option<ProviderKind>,
    pub preset: Option<ProviderPreset>,
    /// Button text; default: the preset's name or the slug.
    pub display_name: String,
    /// Only when the row is first created; afterwards an admin switches it.
    pub enabled: bool,
    pub jit_provisioning: bool,
    /// Protocol settings (`docs/specs/server-v1.md` § Provider settings).
    pub settings: serde_json::Map<String, serde_json::Value>,
    pub client_secret: Option<Secret<String>>,
    pub client_secret_file: Option<PathBuf>,
    pub bind_password: Option<Secret<String>>,
    pub bind_password_file: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct JwtConfig {
    /// `None` = `{data.dir}/jwt-ed25519.pem`, generated when missing.
    pub key_file: Option<PathBuf>,
    pub previous_key_files: Vec<PathBuf>,
    pub audience: String,
    #[serde(with = "crate::duration")]
    pub leeway: Duration,
}

impl Default for JwtConfig {
    fn default() -> Self {
        Self {
            key_file: None,
            previous_key_files: Vec::new(),
            audience: "manthan".to_owned(),
            leeway: Duration::from_secs(30),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PasswordConfig {
    pub argon2_m_kib: u32,
    pub argon2_t: u32,
    pub argon2_p: u32,
    pub max_concurrent_hashes: u32,
    #[serde(with = "crate::duration")]
    pub hash_queue_timeout: Duration,
}

impl Default for PasswordConfig {
    fn default() -> Self {
        Self {
            argon2_m_kib: 19_456,
            argon2_t: 2,
            argon2_p: 1,
            max_concurrent_hashes: 4,
            hash_queue_timeout: Duration::from_secs(5),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TurnstileConfig {
    pub site_key: String,
    pub secret: Option<Secret<String>>,
    pub secret_file: Option<PathBuf>,
    /// Origin of the provider's widget script and frame, added to the SPA CSP when a captcha is
    /// configured.
    pub script_origin: String,
}

/// Cloudflare's origin for the Turnstile widget (`api.js` and its iframe).
pub const TURNSTILE_SCRIPT_ORIGIN: &str = "https://challenges.cloudflare.com";

impl Default for TurnstileConfig {
    fn default() -> Self {
        Self {
            site_key: String::new(),
            secret: None,
            secret_file: None,
            script_origin: TURNSTILE_SCRIPT_ORIGIN.to_owned(),
        }
    }
}

impl TurnstileConfig {
    /// A site key and a secret are both set, so the widget can be shown and checked.
    #[must_use]
    pub fn configured(&self) -> bool {
        !self.site_key.is_empty() && self.secret.as_ref().is_some_and(|s| !s.expose().is_empty())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DeviceFlowConfig {
    pub client_ids: Vec<String>,
}

impl Default for DeviceFlowConfig {
    fn default() -> Self {
        Self {
            client_ids: vec!["manthan-cli".to_owned()],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EmailConfig {
    pub mailer: MailerKind,
    pub from: String,
    pub reply_to: String,
    pub product_name: String,
    pub accent: String,
    #[serde(with = "crate::duration")]
    pub send_timeout: Duration,
    pub retry: EmailRetryConfig,
    pub smtp: SmtpConfig,
}

impl Default for EmailConfig {
    fn default() -> Self {
        Self {
            mailer: MailerKind::default(),
            from: String::new(),
            reply_to: String::new(),
            product_name: "Manthan".to_owned(),
            accent: "#FF5B1F".to_owned(),
            send_timeout: Duration::from_mins(1),
            retry: EmailRetryConfig::default(),
            smtp: SmtpConfig::default(),
        }
    }
}

/// `[email.retry]`: transient failures (no connection, timeouts, 4xx answers) are tried again.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EmailRetryConfig {
    pub attempts: u32,
    #[serde(with = "crate::duration")]
    pub initial_backoff: Duration,
    #[serde(with = "crate::duration")]
    pub max_backoff: Duration,
}

impl Default for EmailRetryConfig {
    fn default() -> Self {
        Self {
            attempts: 4,
            initial_backoff: Duration::from_secs(5),
            max_backoff: Duration::from_mins(2),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MailerKind {
    #[default]
    Log,
    Smtp,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SmtpConfig {
    pub host: String,
    pub port: u16,
    pub tls: SmtpTls,
    pub username: String,
    pub password: Option<Secret<String>>,
    pub password_file: Option<PathBuf>,
    #[serde(with = "crate::duration")]
    pub timeout: Duration,
}

impl Default for SmtpConfig {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: 587,
            tls: SmtpTls::Starttls,
            username: String::new(),
            password: None,
            password_file: None,
            timeout: Duration::from_secs(10),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SmtpTls {
    Starttls,
    Tls,
    None,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BackendsConfig {
    pub models_dir: PathBuf,
    pub llama_server: LlamaServerConfig,
    pub whisper: WhisperConfig,
    pub vllm: Box<GpuEngineConfig>,
    pub sglang: Box<GpuEngineConfig>,
    pub verify_checksums: VerifyChecksums,
}

impl Default for BackendsConfig {
    fn default() -> Self {
        Self {
            models_dir: PathBuf::from("models"),
            llama_server: LlamaServerConfig::default(),
            whisper: WhisperConfig::default(),
            vllm: Box::new(GpuEngineConfig::vllm()),
            sglang: Box::new(GpuEngineConfig::sglang()),
            verify_checksums: VerifyChecksums::Load,
        }
    }
}

/// `[backends.vllm]` and `[backends.sglang]`: a GPU engine started on this machine for models
/// with `backend = "openai_compat"`, `engine = "vllm"` or `"sglang"`, a `path` and no `url`.
/// Host, port range, health interval and restart backoff are those of `llama_server`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GpuEngineConfig {
    /// The program, found on `PATH` when it is a bare name.
    pub binary: PathBuf,
    /// Arguments before the server's own (`serve` for vLLM, `-m sglang.launch_server`).
    pub launcher_args: Vec<String>,
    /// Loading weights onto a GPU can take minutes.
    #[serde(with = "crate::duration")]
    pub startup_timeout: Duration,
    pub extra_args: Vec<String>,
    /// Variables passed to the engine (`CUDA_VISIBLE_DEVICES`, `HF_HOME`, ...).
    pub env_passthrough: Vec<String>,
}

impl GpuEngineConfig {
    fn vllm() -> Self {
        Self {
            binary: PathBuf::from("vllm"),
            launcher_args: vec!["serve".to_owned()],
            startup_timeout: Duration::from_mins(15),
            extra_args: Vec::new(),
            env_passthrough: Vec::new(),
        }
    }

    fn sglang() -> Self {
        Self {
            binary: PathBuf::from("python3"),
            launcher_args: vec!["-m".to_owned(), "sglang.launch_server".to_owned()],
            ..Self::vllm()
        }
    }
}

impl Default for GpuEngineConfig {
    fn default() -> Self {
        Self::vllm()
    }
}

/// `[backends.whisper]`: the whisper.cpp `whisper-server` sidecar that serves models with the
/// `transcription` capability. Host, port range and restart backoff are those of `llama_server`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WhisperConfig {
    pub binary: PathBuf,
    #[serde(with = "crate::duration")]
    pub startup_timeout: Duration,
    /// 0 = whisper-server's own default.
    pub threads: u32,
    /// Let whisper-server convert other audio formats with ffmpeg (`--convert`).
    pub convert: bool,
    pub ffmpeg: PathBuf,
    pub extra_args: Vec<String>,
}

impl Default for WhisperConfig {
    fn default() -> Self {
        Self {
            binary: PathBuf::from("whisper-server"),
            startup_timeout: Duration::from_secs(60),
            threads: 0,
            convert: false,
            ffmpeg: PathBuf::from("ffmpeg"),
            extra_args: Vec::new(),
        }
    }
}

/// `[files]`: where uploads of the Files API keep their bytes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FilesConfig {
    pub store: FileStoreKind,
    /// Empty = `{data.dir}/files`.
    pub dir: PathBuf,
    pub s3: S3Config,
}

/// `[files.s3]`: an S3-compatible bucket (AWS S3, Cloudflare R2, Backblaze B2, MinIO, Garage).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct S3Config {
    pub bucket: String,
    pub region: String,
    /// Empty = AWS (`https://s3.<region>.amazonaws.com`).
    pub endpoint: String,
    /// `https://endpoint/bucket/key` instead of `https://bucket.endpoint/key`.
    pub path_style: bool,
    /// Put before every object key, e.g. `manthan/`.
    pub prefix: String,
    /// Empty = `AWS_ACCESS_KEY_ID` from the environment.
    pub access_key_id: String,
    pub secret_access_key: Option<Secret<String>>,
    pub secret_access_key_file: Option<PathBuf>,
    #[serde(with = "crate::duration")]
    pub timeout: Duration,
}

impl Default for S3Config {
    fn default() -> Self {
        Self {
            bucket: String::new(),
            region: "us-east-1".to_owned(),
            endpoint: String::new(),
            path_style: false,
            prefix: String::new(),
            access_key_id: String::new(),
            secret_access_key: None,
            secret_access_key_file: None,
            timeout: Duration::from_secs(60),
        }
    }
}

impl FilesConfig {
    /// The directory of the local store.
    #[must_use]
    pub fn local_dir(&self, data_dir: &std::path::Path) -> PathBuf {
        if self.dir.as_os_str().is_empty() {
            data_dir.join("files")
        } else {
            self.dir.clone()
        }
    }
}

/// `[images]`: fetching http(s) image URLs of chat requests (flag `features.vision_remote_urls`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ImagesConfig {
    /// Private or local networks the server may still fetch images from (a LAN image host).
    /// Empty = public addresses only.
    pub fetch_allowed_networks: Vec<IpNet>,
    /// Whole fetch, redirects included.
    #[serde(with = "crate::duration")]
    pub fetch_timeout: Duration,
    /// Redirects followed; each target is checked again.
    pub fetch_max_redirects: u32,
}

impl Default for ImagesConfig {
    fn default() -> Self {
        Self {
            fetch_allowed_networks: Vec::new(),
            fetch_timeout: Duration::from_secs(10),
            fetch_max_redirects: 3,
        }
    }
}

/// `[chat]`: the web chat's server-side tools.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ChatConfig {
    /// Private or local networks the fetch page tool may still read (a LAN wiki). Empty =
    /// public addresses only.
    pub fetch_allowed_networks: Vec<IpNet>,
    /// Whole fetch of one page, redirects and robots.txt included.
    #[serde(with = "crate::duration")]
    pub fetch_timeout: Duration,
    /// Largest page read, in bytes; the rest is cut off.
    pub fetch_max_bytes: u64,
    /// Redirects followed; each target is checked again.
    pub fetch_max_redirects: u32,
    /// `[chat.run_code]`: the sandbox of the `run_code` tool.
    pub run_code: RunCodeConfig,
    /// `[chat.mcp]`: limits of MCP connectors.
    pub mcp: McpConfig,
}

impl Default for ChatConfig {
    fn default() -> Self {
        Self {
            fetch_allowed_networks: Vec::new(),
            fetch_timeout: Duration::from_secs(10),
            fetch_max_bytes: 2 * 1024 * 1024,
            fetch_max_redirects: 3,
            run_code: RunCodeConfig::default(),
            mcp: McpConfig::default(),
        }
    }
}

/// `[chat.run_code]`: every run is a throwaway container started with the container command
/// line, never code inside the server process.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RunCodeConfig {
    /// The container command: `docker` or `podman`, a name on `PATH` or a full path.
    pub container_cli: String,
    /// The runner image (built from `deploy/docker/sandbox`).
    pub image: String,
    /// OCI runtime passed as `--runtime`, e.g. `runsc` for gVisor. Empty = the engine's default.
    pub runtime: String,
    /// Wall-clock time of one run; the container is killed and removed after it.
    #[serde(with = "crate::duration")]
    pub timeout: Duration,
    /// Memory of one run, MiB (swap is not added).
    pub memory_mb: u32,
    /// CPUs of one run (`--cpus`).
    pub cpus: f64,
    /// Processes and threads of one run (`--pids-limit`).
    pub pids_limit: u32,
    /// Size of the writable work directory (a tmpfs), MiB.
    pub work_mb: u32,
    /// Largest program text, bytes.
    pub max_code_bytes: u64,
    /// Input files the model may pass.
    pub max_input_files: u32,
    /// Total size of the input files and the program, bytes.
    pub max_input_bytes: u64,
    /// Bytes of stdout and of stderr kept, each.
    pub max_output_bytes: u64,
    /// Files returned from the output directory.
    pub max_files: u32,
    /// Largest returned file, bytes; bigger files are listed but not returned.
    pub max_file_bytes: u64,
    /// Runs at once on this server.
    pub max_concurrent: u32,
    /// Runs at once per person.
    pub max_concurrent_per_user: u32,
}

impl Default for RunCodeConfig {
    fn default() -> Self {
        Self {
            container_cli: "docker".to_owned(),
            image: "manthan-sandbox:latest".to_owned(),
            runtime: String::new(),
            timeout: Duration::from_secs(20),
            memory_mb: 256,
            cpus: 1.0,
            pids_limit: 64,
            work_mb: 64,
            max_code_bytes: 100 * 1024,
            max_input_files: 10,
            max_input_bytes: 1024 * 1024,
            max_output_bytes: 64 * 1024,
            max_files: 5,
            max_file_bytes: 512 * 1024,
            max_concurrent: 4,
            max_concurrent_per_user: 1,
        }
    }
}

/// `[chat.mcp]`: how the server talks to the MCP connectors an admin registered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct McpConfig {
    /// Private or local networks connectors may still be reached on (a server on the LAN).
    /// Empty = public addresses only, the same guard as the fetch page tool.
    pub allowed_networks: Vec<IpNet>,
    /// One request to a connector (connect, send, read the answer).
    #[serde(with = "crate::duration")]
    pub timeout: Duration,
    /// Largest answer read from a connector, bytes.
    pub max_response_bytes: u64,
    /// Connector tools offered to the model in one chat, at most.
    pub max_tools: u32,
    /// How long the chat waits for the person to allow or deny a tool call; then it is denied.
    #[serde(with = "crate::duration")]
    pub approval_timeout: Duration,
    /// Text the model gets from one tool call, at most this many characters.
    pub max_result_chars: u32,
}

impl Default for McpConfig {
    fn default() -> Self {
        Self {
            allowed_networks: Vec::new(),
            timeout: Duration::from_secs(20),
            max_response_bytes: 1024 * 1024,
            max_tools: 32,
            approval_timeout: Duration::from_secs(300),
            max_result_chars: 20_000,
        }
    }
}

/// `[abuse]`: infrastructure of the abuse controls (the switches are flags `abuse.*`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AbuseConfig {
    pub moderation: ModerationConfig,
}

/// `[abuse.moderation]`: an OpenAI-compatible `/v1/moderations` endpoint that checks prompts while
/// flag `abuse.moderation.enabled` is on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModerationConfig {
    /// Full URL of the endpoint, e.g. `http://127.0.0.1:8090/v1/moderations`. Empty = not set up.
    pub url: String,
    /// Name of the environment variable holding the endpoint's API key, sent as a bearer token.
    pub api_key_env: Option<String>,
    /// Sent as `model`; empty = left out.
    pub model: String,
    /// One check.
    #[serde(with = "crate::duration")]
    pub timeout: Duration,
}

impl Default for ModerationConfig {
    fn default() -> Self {
        Self {
            url: String::new(),
            api_key_env: None,
            model: String::new(),
            timeout: Duration::from_secs(3),
        }
    }
}

/// `[web_search]`: where searches go (flag `web_search.provider` picks the provider).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WebSearchConfig {
    pub searxng: SearxngConfig,
}

/// `[web_search.searxng]`: a self-hosted SearXNG.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SearxngConfig {
    /// Base URL of the SearXNG instance, e.g. `http://127.0.0.1:8888`. Empty = not set up.
    pub base_url: String,
    /// One search.
    #[serde(with = "crate::duration")]
    pub timeout: Duration,
}

impl Default for SearxngConfig {
    fn default() -> Self {
        Self {
            base_url: String::new(),
            timeout: Duration::from_secs(8),
        }
    }
}

/// `files.store`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileStoreKind {
    #[default]
    Local,
    S3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerifyChecksums {
    Startup,
    Load,
    Off,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LlamaServerConfig {
    pub binary: PathBuf,
    /// Must be loopback (validated by the config loader, enforced again by the backends).
    pub host: IpAddr,
    /// `"lo-hi"`; empty = ask the OS for a free port per sidecar.
    pub port_range: String,
    #[serde(with = "crate::duration")]
    pub startup_timeout: Duration,
    #[serde(with = "crate::duration")]
    pub health_interval: Duration,
    #[serde(with = "crate::duration")]
    pub restart_backoff_max: Duration,
    pub extra_args: Vec<String>,
    pub env_passthrough: Vec<String>,
}

impl Default for LlamaServerConfig {
    fn default() -> Self {
        Self {
            binary: PathBuf::from("llama-server"),
            host: IpAddr::from(Ipv4Addr::LOCALHOST),
            port_range: String::new(),
            startup_timeout: Duration::from_secs(180),
            health_interval: Duration::from_secs(5),
            restart_backoff_max: Duration::from_secs(60),
            extra_args: Vec::new(),
            env_passthrough: Vec::new(),
        }
    }
}

/// One `[[models]]` entry. `None` means "use the documented default", which may depend on other
/// fields (`max_context` = `ctx_size`, `display_name` = `name`, ...).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelConfig {
    pub name: String,
    #[serde(default)]
    pub display_name: Option<String>,
    pub backend: BackendKind,
    #[serde(default = "default_capabilities")]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub path: Option<PathBuf>,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub mmproj_path: Option<PathBuf>,
    #[serde(default)]
    pub mmproj_sha256: Option<String>,
    #[serde(default)]
    pub url: Option<Url>,
    #[serde(default)]
    pub api_key_env: Option<String>,
    #[serde(default = "default_ctx_size")]
    pub ctx_size: u32,
    #[serde(default = "default_parallel")]
    pub parallel: u32,
    #[serde(default)]
    pub max_context: Option<u32>,
    #[serde(default = "default_max_output_tokens")]
    pub max_output_tokens: u32,
    #[serde(default)]
    pub gpu_layers: GpuLayers,
    #[serde(default)]
    pub cache_type_k: Option<String>,
    #[serde(default)]
    pub cache_type_v: Option<String>,
    #[serde(default = "default_true")]
    pub jinja: bool,
    #[serde(default)]
    pub pooling: Option<Pooling>,
    #[serde(default)]
    pub extra_args: Vec<String>,
    #[serde(default = "default_load_mode")]
    pub load_mode: LoadMode,
    #[serde(default = "default_idle_unload", with = "crate::duration")]
    pub idle_unload: Duration,
    #[serde(default)]
    pub memory_estimate_mb: Option<u32>,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default = "default_allowed_plans")]
    pub allowed_plans: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_owned_by")]
    pub owned_by: String,
    /// The engine behind an `openai_compat` model: what it supports (constrained output, LoRA,
    /// load reports) and, without `url`, how it is reached (`path` set: started here; else
    /// registered workers).
    #[serde(default)]
    pub engine: Option<ModelEngine>,
    /// How the model writes tool calls as text, for `api.tool_call_normalisation`.
    #[serde(default)]
    pub tool_call_format: Option<ToolCallFormat>,
    /// Models or aliases tried in order when this one cannot serve (`routing.fallbacks.enabled`).
    #[serde(default)]
    pub fallbacks: Vec<String>,
    /// LoRA adapters the engine serves on top of this model, each a model name of its own
    /// (`routing.lora_adapters`).
    #[serde(default)]
    pub lora_adapters: Vec<String>,
}

/// The engine behind a model (`models[].engine`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelEngine {
    /// llama.cpp `llama-server` (JSON-schema grammars).
    LlamaServer,
    /// vLLM (guided decoding, LoRA, `/metrics`).
    Vllm,
    /// SGLang (constrained decoding, LoRA).
    Sglang,
    /// Any other OpenAI-compatible server: nothing beyond the OpenAI API is assumed.
    Openai,
}

impl ModelEngine {
    /// The config spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LlamaServer => "llama_server",
            Self::Vllm => "vllm",
            Self::Sglang => "sglang",
            Self::Openai => "openai",
        }
    }
}

/// How a model writes tool calls when its server does not parse them (`models[].tool_call_format`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolCallFormat {
    /// Try every format below.
    Auto,
    /// `<tool_call>{"name": …, "arguments": …}</tool_call>` (Hermes, Qwen 2.5, Qwen 3).
    Hermes,
    /// Hermes, or Qwen3-Coder's `<function=name><parameter=p>…</parameter></function>`.
    Qwen,
    /// Llama 3.1–3.3: `<|python_tag|>` or a bare `{"name": …, "parameters": …}`.
    Llama3,
    /// `[TOOL_CALLS][{"name": …, "arguments": …}]` or `[TOOL_CALLS]name[ARGS]{…}`.
    Mistral,
}

fn default_capabilities() -> Vec<String> {
    vec!["chat".to_owned(), "completions".to_owned()]
}
const fn default_ctx_size() -> u32 {
    8192
}
const fn default_parallel() -> u32 {
    2
}
const fn default_max_output_tokens() -> u32 {
    4096
}
const fn default_true() -> bool {
    true
}
const fn default_load_mode() -> LoadMode {
    LoadMode::OnDemand
}
const fn default_idle_unload() -> Duration {
    Duration::from_secs(600)
}
fn default_allowed_plans() -> Vec<String> {
    vec!["*".to_owned()]
}
fn default_owned_by() -> String {
    "manthan".to_owned()
}

/// `--n-gpu-layers`: `"auto"`, `"all"` or a number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum GpuLayers {
    Count(u32),
    Named(GpuLayersNamed),
}

impl Default for GpuLayers {
    fn default() -> Self {
        Self::Named(GpuLayersNamed::All)
    }
}

/// The word forms of [`GpuLayers`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuLayersNamed {
    Auto,
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pooling {
    None,
    Mean,
    Cls,
    Last,
    Rank,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TelemetryConfig {
    pub log_format: LogFormat,
    pub otlp: OtlpConfig,
    pub service_name: String,
    pub metrics: MetricsConfig,
}

impl Default for TelemetryConfig {
    fn default() -> Self {
        Self {
            log_format: LogFormat::Auto,
            otlp: OtlpConfig::default(),
            service_name: "manthan-server".to_owned(),
            metrics: MetricsConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogFormat {
    Auto,
    Pretty,
    Json,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OtlpConfig {
    pub endpoint: String,
    pub protocol: OtlpProtocol,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OtlpProtocol {
    #[default]
    Grpc,
    Http,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MetricsConfig {
    /// Socket address of the separate metrics listener; empty = no separate listener.
    pub bind: String,
    pub token: Option<Secret<String>>,
    pub token_file: Option<PathBuf>,
}

impl Default for MetricsConfig {
    fn default() -> Self {
        Self {
            bind: "127.0.0.1:9464".to_owned(),
            token: None,
            token_file: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bind_accepts_tcp_and_unix() {
        for text in ["127.0.0.1:9000", "unix:data/run/manthan.sock"] {
            let bind = BindAddr::try_from(text.to_owned()).unwrap();
            assert_eq!(String::from(bind), text);
        }
        assert!(BindAddr::try_from("unix:".to_owned()).is_err());
        assert!(BindAddr::try_from("localhost".to_owned()).is_err());
    }
}

/// Model names that the fixed flags `models.catalog.*` and `models.ollama.*` would shadow.
pub const RESERVED_MODEL_NAMES: [&str; 2] = ["catalog", "ollama"];

/// `[catalog]`: the model catalog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CatalogConfig {
    pub hf: HfConfig,
    pub curated_file: PathBuf,
    #[serde(with = "crate::duration")]
    pub api_timeout: Duration,
    #[serde(with = "crate::duration")]
    pub connect_timeout: Duration,
    #[serde(with = "crate::duration")]
    pub read_timeout: Duration,
    pub max_redirects: u32,
    pub max_concurrent_downloads: u32,
    /// How long a job's runner (server or CLI) holds it without a heartbeat.
    #[serde(with = "crate::duration")]
    pub job_lease: Duration,
    pub ollama: OllamaConfig,
}

impl Default for CatalogConfig {
    fn default() -> Self {
        Self {
            hf: HfConfig::default(),
            curated_file: PathBuf::new(),
            api_timeout: Duration::from_secs(30),
            connect_timeout: Duration::from_secs(10),
            read_timeout: Duration::from_secs(60),
            max_redirects: 5,
            max_concurrent_downloads: 1,
            job_lease: Duration::from_secs(30),
            ollama: OllamaConfig::default(),
        }
    }
}

/// `[catalog.hf]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HfConfig {
    pub base_url: Url,
    pub download_hosts: Vec<String>,
    pub token: Option<Secret<String>>,
    pub token_file: Option<PathBuf>,
}

impl Default for HfConfig {
    fn default() -> Self {
        Self {
            base_url: Url::parse("https://huggingface.co").expect("static URL"),
            download_hosts: ["huggingface.co", "*.huggingface.co", "hf.co", "*.hf.co"]
                .map(str::to_owned)
                .to_vec(),
            token: None,
            token_file: None,
        }
    }
}

/// `[catalog.ollama]`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OllamaConfig {
    /// Empty = `$OLLAMA_MODELS`, else `~/.ollama/models`.
    pub dir: PathBuf,
    /// Hard-link blobs instead of copying them (saves disk; see threat-model.md T-CAT-06).
    pub hard_link: bool,
}
