//! The server's flag catalogue and its typed accessors, transcribed from `docs/specs/flags.md`
//! § Catalogue. Adding, removing or retyping a flag changes both files together; the registry
//! test compares them.

use std::time::Duration;

use manthan_protocol::manthan::SignupMode;
use manthan_protocol::manthan::admin::LoadMode;
use manthan_protocol::manthan::flags::{FlagScope, FlagType};

use crate::accessors::{
    big_number, duration, list, model_list, model_truth, number, parsed, text, truth,
};
use crate::{
    BackoffScope, CaptchaProvider, EvalContext, FlagDef, Flags, VoiceInput, WebSearchKind,
    WhoCanInvite,
};

/// The fixed flags, in spec order.
pub static FIXED: &[FlagDef] = &[
    FlagDef {
        key: "auth.signup.mode",
        flag_type: FlagType::Enum,
        default_json: "\"invite_only\"",
        allowed: &["open", "approval", "invite_only", "closed"],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: true,
        restart_required: false,
        description: "How people without an invite can join. open: create an account. approval: join the waitlist and an admin approves. invite_only: invite required. closed: no sign-up, not even with an invite",
    },
    FlagDef {
        key: "auth.signup.email_domains_allow",
        flag_type: FlagType::List,
        default_json: "[]",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "If non-empty, only these email domains may sign up (invites included). Exact domain match, lowercase",
    },
    FlagDef {
        key: "auth.signup.email_domains_deny",
        flag_type: FlagType::List,
        default_json: "[]",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Email domains refused at sign-up and waitlist. Checked after the allow list",
    },
    FlagDef {
        key: "auth.signup.captcha",
        flag_type: FlagType::Enum,
        default_json: "\"off\"",
        allowed: &["off", "turnstile", "hcaptcha"],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: true,
        restart_required: false,
        description: "CAPTCHA on sign-up and waitlist. turnstile is supported; hcaptcha is reserved and rejected with invalid_flag_value for now. Needs config auth.turnstile.site_key + secret",
    },
    FlagDef {
        key: "auth.signup.per_ip_limit",
        flag_type: FlagType::Int,
        default_json: "5",
        allowed: &[],
        min: Some(0),
        max: Some(10_000),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Sign-up + waitlist attempts per client IP per window, including accounts made on a first sign-in with a social or company provider. 0 = unlimited",
    },
    FlagDef {
        key: "auth.signup.per_ip_window",
        flag_type: FlagType::Duration,
        default_json: "\"1h\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Window for per_ip_limit",
    },
    FlagDef {
        key: "auth.signup.hide_existing_accounts",
        flag_type: FlagType::Bool,
        default_json: "true",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Sign-up answers 202 check_email for every address, so it never tells whether one has an account. An existing owner gets a notice mail instead (rate-limited per address); self sign-ups get no session and cannot log in until they verify their email. Off: 201 with a session, and 409 email_taken for a taken address",
    },
    FlagDef {
        key: "auth.waitlist.enabled",
        flag_type: FlagType::Bool,
        default_json: "true",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: true,
        restart_required: false,
        description: "Allow POST /auth/waitlist while mode is invite_only or closed. In approval mode sign-up always uses the waitlist",
    },
    FlagDef {
        key: "auth.invites.enabled",
        flag_type: FlagType::Bool,
        default_json: "true",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: true,
        restart_required: false,
        description: "Invite links can be created and redeemed. Off: redemption fails with invites_disabled (except in open mode, where the invite is ignored and normal sign-up applies)",
    },
    FlagDef {
        key: "auth.invites.who_can_invite",
        flag_type: FlagType::Enum,
        default_json: "\"admins\"",
        allowed: &["admins", "members"],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: true,
        restart_required: false,
        description: "Who may create invites. members enables /v1/me/invites for members (member invites always grant role member and plan plans.invited)",
    },
    FlagDef {
        key: "auth.invites.max_per_user",
        flag_type: FlagType::Int,
        default_json: "5",
        allowed: &[],
        min: Some(0),
        max: Some(1_000),
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: false,
        restart_required: false,
        description: "Max active (unexpired, unrevoked, not used up) invites a member may hold. Admins are not limited",
    },
    FlagDef {
        key: "auth.invites.member_max_uses",
        flag_type: FlagType::Int,
        default_json: "1",
        allowed: &[],
        min: Some(1),
        max: Some(1_000),
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: false,
        restart_required: false,
        description: "Largest max_uses of an invite a member creates; more is 400 invalid_body. Admins are not limited",
    },
    FlagDef {
        key: "auth.invites.default_expiry",
        flag_type: FlagType::Duration,
        default_json: "\"7d\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Expiry when the creator gives none",
    },
    FlagDef {
        key: "auth.invites.max_expiry",
        flag_type: FlagType::Duration,
        default_json: "\"30d\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Longest expiry a creator may set",
    },
    FlagDef {
        key: "auth.email_verification.required",
        flag_type: FlagType::Bool,
        default_json: "true",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: true,
        restart_required: false,
        description: "Unverified users can log in but get email_not_verified on model calls and key creation",
    },
    FlagDef {
        key: "auth.email_verification.token_ttl",
        flag_type: FlagType::Duration,
        default_json: "\"24h\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Verification link lifetime",
    },
    FlagDef {
        key: "auth.password.min_length",
        flag_type: FlagType::Int,
        default_json: "8",
        allowed: &[],
        min: Some(8),
        max: Some(128),
        scopes: &[FlagScope::Global],
        client_visible: true,
        restart_required: false,
        description: "Minimum password length (NIST 800-63B)",
    },
    FlagDef {
        key: "auth.password.max_length",
        flag_type: FlagType::Int,
        default_json: "128",
        allowed: &[],
        min: Some(64),
        max: Some(1_024),
        scopes: &[FlagScope::Global],
        client_visible: true,
        restart_required: false,
        description: "Maximum length; bounds hashing work",
    },
    FlagDef {
        key: "auth.password.breached_check",
        flag_type: FlagType::Bool,
        default_json: "true",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Refuse new passwords that are in the bundled list of common breached passwords",
    },
    FlagDef {
        key: "auth.password.reset_token_ttl",
        flag_type: FlagType::Duration,
        default_json: "\"1h\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Password reset link lifetime",
    },
    FlagDef {
        key: "auth.session.access_ttl",
        flag_type: FlagType::Duration,
        default_json: "\"15m\"",
        allowed: &[],
        min: Some(60_000),
        max: Some(900_000),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Access JWT lifetime; capped at 15 min",
    },
    FlagDef {
        key: "auth.session.refresh_idle_ttl",
        flag_type: FlagType::Duration,
        default_json: "\"30d\"",
        allowed: &[],
        min: Some(3_600_000),
        max: Some(7_776_000_000),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Refresh token expires if unused this long",
    },
    FlagDef {
        key: "auth.session.refresh_max_lifetime",
        flag_type: FlagType::Duration,
        default_json: "\"90d\"",
        allowed: &[],
        min: Some(3_600_000),
        max: Some(31_536_000_000),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Absolute lifetime of a refresh family",
    },
    FlagDef {
        key: "auth.session.reauth_window",
        flag_type: FlagType::Duration,
        default_json: "\"5m\"",
        allowed: &[],
        min: Some(0),
        max: Some(3_600_000),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "How recent auth_time must be to create an API key without current_password. 0s = always ask",
    },
    FlagDef {
        key: "auth.session.refresh_replay_window",
        flag_type: FlagType::Duration,
        default_json: "\"10s\"",
        allowed: &[],
        min: Some(0),
        max: Some(30_000),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "The same client may repeat a refresh this long and get the same successor. 0s = off",
    },
    FlagDef {
        key: "auth.login.max_failures_per_account",
        flag_type: FlagType::Int,
        default_json: "5",
        allowed: &[],
        min: Some(1),
        max: Some(100),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Failed logins for one account before backoff starts",
    },
    FlagDef {
        key: "auth.login.max_failures_per_account_global",
        flag_type: FlagType::Int,
        default_json: "50",
        allowed: &[],
        min: Some(1),
        max: Some(100_000),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Failed logins for one account from **all** IPs per 24 h before every login to it needs a CAPTCHA. Never a lockout",
    },
    FlagDef {
        key: "auth.login.lockout_base",
        flag_type: FlagType::Duration,
        default_json: "\"30s\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "First backoff; doubles each further failure",
    },
    FlagDef {
        key: "auth.login.lockout_max",
        flag_type: FlagType::Duration,
        default_json: "\"15m\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Backoff ceiling",
    },
    FlagDef {
        key: "auth.login.max_failures_per_ip",
        flag_type: FlagType::Int,
        default_json: "20",
        allowed: &[],
        min: Some(1),
        max: Some(10_000),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Failed logins per IP per ip_window before too_many_attempts",
    },
    FlagDef {
        key: "auth.login.ip_window",
        flag_type: FlagType::Duration,
        default_json: "\"15m\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Window for the per-IP counter",
    },
    FlagDef {
        key: "auth.login.backoff_scope",
        flag_type: FlagType::Enum,
        default_json: "\"account_ip\"",
        allowed: &["account_ip", "account"],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Key of the per-account backoff counter. account_ip (default) backs off only the IPs that failed for that account, so an attacker cannot lock the real user out. account backs off the account for everyone",
    },
    FlagDef {
        key: "auth.providers.password.enabled",
        flag_type: FlagType::Bool,
        default_json: "true",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: true,
        restart_required: false,
        description: "Password login and sign-up. Off: /auth/login, /auth/signup, /auth/password/* return feature_disabled",
    },
    FlagDef {
        key: "auth.device_flow.enabled",
        flag_type: FlagType::Bool,
        default_json: "true",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: true,
        restart_required: false,
        description: "RFC 8628 device login for the CLI",
    },
    FlagDef {
        key: "auth.device_flow.allow_admin",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Let device-flow sessions use /admin/*",
    },
    FlagDef {
        key: "auth.device_flow.code_ttl",
        flag_type: FlagType::Duration,
        default_json: "\"10m\"",
        allowed: &[],
        min: Some(60_000),
        max: Some(1_800_000),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Device/user code lifetime",
    },
    FlagDef {
        key: "auth.device_flow.poll_interval",
        flag_type: FlagType::Duration,
        default_json: "\"5s\"",
        allowed: &[],
        min: Some(1_000),
        max: Some(60_000),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Minimum polling interval given to clients",
    },
    FlagDef {
        key: "auth.device_flow.per_ip_limit",
        flag_type: FlagType::Int,
        default_json: "10",
        allowed: &[],
        min: Some(1),
        max: Some(10_000),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "POST /auth/device/code calls per client IP per hour",
    },
    FlagDef {
        key: "auth.device_flow.max_pending_per_ip",
        flag_type: FlagType::Int,
        default_json: "5",
        allowed: &[],
        min: Some(1),
        max: Some(1_000),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Unexpired pending device codes per client IP; more → 429 too_many_attempts",
    },
    FlagDef {
        key: "auth.api_keys.enabled",
        flag_type: FlagType::Bool,
        default_json: "true",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: true,
        restart_required: false,
        description: "Creating and using API keys. Off: existing keys get 401 invalid_api_key (kill switch)",
    },
    FlagDef {
        key: "auth.api_keys.max_per_user",
        flag_type: FlagType::Int,
        default_json: "10",
        allowed: &[],
        min: Some(0),
        max: Some(1_000),
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: false,
        restart_required: false,
        description: "Active keys per user",
    },
    FlagDef {
        key: "auth.api_keys.default_expiry",
        flag_type: FlagType::Duration,
        default_json: "\"90d\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Expiry when the creator gives none. 0s = never",
    },
    FlagDef {
        key: "auth.api_keys.max_expiry",
        flag_type: FlagType::Duration,
        default_json: "\"365d\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Longest allowed expiry. 0s = unlimited (allows never-expiring keys)",
    },
    FlagDef {
        key: "email.html",
        flag_type: FlagType::Bool,
        default_json: "true",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Every mail carries a branded HTML part next to its plain text (same content, no remote images or tracking). Off: plain text only",
    },
    FlagDef {
        key: "email.test.per_hour",
        flag_type: FlagType::Int,
        default_json: "5",
        allowed: &[],
        min: Some(1),
        max: Some(100),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Test mails (POST /admin/email/test) one admin may send per hour; more is 429 too_many_attempts",
    },
    FlagDef {
        key: "plans.open_signup",
        flag_type: FlagType::String,
        default_json: "\"free\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Plan for open sign-ups and approved waitlist entries. Must name an existing plan",
    },
    FlagDef {
        key: "plans.invited",
        flag_type: FlagType::String,
        default_json: "\"member\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Default plan pre-filled for new invites; member-created invites always use it",
    },
    FlagDef {
        key: "limits.max_request_bytes",
        flag_type: FlagType::Int,
        default_json: "2097152",
        allowed: &[],
        min: Some(1_024),
        max: Some(8_388_608),
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "Max request body for /v1/* (other routes: fixed 64 KiB). Over → 413",
    },
    FlagDef {
        key: "limits.max_concurrent_parses",
        flag_type: FlagType::Int,
        default_json: "4",
        allowed: &[],
        min: Some(1),
        max: Some(256),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Model request bodies parsed at the same time; others wait (bounded by server.body_read_timeout). Bounds peak parse memory",
    },
    FlagDef {
        key: "limits.max_output_tokens",
        flag_type: FlagType::Int,
        default_json: "8192",
        allowed: &[],
        min: Some(1),
        max: Some(1_000_000),
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "Hard cap on max_tokens whatever the plan says",
    },
    FlagDef {
        key: "limits.max_concurrent_per_key",
        flag_type: FlagType::Int,
        default_json: "4",
        allowed: &[],
        min: Some(0),
        max: Some(1_000),
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: false,
        restart_required: false,
        description: "In-flight requests per API key (plan limit is per user). 0 = no per-key limit",
    },
    FlagDef {
        key: "limits.request_timeout",
        flag_type: FlagType::Duration,
        default_json: "\"10m\"",
        allowed: &[],
        min: Some(1_000),
        max: Some(3_600_000),
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: false,
        restart_required: false,
        description: "Total time a model request may take after leaving the queue",
    },
    FlagDef {
        key: "limits.upstream_idle_timeout",
        flag_type: FlagType::Duration,
        default_json: "\"120s\"",
        allowed: &[],
        min: Some(1_000),
        max: Some(1_800_000),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Abort if the backend sends nothing for this long",
    },
    FlagDef {
        key: "limits.max_messages",
        flag_type: FlagType::Int,
        default_json: "1000",
        allowed: &[],
        min: Some(1),
        max: Some(10_000),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Max messages entries per chat request",
    },
    FlagDef {
        key: "limits.max_tools",
        flag_type: FlagType::Int,
        default_json: "128",
        allowed: &[],
        min: Some(0),
        max: Some(1_000),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Max tools entries per request",
    },
    FlagDef {
        key: "limits.max_schema_bytes",
        flag_type: FlagType::Int,
        default_json: "65536",
        allowed: &[],
        min: Some(1_024),
        max: Some(4_194_304),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Total serialized size of response_format.json_schema.schema plus all tool parameters. Over → 400 invalid_response_format / invalid_tools",
    },
    FlagDef {
        key: "limits.max_schema_depth",
        flag_type: FlagType::Int,
        default_json: "32",
        allowed: &[],
        min: Some(1),
        max: Some(256),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Max nesting depth of any of those schemas. Only local $ref (#/…) is allowed",
    },
    FlagDef {
        key: "limits.max_images",
        flag_type: FlagType::Int,
        default_json: "4",
        allowed: &[],
        min: Some(0),
        max: Some(64),
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: false,
        restart_required: false,
        description: "Image parts per request",
    },
    FlagDef {
        key: "limits.max_image_bytes",
        flag_type: FlagType::Int,
        default_json: "5242880",
        allowed: &[],
        min: Some(1_024),
        max: Some(33_554_432),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Decoded size of one image. Over → 400 unsupported_content_part",
    },
    FlagDef {
        key: "limits.stream_write_stall_timeout",
        flag_type: FlagType::Duration,
        default_json: "\"30s\"",
        allowed: &[],
        min: Some(1_000),
        max: Some(600_000),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "If a streaming client accepts no bytes for this long, the stream is aborted and the slot freed (usage cancelled)",
    },
    FlagDef {
        key: "models.memory_budget_mb",
        flag_type: FlagType::Int,
        default_json: "9216",
        allowed: &[],
        min: Some(256),
        max: Some(1_048_576),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Total estimated memory loaded models may use (9 GiB fits the 16 GB Mac, §9.4). Loading beyond it evicts the least recently used on_demand model, or fails with model_unavailable",
    },
    FlagDef {
        key: "models.list_aliases",
        flag_type: FlagType::Bool,
        default_json: "true",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "GET /v1/models also lists aliases as entries",
    },
    FlagDef {
        key: "models.min_resident",
        flag_type: FlagType::Duration,
        default_json: "\"60s\"",
        allowed: &[],
        min: Some(0),
        max: Some(3_600_000),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "A model loaded less than this long ago is never evicted to make room for another. If nothing can be evicted, the new request gets 503 model_unavailable + Retry-After (stops load thrashing)",
    },
    FlagDef {
        key: "models.catalog.enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Model catalog routes /admin/catalog/{curated,search,repos,downloads} (api.md § Model catalog). Off → 403 feature_disabled. Default off: the catalog makes outbound requests to catalog.hf.base_url",
    },
    FlagDef {
        key: "models.catalog.max_download_bytes",
        flag_type: FlagType::Int,
        default_json: "21474836480",
        allowed: &[],
        min: Some(1_048_576),
        max: Some(1_099_511_627_776),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Most bytes one catalog download may fetch (all its files). Over → 422 download_too_large",
    },
    FlagDef {
        key: "models.catalog.min_free_disk_mb",
        flag_type: FlagType::Int,
        default_json: "5120",
        allowed: &[],
        min: Some(0),
        max: Some(1_048_576),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Free space that must remain in backends.models_dir after a download or import. Less → 507 insufficient_storage (checked at start and before each file)",
    },
    FlagDef {
        key: "models.ollama.import_enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "/admin/catalog/ollama*: list and import models from the local Ollama store (catalog.ollama.dir). Off → 403 feature_disabled",
    },
    FlagDef {
        key: "features.tools",
        flag_type: FlagType::Bool,
        default_json: "true",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[
            FlagScope::Role,
            FlagScope::Plan,
            FlagScope::User,
            FlagScope::Percent,
        ],
        client_visible: true,
        restart_required: false,
        description: "Accept tools/tool_choice. Off: requests with tools get feature_disabled",
    },
    FlagDef {
        key: "features.json_schema",
        flag_type: FlagType::Bool,
        default_json: "true",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[
            FlagScope::Role,
            FlagScope::Plan,
            FlagScope::User,
            FlagScope::Percent,
        ],
        client_visible: true,
        restart_required: false,
        description: "Accept response_format json_object/json_schema",
    },
    FlagDef {
        key: "features.vision",
        flag_type: FlagType::Bool,
        default_json: "true",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[
            FlagScope::Role,
            FlagScope::Plan,
            FlagScope::User,
            FlagScope::Percent,
        ],
        client_visible: true,
        restart_required: false,
        description: "Accept image_url content parts (only for models with the vision capability)",
    },
    FlagDef {
        key: "features.embeddings",
        flag_type: FlagType::Bool,
        default_json: "true",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "POST /v1/embeddings",
    },
    FlagDef {
        key: "features.legacy_completions",
        flag_type: FlagType::Bool,
        default_json: "true",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "POST /v1/completions",
    },
    FlagDef {
        key: "features.reasoning_content",
        flag_type: FlagType::Bool,
        default_json: "true",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "Pass the backend's reasoning_content (thinking text) through to clients; off = strip it",
    },
    FlagDef {
        key: "features.logprobs",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "Accept logprobs/top_logprobs. Off: requests asking for them get feature_disabled",
    },
    FlagDef {
        key: "features.admin_ui",
        flag_type: FlagType::Bool,
        default_json: "true",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: true,
        description: "Serve the embedded SPA. The JSON API is unaffected",
    },
    FlagDef {
        key: "features.docs",
        flag_type: FlagType::Bool,
        default_json: "true",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: true,
        restart_required: false,
        description: "Serve the embedded documentation site at /docs (public, no sign-in). Off: /docs answers 404 and the web console hides its Docs and Learn more links",
    },
    FlagDef {
        key: "features.front_page",
        flag_type: FlagType::Bool,
        default_json: "true",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "GET / serves the public front page (name, description, how to get access, models, base URL, status) to visitors who are not signed in; signed-in users go on to the console. Off: / redirects to the console as before and GET /public/info answers 404",
    },
    FlagDef {
        key: "features.account_export",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: true,
        restart_required: false,
        description: "People can download their own data (profile, sign-ins, key metadata, usage, sessions, personal chats, projects and files) from the account page: POST /v1/me/export",
    },
    FlagDef {
        key: "features.account_delete",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: true,
        restart_required: false,
        description: "People can delete their own account from the account page (POST /v1/me/delete): needs a recent sign-in and the typed address; refused for the last owner of an organisation and the last admin",
    },
    FlagDef {
        key: "api.extra_params_allowlist",
        flag_type: FlagType::List,
        default_json: "[\"top_k\", \"min_p\", \"repeat_penalty\"]",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Non-OpenAI top-level request fields forwarded to the backend. May only contain names from FORWARDABLE_PARAMS (top_k, min_p, typical_p, repeat_penalty, repeat_last_n); anything else, such as n_predict or grammar, → invalid_flag_value. Other unknown fields are accepted and dropped (see api.md § Unknown fields)",
    },
    FlagDef {
        key: "api.openapi.public",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Serve /openapi.json without authentication. Off: it needs a logged-in user",
    },
    FlagDef {
        key: "streaming.keepalive_interval",
        flag_type: FlagType::Duration,
        default_json: "\"15s\"",
        allowed: &[],
        min: Some(1_000),
        max: Some(60_000),
        scopes: &[FlagScope::Global],
        client_visible: true,
        restart_required: false,
        description: "Send : keep-alive if nothing else was sent for this long (streaming.md)",
    },
    FlagDef {
        key: "streaming.queue_position_comments",
        flag_type: FlagType::Bool,
        default_json: "true",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Send : queue position=… comments while a stream waits",
    },
    FlagDef {
        key: "ops.maintenance.enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: true,
        restart_required: false,
        description: "Kill switch: all /v1/* model routes and sign-up/login answer 503 maintenance. Admin, /auth/refresh and health keep working",
    },
    FlagDef {
        key: "ops.maintenance.message",
        flag_type: FlagType::String,
        default_json: "\"Manthan is down for maintenance.\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: true,
        restart_required: false,
        description: "Message used for maintenance errors and shown by clients",
    },
    FlagDef {
        key: "ops.queue.max_depth",
        flag_type: FlagType::Int,
        default_json: "16",
        allowed: &[],
        min: Some(0),
        max: Some(10_000),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Waiting requests per model before queue_full",
    },
    FlagDef {
        key: "ops.queue.max_wait",
        flag_type: FlagType::Duration,
        default_json: "\"120s\"",
        allowed: &[],
        min: Some(1_000),
        max: Some(3_600_000),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Longest time in a queue before queue_timeout",
    },
    FlagDef {
        key: "ops.queue.fair_share",
        flag_type: FlagType::Bool,
        default_json: "true",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Round robin across users inside a priority class, every user with weight 1; a lower class is served after 8 grants in a row to higher ones (interfaces.md § Router). Off = FIFO",
    },
    FlagDef {
        key: "ops.queue.reject_priority_overreach",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "x-manthan-priority above the plan's priority_max: true = 403 priority_not_allowed, false = clamp",
    },
    FlagDef {
        key: "ops.log_level",
        flag_type: FlagType::String,
        default_json: "\"info\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "tracing env-filter directive, e.g. info,manthan_router=debug. Applied live via a reload handle. The dependency targets hyper, h2, reqwest, rustls, sqlx and tower_http are **clamped to info** whatever the directive says, because their debug output can contain headers and bodies",
    },
    FlagDef {
        key: "ops.metrics.enabled",
        flag_type: FlagType::Bool,
        default_json: "true",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: true,
        description: "Serve Prometheus metrics on the metrics listener (config.md telemetry.metrics.bind)",
    },
    FlagDef {
        key: "privacy.log_prompts",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::User],
        client_visible: false,
        restart_required: false,
        description: "Log prompt and completion text at debug level. Off: never logged anywhere. Enabling it is audited, and the user can see it (prompt_logging in GET /v1/me)",
    },
    FlagDef {
        key: "privacy.expose_cached_tokens",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Report usage.prompt_tokens_details.cached_tokens to clients. Off: always reported as 0, so prefix-cache hits do not reveal other users' prompts. Usage events always store the real value",
    },
    FlagDef {
        key: "privacy.usage_retention_days",
        flag_type: FlagType::Int,
        default_json: "90",
        allowed: &[],
        min: Some(1),
        max: Some(3_650),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Delete usage_events older than this",
    },
    FlagDef {
        key: "privacy.audit_retention_days",
        flag_type: FlagType::Int,
        default_json: "365",
        allowed: &[],
        min: Some(30),
        max: Some(3_650),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Delete audit_log entries older than this",
    },
    FlagDef {
        key: "ui.brand.description",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "One line under the name on the front page, e.g. what the server is for. Plain text, at most 200 characters. Empty: no line",
    },
    FlagDef {
        key: "ui.front_page.show_models",
        flag_type: FlagType::Bool,
        default_json: "true",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "The front page and GET /public/info list the names, capabilities and state of the models a new account gets. Off: no model names are public",
    },
    FlagDef {
        key: "ui.front_page.show_powered_by",
        flag_type: FlagType::Bool,
        default_json: "true",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "The small \"Runs on Manthan\" line in the front page footer. Admins may turn it off",
    },
    FlagDef {
        key: "ui.theme.product_name",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "The product name in the web UI: header, tab title and sign-in page. Plain text, at most 60 characters. Empty: Manthan",
    },
    FlagDef {
        key: "ui.theme.accent",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Accent colour of the web UI (lamps, fills, progress), as #rgb or #rrggbb. Empty: the built-in orange",
    },
    FlagDef {
        key: "ui.theme.mode",
        flag_type: FlagType::Enum,
        default_json: "\"system\"",
        allowed: &["light", "dark", "system"],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Light or dark web UI. light, dark: always. system: follow each device's own setting",
    },
    FlagDef {
        key: "ui.theme.font",
        flag_type: FlagType::Enum,
        default_json: "\"plex\"",
        allowed: &["plex", "system"],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Fonts of the web UI. plex: IBM Plex Sans and Plex Mono, served by this server. system: the device's own fonts",
    },
    FlagDef {
        key: "ui.theme.sign_in_headline",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Headline on the sign-in page. Plain text, at most 120 characters. Empty: the built-in line",
    },
    FlagDef {
        key: "ui.theme.logo.light",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Logo on light backgrounds, also the tab icon: an absolute same-origin path such as /brand/logo.svg, or a base64 data:image/png, data:image/svg+xml or data:image/webp URL of at most 60000 characters. Empty: the Manthan mark",
    },
    FlagDef {
        key: "ui.theme.logo.dark",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Logo on dark backgrounds, in the same form as ui.theme.logo.light. Empty: the light logo",
    },
    FlagDef {
        key: "ui.theme.light.bg",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Light colour scheme: page ground, as #rgb or #rrggbb. Empty: the built-in colour",
    },
    FlagDef {
        key: "ui.theme.light.surface",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Light colour scheme: cards, fields and dialogs, as #rgb or #rrggbb. Empty: the built-in colour",
    },
    FlagDef {
        key: "ui.theme.light.fg",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Light colour scheme: text, primary buttons and rules, as #rgb or #rrggbb. Empty: the built-in colour",
    },
    FlagDef {
        key: "ui.theme.light.muted",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Light colour scheme: secondary text, as #rgb or #rrggbb. Empty: the built-in colour",
    },
    FlagDef {
        key: "ui.theme.light.line",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Light colour scheme: thin rules and borders, as #rgb or #rrggbb. Empty: the built-in colour",
    },
    FlagDef {
        key: "ui.theme.light.field",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Light colour scheme: field borders, as #rgb or #rrggbb. Empty: the built-in colour",
    },
    FlagDef {
        key: "ui.theme.light.plate",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Light colour scheme: the dark instrument plate, as #rgb or #rrggbb. Empty: the built-in colour",
    },
    FlagDef {
        key: "ui.theme.light.plate_fg",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Light colour scheme: text on the plate, as #rgb or #rrggbb. Empty: the built-in colour",
    },
    FlagDef {
        key: "ui.theme.light.plate_muted",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Light colour scheme: secondary text on the plate, as #rgb or #rrggbb. Empty: the built-in colour",
    },
    FlagDef {
        key: "ui.theme.light.plate_line",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Light colour scheme: rules on the plate, as #rgb or #rrggbb. Empty: the built-in colour",
    },
    FlagDef {
        key: "ui.theme.light.ok",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Light colour scheme: success text, as #rgb or #rrggbb. Empty: the built-in colour",
    },
    FlagDef {
        key: "ui.theme.light.err",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Light colour scheme: error text, as #rgb or #rrggbb. Empty: the built-in colour",
    },
    FlagDef {
        key: "ui.theme.light.hl",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Light colour scheme: code and highlight backgrounds, as #rgb or #rrggbb. Empty: the built-in colour",
    },
    FlagDef {
        key: "ui.theme.dark.bg",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Dark colour scheme: page ground, as #rgb or #rrggbb. Empty: the built-in colour",
    },
    FlagDef {
        key: "ui.theme.dark.surface",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Dark colour scheme: cards, fields and dialogs, as #rgb or #rrggbb. Empty: the built-in colour",
    },
    FlagDef {
        key: "ui.theme.dark.fg",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Dark colour scheme: text, primary buttons and rules, as #rgb or #rrggbb. Empty: the built-in colour",
    },
    FlagDef {
        key: "ui.theme.dark.muted",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Dark colour scheme: secondary text, as #rgb or #rrggbb. Empty: the built-in colour",
    },
    FlagDef {
        key: "ui.theme.dark.line",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Dark colour scheme: thin rules and borders, as #rgb or #rrggbb. Empty: the built-in colour",
    },
    FlagDef {
        key: "ui.theme.dark.field",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Dark colour scheme: field borders, as #rgb or #rrggbb. Empty: the built-in colour",
    },
    FlagDef {
        key: "ui.theme.dark.plate",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Dark colour scheme: the dark instrument plate, as #rgb or #rrggbb. Empty: the built-in colour",
    },
    FlagDef {
        key: "ui.theme.dark.plate_fg",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Dark colour scheme: text on the plate, as #rgb or #rrggbb. Empty: the built-in colour",
    },
    FlagDef {
        key: "ui.theme.dark.plate_muted",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Dark colour scheme: secondary text on the plate, as #rgb or #rrggbb. Empty: the built-in colour",
    },
    FlagDef {
        key: "ui.theme.dark.plate_line",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Dark colour scheme: rules on the plate, as #rgb or #rrggbb. Empty: the built-in colour",
    },
    FlagDef {
        key: "ui.theme.dark.ok",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Dark colour scheme: success text, as #rgb or #rrggbb. Empty: the built-in colour",
    },
    FlagDef {
        key: "ui.theme.dark.err",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Dark colour scheme: error text, as #rgb or #rrggbb. Empty: the built-in colour",
    },
    FlagDef {
        key: "ui.theme.dark.hl",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Dark colour scheme: code and highlight backgrounds, as #rgb or #rrggbb. Empty: the built-in colour",
    },
    FlagDef {
        key: "auth.providers.passkey.enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: true,
        restart_required: false,
        description: "Passkey (WebAuthn) registration and sign-in. A passkey is bound to the host of public_url: after a domain change people sign in another way and register again",
    },
    FlagDef {
        key: "auth.providers.magic_link.enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: true,
        restart_required: false,
        description: "Sign in with a one-time link sent by email. Needs a working mailer",
    },
    FlagDef {
        key: "auth.providers.email_code.enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: true,
        restart_required: false,
        description: "Sign in with a one-time code sent by email. Needs a working mailer",
    },
    FlagDef {
        key: "auth.providers.email_code.max_attempts",
        flag_type: FlagType::Int,
        default_json: "5",
        allowed: &[],
        min: Some(1),
        max: Some(10),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Wrong codes allowed before the code stops working",
    },
    FlagDef {
        key: "auth.providers.email_login.ttl",
        flag_type: FlagType::Duration,
        default_json: "\"15m\"",
        allowed: &[],
        min: Some(60_000),
        max: Some(3_600_000),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Lifetime of a sign-in link or code",
    },
    FlagDef {
        key: "auth.providers.email_login.per_address_per_hour",
        flag_type: FlagType::Int,
        default_json: "5",
        allowed: &[],
        min: Some(1),
        max: Some(100),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Sign-in links and codes one address may ask for per hour; more is 429 too_many_attempts",
    },
    FlagDef {
        key: "auth.providers.social.enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: true,
        restart_required: false,
        description: "Social sign-in (Google, GitHub, Microsoft, Apple, GitLab). Each provider is also switched on by itself and needs its own client id and secret",
    },
    FlagDef {
        key: "auth.providers.oidc.enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: true,
        restart_required: false,
        description: "Company sign-in through any OpenID Connect provider (Keycloak, Zitadel, Authentik, Entra and others)",
    },
    FlagDef {
        key: "auth.providers.saml.enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: true,
        restart_required: false,
        description: "Company sign-in through SAML 2.0",
    },
    FlagDef {
        key: "auth.providers.ldap.enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: true,
        restart_required: false,
        description: "Sign-in with an LDAP or Active Directory user name and password",
    },
    FlagDef {
        key: "auth.sso.jit_provisioning",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Create an account at the first company or social sign-in when that provider allows it. Off: only people who already have an account (or an invite) get in",
    },
    FlagDef {
        key: "auth.account_linking.by_verified_email",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Link an external sign-in to the existing account with the same email, when the provider says the address is verified and the account's address is verified too. Off: signed-in people link other sign-ins themselves",
    },
    FlagDef {
        key: "auth.mfa.totp.enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: true,
        restart_required: false,
        description: "Two-step sign-in with an authenticator app (TOTP) and recovery codes",
    },
    FlagDef {
        key: "auth.mfa.required",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "Require a second step (authenticator app or passkey) for these people; they set one up at their next sign-in. An organisation can also require it for its members",
    },
    FlagDef {
        key: "auth.mfa.recovery_codes",
        flag_type: FlagType::Int,
        default_json: "10",
        allowed: &[],
        min: Some(5),
        max: Some(20),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Recovery codes made when two-step sign-in is turned on",
    },
    FlagDef {
        key: "auth.mfa.challenge_ttl",
        flag_type: FlagType::Duration,
        default_json: "\"5m\"",
        allowed: &[],
        min: Some(60_000),
        max: Some(900_000),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Time to complete the second step after the password",
    },
    FlagDef {
        key: "orgs.enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: true,
        restart_required: false,
        description: "Organisations and teams: the /v1/orgs routes, organisation roles, and keys, chats and usage that belong to an organisation",
    },
    FlagDef {
        key: "orgs.self_create",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "People may create organisations themselves. Off: only server admins create them",
    },
    FlagDef {
        key: "orgs.max_owned",
        flag_type: FlagType::Int,
        default_json: "5",
        allowed: &[],
        min: Some(0),
        max: Some(100),
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: false,
        restart_required: false,
        description: "Organisations one person may own",
    },
    FlagDef {
        key: "orgs.scim.enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "SCIM 2.0 user and group provisioning at /scim/v2 for organisations that made a SCIM token",
    },
    FlagDef {
        key: "orgs.budgets.enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Monthly token budgets per organisation: requests stop at the budget, and passing the alert percentage is recorded once a month in the audit log",
    },
    FlagDef {
        key: "orgs.budgets.alert_email",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "When an organisation passes its budget alert percentage, also email its owners and admins (once a month, with the audit entry). Needs orgs.budgets.enabled and a mailer",
    },
    FlagDef {
        key: "plans.monthly_quota.enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Enforce each plan's tokens_per_month. Off: the value is kept but not enforced",
    },
    FlagDef {
        key: "features.rerank",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "POST /v1/rerank, for models with the rerank capability",
    },
    FlagDef {
        key: "features.audio_transcriptions",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "POST /v1/audio/transcriptions through a whisper.cpp sidecar",
    },
    FlagDef {
        key: "features.files",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "Files API: upload with POST /v1/files and refer to the file by id",
    },
    FlagDef {
        key: "features.vision_remote_urls",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "Accept http(s) image URLs in chat: the server fetches each image once, refusing private and local addresses. Off: images must be data: URLs",
    },
    FlagDef {
        key: "features.responses_api",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "POST /v1/responses, the OpenAI Responses shape",
    },
    FlagDef {
        key: "features.anthropic_messages",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "POST /v1/messages, the Anthropic Messages shape",
    },
    FlagDef {
        key: "features.web_chat_ui",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: true,
        restart_required: false,
        description: "Serve the web chat for signed-in people. Off: the chat pages answer 404; the API is unaffected",
    },
    FlagDef {
        key: "files.max_bytes",
        flag_type: FlagType::Int,
        default_json: "26214400",
        allowed: &[],
        min: Some(1_024),
        max: Some(536_870_912),
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "Largest single upload, in bytes",
    },
    FlagDef {
        key: "files.storage_per_user_mb",
        flag_type: FlagType::Int,
        default_json: "1024",
        allowed: &[],
        min: Some(0),
        max: Some(1_048_576),
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: false,
        restart_required: false,
        description: "Upload storage per person, in MiB. 0 = no uploads",
    },
    FlagDef {
        key: "files.default_ttl",
        flag_type: FlagType::Duration,
        default_json: "\"0s\"",
        allowed: &[],
        min: Some(0),
        max: Some(315_360_000_000),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Uploads are deleted this long after upload. 0s = kept until deleted",
    },
    FlagDef {
        key: "api.responses.store_ttl",
        flag_type: FlagType::Duration,
        default_json: "\"30d\"",
        allowed: &[],
        min: Some(3_600_000),
        max: Some(7_776_000_000),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "How long stored /v1/responses objects are kept for previous_response_id",
    },
    FlagDef {
        key: "chat.projects.enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "Projects in the web chat: folders of chats with shared files and instructions",
    },
    FlagDef {
        key: "chat.search.enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "Search across one's own chats",
    },
    FlagDef {
        key: "chat.export.enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "Export a chat as Markdown or JSON",
    },
    FlagDef {
        key: "chat.branches.enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "Edit a sent message or regenerate an answer; earlier versions stay as branches",
    },
    FlagDef {
        key: "chat.custom_instructions.enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "Custom instructions per person and per project",
    },
    FlagDef {
        key: "chat.artifacts.enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "Code and documents in a side panel, with versions",
    },
    FlagDef {
        key: "chat.uploads.enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "Attach files and images to chat messages (uses the Files API limits)",
    },
    FlagDef {
        key: "chat.slash_commands.enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "Slash commands in the chat composer",
    },
    FlagDef {
        key: "chat.quota_meter.enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "Show the plan's token use in the chat",
    },
    FlagDef {
        key: "chat.memory.enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "Chat memory. Each person also has their own switch and can see and delete what is remembered",
    },
    FlagDef {
        key: "chat.voice.mode",
        flag_type: FlagType::Enum,
        default_json: "\"off\"",
        allowed: &["off", "server", "browser"],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "Voice input. server: transcribed by this server (needs features.audio_transcriptions). browser: by the browser's own speech recognition",
    },
    FlagDef {
        key: "chat.tools.web_search.enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "The web search tool in chat. Also needs web_search.provider",
    },
    FlagDef {
        key: "chat.tools.fetch_page.enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "The fetch page tool in chat: reads a public web page (robots.txt respected, size limited, no private network addresses)",
    },
    FlagDef {
        key: "chat.tools.run_code.enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "Run Python and JavaScript in a sandbox container from the chat (also needs the sandbox image)",
    },
    FlagDef {
        key: "chat.tools.mcp.enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "Tools of the MCP connectors an admin registered, in the chat (each enabled connector the caller's plan and role may use)",
    },
    FlagDef {
        key: "chat.share.org.enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "Share a chat as a read-only link for members of the same organisation",
    },
    FlagDef {
        key: "chat.share.public.enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "Share a chat as a read-only link anyone can open",
    },
    FlagDef {
        key: "chat.retention",
        flag_type: FlagType::Duration,
        default_json: "\"0s\"",
        allowed: &[],
        min: Some(0),
        max: Some(315_360_000_000),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Delete chats not changed for this long. 0s = keep until the person deletes them",
    },
    FlagDef {
        key: "web_search.provider",
        flag_type: FlagType::Enum,
        default_json: "\"off\"",
        allowed: &["off", "searxng"],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "The web search provider. off: no search. searxng: a self-hosted SearXNG set in config web_search.searxng",
    },
    FlagDef {
        key: "web_search.max_results",
        flag_type: FlagType::Int,
        default_json: "5",
        allowed: &[],
        min: Some(1),
        max: Some(20),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Results per search given to the model",
    },
    FlagDef {
        key: "web_search.safe_search",
        flag_type: FlagType::Int,
        default_json: "1",
        allowed: &[],
        min: Some(0),
        max: Some(2),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "SafeSearch level sent to the provider: 0 off, 1 moderate, 2 strict",
    },
    FlagDef {
        key: "routing.prefix_affinity",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Send requests that share a prompt prefix to the worker that already holds it in its KV cache",
    },
    FlagDef {
        key: "routing.fallbacks.enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "When a model cannot serve, try the next model of its fallback chain",
    },
    FlagDef {
        key: "ops.workers.registration",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Inference workers (vLLM, SGLang, remote llama-server) may register themselves with a worker token",
    },
    FlagDef {
        key: "ops.workers.heartbeat_timeout",
        flag_type: FlagType::Duration,
        default_json: "\"30s\"",
        allowed: &[],
        min: Some(5_000),
        max: Some(600_000),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "A worker silent this long is marked down and gets no requests",
    },
    FlagDef {
        key: "ops.workers.token_failures_per_ip",
        flag_type: FlagType::Int,
        default_json: "0",
        allowed: &[],
        min: Some(0),
        max: Some(10_000),
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Wrong worker tokens from one client IP within 15 minutes before it gets too_many_attempts for the rest of the 15 minutes. 0: no lockout (wrong tokens are still counted and logged)",
    },
    FlagDef {
        key: "ops.status_page.enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Serve the public status summary at GET /public/status",
    },
    FlagDef {
        key: "ops.status_page.message",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "A note on GET /public/status, e.g. the latest incident. Plain text, one line, at most 200 characters. Empty: none (during maintenance, ops.maintenance.message is shown)",
    },
    FlagDef {
        key: "abuse.reports.enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "People may report a chat, message, share link or person to the admins",
    },
    FlagDef {
        key: "abuse.reports.per_day",
        flag_type: FlagType::Int,
        default_json: "10",
        allowed: &[],
        min: Some(1),
        max: Some(1_000),
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: false,
        restart_required: false,
        description: "Reports one person may file per day",
    },
    FlagDef {
        key: "abuse.moderation.enabled",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Check prompts with the moderation service set in config abuse.moderation before they reach a model. Flagged prompts are refused with content_flagged",
    },
    FlagDef {
        key: "abuse.moderation.fail_open",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "When the moderation service cannot be reached, times out or answers with an error, let the prompt through (logged) instead of refusing it with moderation_unavailable",
    },
    FlagDef {
        key: "api.tool_call_normalisation",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Turn tool calls that a model writes as plain text (Hermes, Qwen, Llama and Mistral formats) into structured tool_calls",
    },
    FlagDef {
        key: "api.think_tag_split",
        flag_type: FlagType::Bool,
        default_json: "true",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Move a <think>…</think> block that an OpenAI-compatible engine left at the start of content into reasoning_content",
    },
    FlagDef {
        key: "routing.kv_admission",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Admit a request to a worker only when it reports enough free KV cache for the prompt; otherwise the request waits in the queue",
    },
    FlagDef {
        key: "routing.lora_adapters",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Serve the LoRA adapters registered on a model as model names of their own (vLLM and SGLang workers)",
    },
    FlagDef {
        key: "features.usage_dashboards",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: true,
        restart_required: false,
        description: "Usage dashboards per person, team and model in the admin console and the organisation pages",
    },
    FlagDef {
        key: "usage.rejections.aggregate",
        flag_type: FlagType::Bool,
        default_json: "true",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Count refused requests (rate limits, full queues, quotas: status rejected) per person, key, model, error and minute instead of storing one usage row each. A fix, so on by default: a flood of refusals can no longer fill the disk. Totals stay exact. Off: one usage_events row per refused request, as before",
    },
    FlagDef {
        key: "agent.default_permission_mode",
        flag_type: FlagType::Enum,
        default_json: "\"unset\"",
        allowed: &["unset", "default", "accept-edits", "plan", "auto", "bypass"],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "The permission mode agent sessions start in, above the person's own settings files (--mode on the command line still wins). unset: their settings decide",
    },
    FlagDef {
        key: "agent.bypass_mode_allowed",
        flag_type: FlagType::Bool,
        default_json: "true",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "The agent's bypass mode (no permission checks at all) may be chosen. Off: it is refused, whatever the local settings say",
    },
    FlagDef {
        key: "agent.compaction.threshold",
        flag_type: FlagType::Int,
        default_json: "0",
        allowed: &[],
        min: Some(0),
        max: Some(100),
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "Percent of the context window at which the agent compacts the conversation. 0: the agent's own setting decides",
    },
    FlagDef {
        key: "agent.auto_mode_allowed",
        flag_type: FlagType::Bool,
        default_json: "true",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "The agent's auto mode (sandboxed commands and project edits without asking) may be chosen. It also needs the OS sandbox and the person's own switch. Off: refused",
    },
    FlagDef {
        key: "agent.sandbox.required",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "The agent refuses shell commands when the OS sandbox is not available",
    },
    FlagDef {
        key: "agent.sandbox.network_allowlist",
        flag_type: FlagType::List,
        default_json: "[]",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "Host names sandboxed agent commands may reach, added to every session's allowed domains (a leading *. covers subdomains). The server never connects to them",
    },
    FlagDef {
        key: "agent.mcp.allowed_servers",
        flag_type: FlagType::List,
        default_json: "[]",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "MCP server names people may add to the agent. Empty: no limit",
    },
    FlagDef {
        key: "agent.mcp.denied_servers",
        flag_type: FlagType::List,
        default_json: "[]",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "MCP server names the agent never starts, whatever the local settings say",
    },
    FlagDef {
        key: "agent.hooks.managed_only",
        flag_type: FlagType::Bool,
        default_json: "false",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "Only hooks from managed settings and the server policy run in the agent; the person's and the project's hooks are ignored",
    },
    FlagDef {
        key: "agent.plugins.allowed_marketplaces",
        flag_type: FlagType::List,
        default_json: "[]",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "Plugin marketplace names or addresses the agent may install from. Empty: no limit. The server never connects to them",
    },
    FlagDef {
        key: "agent.subagents.max_parallel",
        flag_type: FlagType::Int,
        default_json: "4",
        allowed: &[],
        min: Some(1),
        max: Some(64),
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "Most subagents one agent session runs at once (a cap on the local setting)",
    },
    FlagDef {
        key: "agent.media.vision_model",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "Default model, as provider/model, that describes images for agent sessions whose model cannot see them. Empty: none",
    },
    FlagDef {
        key: "agent.memory.org_memory",
        flag_type: FlagType::String,
        default_json: "\"\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: true,
        restart_required: false,
        description: "Text added to every agent session's memory, such as team conventions. Empty: none",
    },
    FlagDef {
        key: "agent.policy",
        flag_type: FlagType::Json,
        default_json: "{}",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: false,
        restart_required: false,
        description: "The organisation's agent settings: a settings file as JSON (permissions, sandbox, hooks, MCP server lists), at most 64 KiB, served to each signed-in client at GET /v1/agent/policy and put above the person's own settings. Clients refuse a policy that is not a valid settings file",
    },
];

/// The 5 per-model templates. `<name>` stands for the model name; the default shown here applies
/// only until the model definition (config or DB row) supplies one.
pub static MODEL_TEMPLATES: &[FlagDef] = &[
    FlagDef {
        key: "models.<name>.enabled",
        flag_type: FlagType::Bool,
        default_json: "true",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: false,
        restart_required: false,
        description: "Kill switch. Off: the model and its aliases disappear from /v1/models and return model_not_found; in-flight requests finish",
    },
    FlagDef {
        key: "models.<name>.allowed_plans",
        flag_type: FlagType::List,
        default_json: "[\"*\"]",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Plans allowed to use the model. A caller may use it only if their plan is in this list **and** the model is in the plan's allowed_models",
    },
    FlagDef {
        key: "models.<name>.load_mode",
        flag_type: FlagType::Enum,
        default_json: "\"on_demand\"",
        allowed: &["always", "on_demand"],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "always loads at start and never idles out",
    },
    FlagDef {
        key: "models.<name>.idle_unload",
        flag_type: FlagType::Duration,
        default_json: "\"10m\"",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Unload an on_demand model after this long without requests",
    },
    FlagDef {
        key: "models.<name>.max_context",
        flag_type: FlagType::Int,
        default_json: "4096",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Role, FlagScope::Plan, FlagScope::User],
        client_visible: false,
        restart_required: false,
        description: "Context cap for this model, further limited by the plan's max_context and the backend ctx_size",
    },
];

/// Typed accessors, one per flag. Code uses these and never a key literal. If evaluation fails
/// (impossible once the registry test passes) they return the declared default.
pub trait FlagsExt: Flags {
    /// `auth.signup.mode`
    fn auth_signup_mode(&self, ctx: &EvalContext) -> SignupMode {
        parsed(self, "auth.signup.mode", ctx)
    }

    /// `auth.signup.email_domains_allow`
    fn auth_signup_email_domains_allow(&self, ctx: &EvalContext) -> Vec<String> {
        list(self, "auth.signup.email_domains_allow", ctx)
    }

    /// `auth.signup.email_domains_deny`
    fn auth_signup_email_domains_deny(&self, ctx: &EvalContext) -> Vec<String> {
        list(self, "auth.signup.email_domains_deny", ctx)
    }

    /// `auth.signup.captcha`
    fn auth_signup_captcha(&self, ctx: &EvalContext) -> CaptchaProvider {
        parsed(self, "auth.signup.captcha", ctx)
    }

    /// `auth.signup.per_ip_limit`
    fn auth_signup_per_ip_limit(&self, ctx: &EvalContext) -> u32 {
        number(self, "auth.signup.per_ip_limit", ctx)
    }

    /// `auth.signup.per_ip_window`
    fn auth_signup_per_ip_window(&self, ctx: &EvalContext) -> Duration {
        duration(self, "auth.signup.per_ip_window", ctx)
    }

    /// `auth.signup.hide_existing_accounts`
    fn auth_signup_hide_existing_accounts(&self, ctx: &EvalContext) -> bool {
        truth(self, "auth.signup.hide_existing_accounts", ctx)
    }

    /// `auth.waitlist.enabled`
    fn auth_waitlist_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "auth.waitlist.enabled", ctx)
    }

    /// `auth.invites.enabled`
    fn auth_invites_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "auth.invites.enabled", ctx)
    }

    /// `auth.invites.who_can_invite`
    fn auth_invites_who_can_invite(&self, ctx: &EvalContext) -> WhoCanInvite {
        parsed(self, "auth.invites.who_can_invite", ctx)
    }

    /// `auth.invites.max_per_user`
    fn auth_invites_max_per_user(&self, ctx: &EvalContext) -> u32 {
        number(self, "auth.invites.max_per_user", ctx)
    }

    /// `auth.invites.member_max_uses`
    fn auth_invites_member_max_uses(&self, ctx: &EvalContext) -> u32 {
        number(self, "auth.invites.member_max_uses", ctx)
    }

    /// `auth.invites.default_expiry`
    fn auth_invites_default_expiry(&self, ctx: &EvalContext) -> Duration {
        duration(self, "auth.invites.default_expiry", ctx)
    }

    /// `auth.invites.max_expiry`
    fn auth_invites_max_expiry(&self, ctx: &EvalContext) -> Duration {
        duration(self, "auth.invites.max_expiry", ctx)
    }

    /// `auth.email_verification.required`
    fn auth_email_verification_required(&self, ctx: &EvalContext) -> bool {
        truth(self, "auth.email_verification.required", ctx)
    }

    /// `auth.email_verification.token_ttl`
    fn auth_email_verification_token_ttl(&self, ctx: &EvalContext) -> Duration {
        duration(self, "auth.email_verification.token_ttl", ctx)
    }

    /// `auth.password.min_length`
    fn auth_password_min_length(&self, ctx: &EvalContext) -> u32 {
        number(self, "auth.password.min_length", ctx)
    }

    /// `auth.password.max_length`
    fn auth_password_max_length(&self, ctx: &EvalContext) -> u32 {
        number(self, "auth.password.max_length", ctx)
    }

    /// `auth.password.breached_check`
    fn auth_password_breached_check(&self, ctx: &EvalContext) -> bool {
        truth(self, "auth.password.breached_check", ctx)
    }

    /// `auth.password.reset_token_ttl`
    fn auth_password_reset_token_ttl(&self, ctx: &EvalContext) -> Duration {
        duration(self, "auth.password.reset_token_ttl", ctx)
    }

    /// `auth.session.access_ttl`
    fn auth_session_access_ttl(&self, ctx: &EvalContext) -> Duration {
        duration(self, "auth.session.access_ttl", ctx)
    }

    /// `auth.session.refresh_idle_ttl`
    fn auth_session_refresh_idle_ttl(&self, ctx: &EvalContext) -> Duration {
        duration(self, "auth.session.refresh_idle_ttl", ctx)
    }

    /// `auth.session.refresh_max_lifetime`
    fn auth_session_refresh_max_lifetime(&self, ctx: &EvalContext) -> Duration {
        duration(self, "auth.session.refresh_max_lifetime", ctx)
    }

    /// `auth.session.reauth_window`
    fn auth_session_reauth_window(&self, ctx: &EvalContext) -> Duration {
        duration(self, "auth.session.reauth_window", ctx)
    }

    /// `auth.session.refresh_replay_window`
    fn auth_session_refresh_replay_window(&self, ctx: &EvalContext) -> Duration {
        duration(self, "auth.session.refresh_replay_window", ctx)
    }

    /// `auth.login.max_failures_per_account`
    fn auth_login_max_failures_per_account(&self, ctx: &EvalContext) -> u32 {
        number(self, "auth.login.max_failures_per_account", ctx)
    }

    /// `auth.login.max_failures_per_account_global`
    fn auth_login_max_failures_per_account_global(&self, ctx: &EvalContext) -> u32 {
        number(self, "auth.login.max_failures_per_account_global", ctx)
    }

    /// `auth.login.lockout_base`
    fn auth_login_lockout_base(&self, ctx: &EvalContext) -> Duration {
        duration(self, "auth.login.lockout_base", ctx)
    }

    /// `auth.login.lockout_max`
    fn auth_login_lockout_max(&self, ctx: &EvalContext) -> Duration {
        duration(self, "auth.login.lockout_max", ctx)
    }

    /// `auth.login.max_failures_per_ip`
    fn auth_login_max_failures_per_ip(&self, ctx: &EvalContext) -> u32 {
        number(self, "auth.login.max_failures_per_ip", ctx)
    }

    /// `auth.login.ip_window`
    fn auth_login_ip_window(&self, ctx: &EvalContext) -> Duration {
        duration(self, "auth.login.ip_window", ctx)
    }

    /// `auth.login.backoff_scope`
    fn auth_login_backoff_scope(&self, ctx: &EvalContext) -> BackoffScope {
        parsed(self, "auth.login.backoff_scope", ctx)
    }

    /// `auth.providers.password.enabled`
    fn auth_providers_password_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "auth.providers.password.enabled", ctx)
    }

    /// `auth.device_flow.enabled`
    fn auth_device_flow_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "auth.device_flow.enabled", ctx)
    }

    /// `auth.device_flow.allow_admin`
    fn auth_device_flow_allow_admin(&self, ctx: &EvalContext) -> bool {
        truth(self, "auth.device_flow.allow_admin", ctx)
    }

    /// `auth.device_flow.code_ttl`
    fn auth_device_flow_code_ttl(&self, ctx: &EvalContext) -> Duration {
        duration(self, "auth.device_flow.code_ttl", ctx)
    }

    /// `auth.device_flow.poll_interval`
    fn auth_device_flow_poll_interval(&self, ctx: &EvalContext) -> Duration {
        duration(self, "auth.device_flow.poll_interval", ctx)
    }

    /// `auth.device_flow.per_ip_limit`
    fn auth_device_flow_per_ip_limit(&self, ctx: &EvalContext) -> u32 {
        number(self, "auth.device_flow.per_ip_limit", ctx)
    }

    /// `auth.device_flow.max_pending_per_ip`
    fn auth_device_flow_max_pending_per_ip(&self, ctx: &EvalContext) -> u32 {
        number(self, "auth.device_flow.max_pending_per_ip", ctx)
    }

    /// `auth.api_keys.enabled`
    fn auth_api_keys_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "auth.api_keys.enabled", ctx)
    }

    /// `auth.api_keys.max_per_user`
    fn auth_api_keys_max_per_user(&self, ctx: &EvalContext) -> u32 {
        number(self, "auth.api_keys.max_per_user", ctx)
    }

    /// `auth.api_keys.default_expiry`
    fn auth_api_keys_default_expiry(&self, ctx: &EvalContext) -> Duration {
        duration(self, "auth.api_keys.default_expiry", ctx)
    }

    /// `auth.api_keys.max_expiry`
    fn auth_api_keys_max_expiry(&self, ctx: &EvalContext) -> Duration {
        duration(self, "auth.api_keys.max_expiry", ctx)
    }

    /// `email.html`
    fn email_html(&self, ctx: &EvalContext) -> bool {
        truth(self, "email.html", ctx)
    }

    /// `email.test.per_hour`
    fn email_test_per_hour(&self, ctx: &EvalContext) -> u32 {
        number(self, "email.test.per_hour", ctx)
    }

    /// `plans.open_signup`
    fn plans_open_signup(&self, ctx: &EvalContext) -> String {
        text(self, "plans.open_signup", ctx)
    }

    /// `plans.invited`
    fn plans_invited(&self, ctx: &EvalContext) -> String {
        text(self, "plans.invited", ctx)
    }

    /// `limits.max_request_bytes`
    fn limits_max_request_bytes(&self, ctx: &EvalContext) -> u32 {
        number(self, "limits.max_request_bytes", ctx)
    }

    /// `limits.max_concurrent_parses`
    fn limits_max_concurrent_parses(&self, ctx: &EvalContext) -> u32 {
        number(self, "limits.max_concurrent_parses", ctx)
    }

    /// `limits.max_output_tokens`
    fn limits_max_output_tokens(&self, ctx: &EvalContext) -> u32 {
        number(self, "limits.max_output_tokens", ctx)
    }

    /// `limits.max_concurrent_per_key`
    fn limits_max_concurrent_per_key(&self, ctx: &EvalContext) -> u32 {
        number(self, "limits.max_concurrent_per_key", ctx)
    }

    /// `limits.request_timeout`
    fn limits_request_timeout(&self, ctx: &EvalContext) -> Duration {
        duration(self, "limits.request_timeout", ctx)
    }

    /// `limits.upstream_idle_timeout`
    fn limits_upstream_idle_timeout(&self, ctx: &EvalContext) -> Duration {
        duration(self, "limits.upstream_idle_timeout", ctx)
    }

    /// `limits.max_messages`
    fn limits_max_messages(&self, ctx: &EvalContext) -> u32 {
        number(self, "limits.max_messages", ctx)
    }

    /// `limits.max_tools`
    fn limits_max_tools(&self, ctx: &EvalContext) -> u32 {
        number(self, "limits.max_tools", ctx)
    }

    /// `limits.max_schema_bytes`
    fn limits_max_schema_bytes(&self, ctx: &EvalContext) -> u32 {
        number(self, "limits.max_schema_bytes", ctx)
    }

    /// `limits.max_schema_depth`
    fn limits_max_schema_depth(&self, ctx: &EvalContext) -> u32 {
        number(self, "limits.max_schema_depth", ctx)
    }

    /// `limits.max_images`
    fn limits_max_images(&self, ctx: &EvalContext) -> u32 {
        number(self, "limits.max_images", ctx)
    }

    /// `limits.max_image_bytes`
    fn limits_max_image_bytes(&self, ctx: &EvalContext) -> u32 {
        number(self, "limits.max_image_bytes", ctx)
    }

    /// `limits.stream_write_stall_timeout`
    fn limits_stream_write_stall_timeout(&self, ctx: &EvalContext) -> Duration {
        duration(self, "limits.stream_write_stall_timeout", ctx)
    }

    /// `models.memory_budget_mb`
    fn models_memory_budget_mb(&self, ctx: &EvalContext) -> u32 {
        number(self, "models.memory_budget_mb", ctx)
    }

    /// `models.list_aliases`
    fn models_list_aliases(&self, ctx: &EvalContext) -> bool {
        truth(self, "models.list_aliases", ctx)
    }

    /// `models.min_resident`
    fn models_min_resident(&self, ctx: &EvalContext) -> Duration {
        duration(self, "models.min_resident", ctx)
    }

    /// `models.catalog.enabled`
    fn models_catalog_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "models.catalog.enabled", ctx)
    }

    /// `models.catalog.max_download_bytes`
    fn models_catalog_max_download_bytes(&self, ctx: &EvalContext) -> u64 {
        big_number(self, "models.catalog.max_download_bytes", ctx)
    }

    /// `models.catalog.min_free_disk_mb`
    fn models_catalog_min_free_disk_mb(&self, ctx: &EvalContext) -> u32 {
        number(self, "models.catalog.min_free_disk_mb", ctx)
    }

    /// `models.ollama.import_enabled`
    fn models_ollama_import_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "models.ollama.import_enabled", ctx)
    }

    /// `features.tools`
    fn features_tools(&self, ctx: &EvalContext) -> bool {
        truth(self, "features.tools", ctx)
    }

    /// `features.json_schema`
    fn features_json_schema(&self, ctx: &EvalContext) -> bool {
        truth(self, "features.json_schema", ctx)
    }

    /// `features.vision`
    fn features_vision(&self, ctx: &EvalContext) -> bool {
        truth(self, "features.vision", ctx)
    }

    /// `features.embeddings`
    fn features_embeddings(&self, ctx: &EvalContext) -> bool {
        truth(self, "features.embeddings", ctx)
    }

    /// `features.legacy_completions`
    fn features_legacy_completions(&self, ctx: &EvalContext) -> bool {
        truth(self, "features.legacy_completions", ctx)
    }

    /// `features.reasoning_content`
    fn features_reasoning_content(&self, ctx: &EvalContext) -> bool {
        truth(self, "features.reasoning_content", ctx)
    }

    /// `features.logprobs`
    fn features_logprobs(&self, ctx: &EvalContext) -> bool {
        truth(self, "features.logprobs", ctx)
    }

    /// `features.admin_ui`
    fn features_admin_ui(&self, ctx: &EvalContext) -> bool {
        truth(self, "features.admin_ui", ctx)
    }

    /// `features.docs`
    fn features_docs(&self, ctx: &EvalContext) -> bool {
        truth(self, "features.docs", ctx)
    }

    /// `features.front_page`
    fn features_front_page(&self, ctx: &EvalContext) -> bool {
        truth(self, "features.front_page", ctx)
    }

    /// `features.account_export`
    fn features_account_export(&self, ctx: &EvalContext) -> bool {
        truth(self, "features.account_export", ctx)
    }

    /// `features.account_delete`
    fn features_account_delete(&self, ctx: &EvalContext) -> bool {
        truth(self, "features.account_delete", ctx)
    }

    /// `api.extra_params_allowlist`
    fn api_extra_params_allowlist(&self, ctx: &EvalContext) -> Vec<String> {
        list(self, "api.extra_params_allowlist", ctx)
    }

    /// `api.openapi.public`
    fn api_openapi_public(&self, ctx: &EvalContext) -> bool {
        truth(self, "api.openapi.public", ctx)
    }

    /// `streaming.keepalive_interval`
    fn streaming_keepalive_interval(&self, ctx: &EvalContext) -> Duration {
        duration(self, "streaming.keepalive_interval", ctx)
    }

    /// `streaming.queue_position_comments`
    fn streaming_queue_position_comments(&self, ctx: &EvalContext) -> bool {
        truth(self, "streaming.queue_position_comments", ctx)
    }

    /// `ops.maintenance.enabled`
    fn ops_maintenance_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "ops.maintenance.enabled", ctx)
    }

    /// `ops.maintenance.message`
    fn ops_maintenance_message(&self, ctx: &EvalContext) -> String {
        text(self, "ops.maintenance.message", ctx)
    }

    /// `ops.queue.max_depth`
    fn ops_queue_max_depth(&self, ctx: &EvalContext) -> u32 {
        number(self, "ops.queue.max_depth", ctx)
    }

    /// `ops.queue.max_wait`
    fn ops_queue_max_wait(&self, ctx: &EvalContext) -> Duration {
        duration(self, "ops.queue.max_wait", ctx)
    }

    /// `ops.queue.fair_share`
    fn ops_queue_fair_share(&self, ctx: &EvalContext) -> bool {
        truth(self, "ops.queue.fair_share", ctx)
    }

    /// `ops.queue.reject_priority_overreach`
    fn ops_queue_reject_priority_overreach(&self, ctx: &EvalContext) -> bool {
        truth(self, "ops.queue.reject_priority_overreach", ctx)
    }

    /// `ops.log_level`
    fn ops_log_level(&self, ctx: &EvalContext) -> String {
        text(self, "ops.log_level", ctx)
    }

    /// `ops.metrics.enabled`
    fn ops_metrics_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "ops.metrics.enabled", ctx)
    }

    /// `privacy.log_prompts`
    fn privacy_log_prompts(&self, ctx: &EvalContext) -> bool {
        truth(self, "privacy.log_prompts", ctx)
    }

    /// `privacy.expose_cached_tokens`
    fn privacy_expose_cached_tokens(&self, ctx: &EvalContext) -> bool {
        truth(self, "privacy.expose_cached_tokens", ctx)
    }

    /// `privacy.usage_retention_days`
    fn privacy_usage_retention_days(&self, ctx: &EvalContext) -> u32 {
        number(self, "privacy.usage_retention_days", ctx)
    }

    /// `privacy.audit_retention_days`
    fn privacy_audit_retention_days(&self, ctx: &EvalContext) -> u32 {
        number(self, "privacy.audit_retention_days", ctx)
    }

    /// `ui.brand.description`
    fn ui_brand_description(&self, ctx: &EvalContext) -> String {
        text(self, "ui.brand.description", ctx)
    }

    /// `ui.front_page.show_models`
    fn ui_front_page_show_models(&self, ctx: &EvalContext) -> bool {
        truth(self, "ui.front_page.show_models", ctx)
    }

    /// `ui.front_page.show_powered_by`
    fn ui_front_page_show_powered_by(&self, ctx: &EvalContext) -> bool {
        truth(self, "ui.front_page.show_powered_by", ctx)
    }

    /// `auth.providers.passkey.enabled`
    fn auth_providers_passkey_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "auth.providers.passkey.enabled", ctx)
    }

    /// `auth.providers.magic_link.enabled`
    fn auth_providers_magic_link_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "auth.providers.magic_link.enabled", ctx)
    }

    /// `auth.providers.email_code.enabled`
    fn auth_providers_email_code_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "auth.providers.email_code.enabled", ctx)
    }

    /// `auth.providers.email_code.max_attempts`
    fn auth_providers_email_code_max_attempts(&self, ctx: &EvalContext) -> u32 {
        number(self, "auth.providers.email_code.max_attempts", ctx)
    }

    /// `auth.providers.email_login.ttl`
    fn auth_providers_email_login_ttl(&self, ctx: &EvalContext) -> Duration {
        duration(self, "auth.providers.email_login.ttl", ctx)
    }

    /// `auth.providers.email_login.per_address_per_hour`
    fn auth_providers_email_login_per_address_per_hour(&self, ctx: &EvalContext) -> u32 {
        number(self, "auth.providers.email_login.per_address_per_hour", ctx)
    }

    /// `auth.providers.social.enabled`
    fn auth_providers_social_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "auth.providers.social.enabled", ctx)
    }

    /// `auth.providers.oidc.enabled`
    fn auth_providers_oidc_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "auth.providers.oidc.enabled", ctx)
    }

    /// `auth.providers.saml.enabled`
    fn auth_providers_saml_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "auth.providers.saml.enabled", ctx)
    }

    /// `auth.providers.ldap.enabled`
    fn auth_providers_ldap_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "auth.providers.ldap.enabled", ctx)
    }

    /// `auth.sso.jit_provisioning`
    fn auth_sso_jit_provisioning(&self, ctx: &EvalContext) -> bool {
        truth(self, "auth.sso.jit_provisioning", ctx)
    }

    /// `auth.account_linking.by_verified_email`
    fn auth_account_linking_by_verified_email(&self, ctx: &EvalContext) -> bool {
        truth(self, "auth.account_linking.by_verified_email", ctx)
    }

    /// `auth.mfa.totp.enabled`
    fn auth_mfa_totp_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "auth.mfa.totp.enabled", ctx)
    }

    /// `auth.mfa.required`
    fn auth_mfa_required(&self, ctx: &EvalContext) -> bool {
        truth(self, "auth.mfa.required", ctx)
    }

    /// `auth.mfa.recovery_codes`
    fn auth_mfa_recovery_codes(&self, ctx: &EvalContext) -> u32 {
        number(self, "auth.mfa.recovery_codes", ctx)
    }

    /// `auth.mfa.challenge_ttl`
    fn auth_mfa_challenge_ttl(&self, ctx: &EvalContext) -> Duration {
        duration(self, "auth.mfa.challenge_ttl", ctx)
    }

    /// `orgs.enabled`
    fn orgs_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "orgs.enabled", ctx)
    }

    /// `orgs.self_create`
    fn orgs_self_create(&self, ctx: &EvalContext) -> bool {
        truth(self, "orgs.self_create", ctx)
    }

    /// `orgs.max_owned`
    fn orgs_max_owned(&self, ctx: &EvalContext) -> u32 {
        number(self, "orgs.max_owned", ctx)
    }

    /// `orgs.scim.enabled`
    fn orgs_scim_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "orgs.scim.enabled", ctx)
    }

    /// `orgs.budgets.enabled`
    fn orgs_budgets_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "orgs.budgets.enabled", ctx)
    }

    /// `orgs.budgets.alert_email`
    fn orgs_budgets_alert_email(&self, ctx: &EvalContext) -> bool {
        truth(self, "orgs.budgets.alert_email", ctx)
    }

    /// `plans.monthly_quota.enabled`
    fn plans_monthly_quota_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "plans.monthly_quota.enabled", ctx)
    }

    /// `features.rerank`
    fn features_rerank(&self, ctx: &EvalContext) -> bool {
        truth(self, "features.rerank", ctx)
    }

    /// `features.audio_transcriptions`
    fn features_audio_transcriptions(&self, ctx: &EvalContext) -> bool {
        truth(self, "features.audio_transcriptions", ctx)
    }

    /// `features.files`
    fn features_files(&self, ctx: &EvalContext) -> bool {
        truth(self, "features.files", ctx)
    }

    /// `features.vision_remote_urls`
    fn features_vision_remote_urls(&self, ctx: &EvalContext) -> bool {
        truth(self, "features.vision_remote_urls", ctx)
    }

    /// `features.responses_api`
    fn features_responses_api(&self, ctx: &EvalContext) -> bool {
        truth(self, "features.responses_api", ctx)
    }

    /// `features.anthropic_messages`
    fn features_anthropic_messages(&self, ctx: &EvalContext) -> bool {
        truth(self, "features.anthropic_messages", ctx)
    }

    /// `features.web_chat_ui`
    fn features_web_chat_ui(&self, ctx: &EvalContext) -> bool {
        truth(self, "features.web_chat_ui", ctx)
    }

    /// `files.max_bytes`
    fn files_max_bytes(&self, ctx: &EvalContext) -> u32 {
        number(self, "files.max_bytes", ctx)
    }

    /// `files.storage_per_user_mb`
    fn files_storage_per_user_mb(&self, ctx: &EvalContext) -> u32 {
        number(self, "files.storage_per_user_mb", ctx)
    }

    /// `files.default_ttl`
    fn files_default_ttl(&self, ctx: &EvalContext) -> Duration {
        duration(self, "files.default_ttl", ctx)
    }

    /// `api.responses.store_ttl`
    fn api_responses_store_ttl(&self, ctx: &EvalContext) -> Duration {
        duration(self, "api.responses.store_ttl", ctx)
    }

    /// `chat.projects.enabled`
    fn chat_projects_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "chat.projects.enabled", ctx)
    }

    /// `chat.search.enabled`
    fn chat_search_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "chat.search.enabled", ctx)
    }

    /// `chat.export.enabled`
    fn chat_export_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "chat.export.enabled", ctx)
    }

    /// `chat.branches.enabled`
    fn chat_branches_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "chat.branches.enabled", ctx)
    }

    /// `chat.custom_instructions.enabled`
    fn chat_custom_instructions_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "chat.custom_instructions.enabled", ctx)
    }

    /// `chat.artifacts.enabled`
    fn chat_artifacts_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "chat.artifacts.enabled", ctx)
    }

    /// `chat.uploads.enabled`
    fn chat_uploads_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "chat.uploads.enabled", ctx)
    }

    /// `chat.slash_commands.enabled`
    fn chat_slash_commands_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "chat.slash_commands.enabled", ctx)
    }

    /// `chat.quota_meter.enabled`
    fn chat_quota_meter_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "chat.quota_meter.enabled", ctx)
    }

    /// `chat.memory.enabled`
    fn chat_memory_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "chat.memory.enabled", ctx)
    }

    /// `chat.voice.mode`
    fn chat_voice_mode(&self, ctx: &EvalContext) -> VoiceInput {
        parsed(self, "chat.voice.mode", ctx)
    }

    /// `chat.tools.web_search.enabled`
    fn chat_tools_web_search_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "chat.tools.web_search.enabled", ctx)
    }

    /// `chat.tools.fetch_page.enabled`
    fn chat_tools_fetch_page_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "chat.tools.fetch_page.enabled", ctx)
    }

    /// `chat.tools.run_code.enabled`
    fn chat_tools_run_code_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "chat.tools.run_code.enabled", ctx)
    }

    /// `chat.tools.mcp.enabled`
    fn chat_tools_mcp_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "chat.tools.mcp.enabled", ctx)
    }

    /// `chat.share.org.enabled`
    fn chat_share_org_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "chat.share.org.enabled", ctx)
    }

    /// `chat.share.public.enabled`
    fn chat_share_public_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "chat.share.public.enabled", ctx)
    }

    /// `chat.retention`
    fn chat_retention(&self, ctx: &EvalContext) -> Duration {
        duration(self, "chat.retention", ctx)
    }

    /// `web_search.provider`
    fn web_search_provider(&self, ctx: &EvalContext) -> WebSearchKind {
        parsed(self, "web_search.provider", ctx)
    }

    /// `web_search.max_results`
    fn web_search_max_results(&self, ctx: &EvalContext) -> u32 {
        number(self, "web_search.max_results", ctx)
    }

    /// `web_search.safe_search`
    fn web_search_safe_search(&self, ctx: &EvalContext) -> u32 {
        number(self, "web_search.safe_search", ctx)
    }

    /// `routing.prefix_affinity`
    fn routing_prefix_affinity(&self, ctx: &EvalContext) -> bool {
        truth(self, "routing.prefix_affinity", ctx)
    }

    /// `routing.fallbacks.enabled`
    fn routing_fallbacks_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "routing.fallbacks.enabled", ctx)
    }

    /// `ops.workers.registration`
    fn ops_workers_registration(&self, ctx: &EvalContext) -> bool {
        truth(self, "ops.workers.registration", ctx)
    }

    /// `ops.workers.heartbeat_timeout`
    fn ops_workers_heartbeat_timeout(&self, ctx: &EvalContext) -> Duration {
        duration(self, "ops.workers.heartbeat_timeout", ctx)
    }

    /// `ops.workers.token_failures_per_ip`
    fn ops_workers_token_failures_per_ip(&self, ctx: &EvalContext) -> u32 {
        number(self, "ops.workers.token_failures_per_ip", ctx)
    }

    /// `ops.status_page.enabled`
    fn ops_status_page_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "ops.status_page.enabled", ctx)
    }

    /// `ops.status_page.message`
    fn ops_status_page_message(&self, ctx: &EvalContext) -> String {
        text(self, "ops.status_page.message", ctx)
    }

    /// `abuse.reports.enabled`
    fn abuse_reports_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "abuse.reports.enabled", ctx)
    }

    /// `abuse.reports.per_day`
    fn abuse_reports_per_day(&self, ctx: &EvalContext) -> u32 {
        number(self, "abuse.reports.per_day", ctx)
    }

    /// `abuse.moderation.enabled`
    fn abuse_moderation_enabled(&self, ctx: &EvalContext) -> bool {
        truth(self, "abuse.moderation.enabled", ctx)
    }

    /// `abuse.moderation.fail_open`
    fn abuse_moderation_fail_open(&self, ctx: &EvalContext) -> bool {
        truth(self, "abuse.moderation.fail_open", ctx)
    }

    /// `api.tool_call_normalisation`
    fn api_tool_call_normalisation(&self, ctx: &EvalContext) -> bool {
        truth(self, "api.tool_call_normalisation", ctx)
    }

    /// `api.think_tag_split`
    fn api_think_tag_split(&self, ctx: &EvalContext) -> bool {
        truth(self, "api.think_tag_split", ctx)
    }

    /// `routing.kv_admission`
    fn routing_kv_admission(&self, ctx: &EvalContext) -> bool {
        truth(self, "routing.kv_admission", ctx)
    }

    /// `routing.lora_adapters`
    fn routing_lora_adapters(&self, ctx: &EvalContext) -> bool {
        truth(self, "routing.lora_adapters", ctx)
    }

    /// `features.usage_dashboards`
    fn features_usage_dashboards(&self, ctx: &EvalContext) -> bool {
        truth(self, "features.usage_dashboards", ctx)
    }

    /// `usage.rejections.aggregate`
    fn usage_rejections_aggregate(&self, ctx: &EvalContext) -> bool {
        truth(self, "usage.rejections.aggregate", ctx)
    }

    /// `agent.policy`: the agent's org settings (a JSON object; `{}` when none).
    fn agent_policy(&self, ctx: &EvalContext) -> serde_json::Value {
        self.evaluate("agent.policy", ctx)
            .ok()
            .map(|e| e.value)
            .filter(serde_json::Value::is_object)
            .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new()))
    }

    /// `ui.theme.*`: the web UI's theme as `GET /auth/config` publishes it; `None` while every
    /// theme flag keeps its default.
    fn ui_theme(&self, ctx: &EvalContext) -> Option<manthan_protocol::manthan::auth::Theme> {
        crate::theme::theme(self, ctx)
    }

    /// `models.<name>.enabled`; false for a model the flags do not know.
    fn model_enabled(&self, model: &str, ctx: &EvalContext) -> bool {
        model_truth(self, &format!("models.{model}.enabled"), ctx)
    }

    /// `models.<name>.allowed_plans`; empty for a model the flags do not know.
    fn model_allowed_plans(&self, model: &str, ctx: &EvalContext) -> Vec<String> {
        model_list(self, &format!("models.{model}.allowed_plans"), ctx)
    }

    /// `models.<name>.load_mode`
    fn model_load_mode(&self, model: &str, ctx: &EvalContext) -> LoadMode {
        parsed(self, &format!("models.{model}.load_mode"), ctx)
    }

    /// `models.<name>.idle_unload`
    fn model_idle_unload(&self, model: &str, ctx: &EvalContext) -> Duration {
        duration(self, &format!("models.{model}.idle_unload"), ctx)
    }

    /// `models.<name>.max_context`
    fn model_max_context(&self, model: &str, ctx: &EvalContext) -> u32 {
        number(self, &format!("models.{model}.max_context"), ctx)
    }
}

impl<F: Flags + ?Sized> FlagsExt for F {}
