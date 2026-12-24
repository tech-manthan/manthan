# Threat model (Phase 1 contract)

Scope: Manthan Server as built in Phase 1. That covers the gateway (`manthan-server`), the embedded admin SPA, the managed `llama-server` sidecars, the SQLite/Postgres database and files under `data.dir`, and public exposure through Tailscale Funnel (default) or Cloudflare Tunnel (ADR-0014). The agent/CLI is covered only where it talks to the server (device flow, API keys).

This file is a **contract**. Every threat has an ID (`T-<AREA>-NN`), a mitigation that names the spec, ADR, flag or config key that implements it, and a named test. Phase 1 test code references the ID in a doc comment (`/// Threat: T-AUTH-01`), and 1.J's suite fails if a test listed here does not exist (exit criterion 8: "All threat-model tests pass").

Reviewed against the 0.C drafts on branch `ws/p0-c-specs`, commit `fe94ba5` ("docs(specs): first drafts of Phase 1 contracts"; rechecked at `b5687e6`, which changes no spec): [api.md](api.md), [errors.md](errors.md), [flags.md](flags.md), [config.md](config.md), [db-schema.md](db-schema.md), [streaming.md](streaming.md), and `crates/manthan-db/migrations/0001_init.sql`. `interfaces.md` did not exist yet. Where those specs are silent, the threat says **GAP-NN**, and the [Gaps / decisions needed](#gaps--decisions-needed) section lists the change request.

**Test layers.** *unit* = `#[test]` inside the owning crate. *integration* = crate-level `tests/` using the in-memory fakes from `interfaces.md` (`test-util` feature). *e2e* = workspace `tests/` that spawn `manthan-server` with `MockBackend` and a temp `data.dir` (1.J). *model* = e2e with the tiny CI model and a real `llama-server` (skipped with a message when the file is absent). *doctor* = a `manthan-server doctor` check with its own unit test. *lint* = a CI script check. The owner column is the Phase 1 workstream that writes the test.

## Summary

Severity = likelihood × impact for a Mac on a public `*.ts.net` URL with 2–4 testers. **High**: likely and damaging, must be fixed before exposure is turned on. **Med**: real but bounded, or needs some access first. **Low**: hard to exploit, small impact, or accepted.

| ID | Short name | Sev | Why this severity | Mitigation (where) | Primary test |
|---|---|---|---|---|---|
| T-NET-01 | TLS stripping / plaintext at the edge | Med | Tunnel gives TLS; Cloudflare edge sees plaintext by design | https `public_url`, HSTS (api.md security headers), ADR-0014 | `security_headers_hsts_when_public_url_https` |
| T-NET-02 | Bypass the tunnel via a LAN-reachable listener | High | One wrong `bind` exposes everything on café Wi-Fi | `server.bind` must be loopback with a tunnel (config.md) | `config_rejects_non_loopback_bind_with_tunnel_provider` |
| T-NET-03 | Client-IP spoofing via forwarded headers | High | Breaks every per-IP limit and audit IP | `server.trusted_proxies`, `server.client_ip_header`; GAP-03 | `client_ip_uses_rightmost_untrusted_xff_entry` |
| T-NET-04 | Host-header abuse / DNS rebinding to loopback | Med | Any web page the Mac's browser opens can reach loopback ports | Auth on every route; GAP-05 Host allow-list | `gateway_rejects_unknown_host_header` |
| T-AUTH-01 | Credential stuffing / password brute force | High | Public login form, reused passwords | `auth.login.*` flags, ADR-0008, audit `auth.login.failure` | `auth_login_rate_limited_after_max_failures_per_account` |
| T-AUTH-02 | Lockout DoS against a known account | Med | Attacker can keep a victim locked out | `auth.login.lockout_max` cap; GAP-23 | `auth_login_backoff_capped_at_lockout_max` |
| T-AUTH-03 | Argon2 hashing exhaustion | Med | 19 MiB per hash on a 16 GB Mac | `auth.password.max_concurrent_hashes`, `auth.password.max_length`; GAP-27 | `auth_hashing_bounded_by_semaphore` |
| T-AUTH-04 | Account enumeration via login | Med | Helps targeted stuffing | dummy hash (ADR-0008), one `invalid_credentials` message | `auth_login_unknown_email_runs_dummy_verify` |
| T-AUTH-05 | Enumeration via sign-up, forgot, waitlist | Med | `email_taken` 409 leaked existence (mitigated: GAP-09 option B) | always-202 routes (api.md); sign-up 202 `check_email` behind `auth.signup.hide_existing_accounts`; GAP-09, GAP-10 | `auth_password_forgot_always_202_same_body`, `signup_hidden_same_answer_for_new_and_existing_email` |
| T-AUTH-06 | Email token reuse / replay | High | A reused reset token is account takeover | `email_tokens` single use + TTL flags, reset revokes sessions | `auth_reset_token_single_use` |
| T-AUTH-07 | Tokens leaked through URLs | Med | Reset/verify/invite tokens sit in query strings | `referrer-policy: no-referrer`; GAP-08 | `logs_redact_query_tokens_on_ui_routes` |
| T-AUTH-08 | Distributed password guessing (IPv6 rotation) | High | One IPv6 /64 is 2^64 addresses | `ip_key()` /64, `auth.login.max_failures_per_account_global` → CAPTCHA, breached-password list | `login_ipv6_addresses_in_one_64_share_a_bucket` |
| T-SIGN-01 | Sign-up abuse / Sybil accounts | High | In `open` mode quotas multiply per account | default `invite_only`, CAPTCHA, `auth.signup.per_ip_limit`, verification | `signup_per_ip_limit_returns_429` |
| T-SIGN-02 | Invite code guessing | Low | 155-bit codes, hashed lookup | `invites.code_hash`, one `invite_invalid` code | `invite_code_has_at_least_128_bits` |
| T-SIGN-03 | Invite over-redemption race | Med | Concurrency bug grants extra accounts | atomic `UPDATE invites ... uses_count < max_uses` (db-schema.md) | `invite_concurrent_redemption_respects_max_uses` |
| T-SIGN-04 | Privilege escalation through sign-up / invites | High | Mass assignment or member invite → admin | member invites force role `member`; server ignores body `role` | `member_invite_always_grants_member_role` |
| T-SIGN-05 | Leaked invite: squatting, or instant admin | High | A leaked admin invite would give admin, and a second admin survives a reset | admin invites locked to one email and one use (DB CHECK); unverified users refused on `/admin/*`; alert | `invite_locked_signup_starts_unverified` |
| T-SESS-01 | Access-token theft and replay | Med | Bearer token valid ≤ 15 min | `auth.session.access_ttl`, `sid` revocation set, active-user check | `jwt_rejected_after_session_revoked` |
| T-SESS-02 | JWT forgery / algorithm confusion | High | Forged token = any user, any role | EdDSA only, `iss`/`aud`/`kid` checks (ADR-0007) | `jwt_rejects_alg_none_and_hs256` |
| T-SESS-03 | Refresh-token theft and reuse | High | 90-day credential | rotation + reuse detection (db-schema.md `sessions`) | `refresh_reuse_revokes_family` |
| T-SESS-04 | Stale `role` claim after demotion | Med | Up to 15 min of admin after demotion | GAP-06 (authorise on current DB role) | `demoted_admin_jwt_rejected_on_admin_routes` |
| T-SESS-05 | JWT signing-key theft | High | Key = forge admin tokens | `auth.jwt.key_file` 0600 in 0700 `data.dir`, rotation by `kid` | `jwt_key_file_generated_with_mode_0600` |
| T-SESS-06 | Stolen session mints a long-lived API key | High | A 365-day key would outlive the reset | recent login for key creation, reset revokes keys, email to owner | `api_key_create_requires_recent_auth` |
| T-CSRF-01 | CSRF on cookie routes | Med | Forced logout / refresh from a foreign site | SameSite=Strict + `x-csrf-token` + Origin check (api.md) | `csrf_refresh_rejected_without_matching_header` |
| T-CSRF-02 | Ambient-credential CSRF / login CSRF | Med | Would hit model and admin routes | no cookies on `/v1/*`, `/admin/*`; JSON-only 415; CORS | `v1_and_admin_routes_ignore_cookies` |
| T-CSRF-03 | Refresh race revokes a legitimate family | Low | Two tabs refresh at once → false reuse | SPA single-flight refresh; GAP-29 | `spa_refresh_is_single_flight` |
| T-KEY-01 | API key leakage | High | Keys get pasted into repos, logs, chats | SHA-256 only, shown once, `mk_live_` prefix, expiry, kill switch | `api_key_stored_only_as_sha256` |
| T-KEY-02 | Stolen key escalates privileges | High | Key holder tries to mint keys / reach admin | `api_key_not_allowed`, scopes (api.md) | `api_key_rejected_on_key_invite_and_admin_routes` |
| T-KEY-03 | Revoked key still accepted from a cache | Med | "cacheable briefly" has no bound | GAP-19 | `api_key_revoke_takes_effect_on_next_request` |
| T-KEY-04 | Timing attacks on secret comparison | Low | High-entropy secrets, hashed lookups | `subtle` compare (db-schema.md), hash-then-lookup | `secret_comparisons_use_constant_time_helper` |
| T-DEV-01 | Device-flow phishing | High | Victim approves an attacker's code; an admin victim would hand over the server | no `/admin/*`, keys or invites for device sessions (`auth.device_flow.allow_admin` off), explicit approve with warning, GAP-07 | `device_approve_page_shows_request_details` |
| T-DEV-02 | User-code brute force | Med | 34.6-bit codes | 10 wrong codes / user / 10 min, `auth.device_flow.code_ttl` | `device_approve_rate_limited_after_10_wrong_codes` |
| T-DEV-03 | Device-code replay / polling abuse | Low | Code is 256-bit, single use | `device_codes` status machine, `slow_down` | `device_token_issued_once` |
| T-DOS-01 | Huge bodies and JSON bombs | Med | Cheap for the attacker | `limits.max_request_bytes`, 64 KiB elsewhere, serde depth limit | `body_over_max_request_bytes_returns_413` |
| T-DOS-02 | `max_tokens` / context abuse | Med | Long generations pin slots | plan `max_output_tokens`, `limits.max_output_tokens`, `context_length_exceeded` | `max_tokens_above_cap_returns_400` |
| T-DOS-03 | Many streams / queue flooding | High | 4 slots serve everyone | `concurrent_streams`, `limits.max_concurrent_per_key`, `ops.queue.*`, rpm, tokens/day | `concurrency_limit_returns_429_with_retry_after` |
| T-DOS-04 | Slowloris, slow readers, connection exhaustion | Med | No server timeouts specified yet | GAP-04 | `slow_header_client_closed_after_header_timeout` |
| T-DOS-05 | Pathological JSON Schema / tools | Med | Grammar build is CPU/memory heavy | `limits.max_tools`; GAP-12 | `oversized_response_schema_rejected` |
| T-DOS-06 | Model load thrashing | Med | Alternating on-demand models | `models.memory_budget_mb`, `models.<name>.allowed_plans`; GAP-20 | `on_demand_model_not_evicted_before_min_residency` |
| T-DOS-07 | Abandoned requests holding slots | Med | Slot stays busy after the client left | cancel on disconnect (streaming.md) | `client_disconnect_frees_slot_within_1s` |
| T-DOS-08 | Floods on unauthenticated endpoints | Low | `/readyz`, `/auth/device/code` | `too_many_attempts`; GAP-21 | `device_code_creation_rate_limited_per_ip` |
| T-SSRF-01 | SSRF via `image_url` | High | Would let anyone probe the Mac's LAN | only `data:` URLs (api.md); GAP-13 | `chat_image_url_non_data_scheme_rejected` |
| T-SSRF-02 | SSRF via model/backend URLs | Med | Admin API could point `openai_compat` anywhere | `openai_compat` config-only (api.md ¹) | `admin_create_openai_compat_model_rejected` |
| T-SSRF-03 | Remote `$ref` in JSON Schema | Low | Backend resolves local refs only today | GAP-12 local-only `$ref` | `json_schema_remote_ref_rejected` |
| T-SSRF-04 | Outbound endpoints set at runtime | Low | Only config sets outbound URLs | no URL-typed flags (flags.md) | `no_flag_holds_an_outbound_url` |
| T-PRIV-01 | Prompts or secrets in logs | High | Default logs are kept and shared for debugging | `privacy.log_prompts` off, redaction layer (ADR-0016) | `logs_contain_no_secrets_or_prompts` |
| T-PRIV-02 | Silent prompt logging for a user | Med | Admin can target one user | audit on enable; GAP-16 transparency | `enabling_log_prompts_is_audited` |
| T-PRIV-03 | Prompts in sidecar logs, backend errors, spans | Med | Third-party output bypasses our redaction | no verbose sidecar args, error mapping (ADR-0012) | `backend_error_body_not_forwarded_to_client` |
| T-PRIV-04 | Cross-user prompt-cache leak | Med | `cached_tokens` reveals other users' prefixes | GAP-14 | `cached_tokens_not_reported_across_users` |
| T-PRIV-05 | Trace-level logs dump bodies | Med | `ops.log_level` is a live admin flag | GAP-15 clamp dependency targets | `log_level_override_clamps_dependency_targets` |
| T-UI-01 | Stored XSS in the admin SPA | High | XSS on an admin = full takeover | Svelte escaping, no `{@html}`, CSP (ADR-0013); GAP-11 | `spa_csp_header_exact` |
| T-UI-02 | Clickjacking | Low | CSP `frame-ancestors 'none'` | ADR-0013; GAP-11 | `spa_and_api_forbid_framing` |
| T-UI-03 | Open redirect in SPA navigation | Low | Phishing helper only | relative-path-only redirects | `spa_login_redirect_accepts_only_relative_paths` |
| T-UI-04 | Third-party script / CDN injection | Low | No CDNs allowed | ADR-0013 no CDNs, `script-src 'self'` | `spa_bundle_references_no_external_origins` |
| T-ADM-01 | Broken access control on `/admin/*` | High | One missed check = takeover | `admin` auth on every route (api.md) | `member_gets_403_on_every_admin_route` |
| T-ADM-02 | Admin session → OS code execution | High | `extra_args` can write files / serve dirs | GAP-02 (no args/paths through the API) | `admin_model_extra_args_rejected` |
| T-ADM-03 | Repudiation of admin actions | Med | Shared admin, no trail | audit catalogue (api.md § Audit actions) | `every_admin_mutation_writes_audit_entry` |
| T-ADM-04 | Flag tampering / client-visible leakage | Med | Flags gate security behaviour | admin-only writes, typed values, CV list (flags.md) | `v1_flags_returns_only_client_visible_keys` |
| T-ADM-05 | Last-admin lockout | Low | Recoverable via CLI | `invalid_state_change` (api.md #37) | `cannot_demote_or_delete_last_admin` |
| T-ADM-06 | IDOR on own resources | Med | Users revoking others' keys/invites | 404 on foreign ids (errors.md `not_found`) | `user_cannot_revoke_other_users_api_key` |
| T-EXPO-01 | Public `/metrics` | Med | Reveals load, models, usage | separate loopback listener, admin on main (api.md) | `metrics_on_main_listener_requires_admin` |
| T-EXPO-02 | `/readyz` detail leak | Low | Names a failing check only | minimal body (api.md) | `readyz_unauthenticated_body_has_no_detail` |
| T-EXPO-03 | Public OpenAPI route list | Low | Recon aid only | `api.openapi.public` off | `openapi_requires_jwt_unless_flag_on` |
| T-EXPO-04 | Internal detail in error messages | Med | Paths/SQL help attackers | errors.md message rules | `internal_error_message_is_generic_with_request_id` |
| T-SIDE-01 | Sidecar port reachable from the network | High | Unauthenticated inference + `/slots` | `backends.llama_server.host` loopback, startup error otherwise | `config_rejects_non_loopback_llama_host` |
| T-SIDE-02 | Unauthenticated sidecar on loopback | Med | Local processes / rebinding reach it | GAP-01 per-spawn sidecar API key | `sidecar_rejects_request_without_api_key` |
| T-SIDE-03 | Dangerous `llama-server` arguments or environment | High | `--host`, `--path`, `--tools`, `-hf`, inherited `LLAMA_ARG_*` defeat other controls | GAP-02 deny-list; `env_clear()` + allow-list | `sidecar_args_reject_reserved_flags`, `sidecar_env_is_cleared` |
| T-SIDE-04 | Malicious or tampered model files | Med | GGUF parser bugs run as the service user | `sha256`, `backends.verify_checksums` | `model_load_fails_on_checksum_mismatch` |
| T-SIDE-05 | Path traversal in model loading | High | Admin-supplied paths reach the filesystem | `invalid_model_path`, canonicalise at load (db-schema.md) | `admin_model_path_traversal_rejected` |
| T-SIDE-06 | Malformed sidecar responses | Low | Sidecar is ours, but can crash | parse + map to `backend_error` | `malformed_backend_stream_yields_backend_error` |
| T-SIDE-07 | `llama-server` binary hijack via `PATH` | Low | Needs local write access | absolute `backends.llama_server.binary` recommended | `doctor_warns_relative_llama_server_binary` |
| T-SIDE-08 | Backend control parameters smuggled in requests | High | `n_predict: -1` + `ignore_eos` in two requests froze the sidecar | `extra` never serialized, fixed `FORWARDABLE_PARAMS`, gateway-owned fields (config.md § Backend request body) | `unknown_request_fields_never_reach_the_backend_body` |
| T-SIDE-09 | Internal sidecar endpoints exposed | Med | `/props` shows local paths, build and template | never proxied (api.md § Never proxied) | `sidecar_internal_endpoints_are_not_proxied` |
| T-CAT-01 | Catalog downloader as SSRF / redirect to any host | Med | Admin-triggered outbound fetches follow redirects | https-only config `catalog.hf.base_url`, manual redirects to `catalog.hf.download_hosts` only, admin only, flag off by default | `catalog_redirect_to_unlisted_host_is_refused` |
| T-CAT-02 | Path traversal through repo, file or Ollama names | High | Names come from an admin and from Hugging Face | strict name rules, fixed `hf/…` and `ollama/…` targets, `check_model_path` | `catalog_names_cannot_escape_models_dir` |
| T-CAT-03 | Tampered or swapped model download | Med | CDN or MITM serves other bytes | SHA-256 vs LFS oid at a pinned commit, GGUF magic, partial deleted | `catalog_checksum_mismatch_deletes_file_and_fails_job` |
| T-CAT-04 | Hugging Face token leaks | Med | Token gives access to the operator's HF account | `Secret`, sent only to the `base_url` origin, sensitive header, never logged | `catalog_token_never_logged_or_sent_to_other_hosts` |
| T-CAT-05 | Disk exhaustion through downloads | Med | 16 GB Mac with little disk | `models.catalog.max_download_bytes`, `models.catalog.min_free_disk_mb`, `catalog.max_concurrent_downloads` | `catalog_refuses_download_over_size_or_disk_margin` |
| T-CAT-06 | Ollama store misuse (escape, tampering, writes) | Med | Store is another app's data | read only, validated names, symlinks refused, digest verified, hard link or copy into `models_dir` | `ollama_import_verifies_digest_and_never_writes_store` |
| T-CAT-07 | Licence acceptance repudiated | Low | Model licences differ | `accept_license` required; licence and acceptor in audit and `settings.origin` | `catalog_download_requires_license_acceptance` |
| T-CAT-08 | Two runners on one job (server and CLI) | Med | `serve` and `models install` share the database and `models_dir` | runner lease claimed by conditional update and renewed; resume only after expiry; exclusive lock on partial files; cancel refused once registering | `a_job_has_one_runner_at_a_time`, `an_expired_lease_is_taken_over`, `partial_files_have_one_writer`, `cancel_is_refused_once_registration_started` |
| T-DATA-01 | Weak file permissions on DB and secrets | Med | Other local users can read the DB | `data.dir` 0700, key 0600 (config.md); GAP-17 | `data_dir_and_db_files_are_owner_only` |
| T-DATA-02 | DB theft yields credentials | Med | Backups and Time Machine copy the DB | only hashes stored (db-schema.md § Secrets) | `db_contains_no_plaintext_secrets` |
| T-DATA-03 | Secrets in config, env dumps or git | Med | TOML gets committed and pasted | secrets env/file only, `Secret<String>` (config.md) | `config_rejects_secret_in_toml` |
| T-DATA-04 | Audit log tampering / early deletion | Low | Needs DB write access | append-only, no API to edit, retention flag | `audit_retention_deletes_only_expired_entries` |
| T-DATA-05 | Quota bypass / usage integrity | Med | Free tokens on a shared Mac | in-memory counters re-seeded, cancelled tokens counted | `cancelled_stream_tokens_count_toward_daily_quota` |
| T-DATA-06 | SQL injection | Med | Search params reach SQL | sqlx bind parameters only (db-schema.md) | `admin_user_search_with_sql_metacharacters_is_literal` |
| T-DATA-07 | Bad values or cascades corrupt quota, expiry or history | High | Negative counters raise the quota; cascades erase abuse history | CHECKs, `RESTRICT`, BIGINT counters (0001_init.sql) | `schema_rejects_out_of_range_values` |
| T-LOCAL-01 | Same-user local process reads all state | Med | Any app the user runs is inside the boundary | accepted for Phase 1; dedicated user is GAP-28 | `doctor_reports_service_user_and_file_modes` |
| T-LOCAL-02 | Local tampering with config or env flags | Low | Needs write access to `manthan.toml` | file modes, `doctor` | `doctor_warns_group_or_world_writable_config` |
| T-LOCAL-03 | Another local user poses as the tunnel | Med | Loopback is trusted, so they can forge any client IP | Unix socket 0600 or `server.proxy_secret_file` (config.md) | `forwarded_header_ignored_without_proxy_secret` |
| T-EGR-01 | Mail channel leaks tokens / header injection | Med | `log` mailer prints live reset links | GAP-18, GAP-22 | `log_mailer_writes_owner_only_mail_file` |
| T-EGR-02 | CAPTCHA verification bypass | Low | Off by default | server-side verify, fail closed | `captcha_verifier_fails_closed_on_network_error` |
| T-EGR-03 | HTML mail carries injected markup or tracking; test mail used as a relay | Med | Key names and addresses reach the HTML part; an admin route sends mail to any address | every value escaped, only `http(s)` links, no remote images, fonts or pixels; `POST /admin/email/test` admin only, `email.test.per_hour`, audited `email.test`; logs and answers carry an error class, never the server's words | `values_are_escaped_and_the_brand_is_used`, `test_mails_are_admin_only_rate_limited_and_checked` |
| T-SUP-01 | Developer tooling runs attacker input | Med | Symlinked `.part`, crafted directory names, unpinned tools | checks in `scripts/`, `lefthook.yml`, `justfile`; pinned versions; `deny.toml` build-script list | `scripts/test-tooling.sh` |

**Counts:** 87 threats. High 26, Med 43, Low 18. The Phase 0 red team ([report](../phases/reports/PHASE-0-redteam.md)) added T-AUTH-08, T-SESS-06, T-SIDE-08, T-SIDE-09, T-DATA-07, T-LOCAL-03 and T-SUP-01 and raised T-DEV-01 and T-SIGN-05.

## Assets

| ID | Asset | Where it lives | Why it matters |
|---|---|---|---|
| AS-01 | Passwords | `credentials_password` (Argon2id PHC), request bodies in transit | Account takeover; reuse elsewhere |
| AS-02 | Refresh tokens | `sessions.token_hash`; `manthan_refresh` cookie; CLI keychain | 30–90 day account access |
| AS-03 | Access JWTs | SPA memory, `Authorization` headers | 15 min account access incl. admin |
| AS-04 | API keys (`mk_live_…`) | `api_keys.key_hash`; client machines | Inference spend under a user's quota |
| AS-05 | JWT signing key | `auth.jwt.key_file` (`{data.dir}/jwt-ed25519.pem`) | Forge any token, any role |
| AS-06 | One-time codes: invite, email-verify, reset, device codes | DB hashes; email links; terminals | Sign-up rights, account takeover |
| AS-07 | Prompts and completions | Memory, sidecar KV cache, network; never stored by default | Users' private data |
| AS-08 | Usage and quota data | `usage_events`, in-memory counters | Fairness, abuse tracing |
| AS-09 | Audit log | `audit_log` | Accountability, incident response |
| AS-10 | Model files | `backends.models_dir` (GGUF, mmproj) | Integrity of what runs; parser attack surface |
| AS-11 | Admin access | `role = admin` users, admin sessions | Controls everything above |
| AS-12 | Server availability | 4 slots, ~9 GiB budget on a 16 GB M4 | The whole service |
| AS-13 | Operator secrets | env / `*_file`: DB URL, SMTP password, Turnstile secret, metrics token, upstream keys | Lateral access to other systems |
| AS-14 | Personal data | `users.email`, `display_name`, IPs in `sessions`, `audit_log`, `waitlist` | Privacy |

## Attackers

| ID | Attacker | Starting point | Typical goals |
|---|---|---|---|
| A1 | Anonymous internet user | Knows the `*.ts.net` URL (it is guessable from the tailnet name, and Certificate Transparency logs list it) | Accounts, free inference, DoS, recon |
| A2 | Malicious signed-up user | Valid account (member) and its own API keys | More quota, other users' data, admin |
| A3 | Stolen API key holder | One `mk_live_` key with some scopes | Spend the victim's quota, escalate |
| A4 | Compromised admin session | Admin access JWT via XSS, or a stolen refresh token | Persistence, data, OS access on the Mac |
| A5 | Malicious local process | Code running on the Mac: same macOS user (any app/npm script) or another local user; also a web page in the Mac's browser hitting loopback | Read the DB/keys, use the sidecar, tamper with config |
| A6 | Supply-chain source | A model file download, an npm package, a `llama-server` build | Code execution inside the boundary |

## Trust boundaries and data flow

![threat-model diagram 1](img/threat-model-1.png)

<details><summary>Mermaid source</summary>

```mermaid
flowchart LR
    subgraph Z0["Internet - untrusted"]
        U["Users<br/>browser SPA, OpenAI SDKs, CLI"]
        ATK["Attackers A1 A2 A3 A4"]
    end
    subgraph Z1["Tunnel provider edge"]
        TS["Tailscale Funnel relay<br/>TLS passes through to the Mac"]
        CF["Cloudflare edge<br/>TLS ends at Cloudflare"]
    end
    subgraph MAC["MacBook - service user account"]
        TD["tailscaled or cloudflared<br/>TLS termination for Funnel"]
        subgraph GWZ["Gateway process manthan-server"]
            GW["Main listener<br/>server.bind loopback"]
            ML["Metrics listener<br/>telemetry.metrics.bind loopback"]
        end
        subgraph SCZ["Sidecars"]
            LS["llama-server per model<br/>127.0.0.1 random port"]
        end
        subgraph DISK["Disk"]
            DB[("Database<br/>data.dir")]
            KEYF["JWT key file 0600"]
            MF["models_dir GGUF files"]
            LOG["Logs and sidecar logs"]
            CFG["manthan.toml and env"]
        end
        LP["Local processes A5<br/>and the Mac's own browser"]
    end
    subgraph EXT["Outbound services"]
        SMTP["SMTP relay"]
        TURN["Turnstile verify"]
        OTLP["OTLP collector"]
    end
    U -->|"HTTPS"| TS
    U -->|"HTTPS"| CF
    ATK -.->|"HTTPS"| TS
    TS -->|"TB1"| TD
    CF -->|"TB1"| TD
    TD -->|"TB2 HTTP on loopback plus forwarded client IP"| GW
    GW -->|"TB3 HTTP plus sidecar key"| LS
    GW -->|"TB4"| DB
    GW -->|"TB4"| KEYF
    GW -->|"TB4"| LOG
    LS -->|"TB4 read"| MF
    CFG -->|"TB4 read at start"| GW
    GW -->|"TB6"| SMTP
    GW -->|"TB6"| TURN
    GW -->|"TB6"| OTLP
    LP -.->|"TB5"| GW
    LP -.->|"TB5"| LS
    LP -.->|"TB5"| ML
    LP -.->|"TB5"| DB
```

</details>

| Boundary | Crossing | Trust change |
|---|---|---|
| **TB1** Internet → tunnel → tunnel agent | HTTPS from anywhere | Untrusted → still untrusted. TLS is real; the client is not. With Funnel, TLS ends in `tailscaled` on the Mac; with Cloudflare, TLS ends at Cloudflare's edge and Cloudflare sees plaintext |
| **TB2** Tunnel agent → gateway | Plain HTTP on loopback to `server.bind`, with a forwarded client-IP header | Every request is untrusted until auth. The header is trusted only from `server.trusted_proxies` |
| **TB3** Gateway → `llama-server` | HTTP to `127.0.0.1:<port>` | The gateway is the only intended client. Requests carry already-authorised user content |
| **TB4** Gateway / sidecar → disk | DB, key file, logs, model files, config | Disk is trusted for integrity only as far as file modes protect it |
| **TB5** Other local processes → loopback ports and files | Any process on the Mac; a browser on the Mac via DNS rebinding | Same-uid processes are inside the boundary (accepted, T-LOCAL-01); other uids are not |
| **TB6** Gateway → outbound services | SMTP, Turnstile siteverify, OTLP | Destinations come only from config, never from requests |

The browser running the SPA is an extra zone inside TB2: it holds the access token in memory, so XSS (T-UI-01) is the main way into AS-03 and AS-11.

## STRIDE by boundary

Each table lists the threat IDs that apply to that boundary under each STRIDE letter. Details follow in [Threat details](#threat-details).

**TB1 Internet → tunnel**

| S | T | R | I | D | E |
|---|---|---|---|---|---|
| T-NET-03 | T-NET-01 | — | T-NET-01 | T-DOS-04 | T-NET-02 |

**TB2 Tunnel → gateway (public HTTP surface, SPA)**

| S | T | R | I | D | E |
|---|---|---|---|---|---|
| T-AUTH-01, T-AUTH-06, T-AUTH-08, T-SIGN-01, T-SIGN-02, T-SIGN-05, T-SESS-01, T-SESS-02, T-SESS-03, T-KEY-01, T-DEV-01, T-DEV-02, T-DEV-03, T-NET-04 | T-CSRF-01, T-CSRF-02, T-SIGN-03, T-ADM-04, T-UI-02 | T-ADM-03 | T-AUTH-04, T-AUTH-05, T-AUTH-07, T-KEY-04, T-EXPO-01..04, T-PRIV-01, T-PRIV-02, T-PRIV-04, T-ADM-06 | T-AUTH-02, T-AUTH-03, T-DOS-01..08, T-CSRF-03, T-ADM-05 | T-SIGN-04, T-SIGN-05, T-DEV-01, T-SESS-04, T-SESS-06, T-KEY-02, T-KEY-03, T-UI-01, T-UI-03, T-UI-04, T-ADM-01, T-ADM-02, T-SSRF-01..04 |

**TB3 Gateway → sidecar**

| S | T | R | I | D | E |
|---|---|---|---|---|---|
| T-SIDE-02 | T-SIDE-06 | — | T-SIDE-01, T-SIDE-09, T-PRIV-03 | T-SIDE-02, T-SIDE-08, T-DOS-07 | T-SIDE-03, T-SIDE-05, T-SIDE-08 |

**TB4 Gateway/sidecar → disk**

| S | T | R | I | D | E |
|---|---|---|---|---|---|
| T-SESS-05 | T-SIDE-04, T-DATA-05, T-DATA-06, T-DATA-07 | T-DATA-04, T-DATA-07 | T-DATA-01, T-DATA-02, T-DATA-03, T-PRIV-05 | — | T-SIDE-07 |

**TB5 Local processes → loopback and files**

| S | T | R | I | D | E |
|---|---|---|---|---|---|
| T-NET-04, T-SIDE-02, T-LOCAL-03 | T-LOCAL-02, T-SUP-01 | — | T-LOCAL-01, T-EXPO-01 | T-SIDE-02 | T-LOCAL-01 |

**TB6 Gateway → outbound**

| S | T | R | I | D | E |
|---|---|---|---|---|---|
| T-EGR-02 | T-EGR-01, T-EGR-03 | — | T-EGR-01, T-EGR-03, T-SSRF-04 | — | — |

---

## Threat details

Format: **STRIDE** letters · **Attacker** · **Severity**, then the threat, the mitigation (with the implementing spec item), and the test(s). For each test: layer and owner, setup, action, expected result.

### TB1 / network edge

#### T-NET-01 TLS stripping, plaintext at the edge
- **STRIDE** T, I · **Attacker** A1 on-path · **Sev** Med
- **Threat:** a client reaches the server over plain HTTP, or a proxy sees traffic in clear. With Cloudflare Tunnel, Cloudflare terminates TLS and can read prompts (AS-07); with Funnel, TLS ends on the Mac.
- **Mitigation:** `exposure.public_url` must be `https` for any tunnel provider (`doctor` error otherwise, config.md); `strict-transport-security` is sent when `public_url` is https (api.md § Security headers); cookies are `Secure` unless `public_url` is `http` on a loopback host (config.md; a non-loopback `http` `public_url` is refused at startup). Cloudflare plaintext visibility is an accepted, documented property of `cloudflare-tunnel` (ADR-0014); `docs/ops/hosting.md` (1.I; with `macos.md`, `linux.md`, `windows.md`) says so.
- **Tests:**
  - `security_headers_hsts_when_public_url_https` (integration, 1.F). Setup: config `public_url = "https://example.test"`. Action: `GET /healthz`. Expect: `strict-transport-security` present with `max-age` ≥ 31536000; absent when `public_url` is `http://127.0.0.1:…`.
  - `doctor_rejects_http_public_url_with_tunnel_provider` (doctor, 1.I). Setup: `provider = "tailscale-funnel"`, `public_url = "http://…"`. Expect: `manthan-server doctor` exits non-zero naming `exposure.public_url` (the config loader refuses it before any check runs).

#### T-NET-02 Bypassing the tunnel through a LAN-reachable listener
- **STRIDE** E, S · **Attacker** A1 on the same network · **Sev** High
- **Threat:** `server.bind = "0.0.0.0:…"` while a tunnel is configured makes the gateway reachable from the local network without TLS, and makes `trusted_proxies` reasoning wrong.
- **Mitigation:** config.md `server.bind`: must be loopback when `exposure.provider` is a tunnel (startup error). `reverse-proxy` may bind elsewhere, but then `server.trusted_proxies` must list the proxy.
- **Test:** `config_rejects_non_loopback_bind_with_tunnel_provider` (unit, 1.A). Setup: `provider = "tailscale-funnel"`, `server.bind = "0.0.0.0:8080"` (test value). Action: load config. Expect: validation error naming `server.bind`. Same for `cloudflare-tunnel` and `[::]`; `127.0.0.1` and `::1` pass.

#### T-NET-03 Client-IP spoofing through forwarded headers
- **STRIDE** S · **Attacker** A1, A5 · **Sev** High
- **Threat:** per-IP limits (`auth.login.max_failures_per_ip`, `auth.signup.per_ip_limit`, device-code limits) and audit IPs depend on the client IP. If the gateway believes an attacker-supplied `X-Forwarded-For`, the attacker rotates IPs freely. If the tunnel sends no client IP at all, every request looks like `127.0.0.1` and one attacker exhausts the per-IP budget for everybody. A local process (A5) connecting from loopback is a "trusted proxy" by default and can set any IP.
- **Mitigation:** config.md `server.trusted_proxies` and `server.client_ip_header` (rightmost untrusted XFF entry; `cf-connecting-ip` for Cloudflare). **GAP-03:** the spec must say, per provider, which header carries the real client IP and whether the tunnel overwrites or appends a client-supplied one (to be verified against the installed `tailscaled`/`cloudflared` in 1.I), what happens when a trusted peer sends no header, and `doctor` must check it end to end.
- **Tests:**
  - `client_ip_ignores_xff_from_untrusted_peer` (unit, 1.F). Setup: peer `203.0.113.9`, header `X-Forwarded-For: 1.2.3.4`. Expect: client IP = `203.0.113.9`.
  - `client_ip_uses_rightmost_untrusted_xff_entry` (unit, 1.F). Setup: peer `127.0.0.1`, `X-Forwarded-For: 6.6.6.6, 198.51.100.7`. Expect: `198.51.100.7`.
  - `client_ip_cf_connecting_ip_only_when_configured` (unit, 1.F). Setup: `client_ip_header = "x-forwarded-for"` and a request carrying `cf-connecting-ip: 6.6.6.6`. Expect: `cf-connecting-ip` ignored.
  - `trust_loopback_proxy_believes_loopback_without_the_secret` (unit, 1.F) and `tunnel_on_tcp_needs_a_proxy_secret_or_trust_loopback_proxy` (config, 1.F). Request 77: neither tunnel client can send `x-manthan-proxy-secret`, so a TCP bind with a tunnel provider refuses to start unless `server.trust_loopback_proxy = true`. With it, a loopback peer's forwarding header is believed without the secret, which re-opens A5 (**accepted risk**, single-user hosts only: any local process can set its client IP and so dodge per-IP limits or put a false IP into the audit log; it gains no credentials). Startup logs a warning; `doctor` warns too (1.I). The Unix socket stays the recommended bind; Windows and a Tailscale without `unix:` targets need the setting.
  - `doctor_reports_who_may_set_the_client_ip` (doctor, 1.I; request 90). Expect: the `config` check prints which header carries the client IP and from whom it is believed (Unix socket, proxy secret, or any loopback peer), and warns when `server.trust_loopback_proxy` lets any local process set it. The end-to-end check through `public_url` (the client IP the server saw is not loopback) needs an endpoint that echoes it and stays open under GAP-03.

#### T-NET-04 Host-header abuse and DNS rebinding against loopback listeners
- **STRIDE** S, I · **Attacker** A5 (a web page in the Mac's browser) · **Sev** Med
- **Threat:** a page on `evil.example` rebinds its name to `127.0.0.1` and talks to the gateway, the metrics listener or a sidecar as "same origin". It has no Manthan credentials, so the gateway itself is safe as long as every route authenticates, but unauthenticated loopback services (sidecars, an untokened metrics listener) are exposed. A wrong `Host` could also leak into generated links if any code used it.
- **Mitigation:** all URLs derive from `exposure.public_url`, never from `Host` (config.md § Derived values). Sidecar auth (GAP-01, T-SIDE-02). **GAP-05:** the main listener rejects requests whose `Host` is not the host of `public_url`, a loopback name/address, or a host in `exposure.extra_origins` (421 or 400 `invalid_body`).
- **Test:** `gateway_rejects_unknown_host_header` (integration, 1.F). Setup: `public_url = "https://manthan.test"`. Action: `GET /v1/models` with `Host: evil.example`. Expect: 421/400 before auth; `Host: manthan.test` and `Host: 127.0.0.1:<port>` accepted.

### TB2 / login, passwords, email tokens

#### T-AUTH-01 Credential stuffing and password brute force
- **STRIDE** S · **Attacker** A1 · **Sev** High
- **Threat:** automated logins with leaked email/password pairs or guessed passwords.
- **Mitigation:** flags `auth.login.max_failures_per_account` (5), `auth.login.lockout_base` (30 s, doubling), `auth.login.lockout_max` (15 m), `auth.login.max_failures_per_ip` (20 / `auth.login.ip_window` 15 m) → 429 `too_many_attempts` with `Retry-After` (errors.md); Argon2id cost (ADR-0008); audit `auth.login.failure` (api.md). Depends on correct client IPs (T-NET-03).
- **Tests:**
  - `auth_login_rate_limited_after_max_failures_per_account` (integration, 1.C). Setup: user `a@x.test`, fake `Clock`, flags at defaults. Action: 5 wrong passwords, then a 6th attempt with the **correct** password inside the backoff. Expect: 6th → 429 `too_many_attempts`, `Retry-After` = 30; after advancing the clock 30 s the correct password succeeds; the next failure series backs off 60 s.
  - `auth_login_rate_limited_per_ip` (integration, 1.C). Action: 20 failures from one IP spread over 20 different emails. Expect: 21st → 429; a different IP still gets 401.
  - `auth_login_failures_are_audited` (integration, 1.G). Expect: `auth.login.failure` rows; `details.email` null for unknown addresses (api.md § Audit actions).

#### T-AUTH-02 Lockout denial of service
- **STRIDE** D · **Attacker** A1 · **Sev** Med
- **Threat:** an attacker who knows a victim's email keeps the per-account backoff active forever.
- **Mitigation:** backoff is capped at `auth.login.lockout_max` and is never a permanent lock; admins can still reset. **GAP-23:** specify that during backoff the server answers 429 **without** running Argon2 (no CPU cost), whether the per-account counter is keyed by account only or by (account, IP), and that a successful login resets it. Recommendation: per-account backoff applies only to IPs that produced failures; a fresh IP gets one attempt per `lockout_base`.
- **Test:** `auth_login_backoff_capped_at_lockout_max` (integration, 1.C). Setup: fake clock. Action: 50 failures. Expect: `Retry-After` never exceeds 900; no hash computed while in backoff (counting fake hasher).

#### T-AUTH-03 Argon2 hashing exhaustion
- **STRIDE** D · **Attacker** A1 · **Sev** Med
- **Threat:** floods of login/sign-up requests each cost ~19 MiB and tens of ms; 128-char limit aside, unbounded concurrency would exhaust memory on the 16 GB Mac and starve inference.
- **Mitigation:** `auth.password.max_concurrent_hashes` semaphore (config.md, ADR-0008), `auth.password.max_length` checked before hashing (flags.md), per-IP limits. **GAP-27:** bound the wait for the semaphore (e.g. config `auth.password.hash_queue_timeout`, default 5 s → 503 `not_ready` or 429 `too_many_attempts` with `Retry-After`) so queued requests cannot pile up without limit.
- **Tests:**
  - `auth_hashing_bounded_by_semaphore` (unit, 1.C). Setup: `max_concurrent_hashes = 2`, a hasher fake that records concurrency. Action: 20 parallel verifies. Expect: max observed concurrency = 2.
  - `auth_login_rejects_password_over_max_length_before_hashing` (integration, 1.C). Action: login with a 10 000-char password. Expect: 401 `invalid_credentials` (login) / 400 `password_policy` (sign-up); hasher call count 0.

#### T-AUTH-04 Account enumeration through login
- **STRIDE** I · **Attacker** A1 · **Sev** Med
- **Mitigation:** unknown email → verify against a dummy hash (ADR-0008, api.md `/auth/login`); one message "Invalid email or password." for every 401 `invalid_credentials` (errors.md); a disabled account answers the same `invalid_credentials` even for the correct password (R4-7).
- **Tests:**
  - `auth_login_unknown_email_runs_dummy_verify` (integration, 1.C). Setup: counting hasher fake. Action: login with an unknown email and with a known email + wrong password. Expect: exactly one verify each; status, headers (minus `x-request-id`) and body byte-identical.
  - `auth_login_disabled_account_is_indistinguishable` (integration, 1.C). Expect: disabled user with the wrong **and** the right password → the same 401 `invalid_credentials`; the audit entry for the right one has `reason: disabled`.

#### T-AUTH-05 Enumeration via sign-up, password-forgot, waitlist and their timing
- **STRIDE** I · **Attacker** A1 · **Sev** Med
- **Threat:** `/auth/signup` returns 409 `email_taken` (errors.md), which tells anyone whether an address has an account. `/auth/password/forgot` returns 202 always, but if the email is sent inline, the response is slower when the account exists.
- **Mitigation:** forgot and waitlist always 202 with the same body (api.md). Sign-up attempts count against `auth.signup.per_ip_limit` (5/h), which bounds bulk probing. **GAP-09: mitigated** (user chose option B 2026-12-24, request 10): with flag `auth.signup.hide_existing_accounts` (default on) sign-up answers 202 `{"status":"check_email"}` for a new and a taken address alike, with no session, after the same password hashing; the owner of a taken address gets a "Someone tried to sign up with this address" mail (links to the sign-in and forgot-password pages from `public_url`, no token, at most 3 per address per 24 h), and the account is not touched. Two side channels are closed with it: (1) a self sign-up cannot log in until it verifies its address (login answers the same 401 `invalid_credentials` as a wrong password), since otherwise signing up and then logging in with the chosen password would tell whether the address was free; (2) with an invite, a taken address spends one use of the invite like a real sign-up, so the invite's use count does not tell either. The flag off restores 201 and 409 `email_taken` (accepted risk, rate-limited). **GAP-10:** state that all mail is enqueued and sent off the request path, so response time does not depend on account existence.
- **Residual risk:** an admin can still see from the audit log (`user.signup_existing`) and the invite list what happened; this is intended. Timing is matched by the same hashing and by mail off the request path, not by padding: the database writes differ (a new account is a user row and an email token, a taken one an audit row), which is far below the noise of the argon2 hash over the network. A self sign-up that has lost its verification mail recovers through "Forgot password" (a reset marks the address verified).
- **Tests:**
  - `auth_password_forgot_always_202_same_body` (integration, 1.C). Action: forgot for existing, unknown, and disabled emails. Expect: 202 `{}` each, identical bodies; mailer fake received exactly one message (for the active account).
  - `auth_password_forgot_does_not_wait_for_mailer` (integration, 1.C). Setup: mailer fake that sleeps 2 s. Expect: response in < 500 ms for an existing account.
  - `auth_waitlist_always_202_for_existing_account` (integration, 1.C). Expect: 202 `{"status":"waitlisted"}` for an existing user's email and for an email with a pending entry; no second row.
  - `signup_email_taken_counts_against_per_ip_limit` (integration, 1.C). Expect: the 6th probe within the window → 429.
  - `signup_hidden_same_answer_for_new_and_existing_email` (integration, request 10). Expect: a taken and a new address both get `CheckEmail` after exactly one hash each; no session; one verification mail, for the new address.
  - `signup_hidden_notifies_existing_owner` (integration, request 10). Setup: mailer fake that sleeps 2 s. Expect: answer in < 500 ms; one notice to the owner with the sign-in and forgot-password links from `public_url` and no token.
  - `signup_hidden_leaves_existing_account_unchanged` (integration, request 10). Expect: user row and password hash unchanged; the attacker's password does not log in; one audit entry `user.signup_existing` without the password, no `user.signup`.
  - `signup_hidden_notices_are_rate_limited_per_address` (integration, request 10). Expect: 6 attempts from 6 IPs → 6 identical answers, 3 notices; one more after 24 h.
  - `signup_hidden_invite_for_existing_email` (integration, request 10). Expect: an unlocked and an email-locked single-use invite for a taken address are spent (use count 1, no redemption), and the next sign-up with them gets `invite_invalid`, as after a real sign-up.
  - `signup_hidden_login_waits_for_verification` (integration, request 10). Expect: before verification, login with the right password answers exactly as with a wrong one (audit reason says why); after it, login works; accounts made by an admin or the CLI are not affected.
  - `signup_hide_off_restores_email_taken` (integration, request 10). Expect: flag off → 409 `email_taken` with `param: email`, and 201 with a session for a new address.
  - `signup_hides_existing_accounts` (e2e, request 10). Expect: over HTTP, status, header names and body are the same for a new and a taken address, no cookies; the notice and verification mails are in the log mailer; the audit entry has no password.

#### T-AUTH-06 Email token reuse and replay (verify / reset)
- **STRIDE** S, E · **Attacker** A1 with access to an old email, A5 · **Sev** High
- **Mitigation:** `email_tokens`: 256-bit, stored as SHA-256, `purpose`-bound, single use (`used_at`), expiring (`auth.email_verification.token_ttl` 24 h, `auth.password.reset_token_ttl` 1 h), and issuing a new token marks older unused ones of the same purpose used (db-schema.md). Reset revokes **all** sessions (`revoked_reason = password_changed`, api.md). One error code `invalid_token` (errors.md).
- **Tests:**
  - `auth_reset_token_single_use` (integration, 1.C). Action: reset with token T, then again with T. Expect: 200, then 400 `invalid_token`.
  - `auth_reset_token_expires_after_ttl` (integration, 1.C). Setup: fake clock +61 min. Expect: 400 `invalid_token`.
  - `auth_new_reset_token_invalidates_older` (integration, 1.C). Action: request twice (T1, T2), use T1. Expect: 400; T2 works.
  - `auth_verify_token_cannot_reset_password` (integration, 1.C). Action: a `verify_email` token on `/auth/password/reset`. Expect: 400 `invalid_token`.
  - `auth_password_reset_revokes_all_sessions` (e2e, 1.J). Setup: two logged-in sessions. Action: reset. Expect: both refresh tokens → 401 `invalid_refresh_token`; existing access JWTs → 401 `invalid_access_token` (session revoked).

#### T-AUTH-07 Tokens leaked through URLs
- **STRIDE** I · **Attacker** A5, anyone with log or browser-history access · **Sev** Med
- **Threat:** email links put secrets in query strings (`/ui/reset-password?token=…`, `/ui/verify-email?token=…`, `/ui/signup?invite=mki_…`, `/ui/device?user_code=…`, config.md § Derived values). Loading the SPA sends that URL to the server, where an access-log/trace layer may record it; it also stays in browser history.
- **Mitigation:** `referrer-policy: no-referrer` (api.md), single-use short-lived tokens (T-AUTH-06). **GAP-08:** (a) the HTTP trace layer logs only the path, never the query string, on every route; (b) preferably email links carry secrets in the fragment (`#token=…`), which browsers never send to the server.
- **Test:** `logs_redact_query_tokens_on_ui_routes` (e2e, 1.G). Setup: capture logs at `debug`. Action: `GET /ui/reset-password?token=SENTINEL_RESET_TOKEN` and `GET /ui/signup?invite=mki_SENTINEL`. Expect: neither sentinel appears in captured logs or spans.

#### T-AUTH-08 Distributed password guessing
- **STRIDE** S · **Attacker** A1 · **Sev** High
- **Threat:** per-IP and per-(account, IP) limits reset with every new address, and one IPv6 customer has at least a /64 (R4-4).
- **Mitigation:** flags.md § Login throttling: IP key /32 or /64; `auth.login.max_failures_per_account_global` then needs a CAPTCHA, never a lockout; `auth.password.breached_check`.
- **Tests (integration, 1.C):** `login_ipv6_addresses_in_one_64_share_a_bucket` (20 failures from 20 addresses of one /64 → the 21st gets 429; another /64 does not); `login_global_failures_require_captcha` (50 failures from 50 /64s → correct password without token 400 `captcha_failed`, with token 200; same answers for an unknown email); `login_global_limit_without_captcha_keeps_known_ips_working`; `breached_password_rejected`.

### TB2 / sign-up and invites

#### T-SIGN-01 Sign-up abuse and Sybil accounts
- **STRIDE** S, D · **Attacker** A1 · **Sev** High (in `open` mode; Low in the default `invite_only`)
- **Threat:** scripted sign-ups to multiply free quota, fill the queue, or send verification mail to victims.
- **Mitigation:** `auth.signup.mode` default `invite_only`; `auth.signup.captcha` (Turnstile); `auth.signup.per_ip_limit` / `per_ip_window`; `auth.signup.email_domains_allow` / `_deny`; `auth.email_verification.required` blocks model calls and key creation for unverified users (`email_not_verified`); `plans.open_signup = free` (lowest quota); `approval` mode as a middle ground (api.md `/auth/signup`).
- **Tests:**
  - `signup_mode_invite_only_rejects_without_invite` (integration, 1.C). Expect: 403 `signup_closed`.
  - `signup_mode_closed_rejects_valid_invite` (integration, 1.C). Expect: 403 `signup_closed` even with a valid code.
  - `signup_per_ip_limit_returns_429` (integration, 1.C). Setup: `per_ip_limit = 5`. Action: 6 sign-ups (mixed sign-up and waitlist) from one IP. Expect: 6th → 429 `too_many_attempts` with `Retry-After`.
  - `signup_domain_deny_list_enforced` (integration, 1.C). Setup: deny `mailinator.test`. Expect: 403 `email_domain_not_allowed`, also with a valid invite.
  - `signup_captcha_required_when_enabled` (integration, 1.C). Setup: `captcha = turnstile`, fake verifier. Expect: missing/rejected token → 400 `captcha_failed`.
  - `signup_unverified_user_cannot_call_models` (e2e, 1.J). Expect: `POST /v1/chat/completions` and `POST /v1/me/api-keys` → 403 `email_not_verified`.

#### T-SIGN-02 Invite code guessing and enumeration
- **STRIDE** S, I · **Attacker** A1 · **Sev** Low
- **Mitigation:** `mki_` + 26 base62 chars (~155 bits, ≥ 128 required), stored as SHA-256 and looked up by hash (db-schema.md); one code `invite_invalid` for unknown/expired/used-up/revoked/email-mismatch (errors.md). **Decision on errors.md's "message says which":** the message may name the reason (expired, used up, revoked, wrong email) because only someone who already holds a real code can see it; for an *unknown* code the message is the generic "This invite link is not valid." Guessing attempts count against `auth.signup.per_ip_limit`.
- **Tests:**
  - `invite_code_has_at_least_128_bits` (unit, 1.C). Action: generate 10 000 codes. Expect: format `^mki_[0-9A-Za-z]{26}$`, no duplicates, generator uses `OsRng`/`ThreadRng` (`CryptoRng` bound).
  - `invite_invalid_same_code_for_unknown_and_revoked` (integration, 1.C). Expect: both 403 `invite_invalid`; the unknown code's message is the generic text.

#### T-SIGN-03 Invite over-redemption race
- **STRIDE** T · **Attacker** A2 sharing one code with friends · **Sev** Med
- **Mitigation:** one atomic `UPDATE invites SET uses_count = uses_count + 1 WHERE … AND uses_count < max_uses` in the same transaction as the user insert; `CHECK (uses_count <= max_uses)` (db-schema.md).
- **Test:** `invite_concurrent_redemption_respects_max_uses` (integration, 1.B, SQLite and Postgres). Setup: invite `max_uses = 1`. Action: 20 concurrent sign-ups with different emails. Expect: exactly one user created, 19 × 403 `invite_invalid`, `uses_count = 1`, one `invite_redemptions` row.

#### T-SIGN-04 Privilege escalation through sign-up or invites
- **STRIDE** E · **Attacker** A1, A2 · **Sev** High
- **Threat:** sending `role`/`plan` in the sign-up body; a member creating an admin invite; using an invite after its creator was demoted.
- **Mitigation:** sign-up takes role and plan only from the invite or `plans.open_signup` (api.md `/auth/signup`); member invites always grant role `member` and plan `plans.invited`, `auth.invites.who_can_invite`, `auth.invites.max_per_user` (api.md `/v1/me/invites`); admin invites need `admin`.
- **Tests:**
  - `signup_ignores_role_and_plan_fields` (integration, 1.C). Action: open-mode sign-up with `"role":"admin","plan":"admin"`. Expect: user is `member` on `plans.open_signup`.
  - `member_invite_always_grants_member_role` (integration, 1.C). Setup: `who_can_invite = members`. Action: member POSTs `/v1/me/invites` with `"role":"admin","plan":"admin"`. Expect: invite role `member`, plan = `plans.invited` (or 400 `invalid_body` for the unknown fields, whichever 0.C fixes; never admin).
  - `member_invites_disabled_by_default` (integration, 1.C). Expect: 403 `invites_disabled` with `who_can_invite = admins`.

#### T-SIGN-05 Leaked invite: email squatting or instant admin
- **STRIDE** S, E · **Attacker** A1 holding a leaked invite · **Sev** High
- **Threat:** a leaked admin invite made the finder an admin at once, without a verified email, and a second admin they create survives the real owner's reset (R4-3).
- **Mitigation for admin invites:** `email_lock` and `max_uses = 1` are required (api.md, DB CHECK); unverified users get 403 `email_not_verified` on `/admin/*` and `/v1/me/invites`; `user.admin_created` alerts the other admins.
- **Tests (integration, 1.C):** `admin_invite_requires_email_lock_and_single_use`, `unverified_admin_rejected_on_admin_routes`, `admin_created_is_audited_and_mailed`
- **Mitigation:** `email_lock` must match (`invite_invalid` otherwise); the account starts `email_verified = false`, so it cannot use models until the mailbox owner verifies; the real owner can take it back with `/auth/password/forgot` (reset revokes all sessions).
- **Tests:** `invite_email_lock_mismatch_rejected` (integration, 1.C; expect 403 `invite_invalid`) and `invite_locked_signup_starts_unverified` (integration, 1.C; expect `email_verified: false` in the token response).

### TB2 / sessions and tokens

#### T-SESS-01 Access-token theft and replay
- **STRIDE** S · **Attacker** A4, A5 · **Sev** Med
- **Mitigation:** 15-minute `auth.session.access_ttl` (capped, flags.md); the SPA keeps the token in memory only (api.md § Browser sessions); every request checks the user is `active` and not deleted, and the `sid` against the revocation set (api.md § Authentication); `Authorization` is redacted in logs (ADR-0016).
- **Tests:**
  - `jwt_rejected_after_session_revoked` (integration, 1.C). Action: logout (or admin `revoke-sessions`), then reuse the old access JWT. Expect: 401 `invalid_access_token` immediately, not after expiry.
  - `jwt_rejected_for_disabled_user` (e2e, 1.J). Action: admin disables user, user calls `/v1/models` with a live JWT. Expect: 401/403 at once.

#### T-SESS-02 JWT forgery and algorithm confusion
- **STRIDE** S, E · **Attacker** A1 · **Sev** High
- **Mitigation:** ADR-0007: only `alg = EdDSA`; `none` and HS*/RS* rejected; `iss` = `public_url`, `aud` = `auth.jwt.audience`; `exp` with `auth.jwt.leeway`; `kid` must match a loaded key (`auth.jwt.key_file`, `auth.jwt.previous_key_files`) by map lookup, never used as a path.
- **Tests (unit, 1.C):**
  - `jwt_rejects_alg_none_and_hs256`. Action: tokens with `alg: none` and with HS256 keyed by the Ed25519 public key bytes. Expect: both → `invalid_access_token`.
  - `jwt_rejects_wrong_iss_or_aud`. Expect: `invalid_access_token`.
  - `jwt_rejects_unknown_kid`. Setup: `kid: "../../etc/passwd"`. Expect: `invalid_access_token`, no file access (fake fs).
  - `jwt_expired_returns_access_token_expired`. Setup: fake clock past `exp` + leeway. Expect: 401 `access_token_expired`.
  - `jwt_previous_key_still_verifies_during_rotation`. Expect: token signed with a previous key verifies; a token signed with a removed key fails.

#### T-SESS-03 Refresh-token theft and reuse
- **STRIDE** S · **Attacker** A4, A5 · **Sev** High
- **Mitigation:** opaque 256-bit tokens, SHA-256 at rest, rotated on every use; reuse of a rotated token revokes the whole family (`revoked_reason = reuse_detected`) and audits `auth.refresh.reuse_detected`; idle (`auth.session.refresh_idle_ttl`) and absolute (`auth.session.refresh_max_lifetime`) lifetimes (db-schema.md § sessions, ADR-0007). Cookie is `HttpOnly; Secure; SameSite=Strict; Path=/auth`; `Secure` is dropped only when `public_url` is `http` on a loopback host, and a non-loopback `http` `public_url` is refused at startup (config.md § Derived values).
- **Tests:**
  - `refresh_reuse_revokes_family` (integration, 1.C). Action: refresh R1 → R2; 11 s later refresh R1 again. Expect: 401 `invalid_refresh_token`; R2 now also 401; access JWTs of the family rejected; one `auth.refresh.reuse_detected` audit row.
  - `refresh_replay_returns_same_successor` (integration, 1.C; R4-6). Action: R1 → R2, then R1 again within 10 s from the same client. Expect: exactly R2 again, one child row. `refresh_replay_refused_for_other_client_or_used_successor`: another user agent or IP key, R2 already used, or after 10 s → family revoked.
  - `refresh_expired_after_idle_ttl` (integration, 1.C). Setup: fake clock + 30 d + 1 s. Expect: 401.
  - `refresh_family_max_lifetime_enforced` (integration, 1.C). Action: refresh every day for 91 days. Expect: rejected after day 90.
  - `refresh_cookie_attributes` (integration, 1.F). Expect: `Set-Cookie` has `HttpOnly`, `Secure`, `SameSite=Strict`, `Path=/auth`, no `Domain`, for an `https` `public_url`; without `Secure` only for `http://127.0.0.1:<port>`; startup fails for `http://example.test`.

#### T-SESS-04 Stale `role` claim after demotion
- **STRIDE** E · **Attacker** A4 (a demoted or disabled admin) · **Sev** Med
- **Threat:** the access JWT carries `role`. If `/admin/*` trusts the claim, a demoted admin keeps admin rights for up to 15 minutes.
- **Mitigation:** **GAP-06:** api.md must state that authorization uses the user's **current** role (read with the active-status check), not the `role` claim, or that a role change revokes the user's session families (as disabling does).
- **Test:** `demoted_admin_jwt_rejected_on_admin_routes` (e2e, 1.J). Setup: admins A and B, B logged in. Action: A demotes B; B calls `GET /admin/users` with its existing JWT. Expect: 403 `admin_required`.

#### T-SESS-05 JWT signing-key theft
- **STRIDE** S, E, I · **Attacker** A5 · **Sev** High
- **Mitigation:** the key is a file, never TOML or git: `auth.jwt.key_file` (default `{data.dir}/jwt-ed25519.pem`, generated with mode 0600; `data.dir` 0700) (config.md). Rotation: new key + old one in `auth.jwt.previous_key_files`; on suspected theft, rotate **without** keeping the old key (all sessions must log in again). The runbook goes in `docs/ops/` (1.I).
- **Tests:**
  - `jwt_key_file_generated_with_mode_0600` (integration, 1.F). Setup: empty temp `data.dir`. Action: start `serve`. Expect: key file mode `0600`, dir `0700`, one info log saying it was generated, key bytes not in the log.
  - `doctor_fails_on_world_readable_secret_files` (doctor, 1.I). Setup: chmod the key and the database 0644. Expect: a `files` failure naming each file with the `chmod 600` that fixes it.

#### T-SESS-06 A stolen session mints a long-lived credential
- **STRIDE** E, S · **Attacker** A4 · **Sev** High
- **Threat:** a 15-minute JWT or a stolen refresh token creates a 365-day API key, which survives logout and password reset (R4-1).
- **Mitigation:** `POST /v1/me/api-keys` needs `auth_time` within `auth.session.reauth_window` or `current_password`; refresh never renews `auth_time`; device sessions cannot create keys or invites; password reset revokes all keys, change does so by default; the owner is mailed (api.md).
- **Tests (integration, 1.C unless noted):** `api_key_create_requires_recent_auth` (6 min after login, also after a refresh → 403 `reauthentication_required`; with the password → 201); `password_reset_revokes_api_keys`; `password_change_revokes_api_keys_by_default`; `device_session_cannot_create_key_or_invite`; `api_key_create_sends_email` (no key in the mail).

### TB2 / CSRF

#### T-CSRF-01 CSRF on cookie routes
- **STRIDE** T · **Attacker** A1 via a page the victim opens · **Sev** Med
- **Mitigation:** only `/auth/refresh` and `/auth/logout` read cookies; they require `x-csrf-token` equal to the `__Host-manthan_csrf` cookie (constant time), an allowed `Origin` (or `Sec-Fetch-Site: same-origin` when absent), and a JSON content type; otherwise 403 `csrf_failed` (api.md § Browser sessions). Cookies are `SameSite=Strict`.
- **Tests (integration, 1.F):**
  - `csrf_refresh_rejected_without_matching_header`. Action: refresh with cookies but no header; with a wrong header. Expect: 403 `csrf_failed`, refresh token not rotated.
  - `csrf_refresh_rejected_foreign_origin`. Action: correct header, `Origin: https://evil.example`. Expect: 403 `csrf_failed`.
  - `csrf_logout_rejected_cross_site`. Action: `Sec-Fetch-Site: cross-site`, no `Origin`. Expect: 403; session still valid.

#### T-CSRF-02 Ambient-credential CSRF on API routes, login CSRF
- **STRIDE** T, S · **Attacker** A1 · **Sev** Med
- **Threat:** a cross-site form posting to `/v1/*`, `/admin/*`, or logging the victim into the attacker's account (`/auth/login` with cookie delivery).
- **Mitigation:** no `/v1/*` or `/admin/*` route reads cookies (api.md); every `POST/PUT/PATCH` needs `content-type: application/json` (415 `unsupported_media_type`), which a cross-site form cannot send without a CORS preflight; CORS allows only the `public_url` origin plus `exposure.extra_origins`. `/auth/device/code` and `/auth/device/token` accept forms but use no cookies.
- **Tests (integration, 1.F):**
  - `v1_and_admin_routes_ignore_cookies`. Action: valid refresh + CSRF cookies, no `Authorization`, on `GET /v1/me` and `GET /admin/users`. Expect: 401 `missing_credentials`.
  - `login_rejects_form_content_type`. Action: `application/x-www-form-urlencoded` to `/auth/login`, `/auth/signup`. Expect: 415, no `Set-Cookie`.
  - `cors_rejects_foreign_origin_with_credentials`. Action: preflight from `https://evil.example`. Expect: no `access-control-allow-origin`; allowed origin gets it with `access-control-allow-credentials: true`.

#### T-CSRF-03 Refresh race revokes a legitimate family
- **STRIDE** D · **Attacker** none (self-inflicted) · **Sev** Low
- **Threat:** two SPA tabs refresh with the same token at once; the second looks like reuse and logs the user out everywhere.
- **Mitigation:** the SPA serialises refresh across tabs (Web Locks API or `BroadcastChannel`, 1.H). **GAP-29:** api.md states this client obligation. A lost response is covered by the 10 s idempotent replay (R4-6), which hands out no second successor.
- **Test:** `spa_refresh_is_single_flight` (unit/vitest, 1.H). Action: 5 concurrent API calls that all see 401 `access_token_expired`. Expect: exactly one `/auth/refresh` request.

### TB2 / API keys

#### T-KEY-01 API key leakage
- **STRIDE** I, S · **Attacker** A3 · **Sev** High
- **Mitigation:** `mk_live_` + 32 random bytes (scanner-detectable prefix), shown once at creation, stored as `prefix` + SHA-256 `key_hash` (db-schema.md, ADR-0007); default expiry `auth.api_keys.default_expiry` (90 d), cap `auth.api_keys.max_expiry` (365 d); `last_used_at`/`last_used_ip` visible to the owner; revoke (`DELETE /v1/me/api-keys/{key_id}`, admin `DELETE /admin/api-keys/{key_id}`); global kill switch `auth.api_keys.enabled`; `Authorization` redacted in logs. Rotation = create new, then revoke old (no separate rotate endpoint in Phase 1; accepted).
- **Tests:**
  - `api_key_stored_only_as_sha256` (integration, 1.B/1.C). Action: create a key, dump the `api_keys` row. Expect: the full key appears nowhere; `key_hash = sha256(key)`; `prefix` = first 12 chars after `mk_live_`.
  - `api_key_secret_never_returned_after_create` (e2e, 1.J). Expect: `GET /v1/me/api-keys` and admin listing contain no `key` field.
  - `api_keys_kill_switch_rejects_existing_keys` (e2e, 1.J). Action: override `auth.api_keys.enabled = false`. Expect: existing key → 401 `invalid_api_key` on the next request (no restart).
  - `api_key_expired_rejected` (integration, 1.C). Setup: fake clock past `expires_at`. Expect: 401 `invalid_api_key`.

#### T-KEY-02 A stolen key escalates privileges
- **STRIDE** E · **Attacker** A3 · **Sev** High
- **Mitigation:** keys are refused on key and invite management and on all `/admin/*` (403 `api_key_not_allowed`); scopes `inference`, `flags:read`, `me:read` enforced per route (403 `insufficient_scope`); per-key concurrency `limits.max_concurrent_per_key` bounds the damage.
- **Tests (e2e, 1.J):**
  - `api_key_rejected_on_key_invite_and_admin_routes`. Action: with an admin user's key, call `POST /v1/me/api-keys`, `POST /v1/me/invites`, and every `/admin/*` route. Expect: 403 `api_key_not_allowed` everywhere.
  - `api_key_scope_enforced`. Setup: key with only `me:read`. Expect: `POST /v1/chat/completions` → 403 `insufficient_scope`; `GET /v1/me` → 200.

#### T-KEY-03 Revoked key still accepted from a cache
- **STRIDE** E · **Attacker** A3 · **Sev** Med
- **Threat:** ADR-0007 says key checks are "cacheable briefly"; with no bound, a revoked key keeps working.
- **Mitigation:** **GAP-19:** api.md/interfaces.md must fix the cache rule: revoke, user disable/delete, and the `auth.api_keys.enabled` switch invalidate in-process caches synchronously; any positive cache TTL ≤ 5 s.
- **Test:** `api_key_revoke_takes_effect_on_next_request` (e2e, 1.J). Action: use key (warms cache), revoke, use again immediately. Expect: 401 `invalid_api_key`.

#### T-KEY-04 Timing attacks on key and token comparison
- **STRIDE** I · **Attacker** A1 · **Sev** Low
- **Mitigation:** keys are found by `prefix`, then the SHA-256 is compared with `subtle` (db-schema.md); refresh, email, device and invite secrets are hashed before an exact index lookup, so lookup timing reveals nothing useful; CSRF token comparison is constant time (api.md); the metrics bearer token must be compared in constant time too (**GAP-24**).
- **Test:** `secret_comparisons_use_constant_time_helper` (unit + lint, 1.C/1.F). Unit: `manthan_auth::ct_eq` returns correct results for equal/unequal/different-length inputs. Lint: CI fails if `key_hash`, `csrf`, or `metrics.token` values are compared with `==` outside that helper (grep in `crates/manthan-auth`, `crates/manthan-gateway`).

### TB2 / device flow

#### T-DEV-01 Device-flow phishing
- **STRIDE** S, E · **Attacker** A1 · **Sev** High
- **Threat:** the attacker runs `POST /auth/device/code` and sends the victim `verification_uri_complete` ("log in to Manthan to continue"). The victim, already logged in, approves; the attacker's poller receives tokens for the victim's account.
- **Mitigation:** approval needs a logged-in user and an explicit `decision` (api.md `/auth/device/approve`); codes expire (`auth.device_flow.code_ttl`, 10 m); only `auth.device_flow.client_ids` may start a flow; `device.approve` and `device.token_issued` are audited; device sessions are `client_kind = device`, and a password change revokes other families. **GAP-07:** the approval page must show what is being approved (client id, requesting IP and time, expiry) and require a click even when `user_code` is pre-filled; that needs an endpoint such as `GET /auth/device/lookup?user_code=` (jwt) or a two-step approve.
- **Tests:**
  - `device_approve_requires_explicit_decision` (integration, 1.C). Action: approve without `decision`. Expect: 400 `invalid_body`; code still `pending`.
  - `device_approve_page_shows_request_details` (e2e, 1.J; after GAP-07). Action: lookup a pending code. Expect: `client_id`, `created_at`, `ip`, `expires_at`; unknown code → 400 `invalid_user_code`.
  - `device_session_rejected_on_admin_routes` (e2e, 1.J; R4-2). Action: an admin approves a device login; the device calls every `/admin/*` route. Expect: 403 `device_session_not_allowed`; with `auth.device_flow.allow_admin` on → 200.
  - `device_page_does_not_prefill_code_for_admin` (vitest, 1.H), `device_page_shows_phishing_warning` (vitest, 1.H).
  - `device_code_unknown_client_id_rejected` (integration, 1.C). Expect: 401 `invalid_client` (RFC format).

#### T-DEV-02 User-code brute force
- **STRIDE** S · **Attacker** A2 (has an account, guesses others' pending codes) · **Sev** Med
- **Threat:** 8 chars from a 20-letter alphabet ≈ 34.6 bits (db-schema.md). A logged-in attacker who guesses a victim's pending code links the victim's CLI to the attacker's account (or denies it).
- **Mitigation:** at most 10 wrong codes per user per 10 min (429, api.md); codes valid only while `pending` and unexpired; with the default 10-minute TTL the success chance per pending code per account is ≈ 10 / 2^34.6, negligible. A global cap on wrong codes per IP is also recommended (part of GAP-07).
- **Test:** `device_approve_rate_limited_after_10_wrong_codes` (integration, 1.C). Action: 10 wrong codes, then the correct one. Expect: 11th → 429 `too_many_attempts`; after the window, the correct code works.

#### T-DEV-03 Device-code replay and polling abuse
- **STRIDE** S, D · **Attacker** A1 · **Sev** Low
- **Mitigation:** `device_code` is 256-bit, stored hashed, `status` moves `approved` → `consumed` once; polling faster than `interval` → `slow_down` and `interval_secs += 5` (db-schema.md, errors.md § Device token errors).
- **Tests (integration, 1.C):** `device_token_issued_once` (second token request after success → 400 `invalid_grant`); `device_token_slow_down_on_fast_poll` (two polls 1 s apart → `slow_down`, stored interval grows by 5).

### TB2 / resource exhaustion

#### T-DOS-01 Huge bodies and JSON bombs
- **STRIDE** D · **Attacker** A1, A2 · **Sev** Med
- **Mitigation:** `limits.max_request_bytes` (2 MiB, at most 8 MiB) on `/v1/*`, fixed 64 KiB elsewhere, checked while streaming the body (not after buffering) → 413 `request_too_large`; `limits.max_messages`, `limits.max_tools`; serde_json's recursion limit (128) stays on. A 2 MiB body used to need 136 MiB once parsed (R1-1), so the parser enforces counts itself (`manthan_protocol::limits`), and `limits.max_concurrent_parses` bounds parallel parsing.
- **Tests:** `request_count_limits_are_enforced_while_parsing`, `wrong_shapes_fail_at_the_first_element`, `token_batches_are_bounded` (unit, `manthan-protocol`, exist); `concurrent_parses_are_bounded` (integration, 1.F).
- **Tests (integration, 1.F):** `body_over_max_request_bytes_returns_413` (2 MiB + 1 byte with `content-length`, and the same chunked without it → 413); `auth_body_over_64kib_returns_413`; `deeply_nested_json_rejected` (10 000 nested arrays → 400 `invalid_json`, no stack overflow).

#### T-DOS-02 `max_tokens` and context abuse
- **STRIDE** D · **Attacker** A2, A3 · **Sev** Med
- **Mitigation:** default `max_tokens` = plan `max_output_tokens`; above plan or `limits.max_output_tokens` → 400 `max_tokens_too_large`; prompt + `max_tokens` above plan/model `max_context` (`models.<name>.max_context`) → 400 `context_length_exceeded`; `limits.request_timeout`. The client cannot set `n_predict`, `ignore_eos` or `n_keep` (T-SIDE-08, R5-1).
- **Tests (integration, 1.F with MockBackend):** `max_tokens_above_cap_returns_400`; `default_max_tokens_is_plan_value` (request without `max_tokens` reaches the backend with the plan value); `context_over_plan_max_returns_context_length_exceeded`; `request_timeout_aborts_long_generation` (mock streams forever → `backend_timeout` event after the flag duration).

#### T-DOS-03 Many streams and queue flooding
- **STRIDE** D · **Attacker** A2, A3, Sybil A1 · **Sev** High
- **Mitigation:** plan `rpm`, `tokens_per_day`, `concurrent_streams` (queued + running); `limits.max_concurrent_per_key`; per-model `ops.queue.max_depth` → 429 `queue_full`; `ops.queue.max_wait` → `queue_timeout`; `ops.queue.fair_share`; all admission checks run before SSE headers so 429s carry `Retry-After` (streaming.md § When the headers are sent).
- **Tests:**
  - `concurrency_limit_returns_429_with_retry_after` (integration, 1.E). Setup: plan `concurrent_streams = 2`. Action: 3 parallel streams. Expect: 3rd → 429 `concurrency_limit_exceeded` with `Retry-After`.
  - `queue_full_returns_429` (integration, 1.E). Setup: `ops.queue.max_depth = 2`, slots busy. Expect: 3rd waiting request → 429 `queue_full` before any SSE byte.
  - `fair_share_heavy_user_does_not_starve_others` (property, 1.E). Setup: user A submits 100 requests, user B 1. Expect: B is served within one round of A's requests.
  - `rpm_limit_returns_rate_limit_exceeded` (integration, 1.E).

#### T-DOS-04 Slowloris, slow readers, connection exhaustion
- **STRIDE** D · **Attacker** A1 · **Sev** Med
- **Threat:** clients that send headers byte by byte, never finish the body, or open an SSE stream and stop reading (TCP back-pressure keeps the slot busy until `limits.request_timeout`, 10 min).
- **Mitigation:** tunnels absorb some of this, but not all. **GAP-04:** add config `server.header_read_timeout`, `server.body_read_timeout`, `server.max_connections`, `server.http2_max_concurrent_streams`, and a flag `limits.stream_write_stall_timeout` (abort and free the slot when the client has not accepted bytes for N seconds).
- **Tests (integration, 1.F):** `slow_header_client_closed_after_header_timeout` (send one header byte per second → connection closed after the timeout); `stalled_sse_reader_aborted_after_write_stall_timeout` (client stops reading → backend request cancelled, usage `cancelled`); `connections_over_max_are_refused`.

#### T-DOS-05 Pathological JSON Schema and tool definitions
- **STRIDE** D · **Attacker** A2, A3 · **Sev** Med
- **Threat:** `response_format.json_schema` and `tools[].function.parameters` are converted into grammars by `llama-server`; huge or deeply recursive schemas cost CPU/memory and can crash the sidecar.
- **Mitigation:** `limits.max_tools`; `invalid_response_format` / `invalid_tools` (errors.md). **GAP-12:** flags `limits.max_schema_bytes` (e.g. 64 KiB summed over all schemas) and `limits.max_schema_depth` (e.g. 32), and only local `$ref` (`#/…`).
- **Test:** `oversized_response_schema_rejected` (integration, 1.F). Action: 1 MiB schema; depth-100 schema. Expect: 400 `invalid_response_format` with `param`; backend never called.

#### T-DOS-06 Model load thrashing
- **STRIDE** D · **Attacker** A2 · **Sev** Med
- **Threat:** alternating requests between two `on_demand` models whose sum exceeds `models.memory_budget_mb` forces LRU eviction and reload every time; each load takes seconds and blocks everyone.
- **Mitigation:** `models.memory_budget_mb`; `models.<name>.allowed_plans` / plan `allowed_models` can keep big models away from open sign-ups. **GAP-20:** flag `models.min_resident` (duration, e.g. `60s`): a model loaded less than this long ago is not evicted; a request that would need eviction gets 503 `model_unavailable` with `Retry-After`.
- **Test:** `on_demand_model_not_evicted_before_min_residency` (integration, 1.E/1.D with mock sidecar manager). Setup: budget fits one model. Action: request A, then B 5 s later. Expect: B → 503 `model_unavailable` with `Retry-After`; A stays loaded.

#### T-DOS-07 Abandoned requests holding slots
- **STRIDE** D · **Attacker** A2 · **Sev** Med
- **Mitigation:** streaming.md § Client disconnect: queued requests removed at once, running requests drop the upstream call, slot free within 1 s; usage recorded as `cancelled` and counted against `tokens_per_day`.
- **Tests:** `client_disconnect_frees_slot_within_1s` (model, 1.D/1.J; `manthan_cancel_seconds` < 1); `queued_request_removed_on_disconnect` (integration, 1.E; backend never sees it).

#### T-DOS-08 Floods on unauthenticated endpoints
- **STRIDE** D · **Attacker** A1 · **Sev** Low
- **Threat:** `/readyz` runs a DB query per call; `/auth/device/code` inserts a row per call; `/auth/config` is free.
- **Mitigation:** `/auth/device/code` → 429 `too_many_attempts` (api.md). **GAP-21:** cache the `/readyz` result for ~2 s, and specify the per-IP limit for `/auth/device/code` (e.g. 10 per 10 min) plus a cap on pending codes per IP.
- **Tests:** `device_code_creation_rate_limited_per_ip` (integration, 1.C); `readyz_result_cached` (integration, 1.F: 100 calls in 1 s → ≤ 1 DB query, counted by a fake repository).

### TB2 / SSRF

#### T-SSRF-01 SSRF through `image_url`
- **STRIDE** E, I · **Attacker** A2, A3 · **Sev** High (if it were allowed)
- **Mitigation:** only `data:` URLs are accepted; remote http(s) URLs are rejected (api.md `messages[].content`). **GAP-13:** also fix the accepted image MIME types (`image/png`, `image/jpeg`, `image/webp`, `image/gif`; never `image/svg+xml`), a per-request image count (flag `limits.max_images`), and a decoded-size cap, since images go to C++ decoders in the sidecar.
- **Test:** `chat_image_url_non_data_scheme_rejected` (integration, 1.F). Action: `image_url` with `http://127.0.0.1:…`, `https://example.test/x.png`, `file:///etc/passwd`, `ftp://…`, and `data:text/html;base64,…`. Expect: 400 `unsupported_content_part` (or `invalid_body`) with `param` `messages[0].content[1].image_url.url`; MockBackend never called; no outbound connection (the test runs with an HTTP client fake that fails on use).

#### T-SSRF-02 SSRF through model or backend URLs
- **STRIDE** E · **Attacker** A4 · **Sev** Med
- **Mitigation:** `openai_compat` models (outbound `url`) can be defined only in `manthan.toml`; `POST /admin/models` with `backend = openai_compat` → 400 `invalid_body`; PATCH cannot change `url` (api.md footnote ¹).
- **Tests (integration, 1.F):** `admin_create_openai_compat_model_rejected`; `admin_patch_cannot_change_model_url`.

#### T-SSRF-03 Remote `$ref` in JSON Schema
- **STRIDE** E · **Attacker** A2 · **Sev** Low
- **Mitigation:** **GAP-12** local-only `$ref`; the gateway never resolves refs itself.
- **Test:** `json_schema_remote_ref_rejected` (integration, 1.F). Action: `{"$ref":"http://169.254.169.254/latest"}` in `response_format` and in a tool. Expect: 400 `invalid_response_format` / `invalid_tools`.

#### T-SSRF-04 Outbound endpoints changed at runtime
- **STRIDE** E, I · **Attacker** A4 · **Sev** Low
- **Mitigation:** SMTP host, OTLP endpoint, Turnstile, `ui.dev_proxy` and `openai_compat` URLs are config (restart, operator only), never flags (flags.md has no URL-typed flag).
- **Test:** `no_flag_holds_an_outbound_url` (unit, 1.A). Action: iterate the flag registry. Expect: no key whose name, default or description looks like a URL, and every flag that takes free text (string, list, json) is on a reviewed list in the test, so a neutrally named new one fails until it is reviewed; the catalogue test fails if one is added without updating this threat.

### TB2 / privacy of prompts and logs

#### T-PRIV-01 Prompts or secrets in logs
- **STRIDE** I · **Attacker** A5, anyone given logs · **Sev** High
- **Mitigation:** `privacy.log_prompts` default `false` (ADR-0016); redaction of `Authorization`, cookies, `x-csrf-token` by a `tower-http` layer; `Secret<String>` for config secrets (config.md); audit `details` never hold secrets or prompt text (api.md); `user` field logged hashed.
- **Test:** `logs_contain_no_secrets_or_prompts` (e2e, 1.J; exit criterion 8). Setup: log level `debug`, JSON logs captured from the process, MockBackend. Action: run sign-up, verify, login (cookie and body mode), refresh, API key create + use, a chat completion with prompt `SENTINEL_PROMPT_7f3a` returning `SENTINEL_COMPLETION_9b2c`, password reset, device flow, flag change. Expect: none of these appear in logs: the password, refresh/access tokens, API key, CSRF token, invite code, email tokens, device code, both sentinels, the DB URL password (set via env), SMTP password, sidecar key (GAP-01). Then with `privacy.log_prompts = true` for that user, the prompt sentinel **does** appear (proves the test can see it).

#### T-PRIV-02 Silent prompt logging for a user
- **STRIDE** I, R · **Attacker** A4 · **Sev** Med
- **Mitigation:** `privacy.log_prompts` has scope `user` and enabling it is audited (`flag.override.set` / `flag.rule.create`, flags.md). **GAP-16:** tell the affected user: add `prompt_logging: bool` to the User object (`GET /v1/me`) so clients can show a banner.
- **Tests:** `enabling_log_prompts_is_audited` (integration, 1.G: rule for one user → audit row with old → new); `me_reports_prompt_logging_state` (e2e, 1.J, after GAP-16).

#### T-PRIV-03 Prompts in sidecar logs, backend errors and spans
- **STRIDE** I · **Attacker** A5 · **Sev** Med
- **Threat:** `llama-server` stdout/stderr is captured into tracing (ADR-0004) and may print prompt text at verbose levels; backend error bodies can echo input; OTLP spans could carry request bodies.
- **Mitigation:** backend error bodies are never forwarded (ADR-0012, errors.md `backend_error`); sidecar args never include verbose flags (GAP-02 deny-list); spans record ids, sizes and timings only (ADR-0016).
- **Tests:** `backend_error_body_not_forwarded_to_client` (integration, 1.F: mock returns 500 with body `SENTINEL_UPSTREAM` → client gets generic `backend_error`, sentinel absent from body and logs); `sidecar_log_capture_contains_no_prompt` (model, 1.D: prompt sentinel absent from captured sidecar lines); `spans_have_no_prompt_attributes` (integration, 1.G with an in-memory span exporter).

#### T-PRIV-04 Cross-user prompt-cache leak
- **STRIDE** I · **Attacker** A2 · **Sev** Med
- **Threat:** `llama-server` reuses KV cache within a slot. `usage.prompt_tokens_details.cached_tokens` (api.md response shape) and time-to-first-token reveal whether another user recently sent the same prefix (a known prompt-caching side channel).
- **Mitigation:** **GAP-14:** flag `privacy.expose_cached_tokens` (bool, default `false`): when off, the gateway reports `cached_tokens: 0` to clients (admins still see it in `usage_events`). The timing channel remains; accepted for a small trusted tester group and documented.
- **Test:** `cached_tokens_not_reported_across_users` (integration, 1.F with MockBackend reporting `cached_tokens = 100`). Expect: client sees 0 with the flag off, 100 with it on; `usage_events.cached_tokens = 100` either way.

#### T-PRIV-05 Trace-level logs dump bodies
- **STRIDE** I · **Attacker** A4 · **Sev** Med
- **Threat:** `ops.log_level` is a live admin flag taking any `tracing` filter. `trace` on `hyper`, `h2`, `reqwest` or `sqlx` can print headers, bodies or bound values, bypassing the redaction layer.
- **Mitigation:** **GAP-15:** the flag evaluator clamps dependency targets (`hyper`, `h2`, `reqwest`, `rustls`, `sqlx`, `tower_http`) to `info` at most unless a config-only (restart) setting allows more; the override is audited (flags.md).
- **Test:** `log_level_override_clamps_dependency_targets` (unit, 1.G). Action: apply `trace`. Expect: the effective filter has `hyper=info`, `h2=info`, `reqwest=info`, `sqlx=info`; Manthan crates at `trace`.

### TB2 / admin SPA

#### T-UI-01 Stored XSS in the admin SPA
- **STRIDE** E, S · **Attacker** A1/A2 planting data, A4 is the result · **Sev** High
- **Threat:** attacker-controlled strings shown to admins: `display_name`, email, waitlist `message`, invite `note`, flag override `note`, audit `user_agent`/`details`, model `display_name`, `ops.maintenance.message`, `requested_model` in usage events. Script running in the admin's tab can read the in-memory access token and call `/admin/*`.
- **Mitigation:** Svelte escapes by default, `{@html}` with user data is forbidden, strict CSP with no inline script, no CDNs (ADR-0013); API responses are JSON with `nosniff` (api.md). **GAP-11:** api.md must give the literal headers: SPA `content-security-policy: default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self'; font-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'` and JSON responses `content-security-policy: default-src 'none'; frame-ancestors 'none'`. GAP-22 limits and strips control characters in free-text fields.
- **Tests:**
  - `spa_csp_header_exact` (integration, 1.F). Action: `GET {ui.base_path}/` and an asset. Expect: exactly the CSP above; no `unsafe-inline`/`unsafe-eval`. With a captcha configured (`spa_csp_header_exact_with_captcha`): exactly the CSP with `auth.turnstile.script_origin` in `script-src` and `frame-src`, the JSON CSP unchanged, and `/auth/config` returning the site key and script URL; without one, exactly api.md's CSP. The added origin is the provider's only (accepted: it can run script in the SPA's page, so it is part of the trusted base whenever a captcha is configured).
  - `web_admin_forbids_html_directive` (lint, 1.H/0.B CI). Expect: `grep -R "{@html" web/admin/src` finds nothing (allow-list file for reviewed static uses only).
  - `ui_renders_untrusted_fields_as_text` (vitest component test, 1.H). Setup: users, waitlist and audit fixtures containing `<img src=x onerror=alert(1)>` and `javascript:` links. Expect: rendered as text; no `img` element created; links not clickable.

#### T-UI-02 Clickjacking
- **STRIDE** T · **Attacker** A1 · **Sev** Low
- **Mitigation:** `frame-ancestors 'none'` (ADR-0013); GAP-11 adds `x-frame-options: DENY` for old browsers.
- **Test:** `spa_and_api_forbid_framing` (integration, 1.F). Expect: both headers on SPA and JSON responses.

#### T-UI-03 Open redirect in SPA navigation
- **STRIDE** S · **Attacker** A1 · **Sev** Low
- **Mitigation:** the SPA's post-login `next`/return parameter accepts only relative paths under `ui.base_path`; `GET /` redirects to a fixed path (api.md).
- **Test:** `spa_login_redirect_accepts_only_relative_paths` (vitest, 1.H). Input `//evil.example`, `https://evil.example`, `/\evil.example`, `javascript:…` → navigates to `{base_path}/`.

#### T-UI-04 Third-party script or CDN injection
- **STRIDE** E · **Attacker** A6 · **Sev** Low
- **Mitigation:** no CDNs or remote fonts, `script-src 'self'` (ADR-0013); npm licence/advisory check (requested by ADR-0013 from 0.B).
- **Test:** `spa_bundle_references_no_external_origins` (lint, 1.H). Action: scan the built `dist/` HTML/JS/CSS for `http://` or `https://` in `src`, `href`, `@import`, `url(`. Expect: none (allow-list for documentation links in text).

### TB2 / admin API and flags

#### T-ADM-01 Broken access control on `/admin/*`
- **STRIDE** E · **Attacker** A2 · **Sev** High
- **Mitigation:** auth `admin` on every `/admin/*` route; 403 `admin_required` for members, `api_key_not_allowed` for keys (api.md, errors.md).
- **Test:** `member_gets_403_on_every_admin_route` (e2e, 1.J). Setup: iterate the OpenAPI route table (all 44 admin endpoints). Action: call each with a member JWT, with no auth, and with an admin's API key. Expect: 403 `admin_required` / 401 / 403 `api_key_not_allowed`; no state changed (DB snapshot equal). The test fails if a new `/admin` route is not in the iteration.

#### T-ADM-02 Admin session escalates to OS code execution
- **STRIDE** E · **Attacker** A4 · **Sev** High
- **Threat:** `POST/PATCH /admin/models` accepts `settings` with `extra_args` and `api_key_env` (db-schema.md `models.settings`). `llama-server` flags such as `--log-file <path>` (write any file the service user can, e.g. a shell profile), `--path <dir>` (serve a directory over the sidecar's HTTP), `--host 0.0.0.0`, `-hf`/`--model-url` (download and run remote files), `--lora`, `--chat-template-file`, `--slot-save-path` turn an XSS on an admin into code execution or file disclosure on the Mac. `api_key_env` could name `MANTHAN_DATABASE__URL` and send it upstream.
- **Mitigation:** **GAP-02:** (a) the admin API does not accept `extra_args` or `api_key_env` at all (config-only, like `openai_compat` URLs); (b) the sidecar argument builder rejects reserved flags in any `extra_args`, config included (see T-SIDE-03).
- **Test:** `admin_model_extra_args_rejected` (integration, 1.F). Action: `POST /admin/models` with `settings.extra_args = ["--log-file","/tmp/x"]`, and with `settings.api_key_env`. Expect: 400 `invalid_body` with `param` `settings.extra_args` / `settings.api_key_env`; nothing written.

#### T-ADM-03 Repudiation of admin actions
- **STRIDE** R · **Attacker** A4, a careless admin · **Sev** Med
- **Mitigation:** every admin mutation writes an `audit_log` row with actor, IP, user agent, request id and old → new values (api.md § Audit actions); CLI writes use `actor_kind = cli` (flags.md § CLI); `audit_log` has no foreign keys so entries outlive their targets.
- **Test:** `every_admin_mutation_writes_audit_entry` (e2e, 1.J). Iterate all `POST/PUT/PATCH/DELETE` admin routes with valid bodies; expect one audit row each with the catalogued action, `actor_user_id`, `ip`, `request_id`; `manthan-server flags set` writes `actor_kind = cli`.

#### T-ADM-04 Flag tampering and client-visible leakage
- **STRIDE** T, I · **Attacker** A2, A4, A5 · **Sev** Med
- **Threat:** clients trying to set flags; flag values revealing configuration (e.g. domain allow lists); malformed override values bypassing a check; targeting rules with scopes a flag does not support.
- **Mitigation:** flags are read-only to non-admins (`GET /v1/flags` only); only `CV = yes` flags are returned (flags.md § Client view); security decisions are made only from server-side evaluation, never from a client-sent value; typed values and unknown keys rejected (`invalid_flag_value`, `flag_not_found`); scope validation on rules; `global` flags take no rules; secrets are never flags; file and env layers need local write access (T-LOCAL-02).
- **Tests:**
  - `v1_flags_returns_only_client_visible_keys` (integration, 1.F). Expect: response keys == registry keys with `client_visible = true`.
  - `no_sensitive_flag_is_client_visible` (unit, 1.A). Expect: none of `auth.signup.email_domains_*`, `privacy.*`, `auth.login.*`, `limits.max_concurrent_per_key`, `ops.log_level` is CV.
  - `flag_override_wrong_type_rejected` (integration, 1.A): `auth.signup.mode = "wide_open"` → 400 `invalid_flag_value`.
  - `flag_rule_disallowed_scope_rejected` (integration, 1.A): rule `{roles:["admin"]}` on `auth.signup.mode` → 400.
  - `client_sent_flag_values_are_ignored` (e2e, 1.J): header `x-manthan-flag-features.tools: true` or body field `features` has no effect when `features.tools = false` → 403 `feature_disabled`.

#### T-ADM-05 Last-admin lockout
- **STRIDE** D · **Attacker** A4 · **Sev** Low
- **Mitigation:** 422 `invalid_state_change` for demoting, disabling or deleting the last active admin or yourself (api.md #37, #38); recovery via `manthan-server admin create-user --admin` (local).
- **Test:** `cannot_demote_or_delete_last_admin` (integration, 1.F).

#### T-ADM-06 IDOR on user-owned resources
- **STRIDE** I, T · **Attacker** A2 · **Sev** Med
- **Mitigation:** another user's key or invite → 404 `not_found` (api.md `DELETE /v1/me/api-keys/{key_id}`); public ids with the wrong prefix → 404 (db-schema.md § Public ids).
- **Tests (e2e, 1.J):** `user_cannot_revoke_other_users_api_key` (404, key still works); `user_cannot_revoke_other_users_invite`; `wrong_prefix_id_returns_404` (`/v1/me/api-keys/usr_…` → 404).

### TB2 / public meta endpoints and error messages

#### T-EXPO-01 Public `/metrics`
- **STRIDE** I · **Attacker** A1, A5 · **Sev** Med
- **Mitigation:** metrics are served on a separate listener `telemetry.metrics.bind` (loopback by default, never forwarded by the tunnel); non-loopback requires `telemetry.metrics.token`; on the main listener `/metrics` needs `admin`; `ops.metrics.enabled` turns both off; no user ids, emails or keys as labels (ADR-0016, api.md, config.md).
- **Tests:** `metrics_on_main_listener_requires_admin` (integration, 1.F: anonymous and member → 401/403); `metrics_listener_requires_token_when_set` (integration, 1.G); `config_rejects_non_loopback_metrics_bind_without_token` (unit, 1.A); `metrics_have_no_user_identifying_labels` (unit, 1.G: no label named `user`, `email`, `api_key`, `ip`).

#### T-EXPO-02 `/readyz` detail leak
- **STRIDE** I · **Attacker** A1 · **Sev** Low
- **Mitigation:** 503 body names only the failing check (`database`/`models`), no versions, paths or errors; detail only in `GET /admin/stats` (api.md).
- **Test:** `readyz_unauthenticated_body_has_no_detail` (integration, 1.F). Setup: DB fake failing with an error containing a path. Expect: 503 `not_ready`; body contains no path or driver text.

#### T-EXPO-03 Public OpenAPI route list
- **STRIDE** I · **Attacker** A1 · **Sev** Low
- **Mitigation:** `/openapi.json` needs `jwt` unless `api.openapi.public` (default off).
- **Test:** `openapi_requires_jwt_unless_flag_on` (integration, 1.F): anonymous → 401; with the flag override on → 200 without restart.

#### T-EXPO-04 Internal detail in error messages and headers
- **STRIDE** I · **Attacker** A1 · **Sev** Med
- **Mitigation:** errors.md: messages never contain stack traces, SQL, file paths, upstream bodies or secrets; 5xx messages are generic with `(request id: req_…)`; `invalid_model_path` must not echo the resolved absolute path. GAP-11: no `server` or `x-powered-by` header with versions.
- **Tests (integration, 1.F):** `internal_error_message_is_generic_with_request_id` (handler panics / repository returns a SQL error → 500 `internal_error`, message matches the generic text, SQL appears only in logs under that request id); `invalid_model_path_error_has_no_absolute_path`; `responses_have_no_server_version_header`.

### TB3 / gateway → sidecar

#### T-SIDE-01 Sidecar port reachable from the network
- **STRIDE** I, D, E · **Attacker** A1 · **Sev** High
- **Mitigation:** `backends.llama_server.host` must be loopback, startup error otherwise (config.md, ADR-0004); ports are OS-assigned or from `backends.llama_server.port_range`; the tunnel forwards only `server.bind`.
- **Tests:** `config_rejects_non_loopback_llama_host` (unit, 1.A: `0.0.0.0`, `::`, a LAN IP → error); `sidecar_spawn_args_bind_loopback` (unit, 1.D: the built argv contains `--host 127.0.0.1` exactly once and nothing later overrides it).

#### T-SIDE-02 Unauthenticated sidecar on loopback
- **STRIDE** S, I, D · **Attacker** A5 (other local users, any local process, a browser page via DNS rebinding) · **Sev** Med
- **Threat:** anything that can reach `127.0.0.1:<port>` can run inference outside quotas, and `GET /slots` may show in-flight prompt data.
- **Mitigation:** **GAP-01:** the sidecar manager generates a random 256-bit key per spawn, passes it to `llama-server` via its API-key environment variable (not argv, which other local users can see in `ps`), and sends it as a bearer token on every call; also pass `--no-webui`. Exact flag/env names to be confirmed by 0.E in `test-models.md`.
- **Test:** `sidecar_rejects_request_without_api_key` (model, 1.D). Action: call the spawned sidecar's `/v1/chat/completions` and `/slots` directly without the key. Expect: 401; with the key: 200; the key appears neither in `ps` output for the process nor in logs.

#### T-SIDE-03 Dangerous `llama-server` arguments or environment
- **STRIDE** E, I · **Attacker** A4, operator mistake · **Sev** High
- **Threat:** `backends.llama_server.extra_args` and `[[models]].extra_args` are appended to the argv, so `--host`, `--port`, `-m/--model`, `--mmproj`, `--api-key`, `--path`, `--log-file`, `-hf/--hf-repo`, `--model-url`, `--lora`, `--chat-template-file`, `--slot-save-path`, `--props`, `-v/--verbose` would override the loopback bind, the path checks, sidecar auth or log privacy; `--tools`, `--media-path`, `--models-dir`, `--grammar-file`, `--control-vector`, draft-model and CORS flags would load extra files, run built-in tools or widen CORS. `llama-server` also reads `LLAMA_ARG_*` environment variables as flags, so a variable inherited from the Manthan process (`LLAMA_ARG_HOST=0.0.0.0`) would bypass an argv-only check.
- **Mitigation:** **GAP-02:** [config.md § Sidecar hardening](config.md#sidecar-hardening-gap-01-gap-02) is the launch contract: manager-owned fixed args (`--host 127.0.0.1`, `--alias`, `--fit off`, ...), a reserved-flag deny-list rejected by the argument builder (startup error for config, 400 for the API), the API key only via `LLAMA_API_KEY`, and a spawn with `env_clear()` plus a fixed allow-list (`HOME`, `TMPDIR`, `LANG`, `LC_ALL`, `backends.llama_server.env_passthrough`, which may not name `LLAMA_*`/`MANTHAN_*`). The admin API takes no `extra_args` at all (T-ADM-02). The deny-list is re-checked against `llama-server --help` whenever the pinned build changes.
- **Tests:** `sidecar_args_reject_reserved_flags` (unit, 1.D). Action: build argv with each reserved flag in global and per-model `extra_args`, in short, long, `--flag value` and `--flag=value` forms. Expect: error naming the flag; harmless flags (e.g. `--threads 4`) pass. `sidecar_env_is_cleared` (unit, 1.D). Setup: parent env has `LLAMA_ARG_HOST=0.0.0.0` and `MANTHAN_AUTH__JWT__KEY_FILE`. Action: build the `Command`. Expect: child env is exactly the allow-list plus `LLAMA_API_KEY`; `env_passthrough = ["LLAMA_ARG_HOST"]` is a startup error.

#### T-SIDE-04 Malicious or tampered model files
- **STRIDE** T, E · **Attacker** A6, A5 · **Sev** Med
- **Threat:** a crafted GGUF (or mmproj, or embedded chat template) exploits a parser bug in `llama-server`, which runs as the service user.
- **Mitigation:** `[[models]].sha256` / `mmproj_sha256` and `backends.verify_checksums` (`load` default) (config.md, ADR-0004); models come from known sources recorded in `test-models.md`; sidecar crash isolation (ADR-0004). Running sidecars under a separate macOS user or sandbox is a Phase 3 hardening item (GAP-28).
- **Tests:** `model_load_fails_on_checksum_mismatch` (integration, 1.D: a file whose hash differs → model `error`, `model_unavailable`, sidecar never spawned); `doctor_warns_model_without_sha256` (doctor, 1.I).

#### T-SIDE-05 Path traversal in model loading
- **STRIDE** E, I · **Attacker** A4 · **Sev** High
- **Mitigation:** `path` and `mmproj_path` are relative to `backends.models_dir`; absolute paths and `..` rejected on write and again at load after canonicalisation (resolving symlinks), 400 `invalid_model_path` (db-schema.md § models, errors.md).
- **Tests:**
  - `admin_model_path_traversal_rejected` (integration, 1.F). Action: `path` = `../data/manthan.db`, `/etc/hosts`, `sub/../../x.gguf`, `%2e%2e/x.gguf`, a name with a NUL byte. Expect: 400 `invalid_model_path` for each.
  - `model_load_rechecks_canonical_path` (integration, 1.D). Setup: a valid relative path that is a symlink pointing outside `models_dir`. Expect: load refused; sidecar not spawned.

#### T-SIDE-06 Malformed or hostile sidecar responses
- **STRIDE** T, D · **Attacker** a crashed or buggy sidecar · **Sev** Low
- **Mitigation:** the gateway parses upstream SSE into typed chunks and re-emits them (1.D), and never relays raw bytes or backend comments (R1-3; unit tests `sse_comment_with_line_break_is_rejected`, `sse_multi_line_data_stays_one_event`, `sse_parser_sees_what_a_browser_sees` exist); unparseable data → `backend_error`; per-line size cap; `limits.upstream_idle_timeout`.
- **Test:** `malformed_backend_stream_yields_backend_error` (integration, 1.D with a fake HTTP sidecar sending invalid JSON and a 10 MiB line). Expect: client gets a `backend_error` event and the stream closes without `[DONE]`.

#### T-SIDE-07 `llama-server` binary hijack via `PATH`
- **STRIDE** E · **Attacker** A5 with write access to a `PATH` directory · **Sev** Low
- **Mitigation:** `backends.llama_server.binary` should be absolute in production (config.md default `llama-server` is resolved via `PATH`); `doctor` reports the resolved path and version.
- **Test:** `doctor_warns_relative_llama_server_binary` (doctor, 1.I).

#### T-SIDE-08 Backend control parameters smuggled in requests
- **STRIDE** D, E · **Attacker** A2, A3 · **Sev** High
- **Threat:** llama-server reads its own parameters from the OpenAI body. `n_predict: -1` with `ignore_eos: true` pins a slot until the context is full; two such requests froze the sidecar for everyone (R5-1). `id_slot` picks a victim's slot (R5-2), `n_probs` returns probabilities (R5-3), `lora` and `grammar` change the model's behaviour (R1-2).
- **Mitigation:** request `extra` is never serialized, nested unknown fields are dropped, only `FORWARDABLE_PARAMS` can be allow-listed and their values are checked (manthan-protocol); the gateway sets `n_predict`, `ignore_eos`, `n_keep` and `t_max_predict_ms` itself and enforces the wall clock (config.md § Backend request body).
- **Tests:** `unknown_request_fields_never_reach_the_backend_body`, `unknown_nested_fields_are_stripped`, `forwarded_params_are_validated` (unit, `manthan-protocol`, exist); `extra_params_allowlist_rejects_control_parameters` (unit, 1.A); `backend_body_has_gateway_owned_limits` (unit, 1.D); `runaway_generation_stops_at_wall_clock` (model, 1.D: attack body from two clients → a third request is served).

#### T-SIDE-09 Internal sidecar endpoints exposed
- **STRIDE** I · **Attacker** A1, A2 · **Sev** Med
- **Mitigation:** the gateway has no pass-through route; `/props`, `/slots`, `/metrics` and the raw `/v1/models` are never proxied or copied into responses (api.md § Never proxied, R5-4).
- **Test:** `sidecar_internal_endpoints_are_not_proxied` (integration, 1.F: `/props`, `/slots`, `/v1/props`, `/v1/slots` → 404 and the backend is never called).

#### T-CAT-01 Catalog downloader as SSRF
- **STRIDE** S, I · **Attacker** A4 (a stolen admin session), a hostile Hugging Face repo or CDN · **Sev** Med
- **Threat:** the catalog fetches URLs and follows redirects; a redirect (or a crafted repo name) could make the server request internal addresses or other hosts.
- **Mitigation:** the base URL is config only and must be `https`; repo, file and revision names are validated before any request and placed in fixed URL templates; redirects are followed by hand, at most `catalog.max_redirects`, only to `https` hosts in `catalog.hf.download_hosts`; flag `models.catalog.enabled` off by default; admin only and audited.
- **Tests:** `catalog_redirect_to_unlisted_host_is_refused` (1.K: the mock redirects to a host outside the list; job fails `redirect_refused`, the other host gets no request); `catalog_rejects_http_base_url` (1.K, config).

#### T-CAT-02 Path traversal through catalog names
- **STRIDE** T, E · **Attacker** A4, a hostile repo tree · **Sev** High
- **Mitigation:** strict name rules (api.md § Model catalog); targets are `hf/<owner>/<name>/<file>` or `ollama/<namespace>/<name>/<tag>/model.gguf` (one directory per name part, so names never collide), checked with `check_model_path`; partial files live in `.partial/<uuid>/<n>.part`; tree entries that fail the rules are dropped.
- **Test:** `catalog_names_cannot_escape_models_dir` (1.K: `../x`, `a/../../b.gguf`, `/etc/x.gguf`, `%2e%2e`, NUL, backslash in repo, file and Ollama names → 400 `invalid_body`, nothing fetched or written).

#### T-CAT-03 Tampered or swapped model download
- **STRIDE** T · **Attacker** a compromised CDN or network path · **Sev** Med
- **Mitigation:** the revision is pinned to a commit sha; each file's SHA-256 must equal the LFS `oid` of that commit's tree and its size the LFS size; the first bytes must be `GGUF`; on mismatch the partial file is deleted and the job fails; the recorded `sha256` is checked again at load (`backends.verify_checksums`).
- **Tests:** `catalog_checksum_mismatch_deletes_file_and_fails_job`, `catalog_refuses_non_gguf_file`, `a_resume_with_the_wrong_content_range_restarts_the_file` (1.K).

#### T-CAT-04 Hugging Face token leaks
- **STRIDE** I · **Attacker** A5 (log reader), a redirect target · **Sev** Med
- **Mitigation:** `catalog.hf.token` is env/file only (`Secret`); it is sent as a sensitive header only to the origin of `base_url`, never to redirect targets; error messages and audit details never contain it.
- **Test:** `catalog_token_never_logged_or_sent_to_other_hosts` (1.K: captured logs and the CDN mock's request headers never contain the token).

#### T-CAT-05 Disk exhaustion through downloads
- **STRIDE** D · **Attacker** A4, or a mistaken admin · **Sev** Med
- **Mitigation:** flags `models.catalog.max_download_bytes` and `models.catalog.min_free_disk_mb` are checked before a job starts and before each file, on the filesystem of `models_dir`, reserving the bytes other live jobs still have to write and counting the whole size of an Ollama copy; at most `catalog.max_concurrent_downloads` run; failed and cancelled jobs delete their partial files.
- **Tests:** `catalog_refuses_download_over_size_or_disk_margin` (with live jobs reserved), `free_space_is_measured_on_the_models_filesystem` (1.K).

#### T-CAT-06 Ollama store misuse
- **STRIDE** T, E · **Attacker** another local user or app that writes the store · **Sev** Med
- **Mitigation:** the store is only read; manifest and blob paths are built from validated names and a `sha256:<64 hex>` digest; symlinks are refused; the blob is copied into `models_dir` by default, opened with `O_NOFOLLOW` and checked as a regular file on the open handle (no gap between check and use), then hashed against the digest and checked for the GGUF magic; it is never symlinked.
- **Trade-off (`catalog.ollama.hard_link`, default `false`):** a hard link saves the disk space of a copy, but the model file and the Ollama blob are then one inode: whoever can write the store can change the model after it was verified. With the option on, the link is checked to be one regular-file inode (else it is removed and the blob copied), and `backends.verify_checksums` re-checks the recorded SHA-256 at load; leave it off unless the store is trusted as much as `models_dir`.
- **Tests:** `ollama_targets_never_collide`, `ollama_import_verifies_digest_and_never_writes_store` (copy by default, link only with the option), `ollama_import_refuses_bad_magic`, `blobs_are_opened_without_following_links` (1.K).

#### T-CAT-07 Licence acceptance repudiated
- **STRIDE** R · **Attacker** — (compliance) · **Sev** Low
- **Mitigation:** `accept_license: true` is required; the licence id at the pinned revision and the accepting admin are in the `catalog.download.start` audit entry and in the model's `settings.origin`.
- **Test:** `catalog_download_requires_license_acceptance` (1.K).

#### T-CAT-08 Two runners on one job
- **STRIDE** T, D · **Attacker** — (a race between a running server and a `models` CLI, or two servers on one database) · **Sev** Med
- **Risk:** both write one partial file (a corrupt file that may still pass a check written for the other writer), register the model twice, or a model is registered for a job that reads `cancelled`.
- **Mitigation:** each process has a runner id; a job is taken with a conditional `UPDATE` (`claim`) and kept by renewing a lease (`catalog.job_lease`); `serve` resumes only jobs whose lease expired; a runner whose renewal fails stops without touching the row or files; partial files are written under an exclusive file lock and truncated only once it is held; cancelling is a conditional update that refuses `registering`; a late final update still records `model_id`.
- **Tests:** `a_job_has_one_runner_at_a_time`, `an_expired_lease_is_taken_over`, `partial_files_have_one_writer`, `cancel_is_refused_once_registration_started` (1.K review).

### TB4 / disk and database

#### T-DATA-01 Weak file permissions on DB and secrets
- **STRIDE** I, T · **Attacker** A5 (another local user) · **Sev** Med
- **Mitigation:** `data.dir` created 0700, JWT key 0600 (config.md); `*_FILE` secrets must not be world-readable (`doctor`). **GAP-17:** also create the SQLite file and its `-wal`/`-shm` files 0600, sidecar logs 0600, and have `doctor` check `data.dir`, the DB files, the key, `*_FILE` secrets, `manthan.toml` and `models_dir` (not group/world-writable).
- **Tests:** `data_dir_and_db_files_are_owner_only` (integration, 1.B/1.F: after `migrate` and one write, modes are 0700/0600 for dir, db, wal, shm and key; `data_dir_and_db_files_are_owner_only_under_any_umask` runs the same check in a child test process under umask 000, 002 and 022, set with `rustix::process::umask`, unix only); `doctor_fails_on_world_readable_secret_files` (doctor, 1.I: a `files` failure naming the file).

#### T-DATA-02 Database theft yields credentials
- **STRIDE** I · **Attacker** A5, backup theft · **Sev** Med
- **Mitigation:** passwords as Argon2id PHC; every token, key and code only as SHA-256 (db-schema.md § Conventions); prompts never stored.
- **Test:** `db_contains_no_plaintext_secrets` (e2e, 1.J). Action: after the full flow of `logs_contain_no_secrets_or_prompts`, dump every table as text. Expect: no password, token, key, code or prompt sentinel present.

#### T-DATA-03 Secrets in config, env dumps or git
- **STRIDE** I · **Attacker** A5, accidental sharing · **Sev** Med
- **Mitigation:** secrets only from env or `*_file`, never TOML (startup error); DB URL with a password refused in TOML; `Secret<String>` prints `<redacted>`; `config show` redacts (config.md § Secrets); `.env*`, `data/`, `models/` git-ignored (CLAUDE.md).
- **Tests (unit, 1.A):** `config_rejects_secret_in_toml` (e.g. `email.smtp.password` in the file → error naming the key); `config_rejects_db_url_with_password_in_toml`; `config_show_redacts_secrets` (all values from the secrets table print `<redacted>`); `secret_debug_impl_is_redacted`.

#### T-DATA-04 Audit-log tampering or early deletion
- **STRIDE** R, T · **Attacker** A4 · **Sev** Low
- **Mitigation:** append-only; no API to edit or delete entries; only the retention job deletes, after `privacy.audit_retention_days` (min 30) (db-schema.md, flags.md). Direct DB writes need A5 access (accepted).
- **Test:** `audit_retention_deletes_only_expired_entries` (integration, 1.B). Setup: fake clock, rows aged 29/31/400 days, retention 365. Expect: only the 400-day row is deleted. Plus a compile-level check: the audit repository trait has no update/delete-by-id method (reviewed in 1.0).

#### T-DATA-05 Quota bypass and usage integrity
- **STRIDE** T · **Attacker** A2, A3 · **Sev** Med
- **Mitigation:** daily token totals in memory, re-seeded at startup from `usage_events` (db-schema.md); cancelled and errored requests count the tokens produced (streaming.md); usage writes are batched so up to ~1 s may be lost on a crash (accepted).
- **Tests:** `cancelled_stream_tokens_count_toward_daily_quota` (integration, 1.E); `daily_tokens_reseeded_after_restart` (e2e, 1.J: use most of the quota, restart, next request over quota → 429 `tokens_per_day_exceeded`).

#### T-DATA-06 SQL injection
- **STRIDE** T, I · **Attacker** A2, A4 · **Sev** Med
- **Mitigation:** sqlx with bind parameters only; no string-built SQL (db-schema.md, 1.B). Search (`q` on `/admin/users`) uses bound `LIKE` with escaped `%`/`_`.
- **Test:** `admin_user_search_with_sql_metacharacters_is_literal` (integration, 1.B). Action: search `q = "' OR 1=1 --"` and `"%"`. Expect: matches only literal substrings; no error.

#### T-DATA-07 Bad values or cascades corrupt quota, expiry or history
- **STRIDE** T, R · **Attacker** A2, or a bug · **Sev** High
- **Threat:** negative token counts lower the quota sum; a count over 2^31 fails a whole usage batch on Postgres; text in an SQLite time column never expires; deleting a user wiped usage and redemption history; read-then-write over-redeems invites; a refresh token could have two children (R2-1 to R2-10).
- **Mitigation:** CHECKs, `RESTRICT`, unique and composite keys in `0001_init.sql`; repository rules in db-schema.md and interfaces.md.
- **Tests (integration, 1.B, SQLite and Postgres):** `schema_rejects_out_of_range_values`; `usage_batch_accepts_u32_max`; `user_with_usage_cannot_be_hard_deleted`; `anonymise_user_keeps_usage_history`; `refresh_rotation_creates_at_most_one_child` (20 concurrent rotations); `credentials_of_deleted_or_disabled_user_do_not_resolve`; `model_soft_delete_removes_aliases`; `email_normalization_is_engine_independent`.

### TB5 / local processes

#### T-LOCAL-01 Same-user local process reads all state
- **STRIDE** I, E · **Attacker** A5 running as the same macOS user · **Sev** Med
- **Threat:** any app or script the user runs can read `data.dir` (JWT key, DB), connect to loopback ports, and read the environment of Manthan's processes (`ps eww` shows `LLAMA_API_KEY` to the same user, R5-6).
- **Mitigation:** accepted for Phase 1 on a personal Mac: file modes stop *other* users, not the same user. **GAP-28** (decision): run `manthan-server` under a dedicated macOS service account via launchd (1.I) so the user's everyday apps are outside the boundary.
- **Test:** `doctor_reports_service_user_and_file_modes` (doctor, 1.I): the `files` check prints the running user and uid, the owner of `data.dir` and the modes; it warns when `data.dir` belongs to another user, and when the uid is a login account (501 and up on macOS, 1000 and up elsewhere) while `exposure.provider` is not `none`.

#### T-LOCAL-02 Local tampering with config or env flags
- **STRIDE** T · **Attacker** A5 · **Sev** Low
- **Mitigation:** `manthan.toml` `[flags]` is hot-reloaded, so write access to the file equals admin rights; keep it owner-writable only; `MANTHAN_FLAG_*` env is read once at start. File-layer changes are visible in `explain` as `source = file`.
- **Test:** `doctor_warns_group_or_world_writable_config` (doctor, 1.I): a config file with a group or other write bit is a `config` warning naming the file (unix).

#### T-LOCAL-03 Another local user poses as the tunnel
- **STRIDE** S · **Attacker** A5 (a different macOS user) · **Sev** Med
- **Threat:** the default `server.trusted_proxies` trusts loopback, so any local user can connect and forge `X-Forwarded-For`, avoiding per-IP limits and framing others in the audit log (R4-5).
- **Mitigation:** config.md § Who may set the client IP: Unix socket 0600, or a shared proxy secret; startup error when exposure is on with neither.
- **Tests:** `config_requires_unix_socket_or_proxy_secret_with_exposure` (unit, 1.A); `forwarded_header_ignored_without_proxy_secret`, `unix_socket_created_owner_only`, `proxy_secret_header_never_logged` (integration, 1.F).

### TB6 / outbound

#### T-EGR-01 Mail channel leaks tokens; header injection
- **STRIDE** I, T · **Attacker** A5 (reads logs), A1 (crafts names) · **Sev** Med
- **Threat:** `email.mailer = log` writes full reset/verify/invite links at info level into the main log (config.md), which conflicts with T-PRIV-01 and exit criterion 8, and anyone with log access can take over accounts. User-controlled `display_name` placed in mail headers or subjects can inject CRLF.
- **Mitigation:** SMTP needs the user's approval (CLAUDE.md); `email.smtp.tls` `none` only for loopback. **GAP-18:** the `log` mailer writes to `{data.dir}/mail.log` (0600), not the main log, and `doctor` warns when `log` is used with `exposure.provider != none`. **GAP-22:** `display_name`, invite `note`, waitlist `message` have max lengths and reject control characters (C0, C1, bidi overrides); the mailer never puts user text into headers except via `lettre`'s encoding.
- **Tests:** `log_mailer_writes_owner_only_mail_file` (integration, 1.C: link lands in `mail.log` mode 0600, not in captured tracing output); `display_name_control_chars_rejected` (integration, 1.C: `"Asha\r\nBcc: x@y"` → 400 `invalid_body`).

#### T-EGR-02 CAPTCHA verification bypass
- **STRIDE** S · **Attacker** A1 · **Sev** Low
- **Mitigation:** Turnstile tokens are verified server-side with `auth.turnstile.secret`; verification errors or timeouts fail closed (400 `captcha_failed`); the secret is env/file only.
- **Test:** `captcha_verifier_fails_closed_on_network_error` (integration, 1.C with an HTTP fake that times out).

#### T-SUP-01 Developer tooling runs attacker input
- **STRIDE** T, E · **Attacker** A5, A6 · **Sev** Med
- **Threat:** a planted `.part` symlink made the model download append to any file; a staged directory name became cargo flags; recipe arguments ran as shell; npm, Docker and Rust tools floated (R3-1 to R3-9).
- **Mitigation:** symlink and mode checks, https-only curl, validated crate names, positional `just` arguments, pinned versions and digests, `deny.toml` build-script allow-list, `plutil` for the plist.
- **Test:** `scripts/test-tooling.sh` (lint, part of `just check`) replays the attacks.

---

## Gaps / decisions needed

Change requests for 0.C's specs. Each is also a row in [`docs/phases/requests.md`](../phases/requests.md) (From: 0.D, Status: Open). "Decision" items need the user's choice; the others are concrete edits.

| GAP | Spec file | Change requested | Threats |
|---|---|---|---|
| GAP-01 | config.md, interfaces.md | Sidecar auth: the manager generates a random per-spawn key, passes it via `llama-server`'s API-key env var (not argv), sends it as bearer on every call; always pass `--no-webui`. Document in `[backends.llama_server]` and in the `Backend` trait's construction | T-SIDE-02, T-NET-04 |
| GAP-02 | config.md, api.md | Reserved `llama-server` flags rejected in `backends.llama_server.extra_args` and `[[models]].extra_args`; the canonical list (checked against `llama-server --help`, build 11146) is in [config.md § Sidecar hardening](config.md#sidecar-hardening-gap-01-gap-02). Admin API rejects `extra_args` and `api_key_env` | T-SIDE-03, T-ADM-02, T-PRIV-03 |
| GAP-03 | config.md | Per-provider client-IP rule: which header each of `tailscale-funnel`, `cloudflare-tunnel`, `reverse-proxy` must use, verified against real `tailscaled`/`cloudflared` in 1.I; behaviour when a trusted peer sends no header (log a warning once; per-IP limits fall back to the peer address); `doctor` end-to-end check | T-NET-03 |
| GAP-04 | config.md, flags.md | HTTP server limits: config `server.header_read_timeout` (e.g. 10s), `server.body_read_timeout` (e.g. 60s), `server.max_connections` (e.g. 512), `server.http2_max_concurrent_streams` (e.g. 32); flag `limits.stream_write_stall_timeout` (e.g. 30s) | T-DOS-04 |
| GAP-05 | api.md | Host allow-list on the main listener: host of `public_url`, loopback names/addresses, hosts of `exposure.extra_origins`; others → 421 (add `misdirected_request` to errors.md) or 400 | T-NET-04 |
| GAP-06 | api.md | Authorization uses the user's current role from the DB/cache, not the JWT `role` claim; a role change also revokes the user's session families | T-SESS-04 |
| GAP-07 | api.md, errors.md | Device approval shows request details: `GET /auth/device/lookup?user_code=` (jwt) → `{client_id, created_at, ip, expires_at, status}`; per-IP cap on wrong user codes in addition to the per-user cap | T-DEV-01, T-DEV-02 |
| GAP-08 | api.md, config.md | Request logging records path only, never the query string; preferably email/invite links carry secrets in the URL fragment (`#token=`, `#invite=`) | T-AUTH-07 |
| GAP-09 | api.md, errors.md | **Decision:** sign-up `409 email_taken` reveals accounts. Option A (recommended for Phase 1): keep it, rely on `auth.signup.per_ip_limit`, document as accepted. Option B: 202 "check your email" for both cases plus a "you already have an account" mail. **Mitigated:** user chose option B 2026-12-24 (request 10); flag `auth.signup.hide_existing_accounts`, default on; see T-AUTH-05 | T-AUTH-05 |
| GAP-10 | api.md | All mail (verify, reset, invite, waitlist) is enqueued and sent off the request path, so response time is the same whether or not the account exists | T-AUTH-05 |
| GAP-11 | api.md | Literal security headers: SPA CSP and JSON CSP as written in T-UI-01, `x-frame-options: DENY`, and no `server`/`x-powered-by` headers | T-UI-01, T-UI-02, T-EXPO-04 |
| GAP-12 | api.md, flags.md | Schema limits: flags `limits.max_schema_bytes` and `limits.max_schema_depth` for `response_format.json_schema` + tool `parameters`; only local `$ref` (`#/…`) | T-DOS-05, T-SSRF-03 |
| GAP-13 | api.md, flags.md | Image parts: MIME allow-list (png, jpeg, webp, gif), flag `limits.max_images` per request, max decoded bytes per image | T-SSRF-01 |
| GAP-14 | flags.md, api.md | Flag `privacy.expose_cached_tokens` (bool, default false); off → `prompt_tokens_details.cached_tokens` reported as 0 to clients | T-PRIV-04 |
| GAP-15 | flags.md | `ops.log_level`: dependency targets (`hyper`, `h2`, `reqwest`, `rustls`, `sqlx`, `tower_http`) clamped to `info` | T-PRIV-05 |
| GAP-16 | api.md | User object gets `prompt_logging: bool` (effective `privacy.log_prompts` for that user) | T-PRIV-02 |
| GAP-17 | config.md | File modes: SQLite db, `-wal`, `-shm`, sidecar logs 0600 regardless of umask; `doctor` checks `data.dir`, DB, key, `*_FILE`, `manthan.toml`, `models_dir` | T-DATA-01, T-LOCAL-02 |
| GAP-18 | config.md | `email.mailer = log` writes to `{data.dir}/mail.log` (0600), not the main log; `doctor` warns when `log` is used with a tunnel provider | T-EGR-01, T-PRIV-01 |
| GAP-19 | api.md, interfaces.md | Credential cache rule: revoke / disable / delete / `auth.api_keys.enabled` invalidate caches synchronously; positive cache TTL ≤ 5 s | T-KEY-03 |
| GAP-20 | flags.md | Flag `models.min_resident` (duration, e.g. `60s`): no eviction of a model loaded more recently; otherwise 503 `model_unavailable` + `Retry-After` | T-DOS-06 |
| GAP-21 | api.md | `/readyz` result cached ~2 s; `/auth/device/code` per-IP limit and max pending codes per IP stated (values or flags) | T-DOS-08 |
| GAP-22 | api.md | Free-text fields (`display_name`, invite `note`, waitlist `message`, override `note`, model `display_name`): max lengths and no control/bidi characters → 400 `invalid_body` | T-EGR-01, T-UI-01 |
| GAP-23 | flags.md, api.md | Login backoff semantics: during backoff return 429 without hashing; counter key (account vs account + IP); success resets; recommend backoff only for IPs that failed | T-AUTH-02, T-AUTH-01 |
| GAP-24 | api.md, config.md | `telemetry.metrics.token` compared in constant time; missing/wrong → 401 | T-KEY-04, T-EXPO-01 |
| GAP-25 | interfaces.md | An `AttemptLimiter` (or `RateLimiter`) trait for login/sign-up/device/resend counters, in-memory in Phase 1, using `Clock`, so 1.C and 1.E share one implementation and tests can fake time | T-AUTH-01, T-SIGN-01, T-DEV-02 |
| GAP-26 | docs/phases/PHASE-1-server-mvp.md (coordinator) | 1.C says `SameSite=Lax` cookies; ADR-0007 and api.md say `Strict`. Align 1.C to `Strict` | T-CSRF-01 |
| GAP-27 | config.md | `auth.password.hash_queue_timeout` (e.g. 5s): waiting for the hash semaphore longer than this → 429 `too_many_attempts` with `Retry-After` | T-AUTH-03 |
| GAP-28 | docs/ops (1.I), ADR-0014 | **Decision:** run `manthan-server` and sidecars under a dedicated macOS service account (recommended before public exposure) or accept same-user risk for testing | T-LOCAL-01, T-SIDE-04 |
| GAP-29 | api.md | State the client obligation: browser clients serialise `/auth/refresh` (one in flight per family); the server keeps strict reuse detection with no grace window | T-CSRF-03 |

Also resolved here, as the specs asked: **`invite_invalid` message** (errors.md "message says which"): reason text is allowed, except unknown codes get the generic message (T-SIGN-02). **User-code brute force** (db-schema.md "limited by expiry and rate limits"): bound computed in T-DEV-02. **`/metrics` and `/admin` exposure** (ADR-0014, ADR-0016): `/metrics` not public (T-EXPO-01); `/admin/*` stays reachable through the tunnel because it is fully authenticated (T-ADM-01); the SPA can be switched off with `features.admin_ui`.

## How Phase 1 uses this file
- 1.C, 1.D, 1.E, 1.F, 1.G, 1.H, 1.I write the tests named here in their own crates; each test's doc comment names its threat ID.
- 1.J adds a check that every test name in this file exists in the workspace (`cargo test -- --list` plus the vitest and doctor test lists) and fails otherwise.
- A new route, flag or config key that touches a boundary above needs a threat row here in the same change (definition of done).
