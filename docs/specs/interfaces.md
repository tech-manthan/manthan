# Interfaces (Phase 1 contract)

These are the trait signatures that let Phase 1 workstreams build in parallel and mock each other (`docs/phases/PHASE-1-server-mvp.md` §1.0). **Signatures only.** The coordinator's 1.0 step copies them into the named crates without logic, plus in-memory fakes in a `testing` module behind a `test-util` Cargo feature.

Conventions:
- Async traits use `#[async_trait::async_trait]` so they stay object-safe (`Arc<dyn Trait>` in `AppState`). Phase 1.0 adds the `async-trait`, `futures` and `tokio-util` crates (MIT/Apache) to the workspace.
- `Send + Sync + 'static` on every trait object. No method blocks the async runtime: CPU-heavy work (Argon2) uses `spawn_blocking`.
- Wire types come from `manthan-protocol` (`openai::*`, `manthan::*`, `ids::*`, `error::*`).
- `Secret<T>` is the redacting wrapper from `manthan-config` (ADR-0009).
- Time is always `UnixMillis` from `Clock`. Nothing calls `SystemTime::now()` directly.
- Each trait error is a `thiserror` enum. The gateway maps it to an `ErrorCode` ([errors.md](errors.md)).

```rust
use std::sync::Arc;
use futures::stream::BoxStream;
use tokio_util::sync::CancellationToken;
use manthan_protocol::{ids::*, openai::*, manthan::*, error::ErrorCode};

/// Unix epoch milliseconds, UTC (same unit as every `_at` DB column).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct UnixMillis(pub i64);
```

## `Clock` (crate `manthan-telemetry`, re-exported where needed)

```rust
pub trait Clock: Send + Sync + 'static {
    /// Wall-clock time, UTC.
    fn now(&self) -> UnixMillis;
}
pub struct SystemClock;                       // real
pub struct FakeClock { /* AtomicI64 */ }      // testing: set(), advance(Duration)
```
Timers and timeouts use `tokio::time` (tests use `tokio::time::pause()`). `Clock` is used for anything that is stored or compared with stored values (expiry, `created_at`, rate windows).

## `Mailer` (crate `manthan-auth`)

```rust
pub struct EmailMessage {
    pub to: String,                 // single recipient
    pub subject: String,
    pub text_body: String,          // always present
    pub html_body: Option<String>,
    pub kind: EmailKind,            // for logs/metrics, never the link itself
}
pub enum EmailKind { VerifyEmail, PasswordReset, Invite, WaitlistApproved }

#[async_trait]
pub trait Mailer: Send + Sync + 'static {
    async fn send(&self, message: EmailMessage) -> Result<(), MailError>;
}
#[derive(thiserror::Error, Debug)]
pub enum MailError { #[error("transport: {0}")] Transport(String), #[error("rejected: {0}")] Rejected(String) }
```
Implementations: `LogMailer` (development; appends the message, with its link, to `{data.dir}/mail.log` (mode 0600), never to the main log (GAP-18)), `SmtpMailer` (lettre), and `RecordingMailer` (testing; keeps the messages in memory). A send failure never fails the request that triggered it (sign-up still succeeds); it is logged, and the user can resend.

## `CaptchaVerifier` (crate `manthan-auth`)

```rust
#[async_trait]
pub trait CaptchaVerifier: Send + Sync + 'static {
    /// `Ok(true)` = human. Network errors → `Err`, which the caller treats as failure (fail closed).
    async fn verify(&self, token: &str, client_ip: Option<std::net::IpAddr>) -> Result<bool, CaptchaError>;
}
```
Implementations: `TurnstileVerifier` (POSTs to the Cloudflare siteverify URL with the secret from config), `AlwaysPass` / `AlwaysFail` (testing).

## `AttemptLimiter` (crate `manthan-auth`)

One implementation for every auth throttle (GAP-25): login per account / per (account, IP) / per IP, sign-up and waitlist per IP, password-forgot, verify-resend, device-code creation, and wrong device user codes. In memory in Phase 1; it uses `Clock`, so tests drive time with `FakeClock`.

```rust
pub struct AttemptKey { pub scope: &'static str, pub subject: String }   // e.g. ("login_ip", "198.51.100.7")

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
    #[error("unavailable: {0}")] Unavailable(String),                                      // → model_unavailable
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
Implementations: `LlamaServerBackend` + `SidecarManager`, `OpenAiCompatBackend`, and `MockBackend` (deterministic tokens, configurable latency, failure injection, and tool-call output).

Sidecar construction (GAP-01, GAP-02; details in [config.md § Sidecar hardening](config.md#sidecar-hardening-gap-01-gap-02)):
```rust
pub struct SidecarSpec {
    pub model: ModelRow,
    pub port: u16,
    pub api_key: Secret<String>,      // fresh 32 random bytes per spawn; passed via env LLAMA_API_KEY, never argv
    pub args: Vec<String>,            // fixed args (incl. --host 127.0.0.1, --no-webui) + validated extra_args
}
impl LlamaServerBackend {
    /// Every HTTP call to the sidecar sends `Authorization: Bearer <api_key>`.
    pub fn new(base_url: url::Url, api_key: Secret<String>, http: reqwest::Client) -> Self;
}
/// Rejects reserved llama-server flags (short, long and `--flag=value` forms).
pub fn validate_extra_args(args: &[String]) -> Result<(), Vec<String>>;
```

## Router and admission (crate `manthan-router`)

```rust
pub struct Admission {
    pub request_id: RequestId,
    pub user_id: UserId,
    pub api_key_id: Option<ApiKeyId>,
    pub plan: Arc<PlanLimits>,             // plan row + flag caps already applied
    pub model: String,                     // resolved model name (aliases already resolved)
    pub priority: Priority,
    pub estimated_tokens: u32,             // prompt tokens + max_tokens, for daily-quota pre-check
}

#[async_trait]
pub trait Router: Send + Sync + 'static {
    /// Synchronous checks (rpm, tokens/day, concurrency, queue depth). Err → 429 before any byte is sent.
    fn admit(&self, a: Admission) -> Result<QueueTicket, AdmissionError>;
    /// Resolve name or alias → model, checking enabled flag and plan access.
    fn resolve_model(&self, requested: &str, plan: &PlanLimits) -> Result<ResolvedModel, ErrorCode>;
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
    pub actor: Actor,                      // User(UserId) | ApiKey(UserId, ApiKeyId) | System | Cli | Anonymous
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
    async fn record(&self, event: AuditEvent) -> Result<(), RepoError>;
}

pub trait UsageSink: Send + Sync + 'static {
    /// Non-blocking: pushes into a bounded channel flushed every 1 s or N events (1.B).
    /// When the channel is full, the event is counted in a metric and dropped, never awaited.
    fn record(&self, event: NewUsageEvent);
}
```

## Repositories (crate `manthan-db`)

Rows are plain structs mirroring [db-schema.md](db-schema.md), with UUIDs as `uuid::Uuid`, times as `UnixMillis`, and JSON columns already parsed. Every method is async and returns `Result<_, RepoError>`. Operations that must be atomic are single methods, because callers never hold transactions.

```rust
#[derive(thiserror::Error, Debug)]
pub enum RepoError {
    #[error("not found")] NotFound,
    #[error("conflict: {0}")] Conflict(&'static str),      // unique violation: "email", "name", "alias", ...
    #[error("database: {0}")] Database(String),
}

#[async_trait] pub trait UserRepo: Send + Sync + 'static {
    async fn get(&self, id: Uuid) -> Result<UserRow, RepoError>;
    async fn get_by_email(&self, email_normalized: &str) -> Result<UserRow, RepoError>;   // non-deleted only
    async fn list(&self, filter: UserFilter, page: PageReq) -> Result<Page<UserRow>, RepoError>;
    /// Atomic: insert user + password + (if Some) redeem the invite and insert the redemption.
    /// Invite no longer valid → Conflict("invite"); email exists → Conflict("email").
    async fn create(&self, new: NewUser, password_hash: Option<String>, invite: Option<RedeemInvite>) -> Result<UserRow, RepoError>;
    async fn update(&self, id: Uuid, patch: UserPatch, now: UnixMillis) -> Result<UserRow, RepoError>;
    /// Soft delete + revoke all sessions and keys, atomically.
    async fn soft_delete(&self, id: Uuid, now: UnixMillis) -> Result<(), RepoError>;
    async fn count_active_admins(&self) -> Result<u64, RepoError>;
    async fn touch_login(&self, id: Uuid, now: UnixMillis) -> Result<(), RepoError>;
}

#[async_trait] pub trait CredentialRepo: Send + Sync + 'static {
    async fn get_password_hash(&self, user_id: Uuid) -> Result<Option<String>, RepoError>;
    async fn set_password_hash(&self, user_id: Uuid, phc: &str, now: UnixMillis) -> Result<(), RepoError>;
}

#[async_trait] pub trait SessionRepo: Send + Sync + 'static {
    async fn create(&self, new: NewSession) -> Result<SessionRow, RepoError>;
    async fn find_by_hash(&self, token_hash: &str) -> Result<SessionRow, RepoError>;
    /// Atomic rotate: marks `old` rotated and inserts `new` only if `old` was not yet rotated/revoked.
    /// Already rotated → Conflict("reused") (caller then revokes the family).
    async fn rotate(&self, old_id: Uuid, new: NewSession, now: UnixMillis) -> Result<SessionRow, RepoError>;
    async fn revoke_family(&self, family_id: Uuid, reason: RevokeReason, now: UnixMillis) -> Result<u64, RepoError>;
    async fn revoke_all_for_user(&self, user_id: Uuid, except_family: Option<Uuid>, reason: RevokeReason, now: UnixMillis) -> Result<u64, RepoError>;
    /// Family ids revoked since `since`, to keep the in-memory access-token revocation set fresh.
    async fn revoked_families_since(&self, since: UnixMillis) -> Result<Vec<Uuid>, RepoError>;
}

#[async_trait] pub trait ApiKeyRepo: Send + Sync + 'static {
    async fn create(&self, new: NewApiKey) -> Result<ApiKeyRow, RepoError>;          // Conflict("prefix") → regenerate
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
    async fn sync_config(&self, models: Vec<NewModel>, aliases: Vec<(String, String)>, now: UnixMillis) -> Result<(), RepoError>;
    async fn create(&self, new: NewModel) -> Result<ModelRow, RepoError>;
    async fn update(&self, id: Uuid, patch: ModelPatch, now: UnixMillis) -> Result<ModelRow, RepoError>;
    async fn soft_delete(&self, id: Uuid, now: UnixMillis) -> Result<(), RepoError>;
    async fn list_aliases(&self) -> Result<Vec<AliasRow>, RepoError>;
    async fn set_alias(&self, alias: &str, model_id: Uuid, now: UnixMillis) -> Result<AliasRow, RepoError>;
    async fn delete_alias(&self, alias: &str) -> Result<(), RepoError>;
}

#[async_trait] pub trait FlagRepo: Send + Sync + 'static {
    async fn overrides(&self) -> Result<Vec<FlagOverrideRow>, RepoError>;
    async fn rules(&self) -> Result<Vec<FlagRuleRow>, RepoError>;
    /// Returns the previous value (for the audit old → new).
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
    /// pending → approved|denied (else Conflict("decided")).
    async fn decide(&self, id: Uuid, user_id: Uuid, approve: bool, now: UnixMillis) -> Result<DeviceCodeRow, RepoError>;
    /// approved → consumed exactly once (else Conflict("consumed")).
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
    pub device_codes: Arc<dyn DeviceCodeRepo>,
}
pub struct PageReq { pub limit: u32, pub after: Option<Uuid> }
pub struct Page<T> { pub items: Vec<T>, pub has_more: bool }
```
The row, `New*`, `*Patch`, `*Filter` and `*Query` structs are the column lists from db-schema.md. 1.B writes them in 1.0, and they are part of this contract.

## Who implements what

| Trait | Real implementation (workstream) | Fake for tests (1.0, `test-util`) |
|---|---|---|
| `Clock` | `SystemClock` (1.G) | `FakeClock` |
| `Mailer` | `LogMailer`, `SmtpMailer` (1.C) | `RecordingMailer` |
| `CaptchaVerifier` | `TurnstileVerifier` (1.C) | `AlwaysPass`/`AlwaysFail` |
| `AttemptLimiter` | `MemoryAttemptLimiter` (1.C; also used by 1.F for device and resend limits) | the same, with `FakeClock` |
| `CredentialCache` | `TtlCredentialCache` (1.C) | `NoCache` |
| `FlagSource`, `Flags` | file/env/DB sources + evaluator (1.A) | `StaticFlags` (map of values) |
| `Backend`, `ModelManager` | llama-server, openai-compat (1.D) | `MockBackend`, `StaticModelManager` |
| `Router`, `RateLimitStore` | `QueueRouter`, `MemoryRateLimitStore` (1.E) | `AdmitAll`, the memory store |
| `AuditSink`, `UsageSink` | DB-backed writers (1.G / 1.B) | `RecordingAuditSink`, `RecordingUsageSink` |
| Repositories | sqlx, SQLite + Postgres (1.B) | `memory::*` (HashMap-backed, same semantics including the atomic methods) |
