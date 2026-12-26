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
| Ban and kill switches from the command line | Partly: flags yes (`manthan-server flags set`), disable user and revoke keys no | `crates/manthan-server/src/cli.rs` | request 232 |
| Abuse reports | **Not built**: table `abuse_reports` and repo exist (`crates/manthan-db/src/reports.rs`), flags `abuse.reports.enabled` and `abuse.reports.per_day` exist, the routes are placeholders (`crates/manthan-gateway/src/planned.rs` lines 130–135) | | request 230 |
| Moderation hook | **Not built**: flag `abuse.moderation.enabled` exists, nothing reads it, no moderation model setting | | request 231 |
| Audit trail of admin actions | Built | `audit_log`, `privacy.audit_retention_days` (365) | |
| Abuse signals in metrics | Built: `manthan_rate_limited_total`, `manthan_auth_failures_total`, per-user usage in the console | `docs/site/.../admin/uptime-and-status.md` lists alerts | |

## Gaps

1. **Reports** (Medium): needed so users can flag content; request 230.
2. **Moderation hook** (Medium, optional by the checklist): request 231. A small classifier model
   (for example a Qwen-based guard model; check its licence first, see `model-licences.md`) checked
   before answering, behind the flag, failing open or closed by a setting.
3. **Command-line ban tools** (Low): request 232.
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
abuse.reports.enabled          = true          # once request 230 is built
```
