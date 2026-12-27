# Interfaces (Phase 1 contract)

These are the trait signatures that let Phase 1 workstreams build in parallel and mock each other (`docs/phases/PHASE-1-server-mvp.md` §1.0). **Signatures only.** The coordinator's 1.0 step copies them into the named crates without logic, plus in-memory fakes in a `testing` module behind a `test-util` Cargo feature.

Conventions:
- Async traits use `#[async_trait::async_trait]`, not native `async fn` in traits: the gateway holds them as `Arc<dyn Trait>` in `AppState`, and native async trait methods are not object-safe on stable Rust. Plain `fn` methods stay sync (they read in-memory snapshots).
- `Send + Sync + 'static` on every trait object. No method blocks the async runtime: CPU-heavy work (Argon2) uses `spawn_blocking`.
- Wire types come from `manthan-protocol` (`openai::*`, `manthan::*`, `ids::*`, `error::*`, `time::*`).
- `Secret<T>` is the redacting wrapper from `manthan-config` (ADR-0009).
- Time is always `UnixMillis` from a `Clock` (`manthan_protocol::time`). Nothing calls `SystemTime::now()` directly.
- Each trait error is a `thiserror` enum. The gateway maps it to an `ErrorCode` ([errors.md](errors.md)).
- Every type used in a signature below is either defined in this file, a wire type from `manthan-protocol`, or a row/`New*`/`*Patch`/`*Filter`/`*Query` struct from db-schema.md (see [Repositories](#repositories-crate-manthan-db)). Wire types used by name: `Role`, `UserStatus`, `Priority`, `ApiKeyScope`, `FlagLayer`, `FlagRule`, `FlagExplanation`, `ModelRuntime`, `ModelList`, `DeviceTokenError`, and the request/response bodies of `manthan::auth`.

## Crate homes and Phase 1.0 dependencies

Each trait lives in exactly one crate, and the crates form a DAG (no cycles). `UnixMillis` and `Clock` sit in `manthan-protocol` because both `manthan-db` and `manthan-telemetry` need them, and `manthan-telemetry` already depends on `manthan-db` (its sinks write rows).

| Crate | Owns (this file) | Depends on (internal) |
|---|---|---|
| `manthan-os` (ADR-0017) | private files and directories, free space, file identity, child containment (no traits) | none |
| `manthan-protocol` | `UnixMillis`, `Clock`, `SystemClock`, `FakeClock` (module `time`, already in the crate); all wire types | none |
| `manthan-config` | `Secret<T>`, config structs | protocol |
| `manthan-db` | `RepoError`, every `*Repo`, `Repos`, rows, `PlanLimits`, `NewUsageEvent`, `Actor`, `Outcome`, `RevokeReason`, `PageReq`, `Page` | protocol, config |
| `manthan-telemetry` | `AuditEvent`, `AuditSink`, `UsageSink` | protocol, config, db |
| `manthan-flags` | `Flags`, `FlagSource`, `EvalContext`, `Evaluation`, `FlagError` | protocol, config, db |
| `manthan-auth` | `Auth`, `TokenService`, `PasswordHasher`, `Principal`, `UserAuth`, `ApiKeyAuth`, `AuthError`, `Mailer`, `CaptchaVerifier`, `CaptchaError`, `AttemptLimiter`, `CredentialCache` | protocol, config, db, telemetry, flags |
| `manthan-backends` | `Backend`, `ModelManager`, `BackendError`, `SidecarSpec`, `validate_extra_args` | protocol, config, db, flags |
| `manthan-router` | `Router`, `Admission`, `ResolvedModel`, `QueueTicket`, `Lease`, `AdmissionError`, `RateLimitStore` | protocol, config, db, flags, backends |
| `manthan-catalog` (1.K) | `Catalog`, `HfClient`, `Registrar`, `CatalogError`, Ollama store reader, curated list | protocol, config, db, flags, backends |
| `manthan-gateway` | (HTTP handlers; uses all of the above) | all except server |
| `manthan-server` | binary | all |

External crates the 1.0 step adds to `[workspace.dependencies]` for these signatures (all MIT/Apache-2.0): `async-trait`, `futures` (`BoxStream`), `tokio` (`watch`, `time`), `tokio-util` (`CancellationToken`), `url` (`Url`), `uuid` (already present), `reqwest` (in `manthan-backends` only, for `LlamaServerBackend::new`).

```rust
use std::sync::Arc;
use futures::stream::BoxStream;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use manthan_protocol::{ids::*, openai::*, manthan::*, error::ErrorCode, time::{Clock, UnixMillis}};
```

## `Clock` (crate `manthan-protocol`, module `time`)

Implemented in this branch (`crates/manthan-protocol/src/time.rs`), so 1.0 only re-exports it:
```rust
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[serde(transparent)]
pub struct UnixMillis(pub i64);               // as_secs(), saturating_add(Duration)

pub trait Clock: Send + Sync + 'static {
    /// Wall-clock time, UTC.
    fn now(&self) -> UnixMillis;
}
pub struct SystemClock;                       // real
pub struct FakeClock(/* AtomicI64 */);        // testing: new(start), set(t), advance(Duration)
```
Timers and timeouts use `tokio::time` (tests use `tokio::time::pause()`). `Clock` is used for anything that is stored or compared with stored values (expiry, `created_at`, rate windows).

## Auth (crate `manthan-auth`)

The one seam between 1.C (auth) and 1.F (gateway): 1.F's extractors and handlers call only these traits, so 1.F can run against a fake while 1.C is unfinished.

```rust
/// Who is calling, after authentication. Built per request; cheap to clone.
#[derive(Clone, Debug)]
pub struct Principal {
    pub user: Arc<UserAuth>,
    pub via: AuthMethod,
}
#[derive(Clone, Debug)]
pub enum AuthMethod {
    /// `Authorization: Bearer <JWT>` (SPA, CLI, device flow).
    AccessToken {
        session_family: Uuid,
        expires_at: UnixMillis,
        client_kind: ClientKind,        // Device = restricted (api.md § Authentication, R4-2)
        auth_time: UnixMillis,          // last password check (R4-1)
    },
    /// `Authorization: Bearer mk_live_…`.
    ApiKey(Arc<ApiKeyAuth>),
}

/// The authorisation source: always read from the DB (via `CredentialCache`), never from JWT claims (GAP-06).
#[derive(Clone, Debug)]
pub struct UserAuth {
    pub id: Uuid,                       // users.id; public form UserId::from_uuid(id)
    pub email: String,
    pub role: Role,
    pub status: UserStatus,             // only `active` passes authenticate_*
    pub email_verified: bool,
    pub prompt_logging: bool,
    pub plan: Arc<PlanLimits>,          // plan row with flag caps applied
}

#[derive(Clone, Debug)]
pub struct ApiKeyAuth {
    pub id: Uuid,                       // api_keys.id
    pub user_id: Uuid,
    pub prefix: String,                 // 12 chars, the lookup key
    pub key_hash: String,               // lowercase hex SHA-256, compared in constant time
    pub scopes: Vec<ApiKeyScope>,
    pub priority: Priority,
    pub expires_at: Option<UnixMillis>,
    pub revoked_at: Option<UnixMillis>,
}

/// Request facts auth needs (client IP is already resolved per config.md § Client IP).
#[derive(Clone, Debug)]
pub struct RequestMeta {
    pub request_id: RequestId,
    pub ip: Option<std::net::IpAddr>,
    pub user_agent: String,
    pub origin: Option<String>,
}

/// Access and refresh tokens for a successful login, refresh, or device grant.
pub struct IssuedTokens {
    pub access_token: Secret<String>,
    pub access_expires_in: std::time::Duration,
    pub refresh_token: Secret<String>,             // body mode, or set as the `manthan_refresh` cookie
    pub csrf_token: Option<Secret<String>>,        // cookie mode only (`__Host-manthan_csrf`)
    pub user: manthan_protocol::manthan::me::User,
}

/// Every auth failure, already mapped to its errors.md code.
#[derive(thiserror::Error, Debug)]
#[error("{code:?}")]
pub struct AuthError {
    pub code: ErrorCode,
    pub retry_after: Option<std::time::Duration>,  // → Retry-After for too_many_attempts
    pub param: Option<&'static str>,
    /// Replaces the generic text of `code` where errors.md asks for a reason, e.g. why an
    /// `invite_invalid` code no longer works (expired, used up, revoked, other email) (request 41).
    pub message: Option<&'static str>,
}

/// Why the auth services cannot be built at startup (`serve` exits with it).
#[derive(thiserror::Error, Debug)]
pub enum SetupError {
    #[error("{path}: {source}")] Io { path: PathBuf, source: std::io::Error },
    #[error("{0}: not an Ed25519 key (PKCS#8 PEM)")] BadKey(PathBuf),
    #[error("auth.password: {0}")] BadPasswordConfig(String),
    /// `[email]` cannot work. Never quotes the SMTP password.
    #[error("email: {0}")] BadEmailConfig(String),
}

/// EdDSA access JWTs (ADR-0007): iss = public_url, aud = auth.jwt.audience, 15 min.
pub trait TokenService: Send + Sync + 'static {
    fn issue_access(&self, user: &UserAuth, session_family: Uuid, auth_time: UnixMillis, now: UnixMillis)
        -> Result<(Secret<String>, UnixMillis), AuthError>;          // (jwt, expires_at)
    /// Signature, alg, kid, iss, aud, exp (with leeway), and the family revocation set.
    fn verify_access(&self, jwt: &str, now: UnixMillis) -> Result<AccessClaims, AuthError>;
}
pub struct AccessClaims { pub user_id: Uuid, pub session_family: Uuid, pub auth_time: UnixMillis, pub expires_at: UnixMillis, pub jti: String }

/// Argon2id (ADR-0008). Runs on `spawn_blocking`, bounded by `auth.password.max_concurrent_hashes`.
#[async_trait]
pub trait PasswordHasher: Send + Sync + 'static {
    async fn hash(&self, password: Secret<String>) -> Result<String, AuthError>;        // PHC string
    /// `needs_rehash` = the stored parameters are weaker than config.
    async fn verify(&self, password: Secret<String>, phc: &str) -> Result<PasswordCheck, AuthError>;
    /// Same cost as `verify`, for unknown accounts (no timing oracle).
    async fn verify_dummy(&self, password: Secret<String>);
}
pub struct PasswordCheck { pub ok: bool, pub needs_rehash: bool }

/// The auth flows of api.md § Auth. Throttling, CAPTCHA, audit and mail are inside.
#[async_trait]
pub trait Auth: Send + Sync + 'static {
    /// `Authorization: Bearer` value → Principal. Tells a JWT from `mk_live_…` by prefix.
    /// Errors: missing_credentials, invalid_access_token, invalid_api_key, account_disabled, ...
    async fn authenticate_bearer(&self, bearer: &str, meta: &RequestMeta) -> Result<Principal, AuthError>;

    async fn signup(&self, req: SignupRequest, meta: &RequestMeta) -> Result<SignupOutcome, AuthError>;
    async fn login(&self, req: LoginRequest, meta: &RequestMeta) -> Result<IssuedTokens, AuthError>;
    /// Rotates; reuse of a rotated token revokes the family, except an idempotent replay (R4-6): same client,
    /// inside the window, successor unused → the same `IssuedTokens` from an in-memory, size-capped cache. Serialised per family (api.md § refresh).
    async fn refresh(&self, refresh_token: Secret<String>, meta: &RequestMeta) -> Result<IssuedTokens, AuthError>;
    async fn logout(&self, refresh_token: Secret<String>, meta: &RequestMeta) -> Result<(), AuthError>;

    async fn verify_email(&self, token: Secret<String>, meta: &RequestMeta) -> Result<(), AuthError>;
    async fn resend_verification(&self, who: &Principal, meta: &RequestMeta) -> Result<(), AuthError>;
    async fn forgot_password(&self, email: &str, meta: &RequestMeta) -> Result<(), AuthError>;   // always Ok to the caller
    async fn reset_password(&self, req: ResetPasswordRequest, meta: &RequestMeta) -> Result<(), AuthError>;
    async fn change_password(&self, who: &Principal, req: ChangePasswordRequest, meta: &RequestMeta) -> Result<(), AuthError>;

    async fn device_start(&self, req: DeviceCodeRequest, meta: &RequestMeta) -> Result<DeviceCodeResponse, AuthError>;
    async fn device_lookup(&self, who: &Principal, user_code: &str, meta: &RequestMeta) -> Result<DeviceLookupResponse, AuthError>;
    async fn device_decide(&self, who: &Principal, req: DeviceApproveRequest, meta: &RequestMeta) -> Result<DeviceApproveResponse, AuthError>;
    /// RFC 8628 errors (authorization_pending, slow_down, ...) are their own type.
    async fn device_token(&self, req: DeviceTokenRequest, meta: &RequestMeta) -> Result<IssuedTokens, DeviceTokenError>;
}
pub enum SignupOutcome { Created(IssuedTokens), Waitlisted }
```
Fakes (1.0, `test-util`): `StaticAuth` (a fixed map bearer → `Principal`; every flow returns a canned value or a configured `AuthError`), `FixedTokenService` (unsigned test tokens), `PlainHasher` (no Argon2, for fast tests).

## `Mailer` (crate `manthan-auth`)

```rust
pub struct EmailMessage {
    pub to: String,                 // single recipient
    pub subject: String,
    pub text_body: String,          // always present
    pub html_body: Option<String>,
    pub kind: EmailKind,            // for logs/metrics, never the link itself
}
pub enum EmailKind { VerifyEmail, PasswordReset, Invite, WaitlistApproved, ApiKeyCreated, AdminCreated, SignupExisting, Test }

#[async_trait]
pub trait Mailer: Send + Sync + 'static {
    async fn send(&self, message: EmailMessage) -> Result<(), MailError>;
}
#[derive(thiserror::Error, Debug)]
// Our own words only: the server's text may quote the recipient. `class()` maps each to the
// protocol's `EmailErrorClass`; `is_transient()` is true for Transport, Timeout and Temporary.
pub enum MailError {
    Transport(String), // no connection
    Timeout,
    Tls(String),
    Auth(String),      // 530/534/535/538
    Temporary(String), // other 4xx: retried
    Rejected(String),  // 5xx: never retried
    Invalid(String),   // the message could not be built
}
```
Implementations: `LogMailer` (development; appends the message, with its link, to `{data.dir}/mail.log` (mode 0600), never to the main log (GAP-18)), `SmtpMailer` (lettre), and `RecordingMailer` (testing; keeps the messages in memory). A send failure never fails the request that triggered it (sign-up still succeeds); it is logged, and the user can resend. The outbox tries transient failures again with exponential backoff (`[email.retry]`), each attempt bounded by `email.send_timeout`; `SmtpMailer` sets `Message-ID` on the `From` domain, `Auto-Submitted: auto-generated` and the optional `Reply-To`, and has `verify()` (connect, TLS, AUTH, no mail) for `doctor`.

## `CaptchaVerifier` (crate `manthan-auth`)

```rust
#[async_trait]
pub trait CaptchaVerifier: Send + Sync + 'static {
    /// `Ok(true)` = human. Network errors → `Err`, which the caller treats as failure (fail closed).
    async fn verify(&self, token: &str, client_ip: Option<std::net::IpAddr>) -> Result<bool, CaptchaError>;
}
```
```rust
#[derive(thiserror::Error, Debug)]
pub enum CaptchaError {
    #[error("transport: {0}")] Transport(String),          // network/timeout talking to the verifier
    #[error("bad response: {0}")] BadResponse(String),     // non-JSON or unexpected body
    #[error("not configured")] NotConfigured,             // captcha on but no secret: startup should have refused
}
```
Every `CaptchaError` → 400 `captcha_failed` to the client (fail closed) and a warning log.
Implementations: `TurnstileVerifier` (POSTs to the Cloudflare siteverify URL with the secret from config), `AlwaysPass` / `AlwaysFail` (testing).

## `AttemptLimiter` (crate `manthan-auth`)

One implementation for every auth throttle (GAP-25): login per account / per (account, IP) / per IP, sign-up and waitlist per IP, password-forgot, verify-resend, device-code creation, and wrong device user codes. In memory in Phase 1; it uses `Clock`, so tests drive time with `FakeClock`.

```rust
pub struct AttemptKey { pub scope: &'static str, pub subject: String }   // e.g. ("login_ip", "198.51.100.7")

/// The subject of every per-IP limit: IPv4 /32, IPv6 /64, IPv4-mapped as IPv4 (R4-4).
pub fn ip_key(ip: std::net::IpAddr) -> String;

pub enum AttemptDecision {
    Allowed,
    /// Refuse without doing the work (no Argon2 hash during a backoff).
    Blocked { retry_after: std::time::Duration },
}

pub trait AttemptLimiter: Send + Sync + 'static {
    /// Check before doing the work. Does not count.
    fn check(&self, key: &AttemptKey, policy: &AttemptPolicy) -> AttemptDecision;
    /// Count a failure (or, for pure rate limits, every attempt).
    fn record_failure(&self, key: &AttemptKey, policy: &AttemptPolicy);
    /// Reset the counter (successful login).
    fn reset(&self, key: &AttemptKey);
}

pub enum AttemptPolicy {
    /// `max` attempts per sliding `window` (per-IP limits).
    Window { max: u32, window: std::time::Duration },
    /// After `free` failures: base × 2^(n − free), capped at `max_backoff` (account backoff).
    Backoff { free: u32, base: std::time::Duration, max_backoff: std::time::Duration },
}
```
Policies are built from the current flag values on each call, so flag changes apply at once. Memory is bounded: entries expire after their window or backoff, and the map is capped (oldest evicted first).

## Credential cache (crate `manthan-auth`)

```rust
/// Short-lived cache of API-key and user lookups (GAP-19).
pub trait CredentialCache: Send + Sync + 'static {
    fn get_api_key(&self, prefix: &str) -> Option<Arc<ApiKeyAuth>>;   // positive entries only, TTL ≤ 5 s
    fn put_api_key(&self, prefix: &str, value: Arc<ApiKeyAuth>);
    fn get_user(&self, id: Uuid) -> Option<Arc<UserAuth>>;              // role, status, plan: the authorisation source (GAP-06)
    fn put_user(&self, id: Uuid, value: Arc<UserAuth>);
    /// Called synchronously, before the admin/user call returns, by: key revoke, user disable/delete/role change,
    /// session revoke, and a change of `auth.api_keys.enabled` (which clears every key entry).
    fn invalidate_api_key(&self, prefix: &str);
    fn invalidate_user(&self, id: Uuid);
    fn clear_api_keys(&self);
}
```

## Flags (crate `manthan-flags`)

```rust
pub type FlagKey = str;                                    // dotted key, validated against the registry

pub struct EvalContext {
    pub user_id: Option<UserId>,
    pub role: Option<Role>,
    pub plan: Option<String>,                              // plan name
}

pub struct Evaluation {
    pub value: serde_json::Value,                          // already validated against the flag type
    pub source: FlagLayer,                                 // default | file | env | override | rule
    pub rule_id: Option<String>,
}

/// One layer of values: file, env, DB overrides + rules. Default values come from the registry.
pub trait FlagSource: Send + Sync + 'static {
    fn layer(&self) -> FlagLayer;
    /// Current immutable snapshot of this layer.
    fn snapshot(&self) -> Arc<LayerSnapshot>;
    /// Bumps whenever the snapshot changes (file watcher, DB write).
    fn subscribe(&self) -> tokio::sync::watch::Receiver<u64>;
}
pub struct LayerSnapshot {
    pub values: std::collections::BTreeMap<String, serde_json::Value>,
    pub rules: Vec<FlagRule>,                              // only the file and DB layers have rules
}

/// Lock-free evaluator over registry + sources (arc-swap). Hot path: microseconds.
pub trait Flags: Send + Sync + 'static {
    fn evaluate(&self, key: &FlagKey, ctx: &EvalContext) -> Result<Evaluation, FlagError>;
    fn explain(&self, key: &FlagKey, ctx: &EvalContext) -> Result<FlagExplanation, FlagError>;
    /// All client-visible flags for `GET /v1/flags`, plus the snapshot version for the ETag.
    fn client_flags(&self, ctx: &EvalContext) -> (std::collections::BTreeMap<String, serde_json::Value>, u64);
    fn subscribe(&self) -> tokio::sync::watch::Receiver<u64>;
}
#[derive(thiserror::Error, Debug)]
pub enum FlagError { #[error("unknown flag {0}")] Unknown(String), #[error("invalid value for {key}: {reason}")] InvalidValue { key: String, reason: String } }
```
Code never calls `evaluate` with string literals. 1.A generates typed accessors from the registry:
`flags.auth_signup_mode(&ctx) -> SignupMode`, `flags.limits_max_output_tokens(&ctx) -> u32`, `flags.model_enabled("main-chat", &ctx) -> bool`. The accessors return the default when evaluation fails (this cannot happen once the registry test passes). The OpenFeature provider wraps `Flags`.

## Backends (crate `manthan-backends`)

```rust
pub struct BackendRequestCtx {
    pub request_id: RequestId,
    pub cancel: CancellationToken,                         // cancelled on client disconnect / timeout
    pub deadline: tokio::time::Instant,                    // from limits.request_timeout
}

/// The gateway passes requests that already went through `validate()`, with `max_tokens` set to the effective
/// cap and `extra` replaced by the result of `backend_params()`. `LlamaServerBackend` builds the body from
/// typed fields, `extra`, and the gateway-owned values of config.md § Backend request body. It re-emits typed
/// chunks; backend comments and raw frames are never relayed (streaming.md § Framing).
/// One loaded model endpoint (a running sidecar, a remote URL, or the mock).
#[async_trait]
pub trait Backend: Send + Sync + 'static {
    fn model_name(&self) -> &str;
    async fn chat(&self, req: ChatCompletionRequest, ctx: BackendRequestCtx) -> Result<ChatCompletion, BackendError>;
    /// Dropping the stream (or cancelling ctx.cancel) aborts the upstream request.
    async fn chat_stream(&self, req: ChatCompletionRequest, ctx: BackendRequestCtx)
        -> Result<BoxStream<'static, Result<ChatCompletionChunk, BackendError>>, BackendError>;
    async fn completion(&self, req: CompletionRequest, ctx: BackendRequestCtx) -> Result<TextCompletion, BackendError>;
    async fn completion_stream(&self, req: CompletionRequest, ctx: BackendRequestCtx)
        -> Result<BoxStream<'static, Result<TextCompletion, BackendError>>, BackendError>;
    async fn embed(&self, req: EmbeddingRequest, ctx: BackendRequestCtx) -> Result<EmbeddingResponse, BackendError>;
    /// Token count for context checks (llama-server `/tokenize`).
    async fn count_tokens(&self, text: &str) -> Result<u32, BackendError>;
    async fn health(&self) -> BackendHealth;
    /// Slots for the router (llama-server `/slots` or `/metrics`).
    fn capacity(&self) -> Capacity;
}
pub struct Capacity { pub slots_total: u32, pub slots_busy: u32 }
pub enum BackendHealth { Ready, Loading, Unhealthy(String) }

#[derive(thiserror::Error, Debug)]
pub enum BackendError {
    #[error("upstream error {status}: {message}")] Upstream { status: u16, message: String }, // → backend_error
    #[error("timeout")] Timeout,                                                           // → backend_timeout
    #[error("cancelled")] Cancelled,                                                       // client gone
    #[error("unavailable: {message}")] Unavailable { message: String, retry_after: Option<std::time::Duration> }, // → model_unavailable; retry_after = rest of the restart backoff or of models.min_resident (row 51), → Retry-After
    #[error("bad request: {0}")] BadRequest { code: ErrorCode, message: String, param: Option<String> }, // e.g. context_length_exceeded from upstream
}

/// Owns sidecar lifecycles and the memory budget.
#[async_trait]
pub trait ModelManager: Send + Sync + 'static {
    /// Returns a ready backend, loading it (and evicting LRU on_demand models) if needed.
    /// Callers waiting here get keep-alives from the gateway.
    async fn ensure_loaded(&self, model: &str) -> Result<Arc<dyn Backend>, BackendError>;
    async fn unload(&self, model: &str, force: bool) -> Result<(), BackendError>;
    fn state(&self, model: &str) -> Option<ModelRuntime>;
    /// Fires on any state change (for /admin/stats, metrics, readiness).
    fn subscribe(&self) -> tokio::sync::watch::Receiver<u64>;
}
```
Implementations: `LlamaServerBackend` + `SidecarManager`, `OpenAiCompatBackend`, and `MockBackend` (deterministic tokens, configurable latency, failure injection, and tool-call output, including an option to emit **malformed** `function.arguments`, e.g. truncated JSON, which the gateway must pass through unchanged; api.md § chat).

Sidecar construction (GAP-01, GAP-02; details in [config.md § Sidecar hardening](config.md#sidecar-hardening-gap-01-gap-02)):
```rust
pub struct SidecarSpec {
    pub model: ModelRow,
    pub binary: std::path::PathBuf,   // absolute, resolved before spawn (PATH is not passed to the child)
    pub port: u16,
    pub api_key: Secret<String>,      // fresh 32 random bytes per spawn; passed via env LLAMA_API_KEY only, never argv or file
    /// Fixed args from config.md § Sidecar hardening (--host 127.0.0.1, --alias <name>, --fit off, --no-webui,
    /// --metrics, --jinja|--no-jinja, or --embedding --pooling <x> for embedding models) + validated extra_args.
    pub args: Vec<String>,
    /// The complete child environment: the command is built with env_clear() and then exactly these pairs:
    /// LLAMA_API_KEY, HOME, TMPDIR, LANG, LC_ALL (when set) + backends.llama_server.env_passthrough.
    pub env: Vec<(String, Secret<String>)>,
}
impl SidecarSpec {
    /// The only way to build the child process; applies env_clear() + `env`, stdout/stderr to the sidecar log.
    pub fn command(&self) -> tokio::process::Command;
}
impl LlamaServerBackend {
    /// Every HTTP call to the sidecar sends `Authorization: Bearer <api_key>`.
    pub fn new(base_url: url::Url, api_key: Secret<String>, http: reqwest::Client) -> Self;
}
/// Rejects reserved llama-server flags (short, long and `--flag=value` forms).
pub fn validate_extra_args(args: &[String]) -> Result<(), Vec<String>>;
/// Rejects LLAMA_* / MANTHAN_* names.
pub fn validate_env_passthrough(names: &[String]) -> Result<(), Vec<String>>;
```
Metrics (row 63): the sidecar manager emits `manthan_backend_restarts_total{model}` when it starts a model again after a crash, and `manthan_model_load_seconds{model}` for every successful load, through the global `metrics` recorder.

Health while starting: `GET /health` connection refused or `503` → `BackendHealth::Loading` until `startup_timeout`; `200` → `Ready`. The API-key check probes `GET /props` (or `/v1/models`) without the key and expects `401` (`/health` is unauthenticated).

## Router and admission (crate `manthan-router`)

```rust
pub struct Admission {
    pub request_id: RequestId,
    pub user_id: UserId,
    pub api_key_id: Option<ApiKeyId>,
    pub role: Role,                        // current role from the DB; flag rules with `roles` see it (row 50)
    pub plan: Arc<PlanLimits>,             // plan row + flag caps already applied (defined under Repositories)
    pub model: String,                     // resolved model name (aliases already resolved)
    pub priority: Priority,
    pub estimated_tokens: u32,             // prompt tokens + max_tokens, for daily-quota pre-check
}

#[async_trait]
pub trait Router: Send + Sync + 'static {
    /// Checks rpm, tokens/day, concurrency and queue depth, then enqueues. Async because the checks go
    /// through `RateLimitStore` (memory now, Valkey in Phase 3). Err → 429 before any byte is sent.
    async fn admit(&self, a: Admission) -> Result<QueueTicket, AdmissionError>;
    /// Resolve name or alias → model, checking `models.<name>.enabled` (for `who`) and plan access.
    /// Errors: model_not_found, model_not_allowed.
    fn resolve_model(&self, requested: &str, who: &EvalContext, plan: &PlanLimits) -> Result<ResolvedModel, ErrorCode>;
    /// `GET /v1/models`: the enabled models this plan may use, plus their aliases, sorted by id.
    fn list_models(&self, who: &EvalContext, plan: &PlanLimits) -> ModelList;
}

/// Result of resolving `model` in a request.
#[derive(Clone, Debug)]
pub struct ResolvedModel {
    pub model_id: Uuid,
    pub name: String,                      // resolved model name (`x-manthan-model`, body `model`)
    pub requested: String,                 // what the client sent (name or alias), for usage_events
    pub capabilities: Vec<String>,         // chat | completions | embeddings | tools | vision | json_schema
    pub max_context: u32,                  // min(model flag max_context, plan.max_context)
    pub max_output_tokens: u32,            // min(model, plan, flag limits.max_output_tokens)
}

/// Held while queued. Dropping it removes the request from the queue.
pub struct QueueTicket { /* … */ }
impl QueueTicket {
    /// Position updates for `: queue position=` comments.
    pub fn position(&self) -> tokio::sync::watch::Receiver<QueueStatus>;
    /// Resolves when a slot is granted. Err(QueueTimeout) after ops.queue.max_wait.
    pub async fn ready(self) -> Result<Lease, AdmissionError>;
}
pub struct QueueStatus { pub position: u32, pub waited: std::time::Duration }

/// Held while the backend runs. Drop releases the slot and the concurrency count.
pub struct Lease { pub backend: Arc<dyn Backend>, /* … */ }
impl Lease {
    /// Record actual usage (for tokens/day) when the request ends.
    pub fn finish(self, prompt_tokens: u32, completion_tokens: u32);
}

#[derive(thiserror::Error, Debug)]
pub enum AdmissionError {
    #[error("rate limited")] RateLimited { retry_after: std::time::Duration },        // rate_limit_exceeded
    #[error("daily tokens")] TokensPerDay { retry_after: std::time::Duration },       // tokens_per_day_exceeded
    #[error("concurrency")] Concurrency,                                              // concurrency_limit_exceeded
    #[error("queue full")] QueueFull { retry_after: std::time::Duration },            // queue_full
    #[error("queue timeout")] QueueTimeout,                                          // queue_timeout
    #[error(transparent)] Backend(#[from] BackendError),
}
impl AdmissionError {
    /// The errors.md code; a `Backend` error maps through its `BackendError` (request 52).
    pub fn code(&self) -> ErrorCode;
    /// `Retry-After` for the variants that have one.
    pub fn retry_after(&self) -> Option<std::time::Duration>;
}
```

**Scheduling and accounting (request 52; where the specs were silent):**
- Fair share (`ops.queue.fair_share`) gives every user weight 1: inside a priority class, users take turns. A lower class gets the next slot after 8 grants in a row to higher classes (constant `MAX_PASSED_OVER`, no flag), so it cannot starve.
- A request refused after the rpm check (daily tokens, concurrency, queue full) has still used one request of its rpm budget.
- The estimate of a request in flight counts against `tokens_per_day` until it finishes; then `Lease::finish` replaces it with the real usage.
- A request that a free slot takes at once never counts towards `ops.queue.max_depth`, also while its model loads; the time a model takes to load counts towards `ops.queue.max_wait`.
- At startup the daily totals are seeded with one `UsageRepo::aggregate` grouped by user for the current UTC day (`totals_since` sums over all users, so it cannot seed a per-user counter).

```rust

/// Counter store behind the limits, so Valkey can replace memory in Phase 3.
#[async_trait]
pub trait RateLimitStore: Send + Sync + 'static {
    /// Token bucket take; returns Ok(remaining) or Err(retry_after).
    async fn take(&self, key: &str, cost: u32, capacity: u32, refill_per_sec: f64) -> Result<u32, std::time::Duration>;
    /// Daily counter add/read (key includes the UTC day).
    async fn add_daily(&self, key: &str, amount: u64) -> u64;
    async fn get_daily(&self, key: &str) -> u64;
}
```
Auth throttles do not use `RateLimitStore`; they use `AttemptLimiter` (above). A Valkey-backed `AttemptLimiter` can follow in Phase 3.

## Audit and usage sinks (crate `manthan-telemetry`)

```rust
pub struct AuditEvent {
    pub actor: Actor,                      // manthan_db::Actor
    pub action: &'static str,              // from api.md § Audit actions
    pub target_kind: &'static str,
    pub target_id: String,
    pub outcome: Outcome,                  // Success | Failure
    pub ip: Option<std::net::IpAddr>,
    pub user_agent: Option<String>,
    pub request_id: Option<RequestId>,
    pub details: serde_json::Value,        // never secrets
}
#[async_trait]
pub trait AuditSink: Send + Sync + 'static {
    /// Durable: returns after the row is written (admin actions must not be lost).
    async fn record(&self, event: AuditEvent) -> Result<(), manthan_db::RepoError>;
    /// The row of `event`, for `UnitOfWork::audit` (request 83). Default `audit_row(event, now)`,
    /// the same cleaning and redaction as `record`.
    fn row(&self, event: AuditEvent, now: UnixMillis) -> manthan_db::NewAuditRow { audit_row(event, now) }
}

pub trait UsageSink: Send + Sync + 'static {
    /// Non-blocking: pushes into a bounded channel flushed every 1 s or N events (1.B).
    /// When the channel is full, the event is counted in a metric and dropped, never awaited.
    fn record(&self, event: manthan_db::NewUsageEvent);
}
```

## Repositories (crate `manthan-db`)

Rows are plain structs mirroring [db-schema.md](db-schema.md), with UUIDs as `uuid::Uuid`, times as `UnixMillis`, and JSON columns already parsed. Every method is async and returns `Result<_, RepoError>`. Operations that must be atomic are single methods. The one exception is the unit of work (`AtomicRepo`/`UnitOfWork`, below, request 83): an admin write and its audit row on one transaction.

```rust
#[derive(thiserror::Error, Debug)]
pub enum RepoError {
    #[error("not found")] NotFound,
    #[error("conflict: {0}")] Conflict(&'static str),      // unique violation or failed precondition: "email", "last_admin", ...
    #[error("...")] AliasIsModel(String),                  // sync_config: a config alias is the name of an admin-made model
    #[error("foreign key: {0}")] ForeignKey(String),       // refers to a row that does not exist (any more)
    #[error("constraint: {0}")] Constraint(String),        // the row itself is refused (CHECK, NOT NULL, ...); a retry cannot help
    #[error("database: {0}")] Database(String),            // everything else: unreachable, locked, read-only, undecodable
}

/// The plan as enforced: the `plans` row with the global `limits.*` flag caps applied (min of both).
/// Built by manthan-auth for each `UserAuth`; read by the router and the gateway.
#[derive(Clone, Debug)]
pub struct PlanLimits {
    pub plan_id: Uuid,
    pub name: String,
    pub rpm: u32,
    pub tokens_per_day: u64,
    pub concurrent_streams: u32,
    pub max_context: u32,
    pub max_output_tokens: u32,
    pub allowed_models: Vec<String>,       // ["*"] = all
    pub priority_max: Priority,
}

/// audit_log.actor_kind + actor_user_id + actor_api_key_id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Actor { User(Uuid), ApiKey { user_id: Uuid, api_key_id: Uuid }, System, Cli, Anonymous }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome { Success, Failure }

/// sessions.client_kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClientKind { Browser, Cli, Device }

/// sessions.revoked_reason (the CHECK list in 0001_init.sql).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RevokeReason { Logout, ReuseDetected, PasswordChanged, Admin, UserDisabled, Expired }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UsageEndpoint { Chat, Completions, Embeddings }          // usage_events.endpoint
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UsageStatus { Ok, Error, Cancelled, Rejected }           // usage_events.status

/// One usage_events row to insert (id = new UUIDv7, public form `use_…`).
#[derive(Clone, Debug)]
pub struct NewUsageEvent {
    pub id: Uuid,
    pub request_id: RequestId,
    pub user_id: Uuid,
    pub api_key_id: Option<Uuid>,
    pub model_id: Option<Uuid>,
    pub model_name: String,
    pub requested_model: String,
    pub endpoint: UsageEndpoint,           // Chat | Completions | Embeddings
    pub stream: bool,
    pub priority: Priority,
    pub status: UsageStatus,               // Ok | Error | Cancelled | Rejected
    pub error_code: Option<ErrorCode>,
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
    pub cached_tokens: u32,
    pub queue_ms: u32,
    pub ttft_ms: Option<u32>,
    pub duration_ms: u32,
    pub created_at: UnixMillis,            // request arrival
}

/// What else must hold when an API key is inserted. Default = no checks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ApiKeyGuard { pub session_family: Option<Uuid>, pub max_active: Option<u64> }

#[async_trait] pub trait UserRepo: Send + Sync + 'static {
    async fn get(&self, id: Uuid) -> Result<UserRow, RepoError>;
    async fn get_by_email(&self, email_normalized: &str) -> Result<UserRow, RepoError>;   // non-deleted only
    async fn list(&self, filter: UserFilter, page: PageReq) -> Result<Page<UserRow>, RepoError>;
    /// Atomic: insert user + password + (if Some) redeem the invite and insert the redemption.
    /// Invite no longer valid → Conflict("invite"); email exists → Conflict("email").
    async fn create(&self, new: NewUser, password_hash: Option<String>, invite: Option<RedeemInvite>) -> Result<UserRow, RepoError>;
    /// `update`, `anonymise` and `soft_delete` refuse with Conflict("last_admin") to leave no active admin. The check
    /// runs in the write transaction and such changes are serialised, so two admins cannot demote each other.
    async fn update(&self, id: Uuid, patch: UserPatch, now: UnixMillis) -> Result<UserRow, RepoError>;
    /// Erasure (db-schema.md § users): keeps usage and redemptions, removes personal data. One transaction.
    async fn anonymise(&self, id: Uuid, now: UnixMillis) -> Result<(), RepoError>;
    /// Soft delete + revoke all sessions and keys, atomically.
    async fn soft_delete(&self, id: Uuid, now: UnixMillis) -> Result<(), RepoError>;
    async fn count_active_admins(&self) -> Result<u64, RepoError>;
    async fn touch_login(&self, id: Uuid, now: UnixMillis) -> Result<(), RepoError>;
}

#[async_trait] pub trait CredentialRepo: Send + Sync + 'static {
    async fn get_password_hash(&self, user_id: Uuid) -> Result<Option<String>, RepoError>;
    /// NotFound for a deleted or unknown user.
    async fn set_password_hash(&self, user_id: Uuid, phc: &str, now: UnixMillis) -> Result<(), RepoError>;
    /// Compare-and-set for a rehash with new parameters: replaces the hash only if it is still `old_phc`.
    /// false = it changed meanwhile (or the user is deleted); nothing was written.
    async fn replace_password_hash(&self, user_id: Uuid, old_phc: &str, new_phc: &str, now: UnixMillis) -> Result<bool, RepoError>;
    /// Atomic (R4-1): new hash + revoke sessions (except one family) + revoke API keys if asked.
    async fn change_password(&self, user_id: Uuid, phc: &str, keep_family: Option<Uuid>, revoke_api_keys: bool, now: UnixMillis) -> Result<(), RepoError>;
}

#[async_trait] pub trait SessionRepo: Send + Sync + 'static {
    /// One transaction that locks the user: NotFound unless the user is active. `verified_phc` = the hash the password
    /// was checked against; if it is no longer the stored one → Conflict("credentials_changed"). A concurrent rehash
    /// also changes it, so a login may verify again once. None when no password was checked (device grant).
    async fn create(&self, new: NewSession, verified_phc: Option<&str>) -> Result<SessionRow, RepoError>;
    async fn find_by_hash(&self, token_hash: &str) -> Result<SessionRow, RepoError>;
    /// `NewSession` and `SessionRow` carry `client_kind: ClientKind` and `auth_time: UnixMillis`; rotate copies both.
    /// Atomic rotate: marks `old` rotated and inserts `new` only if `old` was not yet rotated/revoked.
    /// Already rotated → Conflict("reused") (caller then revokes the family). NotFound unless the user is active.
    async fn rotate(&self, old_id: Uuid, new: NewSession, now: UnixMillis) -> Result<SessionRow, RepoError>;
    async fn revoke_family(&self, family_id: Uuid, reason: RevokeReason, now: UnixMillis) -> Result<u64, RepoError>;
    /// Returns the number of sessions (families) revoked: the rotated tokens of one session count once (request 43).
    async fn revoke_all_for_user(&self, user_id: Uuid, except_family: Option<Uuid>, reason: RevokeReason, now: UnixMillis) -> Result<u64, RepoError>;
    /// Family ids revoked since `since`, to keep the in-memory access-token revocation set fresh.
    async fn revoked_families_since(&self, since: UnixMillis) -> Result<Vec<Uuid>, RepoError>;
    /// The first row of each of the user's session families, newest first, at most `limit` (the data export).
    /// The default finds none.
    async fn families_of(&self, user_id: Uuid, limit: u32) -> Result<Vec<SessionRow>, RepoError>;
}

#[async_trait] pub trait ApiKeyRepo: Send + Sync + 'static {
    /// One transaction that locks the user: NotFound unless the user is active. Conflict("session_revoked") if
    /// `guard.session_family` has no live token (unrevoked, unexpired, not rotated) of this user; Conflict("key_limit") if
    /// the user already has `guard.max_active` active keys. "Now" is `new.created_at`. Conflict("prefix") → regenerate.
    async fn create(&self, new: NewApiKey, guard: ApiKeyGuard) -> Result<ApiKeyRow, RepoError>;
    /// Only for an active, non-deleted user (joins `users`, R2-9); else NotFound. Same for SessionRepo::find_by_hash,
    /// EmailTokenRepo::consume and DeviceCodeRepo::consume.
    async fn find_by_prefix(&self, prefix: &str) -> Result<ApiKeyRow, RepoError>;
    async fn list_for_user(&self, user_id: Uuid, page: PageReq) -> Result<Page<ApiKeyRow>, RepoError>;
    async fn count_active(&self, user_id: Uuid, now: UnixMillis) -> Result<u64, RepoError>;
    async fn revoke(&self, id: Uuid, user_id: Option<Uuid>, now: UnixMillis) -> Result<(), RepoError>; // Some(user) = must own it
    async fn touch_last_used(&self, batch: Vec<(Uuid, UnixMillis, String)>) -> Result<(), RepoError>;
}

#[async_trait] pub trait InviteRepo: Send + Sync + 'static {
    async fn create(&self, new: NewInvite) -> Result<InviteRow, RepoError>;
    async fn find_by_hash(&self, code_hash: &str) -> Result<InviteRow, RepoError>;
    async fn get(&self, id: Uuid) -> Result<InviteRow, RepoError>;
    async fn list(&self, filter: InviteFilter, page: PageReq) -> Result<Page<InviteRow>, RepoError>;
    async fn count_active_by_creator(&self, user_id: Uuid, now: UnixMillis) -> Result<u64, RepoError>;
    async fn revoke(&self, id: Uuid, by: Option<Uuid>, now: UnixMillis) -> Result<(), RepoError>;
    async fn redemptions(&self, id: Uuid) -> Result<Vec<RedemptionRow>, RepoError>;
}

#[async_trait] pub trait WaitlistRepo: Send + Sync + 'static {
    /// Idempotent for an email that already has a pending entry (returns it).
    async fn join(&self, new: NewWaitlistEntry) -> Result<WaitlistRow, RepoError>;
    async fn list(&self, status: Option<WaitlistStatus>, page: PageReq) -> Result<Page<WaitlistRow>, RepoError>;
    /// Atomic: decide only if pending (else Conflict("decided")); on approve, insert the invite too.
    async fn decide(&self, id: Uuid, decision: WaitlistDecision, now: UnixMillis) -> Result<WaitlistRow, RepoError>;
    // No `get` (request 43): manthan-auth reads one entry as a one-row `list` page whose cursor
    // starts just above the id (ids are UUIDv7, so the order is stable).
}

#[async_trait] pub trait PlanRepo: Send + Sync + 'static {
    async fn list(&self) -> Result<Vec<PlanRow>, RepoError>;
    async fn get(&self, id: Uuid) -> Result<PlanRow, RepoError>;
    async fn get_by_name(&self, name: &str) -> Result<PlanRow, RepoError>;
    async fn create(&self, new: NewPlan) -> Result<PlanRow, RepoError>;
    async fn update(&self, id: Uuid, patch: PlanPatch, now: UnixMillis) -> Result<PlanRow, RepoError>;
    async fn soft_delete(&self, id: Uuid, now: UnixMillis) -> Result<(), RepoError>; // Conflict("in_use") / Conflict("builtin")
}

#[async_trait] pub trait ModelRepo: Send + Sync + 'static {
    async fn list(&self, include_deleted: bool) -> Result<Vec<ModelRow>, RepoError>;
    async fn get(&self, id: Uuid) -> Result<ModelRow, RepoError>;
    /// Startup sync of [[models]]: upsert by name (source=config) and soft-delete config rows not in the list.
    /// The upsert targets the partial index: `ON CONFLICT (name) WHERE deleted_at IS NULL` (db-schema.md).
    /// The config wins over an admin-made alias: one that equals a config model or alias is removed,
    /// with a warning in the log. A config alias that equals an admin-made model → AliasIsModel(alias).
    async fn sync_config(&self, models: Vec<NewModel>, aliases: Vec<(String, String)>, now: UnixMillis) -> Result<(), RepoError>;
    async fn create(&self, new: NewModel) -> Result<ModelRow, RepoError>;
    async fn update(&self, id: Uuid, patch: ModelPatch, now: UnixMillis) -> Result<ModelRow, RepoError>;
    /// Also deletes the model's aliases, in the same transaction (R2-8).
    async fn soft_delete(&self, id: Uuid, now: UnixMillis) -> Result<(), RepoError>;
    /// Only aliases of non-deleted models.
    async fn list_aliases(&self) -> Result<Vec<AliasRow>, RepoError>;
    async fn set_alias(&self, alias: &str, model_id: Uuid, now: UnixMillis) -> Result<AliasRow, RepoError>;
    async fn delete_alias(&self, alias: &str) -> Result<(), RepoError>;
}

#[async_trait] pub trait FlagRepo: Send + Sync + 'static {
    /// FlagRows { rows, skipped: Vec<SkippedRow { table, id, flag_key, reason }> }: a row that does not
    /// decode is reported in `skipped`, without its value, and never hides the others.
    async fn overrides(&self) -> Result<FlagRows<FlagOverrideRow>, RepoError>;
    async fn rules(&self) -> Result<FlagRows<FlagRuleRow>, RepoError>;
    /// Returns the previous value (for the audit old → new); `null` if it does not decode.
    async fn set_override(&self, key: &str, value_json: &str, note: &str, by: Option<Uuid>, now: UnixMillis) -> Result<Option<String>, RepoError>;
    async fn clear_override(&self, key: &str) -> Result<Option<String>, RepoError>;
    async fn create_rule(&self, new: NewFlagRule) -> Result<FlagRuleRow, RepoError>;
    async fn update_rule(&self, id: Uuid, patch: FlagRulePatch, now: UnixMillis) -> Result<(FlagRuleRow, FlagRuleRow), RepoError>; // (old, new)
    async fn delete_rule(&self, id: Uuid) -> Result<FlagRuleRow, RepoError>;
}

#[async_trait] pub trait UsageRepo: Send + Sync + 'static {
    async fn insert_batch(&self, events: Vec<NewUsageEvent>) -> Result<(), RepoError>;
    async fn tokens_since(&self, user_id: Uuid, since: UnixMillis) -> Result<TokenTotals, RepoError>;
    async fn aggregate(&self, q: UsageQuery) -> Result<Vec<UsageBucket>, RepoError>;
    async fn events(&self, q: UsageQuery, page: PageReq) -> Result<Page<UsageEventRow>, RepoError>;
    async fn delete_before(&self, before: UnixMillis) -> Result<u64, RepoError>;
}

#[async_trait] pub trait AuditRepo: Send + Sync + 'static {
    async fn insert(&self, row: NewAuditRow) -> Result<(), RepoError>;
    async fn list(&self, q: AuditQuery, page: PageReq) -> Result<Page<AuditRow>, RepoError>;
    async fn delete_before(&self, before: UnixMillis) -> Result<u64, RepoError>;
}

#[async_trait] pub trait EmailTokenRepo: Send + Sync + 'static {
    /// Marks older unused tokens of the same (user, purpose) used, then inserts.
    async fn issue(&self, new: NewEmailToken) -> Result<(), RepoError>;
    /// Atomic single use: sets used_at only if unused and unexpired; else NotFound.
    async fn consume(&self, token_hash: &str, purpose: EmailTokenPurpose, now: UnixMillis) -> Result<EmailTokenRow, RepoError>;
}

#[async_trait] pub trait DeviceCodeRepo: Send + Sync + 'static {
    async fn create(&self, new: NewDeviceCode) -> Result<DeviceCodeRow, RepoError>;   // Conflict("user_code") → regenerate
    async fn find_by_device_hash(&self, hash: &str) -> Result<DeviceCodeRow, RepoError>;
    async fn find_pending_by_user_code(&self, user_code: &str, now: UnixMillis) -> Result<DeviceCodeRow, RepoError>;
    /// pending → approved|denied (else Conflict("decided")). `family_id` = the approving session family, stored only on approve.
    async fn decide(&self, id: Uuid, user_id: Uuid, approve: bool, family_id: Option<Uuid>, now: UnixMillis) -> Result<DeviceCodeRow, RepoError>;
    /// approved and unexpired → consumed exactly once (else Conflict("consumed")). Inactive user → NotFound.
    /// Approving family revoked, or a session of the user revoked at or after decided_at → Conflict("approval_revoked").
    async fn consume(&self, id: Uuid, now: UnixMillis) -> Result<DeviceCodeRow, RepoError>;
    async fn record_poll(&self, id: Uuid, now: UnixMillis, new_interval_secs: Option<u32>) -> Result<(), RepoError>;
    async fn expire_before(&self, now: UnixMillis) -> Result<u64, RepoError>;
}

/// Everything the gateway needs, so tests can plug in fakes.
pub struct Repos {
    pub users: Arc<dyn UserRepo>, pub credentials: Arc<dyn CredentialRepo>, pub sessions: Arc<dyn SessionRepo>,
    pub api_keys: Arc<dyn ApiKeyRepo>, pub invites: Arc<dyn InviteRepo>, pub waitlist: Arc<dyn WaitlistRepo>,
    pub plans: Arc<dyn PlanRepo>, pub models: Arc<dyn ModelRepo>, pub flags: Arc<dyn FlagRepo>,
    pub usage: Arc<dyn UsageRepo>, pub audit: Arc<dyn AuditRepo>, pub email_tokens: Arc<dyn EmailTokenRepo>,
    pub device_codes: Arc<dyn DeviceCodeRepo>, pub health: Arc<dyn HealthRepo>,
    pub downloads: Arc<dyn DownloadRepo>, pub atomic: Arc<dyn AtomicRepo>,
}

/// Units of work (request 83): admin writes and their audit rows, stored together or not at all.
/// SQL: one transaction (`BEGIN IMMEDIATE` on SQLite, so it holds the write lock: validate and read
/// first, then begin, write, audit, commit; never read through `Repos` while a unit is open).
/// `MemoryDb`: the writes run on a copy and are replayed on the newest state at commit.
#[async_trait]
pub trait AtomicRepo: Send + Sync + 'static {
    async fn begin(&self) -> Result<Box<dyn UnitOfWork>, RepoError>;
}
/// Each write does what the repository method of the same name does, with the same errors.
/// Dropped without `commit` = rolled back. After an error, drop it (Postgres takes no more statements).
#[async_trait]
pub trait UnitOfWork: Send {
    async fn create_plan(&mut self, new: NewPlan) -> Result<PlanRow, RepoError>;
    async fn update_plan(&mut self, id: Uuid, patch: PlanPatch, now: UnixMillis) -> Result<PlanRow, RepoError>;
    async fn delete_plan(&mut self, id: Uuid, now: UnixMillis) -> Result<(), RepoError>;
    async fn create_model(&mut self, new: NewModel) -> Result<ModelRow, RepoError>;
    async fn update_model(&mut self, id: Uuid, patch: ModelPatch, now: UnixMillis) -> Result<ModelRow, RepoError>;
    async fn delete_model(&mut self, id: Uuid, now: UnixMillis) -> Result<(), RepoError>;
    async fn set_alias(&mut self, alias: &str, model_id: Uuid, now: UnixMillis) -> Result<AliasRow, RepoError>;
    async fn delete_alias(&mut self, alias: &str) -> Result<(), RepoError>;
    async fn set_override(&mut self, key: &str, value: &Value, note: &str, by: Option<Uuid>, now: UnixMillis) -> Result<Option<Value>, RepoError>;
    async fn clear_override(&mut self, key: &str) -> Result<Option<Value>, RepoError>;
    async fn create_rule(&mut self, new: NewFlagRule) -> Result<FlagRuleRow, RepoError>;
    async fn update_rule(&mut self, id: Uuid, patch: FlagRulePatch, now: UnixMillis) -> Result<(FlagRuleRow, FlagRuleRow), RepoError>;
    async fn delete_rule(&mut self, id: Uuid) -> Result<FlagRuleRow, RepoError>;
    async fn anonymise_user(&mut self, id: Uuid, now: UnixMillis) -> Result<(), RepoError>;
    async fn audit(&mut self, row: NewAuditRow) -> Result<(), RepoError>;
    async fn commit(self: Box<Self>) -> Result<(), RepoError>;
}
```

Who uses which audit path:
- **One unit of work** (write and entry together; a failure answers 500 and changes nothing): plans create/update/delete; models create (also catalog registration, by the gateway and by the CLI), PATCH (settings, every `models.<name>.*` override and each entry), delete; aliases set/delete; flag overrides set/clear and rules create/update/delete (HTTP and `manthan-server flags set|clear`); the erasure step of `POST /admin/users/{id}/anonymise`.
- **Shared `audit()` in the gateway** (action first, entry after; one retry, then the full entry in the error log as `audit entry lost`, and the request still succeeds), for actions that are not repository writes and so cannot share a transaction: `model.load` and `model.unload` (the model manager acts), `catalog.download.start`, `catalog.ollama.import` and `catalog.download.cancel` (the catalog's job runner owns the job row; the entry is written before the job runs).
- **`AuditSink::record` in `manthan-auth`** (accounts, sessions, keys, invites, waitlist, device flow, and the soft delete that anonymise starts with): the service writes through its own repository methods and fails the request with 500 if the entry cannot be written after the change. Moving these onto units of work is a later change.

```rust
pub struct PageReq { pub limit: u32, pub after: Option<Uuid> }
pub struct Page<T> { pub items: Vec<T>, pub has_more: bool }
```
The row, `New*`, `*Patch`, `*Filter` and `*Query` structs are the column lists from db-schema.md. 1.B writes them in 1.0, and they are part of this contract.

## Model catalog (crate `manthan-catalog`, 1.K)

Shared by the gateway routes (api.md § Model catalog) and the `manthan-server models …` CLI, so both run the same checks.

```rust
/// Registers a finished job's files as a model, with the same validation as `POST /admin/models`.
/// The gateway implements it over `AppState` (registry reload, audit `model.create`, optional
/// load); the CLI over `Repos` (audit actor `cli`; a running server sees the model on restart).
#[async_trait]
pub trait Registrar: Send + Sync + 'static {
    async fn register(&self, job: &DownloadRow, model: RegisterModel) -> Result<Uuid, String>;
}

pub struct Catalog { /* config, flags, repos, http, semaphore, cancel tokens */ }
impl Catalog {
    pub fn new(config: &Config, flags: Arc<dyn Flags>, repos: Repos, registrar: Arc<dyn Registrar>,
               clock: Arc<dyn Clock>) -> Result<Arc<Self>, CatalogError>;
    pub fn curated(&self) -> Result<Vec<CuratedModel>, CatalogError>;
    pub async fn search(&self, q: &str, limit: u32) -> Result<Vec<CatalogModel>, CatalogError>;
    pub async fn repo_files(&self, repo: &str, revision: &str, ctx_size: u32) -> Result<CatalogRepo, CatalogError>;
    pub async fn start_download(&self, req: DownloadRequest, by: Option<Uuid>) -> Result<DownloadRow, CatalogError>;
    pub async fn ollama_list(&self) -> Result<OllamaListing, CatalogError>;
    pub async fn start_ollama_import(&self, req: OllamaImportRequest, by: Option<Uuid>) -> Result<DownloadRow, CatalogError>;
    pub async fn cancel(&self, id: Uuid) -> Result<DownloadRow, CatalogError>;
    /// At start: resume or fail the jobs a restart interrupted.
    pub async fn recover(self: &Arc<Self>) -> Result<(), CatalogError>;
    /// Waits for a job to leave queued/running (CLI).
    pub async fn wait(&self, id: Uuid) -> Result<DownloadRow, CatalogError>;
}

#[async_trait]
pub trait DownloadRepo: Send + Sync + 'static {   // crate manthan-db, in `Repos::downloads`
    async fn create(&self, new: NewDownload) -> Result<DownloadRow, RepoError>;
    async fn get(&self, id: Uuid) -> Result<DownloadRow, RepoError>;
    async fn list(&self, status: Option<DownloadStatus>, page: PageReq) -> Result<Page<DownloadRow>, RepoError>;
    async fn unfinished(&self) -> Result<Vec<DownloadRow>, RepoError>;
    async fn progress(&self, id: Uuid, bytes_done: u64, now: UnixMillis) -> Result<(), RepoError>;
    /// Moves to `status`; `done`/`failed`/`cancelled` also set `finished_at`. A finished row is never moved again: Conflict("finished").
    async fn set_status(&self, id: Uuid, status: DownloadStatus, error: Option<(String, String)>,
                        model_id: Option<Uuid>, now: UnixMillis) -> Result<DownloadRow, RepoError>;
    /// Cancels a queued/running/verifying job in one conditional update: Conflict("registering") or Conflict("finished") otherwise.
    async fn cancel(&self, id: Uuid, error: (String, String), now: UnixMillis) -> Result<DownloadRow, RepoError>;
    /// Takes an unfinished job whose lease is free, expired or the runner's own; false when another runner holds it.
    async fn claim(&self, id: Uuid, runner: &str, lease_until: UnixMillis, now: UnixMillis) -> Result<bool, RepoError>;
    /// Extends the runner's lease; false when the job finished or another runner took it.
    async fn renew(&self, id: Uuid, runner: &str, lease_until: UnixMillis) -> Result<bool, RepoError>;
    async fn set_model_id(&self, id: Uuid, model_id: Uuid) -> Result<(), RepoError>;
}
```
`CatalogError` maps to api.md codes (`feature_disabled`, `invalid_body`, `license_not_accepted`, `download_too_large`, `insufficient_storage`, `upstream_error`, `backend_timeout`, `not_found`, `already_exists`, `download_finished`, `incompatible_model_file`). `manthan-flags` exports `estimate_memory_mb(file_bytes, ctx_size)` so the catalog's `fits` uses the same formula as `[[models]]`. `AppState` gains `catalog: Arc<Catalog>`.

## Additions made in 1.0

The code in the crates is the reference for these signatures.

| Crate | Addition | Why |
|---|---|---|
| `manthan-flags` | `FlagAdmin: Flags` (definitions, validation, file rules, `pending_restart`, `skipped_rows`, `refresh`, `set_models`), `FlagDef`, `catalogue`, `FlagsExt` typed accessors, `ModelFlagDefaults` | The admin API and CLI write through `FlagRepo`, then call `refresh` so the change is live on return |
| `manthan-db` | `HealthRepo::ping`, `DeviceCodeRepo::count_pending_for_ip`, `PlanRepo::count_users`, `UserRepo::counts`, `UsageRepo::totals_since`. `FlagRepo` takes and returns parsed JSON. `InviteRepo::revoke(by: Some(u))` = `u` must be the creator, else `NotFound` | `/readyz`, GAP-21, plan and dashboard numbers |
| `manthan-auth` | `Accounts` (waitlist, API keys, invites, admin user actions, user views, the recent-login check and deleting one's own account) and `Caller { User, Cli, System }` | These flows create secrets, audit and send mail; gateway and CLI share one implementation |
| `manthan-gateway` | `server::{Listener, ServeOptions, serve}`: TCP or Unix socket (0600, parent 0700, stale socket only removed), header timeout, `max_connections` (over the limit: closed), HTTP/1.1 + HTTP/2, `Peer` extension, graceful shutdown on a `CancellationToken` bounded by `server.shutdown_grace` | `manthan-server` and tests run the same listener |
| `manthan-gateway` | `openapi::{ENDPOINTS, document}` (route list of api.md, diffed in CI), `ui::{Index, prepare_index, cache_control}` (index.html prepared once for `ui.base_path`, request 70), `admin_flags::FlagStore` (`list`, `view`, `set_override`, `clear_override`, `explain`), `edge::spa_csp` | The CLI `flags` commands share the admin API's validation and views; the SPA CSP depends on the captcha config |
| `manthan-server` (lib) | `boot::{Core, Server}` (start order of rows 40, 53, 61), `serve::{start, Running, signal}`, `commands::*`, `cli::*` | Integration tests start the real server in-process |
| `manthan-gateway` | `body::{ApiQuery, ApiPath}` (query and path rejections in the error format), `body::watch_parse_limit` (resizes the parse semaphore with the flag), `authz::CallerContext` (the caller's flag context in the request extensions, for per-caller body limits) | Review L1, L7, L2 |
| `manthan-server` (lib) | `boot::Core::finish_within(budget)` (usage first, then mail, each bounded), `boot::COMMAND_BUDGET`; `Running::shutdown` bounded by `server.shutdown_grace` for streams plus as much for cleanup | Review M4 |
| `manthan-config` | `server.trust_loopback_proxy` | Request 77 |
| `manthan-config` | `auth.turnstile.script_origin` (default `TURNSTILE_SCRIPT_ORIGIN`), `TurnstileConfig::configured` | Captcha widget origin for the SPA CSP (1.H review M2) |
| `manthan-protocol` | `CaptchaConfig.script_url` | `/auth/config` tells the SPA which widget script to load |
| `manthan-backends` | `ModelManager::reload`, `ModelManager::shutdown` | Admin model changes; graceful shutdown |
| `manthan-router` | `Router::{limits, queue_stats, reload_models}`, `QueueTicket::new`, `Lease::new`, `LeaseGuard` | `x-ratelimit-*` headers, stats; lets fakes build tickets |
| `manthan-gateway` | `AppState`; `testing::TestApp` behind `test-util` | What each handler can reach |

## Who implements what

| Trait | Real implementation (workstream) | Fake for tests (1.0, `test-util`) |
|---|---|---|
| `Clock` | `SystemClock` (done, `manthan-protocol`) | `FakeClock` (done) |
| `Auth`, `TokenService`, `PasswordHasher` | `AuthService`, `JwtService`, `Argon2Hasher` (1.C) | `StaticAuth`, `FixedTokenService`, `PlainHasher` |
| `Mailer` | `LogMailer`, `SmtpMailer` (1.C) | `RecordingMailer` |
| `CaptchaVerifier` | `TurnstileVerifier` (1.C) | `AlwaysPass`/`AlwaysFail` |
| `AttemptLimiter` | `MemoryAttemptLimiter` (1.C; also used by 1.F for device and resend limits) | the same, with `FakeClock` |
| `CredentialCache` | `TtlCredentialCache` (1.C) | `NoCache` |
| `FlagSource`, `Flags` | file/env/DB sources + evaluator (1.A) | `StaticFlags` (map of values) |
| `Backend`, `ModelManager` | llama-server, openai-compat (1.D) | `MockBackend`, `StaticModelManager` |
| `Router`, `RateLimitStore` | `QueueRouter`, `MemoryRateLimitStore` (1.E) | `AdmitAll`, the memory store |
| `AuditSink`, `UsageSink` | DB-backed writers (1.G / 1.B) | `RecordingAuditSink`, `RecordingUsageSink` |
| Repositories | sqlx, SQLite + Postgres (1.B) | `memory::*` (HashMap-backed, same semantics including the atomic methods) |

## Additions of the Server v1 contract

The traits added for Phase 3, with their fakes and owners, are listed in
[server-v1.md § 11](server-v1.md#11-traits): `OrgRepo`, `IdentityRepo`, `ConversationRepo`,
`ResponseRepo`, `FileRepo`, `FileStore`, `LeaderElection`, `WorkerRepo`, `ReportRepo`
(`manthan-db`); `IdentityProvider`, `IdentityProviders`, `SecretSealer` and the organisation role
table (`manthan-auth`); `FlagChangeFeed` (`manthan-flags`); `WebSearchProvider` (`manthan-tools`).
`RateLimitStore` (`manthan-router`) gained `add_window`, `get_window`, `acquire_slot`,
`release_slot` and `check`, all with default implementations, so existing stores compile unchanged.
