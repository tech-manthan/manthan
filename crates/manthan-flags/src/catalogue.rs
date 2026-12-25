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
use crate::{BackoffScope, CaptchaProvider, EvalContext, FlagDef, Flags, WhoCanInvite};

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
        description: "CAPTCHA on sign-up and waitlist. Phase 1 implements turnstile; hcaptcha is reserved and rejected with invalid_flag_value until implemented. Needs config auth.turnstile.site_key + secret",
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
        description: "Sign-up + waitlist attempts per client IP per window. 0 = unlimited",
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
        description: "Sign-up answers 202 check_email for every address, so it never tells whether one has an account. An existing owner gets a notice mail instead (rate-limited per address); self sign-ups get no session and cannot log in until they verify their email. Off: 201 with a session, and 409 email_taken for a taken address (request 10, T-AUTH-05)",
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
        description: "Minimum password length (ADR-0008, NIST 800-63B)",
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
        description: "Refuse new passwords that are in the bundled list of common breached passwords (R4-4)",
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
        description: "Access JWT lifetime; capped at 15 min (ADR-0007)",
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
        description: "Refresh token expires if unused this long (ADR-0007)",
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
        description: "Absolute lifetime of a refresh family (ADR-0007)",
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
        description: "How recent auth_time must be to create an API key without current_password (R4-1). 0s = always ask",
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
        description: "The same client may repeat a refresh this long and get the same successor (R4-6). 0s = off",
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
        description: "Failed logins for one account from **all** IPs per 24 h before every login to it needs a CAPTCHA (R4-4). Never a lockout",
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
        description: "Key of the per-account backoff counter. account_ip (default) backs off only the IPs that failed for that account, so an attacker cannot lock the real user out (T-AUTH-02). account backs off the account for everyone",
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
        description: "Let device-flow sessions use /admin/* (R4-2)",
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
        description: "Model request bodies parsed at the same time; others wait (bounded by server.body_read_timeout). Bounds peak parse memory (R1-1)",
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
        description: "Total serialized size of response_format.json_schema.schema plus all tool parameters. Over → 400 invalid_response_format / invalid_tools (GAP-12)",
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
        description: "Image parts per request (GAP-13)",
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
        description: "If a streaming client accepts no bytes for this long, the stream is aborted and the slot freed (usage cancelled; GAP-04)",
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
        description: "A model loaded less than this long ago is never evicted to make room for another. If nothing can be evicted, the new request gets 503 model_unavailable + Retry-After (stops load thrashing, GAP-20)",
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
        description: "Accept logprobs/top_logprobs. Off: requests asking for them get feature_disabled (R5-3)",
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
        description: "Serve the embedded SPA (ADR-0013). The JSON API is unaffected",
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
        key: "api.extra_params_allowlist",
        flag_type: FlagType::List,
        default_json: "[\"top_k\", \"min_p\", \"repeat_penalty\"]",
        allowed: &[],
        min: None,
        max: None,
        scopes: &[FlagScope::Global],
        client_visible: false,
        restart_required: false,
        description: "Non-OpenAI top-level request fields forwarded to the backend. May only contain names from FORWARDABLE_PARAMS (top_k, min_p, typical_p, repeat_penalty, repeat_last_n); anything else, such as n_predict or grammar, → invalid_flag_value (R1-2). Other unknown fields are accepted and dropped (see api.md § Unknown fields)",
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
        description: "tracing env-filter directive, e.g. info,manthan_router=debug. Applied live via a reload handle. The dependency targets hyper, h2, reqwest, rustls, sqlx and tower_http are **clamped to info** whatever the directive says, because their debug output can contain headers and bodies (GAP-15)",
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
        description: "Log prompt and completion text at debug level. Off: never logged anywhere (ADR-0016). Enabling it is audited, and the user can see it (prompt_logging in GET /v1/me)",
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
        description: "Report usage.prompt_tokens_details.cached_tokens to clients. Off: always reported as 0, so prefix-cache hits do not reveal other users' prompts (GAP-14). Usage events always store the real value",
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
        description: "Context cap for this model, further limited by the plan's max_context and the backend ctx_size / parallel",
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
