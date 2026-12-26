# Security review against the threat model (2026-12-26)

Reviewed: `main` at `1e7c14f` (sign-in methods, organisations and SCIM, Files API, rerank,
transcription, image links, cluster mode, GPU workers, Responses and Messages APIs), then rechecked
after `main` merged the web chat (`ed5b367`) for its page fetching, share links and artifact
previews only; the rest of the web chat was not reviewed here. Against: [`docs/specs/threat-model.md`](../../../specs/threat-model.md) (87
threats from Phase 1, IDs `T-*`) plus the surfaces Phase 3 added, which the threat model does not
list yet.

**Method.** (1) For every threat, check that its named test exists in the code (script over the
summary table; result in the appendix). (2) Read the code of each Phase 3 surface against the
threat-model areas it touches: auth and sessions, CSRF, API keys, SSRF, uploads, worker
registration, secrets, rate limits, logs and PII. (3) Fix small, clearly safe issues with a test;
file the rest in `docs/phases/requests.md` (rows 230–239).

**Not done.** No live attack on the running server (it is not ours to touch), no fuzzing, no
dependency audit beyond `cargo deny` (which `just check` runs). The workspace test suite was not
rerun here (disk and build time); only `manthan-auth` was built and tested. A pen test by a
person is still advisable before open sign-up.

## Summary

| Severity | Open | Fixed here |
|---|---|---|
| High | 0 (S-3 was a concern before the web chat merged; its fetch tool turned out sound) | 0 |
| Medium | 3 (S-2, S-4, S-6) | 1 (S-1) |
| Low | 5 (S-5, S-7, S-8, S-9, S-10) | 0 |

All 87 Phase 1 threats still have their named test in the code (appendix). Nothing found breaks
a Phase 1 mitigation.

**Launch blockers for `auth.signup.mode = open`** (my recommendation): S-2 (no way for users to
report abuse and no moderation hook), S-6 (one console warning), and the items in the launch
checklist that are the user's (legal review, status page, uptime alerts).

## Findings

### S-1 Medium, fixed: accounts made on first provider sign-in skipped the per-address sign-up limit
- **Where:** `crates/manthan-auth/src/service/signin/external.rs`, `create_external_account`.
- **What:** with open sign-up and "make accounts on first sign-in" on, each Google, GitHub,
  Microsoft, Apple, GitLab or OpenID Connect sign-in made a new account without counting toward
  `auth.signup.per_ip_limit` (password sign-up and the waitlist do, `service/signup.rs` `may_join`).
  A bot holding many throwaway GitHub accounts could farm free-plan quotas from one address
  (T-SIGN-01).
- **Fix:** the same `signup_ip` counter now applies before a just-in-time account is made, for
  providers not bound to an organisation (an organisation's own provider is its admins' choice, as
  before). The CAPTCHA cannot apply to a redirect callback; the provider's own bot checks stand in.
- **Test:** `service::tests::signin::external_sign_up_counts_toward_the_per_ip_limit` (fails
  without the fix, passes with it). `cargo test -p manthan-auth --lib`: 189 passed, 1 ignored.
  Clippy `-D warnings` clean. Docs: `admin/identity-providers` says the limit applies.

### S-2 Medium, open: no abuse reports and no moderation hook
- **Where:** routes `POST /v1/reports`, `GET /admin/reports`, `POST /admin/reports/{report_id}/resolve`
  are placeholders (`crates/manthan-gateway/src/planned.rs` lines 130–135); the table
  `abuse_reports` and its repo exist (`crates/manthan-db/src/reports.rs`). The flag
  `abuse.moderation.enabled` (`crates/manthan-flags/src/catalogue.rs`) is read by no code, and
  there is no moderation model setting.
- **Risk:** with open sign-up there is no in-product way to report content and no automatic
  check; the operator relies on email reports and usage graphs.
- **Requests:** 230, 231.

### S-3 Checked, sound: the web chat's server-side page fetching
- **Concern:** the agent's `web_fetch` tool (`crates/manthan-tools/src/web_fetch.rs`) runs on the
  user's own machine and allows `localhost` names and literal private addresses by design; reusing
  it on the server would have let any signed-in user reach the sidecars, the metrics listener, the
  tailnet or cloud metadata.
- **Found after the web chat merge:** `fetch_page` (`crates/manthan-gateway/src/chat/tools.rs`
  lines 61–97) does not reuse it: every request, redirects included, goes through
  `images::guarded_get` (`crates/manthan-gateway/src/images.rs` line 129), with the same public-address
  rules, pinned connection, size and time limits. Test `fetch_page_refuses_local_addresses`
  (same file, line 314). Web search goes only to the configured SearXNG URL with redirects off
  (lines 141–160). Nothing to fix; request 234 asks only for a test per refused range on the chat
  path.

### S-4 Medium, open: worker registration is reachable through the public tunnel
- **Where:** `POST /internal/workers/register` and `/heartbeat` (`crates/manthan-gateway/src/workers.rs`).
- **Good:** off by default (`ops.workers.registration`); tokens of at least 32 characters compared
  as SHA-256 hashes in constant time (lines 56–81); the announced base URL must match
  `cluster.workers.allowed_base_urls` and may not carry user info (lines 106–125), so a worker
  token cannot point the server at an arbitrary address (T-SSRF-02 holds).
- **Gap:** the routes are on the main listener, so the Funnel publishes them; wrong tokens are not
  counted per address; a stolen worker token lets its holder register a fake engine at any
  allowed URL and receive prompts routed to that model.
- **Fix:** an optional source-network allow-list for `/internal/*` (for example only the tailnet),
  and an attempt counter for wrong tokens. Request 235.

### S-5 Low, open: worker engine traffic may be plain HTTP
- **Where:** `crates/manthan-backends/src/pool.rs` (`engine_key` sent as the bearer to each worker).
- **Detail:** fine over Tailscale (WireGuard encrypts); in plain text if an allowed base URL is an
  `http://` address on the public internet. `doctor` should warn about `http://` base URLs that are
  not tailnet, loopback or private addresses. Request 236.

### S-6 Medium, open (configuration risk): trusting a provider's addresses plus linking by email
- **Where:** `crates/manthan-auth/src/oidc.rs` lines 316 and 703 (`trust_email` makes every address
  from that provider count as verified); linking by verified email is the flag
  `auth.account_linking.by_verified_email` (off by default).
- **Risk:** an admin who turns on both for a provider that lets its users type any address (many
  self-hosted OpenID Connect servers) lets anyone sign in as an existing Manthan user with that
  address: account takeover.
- **Fix:** the console should warn when both are on, and the docs page should say it in a warning
  box. Request 237.

### S-7 Low, open: no self-service account deletion or data export
- Only admins can delete or anonymise (`POST /admin/users/{user_id}/anonymise`). Privacy law in
  many places expects users to be able to ask; the privacy policy draft points to an email address
  for now. Request 233.

### S-8 Low, open: the command line cannot disable a user or revoke keys
- `manthan-server admin` has `create-user`, `invite` and `reset-password` only
  (`crates/manthan-server/src/cli.rs`). If the console is unreachable during an incident, the
  operator needs an admin bearer token and `curl`. Flags (`auth.api_keys.enabled`,
  `ops.maintenance.enabled`, `auth.signup.mode`) do work from the command line. Request 232.

### S-9 Low, open: `/readyz` says not ready when a model is served only by workers
- Already in the known problems list (`docs/phases/PHASE-3-status.md`). Matters for uptime alerts:
  the runbook says not to page on `/readyz` alone until it is fixed.

### S-10 Low, open: the built-in status page is a placeholder
- `GET /public/status` behind `ops.status_page.enabled` is in `planned.rs`. The docs page
  `admin/uptime-and-status` uses an outside status page instead. Request 238.

## Phase 3 surfaces checked and found sound

| Surface | Threat areas | What was checked | Where |
|---|---|---|---|
| Image links in chat (`features.vision_remote_urls`) | SSRF | resolve once, every answer must be public, connection pinned (no rebinding), redirects checked again up to a limit, no proxy, loopback/private/link-local/CGNAT/NAT64/6to4/documentation/reserved refused unless config allows a network, size limit while reading | `crates/manthan-gateway/src/images.rs` lines 1–7, 75–232, tests from 268 |
| Files API and uploads | IDOR, stored XSS, DoS | every query is by owner (`list`/`get`/`delete` take the caller's user id); download is `Content-Disposition: attachment`, `nosniff`, `private, no-store`; multipart body cut at the limit plus 64 KiB with a read timeout; per-user storage cap `files.storage_per_user_mb`; files need a bearer (no cookies on `/v1`, T-CSRF-02) | `files_api.rs` lines 223–453; `upload.rs` 1–20 |
| Responses API storage | IDOR, privacy | stored responses read by owner only | `responses_api.rs` line 665 |
| OpenID Connect and social sign-in | auth, CSRF, open redirect | PKCE, `state` compared in constant time, `nonce` checked, `iss`/`aud`/`exp` and allowed algorithms; provider tokens dropped; the callback always redirects to `public_url` + console path (no caller-chosen target) | `crates/manthan-auth/src/oidc.rs` lines 1–6, 113–139, 567–573, 599–632; `crates/manthan-gateway/src/signin_routes.rs` 353–367 |
| LDAP | injection, anonymous bind | user name escaped (`ldap_escape`), filter must hold `{username}`, empty passwords refused before any bind, attempts counted per account and address | `crates/manthan-auth/src/ldap.rs` lines 6, 12, 93–95, 220; `service/signin/external.rs` 231–272 |
| Second step (authenticator, recovery codes, passkeys) | brute force, replay | 5 wrong answers per challenge (`MFA_MAX_ATTEMPTS`), per-user lock, last used time step stored (no code replay), recovery codes hashed, authenticator secret sealed | `service/signin/mfa.rs` lines 24, 224, 289; migration `0004` tables `user_totp`, `recovery_codes` |
| Email sign-in links and codes | enumeration, brute force | per-address and per-IP counters, CAPTCHA, code attempts capped by `auth.providers.email_code.max_attempts` | `service/signin/email_login.rs` lines 51–66, 173 |
| SCIM | auth, tenancy | the token alone picks the org; stored as SHA-256 and compared in constant time | `crates/manthan-gateway/src/scim.rs` lines 3, 116–157; `orgs.rs` 1055 |
| Disabled accounts | access control | a disabled user's sessions are revoked, and both access tokens and API keys are refused from the next request | `service/users.rs` lines 241–288; `service/sessions.rs` 201–204 |
| Web chat share links | token guessing, leaks | 32 random bytes, only the SHA-256 stored, token carried in the URL fragment so it never reaches logs or a `Referer`; revocable; public links behind `chat.share.public.enabled` | `crates/manthan-gateway/src/chat/shares.rs` lines 3, 104–123 |
| Web chat artifact previews | stored XSS | HTML artifacts render in `<iframe sandbox="" srcDoc=…>` (no scripts, no same origin) under the console CSP `script-src 'self'` | `web/chat/src/chat/Canvas.tsx` line 85; `crates/manthan-gateway/src/edge.rs` line 24 |
| Web chat access | IDOR, tenancy | org rows need live membership; org owners' and admins' reads are audited | `crates/manthan-gateway/src/chat/access.rs` |
| Worker base URLs | SSRF | allow-list, no user info | `workers.rs` 106–125 (see S-4 for the rest) |
| Secrets | storage | sealed provider and authenticator secrets (`secrets.sealing_key*`, ChaCha20-Poly1305), `doctor` warns about providers without a sealing key | `crates/manthan-auth/src/sealer.rs`; `crates/manthan-server/src/doctor/` |
| Logs and PII | T-PRIV-01, -05 | prompt text only with `privacy.log_prompts` (audited, visible to the user); new worker logs carry name and base URL only | `workers.rs` 196; tests in `crates/manthan-gateway/tests/logs.rs`, `tests/e2e/tests/logs.rs` |

## Fix list (requests 230–239)

| Row | Severity | What |
|---|---|---|
| 230 | Medium | Abuse reports: `POST /v1/reports`, admin list and resolve, console page |
| 231 | Medium | Moderation hook: a `[moderation]` model setting and the code behind `abuse.moderation.enabled` |
| 232 | Low | `manthan-server admin disable-user`, `revoke-keys`, `sign-out` |
| 233 | Low | Self-service account deletion and data export |
| 234 | Low | Tests on the chat `fetch_page` path for each refused range (NAT64, 6to4, CGNAT, mapped IPv4), as the image path has |
| 235 | Medium | Optional source-network allow-list for `/internal/*`, wrong worker tokens counted per address |
| 236 | Low | `doctor` warns about `http://` worker base URLs on public addresses |
| 237 | Medium | Console warning when a provider's addresses are trusted and linking by email is on |
| 238 | Low | Built-in status summary at `/public/status` (optional; outside status pages work) |
| 239 | Low | The flag description of `auth.signup.per_ip_limit` should say it also counts accounts made on first provider sign-in (needs the generated reference regenerated) |

## Appendix: every threat and its test

"Test present" means a function (or script) with the threat model's test name exists in the file
shown. It does not repeat the test run.

| ID | Threat | Sev | Status |
|---|---|---|---|
| T-NET-01 | TLS stripping / plaintext at the edge | Med | test present: `security_headers_hsts_when_public_url_https` (crates/manthan-gateway/tests/gateway/edge.rs) |
| T-NET-02 | Bypass the tunnel via a LAN-reachable listener | High | test present: `config_rejects_non_loopback_bind_with_tunnel_provider` (crates/manthan-config/tests/load.rs) |
| T-NET-03 | Client-IP spoofing via forwarded headers | High | test present: `client_ip_uses_rightmost_untrusted_xff_entry` (crates/manthan-gateway/src/client_ip.rs) |
| T-NET-04 | Host-header abuse / DNS rebinding to loopback | Med | test present: `gateway_rejects_unknown_host_header` (crates/manthan-gateway/tests/gateway/edge.rs) |
| T-AUTH-01 | Credential stuffing / password brute force | High | test present: `auth_login_rate_limited_after_max_failures_per_account` (crates/manthan-auth/src/service/tests/login.rs) |
| T-AUTH-02 | Lockout DoS against a known account | Med | test present: `auth_login_backoff_capped_at_lockout_max` (crates/manthan-auth/src/service/tests/login.rs) |
| T-AUTH-03 | Argon2 hashing exhaustion | Med | test present: `auth_hashing_bounded_by_semaphore` (crates/manthan-auth/src/password.rs) |
| T-AUTH-04 | Account enumeration via login | Med | test present: `auth_login_unknown_email_runs_dummy_verify` (crates/manthan-auth/src/service/tests/login.rs) |
| T-AUTH-05 | Enumeration via sign-up, forgot, waitlist | Med | test present: `auth_password_forgot_always_202_same_body` (crates/manthan-auth/src/service/tests/passwords.rs); `signup_hidden_same_answer_for_new_and_existing_email` (crates/manthan-auth/src/service/tests/signup.rs) |
| T-AUTH-06 | Email token reuse / replay | High | test present: `auth_reset_token_single_use` (crates/manthan-auth/src/service/tests/passwords.rs) |
| T-AUTH-07 | Tokens leaked through URLs | Med | test present: `logs_redact_query_tokens_on_ui_routes` (crates/manthan-gateway/tests/logs.rs) |
| T-AUTH-08 | Distributed password guessing (IPv6 rotation) | High | test present: `login_ipv6_addresses_in_one_64_share_a_bucket` (crates/manthan-auth/src/service/tests/login.rs) |
| T-SIGN-01 | Sign-up abuse / Sybil accounts | High | test present: `signup_per_ip_limit_returns_429` (crates/manthan-auth/src/service/tests/signup.rs) |
| T-SIGN-02 | Invite code guessing | Low | test present: `invite_code_has_at_least_128_bits` (crates/manthan-auth/src/secrets.rs) |
| T-SIGN-03 | Invite over-redemption race | Med | test present: `invite_concurrent_redemption_respects_max_uses` (crates/manthan-db/src/tests/concurrency.rs) |
| T-SIGN-04 | Privilege escalation through sign-up / invites | High | test present: `member_invite_always_grants_member_role` (crates/manthan-auth/src/service/tests/keys.rs) |
| T-SIGN-05 | Leaked invite: squatting, or instant admin | High | test present: `invite_locked_signup_starts_unverified` (crates/manthan-auth/src/service/tests/signup.rs) |
| T-SESS-01 | Access-token theft and replay | Med | test present: `jwt_rejected_after_session_revoked` (crates/manthan-auth/src/service/tests/sessions.rs) |
| T-SESS-02 | JWT forgery / algorithm confusion | High | test present: `jwt_rejects_alg_none_and_hs256` (crates/manthan-auth/src/jwt.rs) |
| T-SESS-03 | Refresh-token theft and reuse | High | test present: `refresh_reuse_revokes_family` (crates/manthan-auth/src/service/tests/sessions.rs) |
| T-SESS-04 | Stale `role` claim after demotion | Med | test present: `demoted_admin_jwt_rejected_on_admin_routes` (tests/e2e/tests/e2e/sessions.rs) |
| T-SESS-05 | JWT signing-key theft | High | test present: `jwt_key_file_generated_with_mode_0600` (crates/manthan-server/tests/jwt_key.rs) |
| T-SESS-06 | Stolen session mints a long-lived API key | High | test present: `api_key_create_requires_recent_auth` (crates/manthan-auth/src/service/tests/keys.rs) |
| T-CSRF-01 | CSRF on cookie routes | Med | test present: `csrf_refresh_rejected_without_matching_header` (crates/manthan-gateway/tests/gateway/auth.rs) |
| T-CSRF-02 | Ambient-credential CSRF / login CSRF | Med | test present: `v1_and_admin_routes_ignore_cookies` (crates/manthan-gateway/tests/gateway/auth.rs) |
| T-CSRF-03 | Refresh race revokes a legitimate family | Low | test present: `spa_refresh_is_single_flight` (web/admin/src/lib/api/client.ts) |
| T-KEY-01 | API key leakage | High | test present: `api_key_stored_only_as_sha256` (crates/manthan-auth/src/service/tests/keys.rs) |
| T-KEY-02 | Stolen key escalates privileges | High | test present: `api_key_rejected_on_key_invite_and_admin_routes` (tests/e2e/tests/e2e/admin_authz.rs) |
| T-KEY-03 | Revoked key still accepted from a cache | Med | test present: `api_key_revoke_takes_effect_on_next_request` (crates/manthan-server/tests/server/serve.rs) |
| T-KEY-04 | Timing attacks on secret comparison | Low | test present: `secret_comparisons_use_constant_time_helper` (crates/manthan-auth/src/secrets.rs) |
| T-DEV-01 | Device-flow phishing | High | test present: `device_approve_page_shows_request_details` (tests/e2e/tests/e2e/device.rs) |
| T-DEV-02 | User-code brute force | Med | test present: `device_approve_rate_limited_after_10_wrong_codes` (crates/manthan-auth/src/service/tests/device.rs) |
| T-DEV-03 | Device-code replay / polling abuse | Low | test present: `device_token_issued_once` (crates/manthan-auth/src/service/tests/device.rs) |
| T-DOS-01 | Huge bodies and JSON bombs | Med | test present: `body_over_max_request_bytes_returns_413` (crates/manthan-gateway/tests/gateway/v1.rs) |
| T-DOS-02 | `max_tokens` / context abuse | Med | test present: `max_tokens_above_cap_returns_400` (crates/manthan-gateway/tests/gateway/v1.rs) |
| T-DOS-03 | Many streams / queue flooding | High | test present: `concurrency_limit_returns_429_with_retry_after` (crates/manthan-router/tests/router/admission.rs) |
| T-DOS-04 | Slowloris, slow readers, connection exhaustion | Med | test present: `slow_header_client_closed_after_header_timeout` (crates/manthan-gateway/tests/gateway/server.rs) |
| T-DOS-05 | Pathological JSON Schema / tools | Med | test present: `oversized_response_schema_rejected` (crates/manthan-gateway/tests/gateway/v1.rs) |
| T-DOS-06 | Model load thrashing | Med | test present: `on_demand_model_not_evicted_before_min_residency` (crates/manthan-backends/tests/manager.rs) |
| T-DOS-07 | Abandoned requests holding slots | Med | test present: `client_disconnect_frees_slot_within_1s` (crates/manthan-backends/tests/tiny_model.rs) |
| T-DOS-08 | Floods on unauthenticated endpoints | Low | test present: `device_code_creation_rate_limited_per_ip` (crates/manthan-auth/src/service/tests/device.rs) |
| T-SSRF-01 | SSRF via `image_url` | High | test present: `chat_image_url_non_data_scheme_rejected` (crates/manthan-gateway/tests/gateway/v1.rs) |
| T-SSRF-02 | SSRF via model/backend URLs | Med | test present: `admin_create_openai_compat_model_rejected` (crates/manthan-gateway/tests/gateway/admin.rs) |
| T-SSRF-03 | Remote `$ref` in JSON Schema | Low | test present: `json_schema_remote_ref_rejected` (crates/manthan-gateway/tests/gateway/v1.rs) |
| T-SSRF-04 | Outbound endpoints set at runtime | Low | test present: `no_flag_holds_an_outbound_url` (crates/manthan-flags/tests/registry.rs) |
| T-PRIV-01 | Prompts or secrets in logs | High | test present: `logs_contain_no_secrets_or_prompts` (tests/e2e/tests/logs.rs) |
| T-PRIV-02 | Silent prompt logging for a user | Med | test present: `enabling_log_prompts_is_audited` (crates/manthan-telemetry/src/tests/audit.rs) |
| T-PRIV-03 | Prompts in sidecar logs, backend errors, spans | Med | test present: `backend_error_body_not_forwarded_to_client` (crates/manthan-gateway/tests/gateway/v1.rs) |
| T-PRIV-04 | Cross-user prompt-cache leak | Med | test present: `cached_tokens_not_reported_across_users` (crates/manthan-gateway/tests/gateway/v1.rs) |
| T-PRIV-05 | Trace-level logs dump bodies | Med | test present: `log_level_override_clamps_dependency_targets` (crates/manthan-telemetry/src/tests/telemetry.rs) |
| T-UI-01 | Stored XSS in the admin SPA | High | test present: `spa_csp_header_exact` (crates/manthan-gateway/tests/gateway/ui.rs) |
| T-UI-02 | Clickjacking | Low | test present: `spa_and_api_forbid_framing` (crates/manthan-gateway/tests/gateway/ui.rs) |
| T-UI-03 | Open redirect in SPA navigation | Low | test present: `spa_login_redirect_accepts_only_relative_paths` (web/admin/src/lib/nav.ts) |
| T-UI-04 | Third-party script / CDN injection | Low | test present: `spa_bundle_references_no_external_origins` (web/admin/scripts/check-dist.mjs) |
| T-ADM-01 | Broken access control on `/admin/*` | High | test present: `member_gets_403_on_every_admin_route` (tests/e2e/tests/e2e/admin_authz.rs) |
| T-ADM-02 | Admin session → OS code execution | High | test present: `admin_model_extra_args_rejected` (crates/manthan-gateway/tests/gateway/admin.rs) |
| T-ADM-03 | Repudiation of admin actions | Med | test present: `every_admin_mutation_writes_audit_entry` (tests/e2e/tests/e2e/admin_authz.rs) |
| T-ADM-04 | Flag tampering / client-visible leakage | Med | test present: `v1_flags_returns_only_client_visible_keys` (crates/manthan-gateway/tests/gateway/auth.rs) |
| T-ADM-05 | Last-admin lockout | Low | test present: `cannot_demote_or_delete_last_admin` (crates/manthan-server/tests/server/serve.rs) |
| T-ADM-06 | IDOR on own resources | Med | test present: `user_cannot_revoke_other_users_api_key` (tests/e2e/tests/e2e/keys.rs) |
| T-EXPO-01 | Public `/metrics` | Med | test present: `metrics_on_main_listener_requires_admin` (crates/manthan-gateway/tests/gateway/edge.rs) |
| T-EXPO-02 | `/readyz` detail leak | Low | test present: `readyz_unauthenticated_body_has_no_detail` (crates/manthan-gateway/tests/gateway/edge.rs) |
| T-EXPO-03 | Public OpenAPI route list | Low | test present: `openapi_requires_jwt_unless_flag_on` (crates/manthan-gateway/tests/gateway/ui.rs) |
| T-EXPO-04 | Internal detail in error messages | Med | test present: `internal_error_message_is_generic_with_request_id` (crates/manthan-gateway/tests/logs.rs) |
| T-SIDE-01 | Sidecar port reachable from the network | High | test present: `config_rejects_non_loopback_llama_host` (crates/manthan-config/tests/load.rs) |
| T-SIDE-02 | Unauthenticated sidecar on loopback | Med | test present: `sidecar_rejects_request_without_api_key` (crates/manthan-backends/tests/tiny_model.rs) |
| T-SIDE-03 | Dangerous `llama-server` arguments or environment | High | test present: `sidecar_args_reject_reserved_flags` (crates/manthan-backends/src/args.rs); `sidecar_env_is_cleared` (crates/manthan-backends/src/sidecar.rs) |
| T-SIDE-04 | Malicious or tampered model files | Med | test present: `model_load_fails_on_checksum_mismatch` (crates/manthan-backends/tests/manager.rs) |
| T-SIDE-05 | Path traversal in model loading | High | test present: `admin_model_path_traversal_rejected` (crates/manthan-gateway/tests/gateway/admin.rs) |
| T-SIDE-06 | Malformed sidecar responses | Low | test present: `malformed_backend_stream_yields_backend_error` (crates/manthan-backends/tests/http.rs) |
| T-SIDE-07 | `llama-server` binary hijack via `PATH` | Low | test present: `doctor_warns_relative_llama_server_binary` (crates/manthan-server/tests/server/doctor.rs) |
| T-SIDE-08 | Backend control parameters smuggled in requests | High | test present: `unknown_request_fields_never_reach_the_backend_body` (crates/manthan-protocol/tests/redteam_r1.rs) |
| T-SIDE-09 | Internal sidecar endpoints exposed | Med | test present: `sidecar_internal_endpoints_are_not_proxied` (crates/manthan-gateway/tests/gateway/v1.rs) |
| T-CAT-01 | Catalog downloader as SSRF / redirect to any host | Med | test present: `catalog_redirect_to_unlisted_host_is_refused` (crates/manthan-catalog/tests/catalog.rs) |
| T-CAT-02 | Path traversal through repo, file or Ollama names | High | test present: `catalog_names_cannot_escape_models_dir` (crates/manthan-catalog/tests/catalog.rs) |
| T-CAT-03 | Tampered or swapped model download | Med | test present: `catalog_checksum_mismatch_deletes_file_and_fails_job` (crates/manthan-catalog/tests/catalog.rs) |
| T-CAT-04 | Hugging Face token leaks | Med | test present: `catalog_token_never_logged_or_sent_to_other_hosts` (crates/manthan-catalog/tests/catalog.rs) |
| T-CAT-05 | Disk exhaustion through downloads | Med | test present: `catalog_refuses_download_over_size_or_disk_margin` (crates/manthan-catalog/tests/catalog.rs) |
| T-CAT-06 | Ollama store misuse (escape, tampering, writes) | Med | test present: `ollama_import_verifies_digest_and_never_writes_store` (crates/manthan-catalog/tests/catalog.rs) |
| T-CAT-07 | Licence acceptance repudiated | Low | test present: `catalog_download_requires_license_acceptance` (crates/manthan-catalog/tests/catalog.rs) |
| T-CAT-08 | Two runners on one job (server and CLI) | Med | test present: `a_job_has_one_runner_at_a_time` (crates/manthan-catalog/tests/catalog.rs); `an_expired_lease_is_taken_over` (crates/manthan-catalog/tests/catalog.rs); `partial_files_have_one_writer` (crates/manthan-catalog/src/jobs.rs); `cancel_is_refused_once_registration_started` (crates/manthan-catalog/tests/catalog.rs) |
| T-DATA-01 | Weak file permissions on DB and secrets | Med | test present: `data_dir_and_db_files_are_owner_only` (crates/manthan-db/src/pool_tests.rs) |
| T-DATA-02 | DB theft yields credentials | Med | test present: `db_contains_no_plaintext_secrets` (tests/e2e/tests/logs.rs) |
| T-DATA-03 | Secrets in config, env dumps or git | Med | test present: `config_rejects_secret_in_toml` (crates/manthan-config/tests/load.rs) |
| T-DATA-04 | Audit log tampering / early deletion | Low | test present: `audit_retention_deletes_only_expired_entries` (crates/manthan-db/src/tests/suite.rs) |
| T-DATA-05 | Quota bypass / usage integrity | Med | test present: `cancelled_stream_tokens_count_toward_daily_quota` (crates/manthan-router/tests/router/admission.rs) |
| T-DATA-06 | SQL injection | Med | test present: `admin_user_search_with_sql_metacharacters_is_literal` (crates/manthan-db/src/tests/suite.rs) |
| T-DATA-07 | Bad values or cascades corrupt quota, expiry or history | High | test present: `schema_rejects_out_of_range_values` (crates/manthan-db/src/tests/schema.rs) |
| T-LOCAL-01 | Same-user local process reads all state | Med | test present: `doctor_reports_service_user_and_file_modes` (crates/manthan-server/tests/server/doctor.rs) |
| T-LOCAL-02 | Local tampering with config or env flags | Low | test present: `doctor_warns_group_or_world_writable_config` (crates/manthan-server/tests/server/doctor.rs) |
| T-LOCAL-03 | Another local user poses as the tunnel | Med | test present: `forwarded_header_ignored_without_proxy_secret` (crates/manthan-gateway/src/client_ip.rs) |
| T-EGR-01 | Mail channel leaks tokens / header injection | Med | test present: `log_mailer_writes_owner_only_mail_file` (crates/manthan-auth/src/mail.rs) |
| T-EGR-02 | CAPTCHA verification bypass | Low | test present: `captcha_verifier_fails_closed_on_network_error` (crates/manthan-auth/src/captcha.rs) |
| T-EGR-03 | HTML mail carries injected markup or tracking; test mail used as a relay | Med | test present: `values_are_escaped_and_the_brand_is_used` (crates/manthan-auth/src/emails/tests.rs); `test_mails_are_admin_only_rate_limited_and_checked` (crates/manthan-auth/src/service/tests/email.rs) |
| T-SUP-01 | Developer tooling runs attacker input | Med | test present: `scripts/test-tooling.sh` |
