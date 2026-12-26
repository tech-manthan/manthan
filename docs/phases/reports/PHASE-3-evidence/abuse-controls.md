# Abuse controls audit (2026-12-26)

Checked against the launch checklist item "CAPTCHA, sign-up rate limits, per-plan caps, report and
ban tools, optional moderation hook", on `main` at `1e7c14f` plus the fix on this branch.

| Control | State | Where (code) | Default |
|---|---|---|---|
| Sign-up mode | Built | flag `auth.signup.mode` (`open`, `invite_only`, `approval`, `closed`); waitlist and invites in `crates/manthan-auth/src/service/signup.rs`, `invites.rs` | `invite_only` |
| CAPTCHA on sign-up and waitlist | Built (Cloudflare Turnstile) | `crates/manthan-auth/src/captcha.rs` (server-side check, fails closed); called from `service/signup.rs` `may_join` | off (`auth.signup.captcha`) |
| CAPTCHA on login | Built: asked for once an account passes `auth.login.max_failures_per_account_global` failures over all addresses | `service/login.rs` lines 143–209 | follows `auth.signup.captcha` |
| CAPTCHA on email sign-in links and codes | Built | `service/signin/email_login.rs` line 66 | as above |
| hCaptcha | Reserved value, refused (`invalid_flag_value`) | catalogue description of `auth.signup.captcha` | n/a |
| CAPTCHA on provider sign-in | Not possible (redirect flow); the per-address limit below stands in | | |
| Sign-up rate limit per address | Built (IPv6 grouped by /64) | `service/signup.rs` lines 63–85; now also for accounts made on first provider sign-in (`service/signin/external.rs`, this branch) | 5 per 1 h (`auth.signup.per_ip_limit`, `auth.signup.per_ip_window`) |
| Email domain allow and deny lists | Built, for sign-up and provider accounts | `service/signup.rs` `may_join`; `service/signin/external.rs` `create_external_account` | empty |
| Email verification | Built; unverified users refused on admin routes | `service/signup.rs`, threat T-SIGN-05 tests | on |
| Login backoff and lockout | Built | `crates/manthan-auth/src/limiter.rs`; flags `auth.login.*` | 5 per account, 20 per address per 15 min |
| Per-plan caps | Built: requests per minute, tokens per day, streams at once, max context, max output tokens, allowed models, highest priority; monthly token quotas and org budgets | table `plans` (`crates/manthan-db/migrations/0001_init.sql` lines 25–50); `crates/manthan-router/src/quota.rs`, `limits.rs`; organisations in `crates/manthan-gateway/src/orgs.rs` | plans `free`, `member`, `admin` seeded; monthly quotas off (`plans.monthly_quota.enabled`) |
| Per-key and global limits | Built | flags `limits.max_concurrent_per_key` (4), `limits.max_output_tokens`, `limits.max_request_bytes`, `ops.queue.*`; `files.storage_per_user_mb` | on |
| Disable (ban) a user | Built: console **People** → Disable, or `PATCH /admin/users/{user_id}` `{"status":"disabled"}`; sessions revoked, tokens and keys refused | `service/users.rs` lines 241–288; `service/sessions.rs` 201–204 | |
| Revoke keys, sign out everywhere, delete, anonymise | Built | `crates/manthan-gateway/src/admin.rs`; routes `/admin/api-keys/{key_id}`, `/admin/users/{user_id}/revoke-sessions`, `/anonymise` | |
| Kill switches | Built: all API keys (`auth.api_keys.enabled`), maintenance mode (`ops.maintenance.enabled`), each sign-in method | `crates/manthan-flags/src/catalogue.rs` | |
| Ban and kill switches from the command line | Built: flags (`manthan-server flags set`) and `manthan-server admin disable-user`, `enable-user`, `sign-out`, `revoke-keys` (`--email`), audited as `cli` | `crates/manthan-server/src/cli.rs`, `commands.rs` `ban_tools`; test `admin_disable_enable_sign_out_and_revoke_keys_by_email` | requests 232, 308 |
| Abuse reports | Built: `POST /v1/reports` (signed-in sessions; chat, message, shared link or person; reason and a note up to 2,000 chars; no self-reports; daily cap), `GET /admin/reports` (filters status and kind, with an excerpt and the owner), `POST /admin/reports/{report_id}/resolve` (dismiss, or resolve with no action, revoke the shared link or disable the owner; audited `report.resolve`; once only). Console **People** → **Reports**; **Report** in the web chat on shared pages and under answers. Erasure removes the reporter and their note. Migration `0013_abuse_report_actions` | `crates/manthan-gateway/src/reports.rs`, `crates/manthan-db/src/reports.rs`, `sql/reports.rs`; tests `crates/manthan-gateway/tests/gateway/reports.rs`, db suite `abuse::*` | off (`abuse.reports.enabled`), 10 per day (`abuse.reports.per_day`) |
| Moderation hook | Built: the newest user turn of chat/completions, responses, messages and web chat sends is checked with an OpenAI-format `/v1/moderations` endpoint from config `[abuse.moderation]` (url, api_key_env, model, timeout 3 s) before it reaches a model. Flagged: `400 content_flagged`, counted as refused, audit `moderation.flagged` with categories only. Check failed: `503 moderation_unavailable`, or passed with a warning when `abuse.moderation.fail_open` is on. Tested against a local fake endpoint only | `crates/manthan-gateway/src/moderation.rs`; set-up guide `docs/site/.../admin/moderation.md` | off (`abuse.moderation.enabled`), fail closed |
| Audit trail of admin actions | Built | `audit_log`, `privacy.audit_retention_days` (365) | |
| Abuse signals in metrics | Built: `manthan_rate_limited_total`, `manthan_auth_failures_total`, per-user usage in the console | `docs/site/.../admin/uptime-and-status.md` lists alerts | |

## Gaps

1. **Reports**: built (requests 230, 300–303, 309).
2. **Moderation hook**: built (requests 231, 304–307). The server ships no guard model; the set-up
   guide shows a self-hosted one behind a small adapter (check its licence first).
3. **Command-line ban tools**: built (requests 232, 308).
4. **Disposable email domains** (Low): only hand-made deny lists; a shipped list of throwaway
   domains would help open sign-up. Not filed: the deny list flag covers it by hand.
5. **IP block list** (Low): no address block list; Cloudflare in front (if the user moves to
   Cloudflare Tunnel) or Funnel cannot block either. Not filed yet; the per-address limits cover
   bursts.

## Fixed here

Accounts made on first sign-in with a social or company provider now count toward the per-address
sign-up limit (see `security-review.md` S-1, test
`external_sign_up_counts_toward_the_per_ip_limit`).

## Recommended settings before `auth.signup.mode = open`

```
auth.signup.captcha            = "turnstile"   # with auth.turnstile.site_key and secret in config
auth.signup.per_ip_limit       = 3
auth.signup.hide_existing_accounts = true
plans.open_signup              = "free"        # check its limits: small rpm and tokens per day
plans.monthly_quota.enabled    = true
abuse.reports.enabled          = true
abuse.moderation.enabled       = true          # optional, with [abuse.moderation] url set
```
