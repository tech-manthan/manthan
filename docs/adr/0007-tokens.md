# ADR-0007: Tokens: EdDSA access JWTs, rotating opaque refresh tokens, hashed API keys

- **Status:** Accepted
- **Date:** 2026-12-19
- **Deciders:** project owner (ARCHITECTURE-PLAN §1.3; PHASE-0 table)

## Context

Three kinds of callers: the web admin UI (browser, cookies), the `manthan` CLI/agent/editor
(device-code login, then bearer tokens) and apps/SDKs using OpenAI-style API keys
(ARCHITECTURE-PLAN §1.3). The server is reachable from the public internet (ADR-0014), so stolen
tokens must be short-lived or revocable, and a database leak must not reveal usable credentials.

## Decision

**Access tokens**
- JWT signed with **EdDSA (Ed25519)**, header `alg = "EdDSA"`, `kid` set. Lifetime **15 minutes**
  (flag `auth.session.access_ttl`, capped at 15 min).
- Claims: `iss` = `public_url` from config, `aud` = `"manthan"`, `sub` = public user ID (`usr_…`),
  `sid` = session ID (`ses_…`), `role`, `auth_time` (last password check, copied on refresh), `iat`, `exp`, `jti`. No personal data beyond that.
- The signing key is a secret loaded from a file or env (never TOML, never git). Key rotation by
  `kid`: new key signs, old public keys stay accepted until their tokens expire.
- Verification rejects other algorithms (no `none`, no HS*), wrong `iss`/`aud`, and expired tokens
  (small clock-skew allowance, e.g. 30 s).

**Refresh tokens**
- **Opaque** 256-bit random value (CSPRNG), base64url; only its **SHA-256 hash** is stored in
  `sessions`.
- **Rotated on every use**: refresh returns a new pair and invalidates the old token. Re-use of an
  already-rotated token revokes the whole session family (theft detection) and is audit-logged.
  One exception (2026-12-19, red team R4-6): the same client repeating a refresh within 10 s gets
  the same successor again if it is still unused, so a lost response does not log the user out.
- Revocable server-side (logout, admin revoke, password reset revokes all sessions
  and all API keys). Idle and
  absolute lifetimes are flags (proposed defaults: 30 days idle, 90 days absolute).
- Browser: refresh token in an `HttpOnly; Secure; SameSite=Strict` cookie scoped to `/auth`; the
  access token is held in memory by the SPA. Cookie routes need CSRF protection (threat model).
- CLI/agent: obtained via OAuth 2.0 Device Authorization Grant (RFC 8628) and stored in the OS
  keychain where available. Such sessions cannot use `/admin/*` (flag, default off) and cannot create
  API keys or invites (red team R4-1, R4-2).

**API keys**
- Format: **`mk_live_<random>`**, where `<random>` is 32 bytes from a CSPRNG encoded as base62
  (~43 chars). `mk_test_` is reserved for non-production instances. Shown to the user **once**.
- Stored as: `prefix` = the first 12 characters after `mk_live_` (indexed, unique, shown in UI
  as `mk_live_ab12cd34ef56…`) for lookup, and `hash` = **SHA-256 of the full key**, compared in
  constant time. A fast hash is correct here because keys are high-entropy, unlike passwords.
- Keys carry scopes, optional expiry, `last_used_at`, and can be revoked; every create/revoke is
  audit-logged. Sent as `Authorization: Bearer mk_live_…` exactly like OpenAI keys.
- Creating a key needs a password check within the last 5 minutes, and the owner is mailed. Password
  reset revokes all keys; password change does so by default (red team R4-1).
- The `mk_` prefix makes keys detectable by secret scanners. This supersedes the `fk_live_`
  example in ARCHITECTURE-PLAN §1.3.

## Consequences

- Access checks are stateless and fast; revocation latency is at most the access TTL (15 min);
  refresh/API-key checks hit the DB (cacheable briefly).
- Database theft yields only hashes of high-entropy secrets: useless for login.
- Ed25519 keys are small and fast; we must ship key management (generate on first run via
  `manthan-server`, rotate, document backup).
- Exact flag names and defaults are fixed in `docs/specs/flags.md`; endpoint shapes in
  `docs/specs/api.md`.

## Alternatives considered

- **HS256 JWTs:** shared secret; any verifier could mint tokens. Rejected.
- **RS256/ES256:** fine, but larger keys/signatures and easier to misuse than Ed25519.
- **Opaque access tokens only (DB lookup on every request):** simplest revocation, but a DB hit
  per streamed request; can be revisited if instant revocation is required.
- **PASETO:** good design, smaller ecosystem and tooling; JWT is what clients and IdPs expect.
- **API keys hashed with Argon2:** unnecessary for 256-bit random secrets and too slow per request.
