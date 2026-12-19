# Phase 0 red-team results

Red-team pass requested by the user on 2026-12-19, after Phase 0 approval. Five attacker agents ran on this Mac, all locally: R1 protocol types, R2 database, R3 tooling/supply chain/CI, R4 design (auth/flags/quotas), R5 live llama-server sidecar. Fixes land on branch `fix/p0-redteam`; the Phase 1 coordinator merges it.

Status per finding: **Open**, **Fixed** (commit) or **Accepted** (reason).

## R4: design review (read-only)

| ID | Sev | Finding | Fix to apply (spec) | Status |
|---|---|---|---|---|
| R4-1 | High | A stolen JWT or refresh cookie mints a 365-day API key that survives password reset | api.md: `POST /v1/me/api-keys` needs `current_password` or `auth_time` ≤ 5 min (ADR-0007 `auth_time` claim). Password reset revokes all API keys; password change offers it, on by default. Device sessions cannot create keys or invites. Email on key creation. Add T-SESS-06 | Open |
| R4-2 | High | Device-flow phishing gives the attacker a full admin session | Device sessions get 403 `device_session_not_allowed` on `/admin/*` (flag `auth.device_flow.allow_admin`, default false). No `verification_uri_complete` pre-fill for admins. Warning on the approve page. T-DEV-01 raised to High | Open |
| R4-3 | High | A leaked admin invite gives instant, unverified admin; a second admin survives the reset | `role=admin` invites must be email-locked with `max_uses=1`. Unverified users get 403 `email_not_verified` on `/admin/*` and `/v1/me/invites`. Audit alert when an admin user is created. T-SIGN-05 raised | Open |
| R4-4 | Med-High | IPv6 address rotation defeats per-IP limits, allowing distributed password guessing | Per-IP buckets keyed on IPv4 /32 and IPv6 /64. New flag `auth.login.max_failures_per_account_global`; past it, require CAPTCHA (no lockout). Breached-password check moved earlier | Open |
| R4-5 | Med | Another macOS user on loopback counts as a trusted proxy and can spoof X-Forwarded-For | With a tunnel provider, listen on a 0600 Unix socket, or require a proxy shared-secret header (`server.proxy_secret_file`). Add T-LOCAL-03 | Open |
| R4-6 | Med | A lost refresh response revokes the whole token family | Idempotent replay for 10 s: the same old token from the same client returns the same successor if it is unused. Revoke only if the successor was used | Open |
| R4-7 | Low | `account_disabled` confirms the password was correct | Return `invalid_credentials`; record "disabled" only in the audit log | Open |
| R4-8 | Low | CSRF cookie lacks the `__Host-` prefix | Rename to `__Host-manthan_csrf` | Open |

Not covered by R4: concurrent reservation of daily tokens, SSE header injection, SPA XSS sinks.
