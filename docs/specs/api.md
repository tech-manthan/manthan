# HTTP API (Phase 1 contract)

This is the hand-written contract. The OpenAPI document generated with `utoipa` (ADR-0011) must match it, and a CI test diffs the route list. Errors are in [errors.md](errors.md), SSE framing in [streaming.md](streaming.md), and flags in [flags.md](flags.md). The Rust types for every body are in `manthan-protocol` (module named per section).

## General rules

- **Base URL:** `{public_url}` from config. Nothing in this API names a host or port.
- **JSON only.** Every `POST`/`PUT`/`PATCH` needs `content-type: application/json` (otherwise 415 `unsupported_media_type`). Responses are `application/json; charset=utf-8` unless stated.
- **Timestamps** in JSON are **Unix seconds** (integers), as in OpenAI (`created`, `created_at`, `expires_at`). `null` means "never" or "not yet".
- **Ids** are public ids (`usr_…`, `key_…`, … see [db-schema.md](db-schema.md#public-ids)). OpenAI-compatible objects keep OpenAI's id shapes: `chatcmpl-…`, `cmpl-…`, and the model name for models.
- **Request ids:** the server sets `x-request-id: req_…` on every response. A client-sent `x-request-id` is recorded as `client_request_id` in logs, never trusted as the id.
- **Pagination** (all list endpoints except `/v1/models` and `/v1/flags`): query `limit` (1–200, default 50) and `after` (the `last_id` of the previous page). Newest first. Response:
  ```json
  { "object": "list", "data": [ … ], "has_more": true, "last_id": "usr_01jf…" }
  ```
- **Body size:** `/v1/*` model routes: flag `limits.max_request_bytes`. All other routes: 64 KiB.
- **CORS:** allowed origins are the origin of `public_url` plus `exposure.extra_origins`. Credentials are allowed only for those origins. Preflight responses are cached for 10 min.
- **Security headers** (GAP-11), exactly:
  - every response: `x-content-type-options: nosniff`, `referrer-policy: no-referrer`, `x-frame-options: DENY`, and `strict-transport-security: max-age=31536000` when `public_url` is https. **No** `server` or `x-powered-by` header.
  - JSON and SSE responses: `content-security-policy: default-src 'none'; frame-ancestors 'none'`.
  - Documentation responses (`/docs` and `/docs/*`): `content-security-policy: default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; img-src 'self' data:; connect-src 'self'; font-src 'self'; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'`. The only addition to the SPA policy is `'wasm-unsafe-eval'`, which the in-browser search (Pagefind) needs to compile its WebAssembly module; it does not allow `eval` of strings. No `unsafe-inline`: the build check refuses inline scripts, inline styles and style attributes.
  - SPA responses (`{ui.base_path}/*`, and `/`, which serves the front page): `content-security-policy: default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self'; font-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'`. No `unsafe-inline`, no `unsafe-eval`. When a captcha is configured (`auth.turnstile.site_key` and the secret are set), and only then, the widget's origin `auth.turnstile.script_origin` (default `https://challenges.cloudflare.com`) is added as `script-src 'self' <origin>` and a `frame-src <origin>` directive is inserted after `font-src`; nothing else changes. Without it, a login that needs a captcha (after `auth.login.max_failures_per_account_global`) could not be completed in the SPA, so failed-login spraying would lock the owner out (1.H review M2).
- **Host allow-list** (GAP-05): the main listener accepts only a `Host` (or HTTP/2 `:authority`) equal to the host of `public_url`, a loopback name or address (`localhost`, `127.0.0.1`, `[::1]`, any port), or a host of `exposure.extra_origins`. Anything else → 421 `misdirected_request`. Generated links never use the request's `Host`; they come from `public_url`.
- **Request logging** (GAP-08) records the method, the **path without the query string**, the status, the latency and the request id. Query strings, bodies and auth headers are never logged. Email and invite links carry their secrets in the URL **fragment** (`#token=`, `#invite=`), which never reaches the server; the SPA reads it and POSTs it.
- **Free-text fields** (GAP-22) are trimmed, may not contain control characters (Unicode category Cc) or bidi controls (U+202A–U+202E, U+2066–U+2069), and are limited to: `display_name` 100 chars, invite `note` 500, waitlist `message` 1000, flag override `note` / rule `description` 500, model `display_name` 100, API key `name` 100. Violations → 400 `invalid_body` with `param`.
- **Mail is asynchronous** (GAP-10): verify, reset, invite and waitlist mails are queued and sent off the request path, so a response never waits on SMTP and its timing does not show whether an account exists.
- **Maintenance:** while `ops.maintenance.enabled` is on, the model routes, `/auth/signup`, `/auth/login`, `/auth/waitlist` and `/auth/device/*` return 503 `maintenance`. Admin, `/auth/refresh`, `/v1/me*`, `/v1/flags` and the health routes keep working.

## Authentication

| Name in tables | Credential | Where it is accepted |
|---|---|---|
| `none` | — | public |
| `key` | `Authorization: Bearer mk_live_…` (API key) with the scope named in the table | `/v1/*` model routes, `/v1/flags`, `GET /v1/me` |
| `jwt` | `Authorization: Bearer <access JWT>` (ADR-0007; `sub` = `usr_…`, `sid` = `ses_…`, `role`, `auth_time`) | `/v1/*`, `/admin/*`, `/auth/device/approve`, `/auth/verify-email/resend`, `/auth/password/change` |
| `admin` | `jwt` whose user has role `admin` **and** a verified email (otherwise 403 `email_not_verified`, whatever `auth.email_verification.required` says; R4-3). **API keys are never accepted on `/admin/*`** (403 `api_key_not_allowed`), nor are device-flow sessions (403 `device_session_not_allowed`, unless flag `auth.device_flow.allow_admin`; R4-2) | `/admin/*` |
| `cookie` | refresh cookie `manthan_refresh` + CSRF check | `/auth/refresh`, `/auth/logout` (browser mode) |

Either `key` or `jwt` works wherever both are listed ("key\|jwt"). The server tells them apart by the `mk_` prefix. Before every request, the user behind a credential must be `active` and not deleted; an access JWT whose session family was revoked is rejected (the server checks the `sid` against an in-memory revocation set kept in sync with the DB).

- **Role comes from the DB, not the token** (GAP-06). The JWT `role` claim is informational only. `admin` checks use the user's current role from the user cache. Changing a user's role, disabling or deleting them also revokes all their session families.
- **Credential caches** (GAP-19). API-key and user lookups may be cached for at most **5 s**. Revoking a key, disabling or deleting a user, revoking sessions, and turning off `auth.api_keys.enabled` invalidate the affected cache entries **synchronously** before the admin call returns, so the next request is refused (test `api_key_revoke_takes_effect_on_next_request`). Negative results are not cached.

- **Device-flow sessions are limited** (R4-1, R4-2). A session with `client_kind = device` gets 403 `device_session_not_allowed` on `/admin/*` (unless the flag `auth.device_flow.allow_admin` is on) and, always, on `POST /v1/me/api-keys`, `POST /v1/me/invites`, `/auth/password/change` and `/auth/device/approve`. The server reads `client_kind` from the session, not from a token claim.
- **Recent login** (R4-1). `auth_time` is when the user last proved their password in this session family. A refresh copies it unchanged.
- **Every credential lookup** joins `users` with `deleted_at IS NULL AND status = 'active'` (R2-9), so a key or token of a deleted user does not resolve even if its own row was not revoked.

### Browser sessions, cookies and CSRF

Following ADR-0007, the SPA keeps the **access token in memory** and sends it as `Authorization: Bearer`. Only the refresh token lives in a cookie. So **only two routes read cookies** (`/auth/refresh` and `/auth/logout`), and these are the only routes that need CSRF protection. No `/v1/*` or `/admin/*` route reads cookies, so ambient credentials can never authorise them.

**Client obligation for refresh** (GAP-29): a browser client must run at most **one** `/auth/refresh` per session family at a time (the SPA serialises refreshes across tabs, for example with a Web Lock or `BroadcastChannel`). A lost response must not log the user out (R4-6), so there is one narrow exception to reuse detection, **idempotent replay**: if the same old token is presented again within `auth.session.refresh_replay_window` (default 10 s) by the same client (same `client_kind`, same user agent, same IP key), and its successor has not been used, the server returns the **same** successor pair. It never issues a second successor. Any other reuse (window passed, different client, successor already rotated, or the server restarted) revokes the family. The pair is held in memory only, never in the database.

Cookies set by login, signup and refresh (browser mode):

| Cookie | Attributes | Content |
|---|---|---|
| `manthan_refresh` | `HttpOnly; Secure; SameSite=Strict; Path=/auth` (host-only, no `Domain`) | refresh token |
| `__Host-manthan_csrf` | `Secure; SameSite=Strict; Path=/` (**not** HttpOnly) | random 32 bytes base64url, rotated on every refresh |

The `__Host-` prefix makes browsers refuse the cookie unless it is `Secure`, `Path=/` and has no `Domain`, so a sibling host cannot plant one (R4-8).
The `Secure` attribute is dropped only when `public_url` is plain `http` on a loopback host (local development); the CSRF cookie is then named `manthan_csrf`, because browsers reject a `__Host-` cookie without `Secure`.
A cookie route request passes the CSRF check only when **all** hold: (1) header `x-csrf-token` equals the CSRF cookie (constant-time comparison); (2) the `Origin` header, if present, is an allowed origin, and if `Origin` is absent, `Sec-Fetch-Site` is `same-origin` or absent; (3) the content type is JSON. Otherwise the route returns 403 `csrf_failed`.

**Token delivery.** `/auth/login`, `/auth/signup` and `/auth/refresh` take `"token_delivery": "cookie" | "body"` (default `cookie`):
- `cookie` (browser): the refresh token goes only into the cookie, and the body returns the access token and the CSRF token.
- `body` (CLI, scripts): the body returns both tokens, and no cookies are set. Refresh and logout then take `refresh_token` in the body, so no cookie is involved and CSRF does not apply.

Token response, used by login, signup, refresh and device token:
```json
{
  "token_type": "Bearer",
  "access_token": "eyJhbGciOiJFZERTQSIsImtpZCI6Ii4uLiJ9...",
  "expires_in": 900,
  "refresh_token": "only in body mode",
  "csrf_token": "only in cookie mode",
  "user": { "…": "User object, see GET /v1/me" }
}
```

### Never proxied
The gateway calls the sidecar's `/health`, `/props`, `/slots`, `/metrics`, `/tokenize` and `/v1/models` itself, and never forwards a client to them or copies their bodies into a response (R5-4: `/props` holds the local model path, build and chat template). There is no pass-through route.

## Endpoint index

**203 endpoints** in total: 92 served since Phase 1 (8 health/meta/UI/docs/public + 5 OpenAI + 1 flags + 7 me + 15 auth + 56 admin), and rows 93–203, the Server v1 contract ([server-v1.md](server-v1.md)). Rows 120–155 (organisations and SCIM) are served behind their flags. Until its feature lands, each other row of 93–203 checks the caller as its auth column says and then answers 403 `feature_disabled` (`param` = its first flag) while all its flags are off and 501 `not_implemented` once one is on; rows without a flag answer 501. Also served now, behind their flags: rows 183–189 (§ Rerank, § Audio transcriptions, § Files). New auth kinds: `scim token` (an organisation's SCIM bearer token), `worker token` (an inference worker's bearer token, config `cluster.workers`), and `none, or jwt for org shares`.

| # | Method | Path | Auth | Notes |
|---|---|---|---|---|
| 1 | GET | `/healthz` | none | liveness |
| 2 | GET | `/readyz` | none | readiness |
| 3 | GET | `/metrics` | metrics listener / admin | Prometheus |
| 4 | GET | `/openapi.json` | jwt (none if `api.openapi.public`) | generated spec |
| 5 | GET | `/` | none | while `features.admin_ui` is on: the public front page (the SPA's `index.html`) when `features.front_page` is on, else 302 to `{ui.base_path}/`. See § Public info |
| 6 | GET | `{ui.base_path}/*` | none | embedded SPA (static files, `index.html` fallback) |
| 7 | POST | `/v1/chat/completions` | key[inference]\|jwt | stream + non-stream |
| 8 | POST | `/v1/completions` | key[inference]\|jwt | legacy; flag `features.legacy_completions` |
| 9 | POST | `/v1/embeddings` | key[inference]\|jwt | flag `features.embeddings` |
| 10 | GET | `/v1/models` | key[inference]\|jwt | |
| 11 | GET | `/v1/models/{model}` | key[inference]\|jwt | |
| 12 | GET | `/v1/flags` | key[flags:read]\|jwt | client-visible flags |
| 13 | GET | `/v1/me` | key[me:read]\|jwt | |
| 14 | GET | `/v1/me/api-keys` | jwt | |
| 15 | POST | `/v1/me/api-keys` | jwt | key shown once |
| 16 | DELETE | `/v1/me/api-keys/{key_id}` | jwt | revoke |
| 17 | GET | `/v1/me/invites` | jwt | only if `who_can_invite = members` (admins: always) |
| 18 | POST | `/v1/me/invites` | jwt | |
| 19 | DELETE | `/v1/me/invites/{invite_id}` | jwt | revoke own invite |
| 20 | GET | `/auth/config` | none | public sign-up settings |
| 21 | POST | `/auth/signup` | none | |
| 22 | POST | `/auth/login` | none | |
| 23 | POST | `/auth/logout` | cookie \| body token | |
| 24 | POST | `/auth/refresh` | cookie \| body token | |
| 25 | POST | `/auth/verify-email` | none (token) | |
| 26 | POST | `/auth/verify-email/resend` | jwt | |
| 27 | POST | `/auth/password/forgot` | none | always 202 |
| 28 | POST | `/auth/password/reset` | none (token) | |
| 29 | POST | `/auth/password/change` | jwt | |
| 30 | POST | `/auth/waitlist` | none | |
| 31 | POST | `/auth/device/code` | none | RFC 8628 |
| 32 | POST | `/auth/device/token` | none | RFC 8628 error format |
| 33 | POST | `/auth/device/approve` | jwt | |
| 34 | GET | `/auth/device/lookup` | jwt | details shown before approving |
| 35–43 | | `/admin/users…` | admin | 9 endpoints |
| 44–47 | | `/admin/invites…` | admin | 4 |
| 48–50 | | `/admin/waitlist…` | admin | 3 |
| 51–60 | | `/admin/models…`, `/admin/model-aliases…` | admin | 10 |
| 61–65 | | `/admin/plans…` | admin | 5 |
| 66–74 | | `/admin/flags…` | admin | 9 |
| 75–76 | | `/admin/usage…` | admin | 2 |
| 77 | GET | `/admin/audit` | admin | |
| 78 | GET | `/admin/stats` | admin | dashboard numbers |
| 79 | POST | `/admin/users/{user_id}/anonymise` | admin | erasure |
| 80–88 | | `/admin/catalog…` | admin | 9; model catalog (1.K), flags `models.catalog.enabled`, `models.ollama.import_enabled` |
| 89 | GET | `/docs/{path}` | none | embedded documentation site (static pages and the search index); flag `features.docs`. See § Documentation site |
| 90 | GET | `/admin/email/status` | admin | mailer in use and delivery health (request 128) |
| 91 | POST | `/admin/email/test` | admin | send a test mail; flag `email.test.per_hour` |
| 92 | GET | `/public/info` | none | what the front page shows; flag `features.front_page`. See § Public info |
| 93 | GET | `/auth/providers` | none | sign-in methods that are on; password, passkey, email and external providers for the sign-in page (enabled providers whose flag is on) |
| 94 | POST | `/auth/mfa/verify` | none | complete the second sign-in step; after 202 `mfa_required` from any sign-in route: `{challenge_id, code}` or `{challenge_id, recovery_code}`; after a set-up during sign-in, `{challenge_id}` alone; 400 `invalid_token` for an expired or used challenge (five wrong codes use it up), 401 `invalid_credentials` for a wrong code; flag `auth.mfa.totp.enabled` |
| 95 | POST | `/auth/totp/setup` | jwt, or none with `{challenge_id}` of a 202 with `setup_required: true` | start authenticator app setup; 409 `already_exists` when one is on; 403 `feature_disabled` (`param` `secrets.sealing_key`) without a sealing key; flag `auth.mfa.totp.enabled` |
| 96 | POST | `/auth/totp/enable` | jwt, or none with `{challenge_id}` as for setup | confirm the authenticator app; answers recovery codes, shown once; flag `auth.mfa.totp.enabled` |
| 97 | POST | `/auth/totp/disable` | jwt | turn off the authenticator app; needs a code or the password; refused while `auth.mfa.required` applies; flag `auth.mfa.totp.enabled` |
| 98 | POST | `/auth/recovery-codes/regenerate` | jwt | new recovery codes; flag `auth.mfa.totp.enabled` |
| 99 | POST | `/auth/passkeys/register/start` | jwt | start adding a passkey; flag `auth.providers.passkey.enabled` |
| 100 | POST | `/auth/passkeys/register/finish` | jwt | finish adding a passkey; flag `auth.providers.passkey.enabled` |
| 101 | POST | `/auth/passkeys/login/start` | none | start a passkey sign-in; also a second step; flag `auth.providers.passkey.enabled` |
| 102 | POST | `/auth/passkeys/login/finish` | none | finish a passkey sign-in (no second step: a passkey is two factors); passkeys made for an earlier `public_url` host are refused; flag `auth.providers.passkey.enabled` |
| 103 | GET | `/v1/me/passkeys` | jwt | own passkeys; `outdated: true` for passkeys made for an earlier `public_url` host; flag `auth.providers.passkey.enabled` |
| 104 | PATCH | `/v1/me/passkeys/{passkey_id}` | jwt | rename a passkey; flag `auth.providers.passkey.enabled` |
| 105 | DELETE | `/v1/me/passkeys/{passkey_id}` | jwt | remove a passkey; 409 `last_sign_in_method` for the last sign-in method; flag `auth.providers.passkey.enabled` |
| 106 | POST | `/auth/email-login/start` | none | send a sign-in link or code; always 202, whether or not the address has an account; flag `auth.providers.magic_link.enabled`, `auth.providers.email_code.enabled` |
| 107 | POST | `/auth/email-login/finish` | none | sign in with the link or code; flag `auth.providers.magic_link.enabled`, `auth.providers.email_code.enabled` |
| 108 | GET | `/auth/sso/{provider}/start` | none | start company or social sign-in; 302 to the provider; 404 for an unknown or disabled provider; needs `secrets.sealing_key`; flag `auth.providers.social.enabled`, `auth.providers.oidc.enabled`, `auth.providers.saml.enabled` |
| 109 | GET | `/auth/callback/{provider}` | none | return from the provider; OIDC and OAuth; sets the cookies and answers 302 to the web UI; a pending second step goes to `{ui}/login#mfa=<challenge_id>&methods=…&setup=0|1`, an error to `{ui}/login#error=<code>`; flag `auth.providers.social.enabled`, `auth.providers.oidc.enabled`, `auth.providers.saml.enabled` |
| 110 | POST | `/auth/callback/{provider}` | none | return from the provider (form post); SAML POST binding and `response_mode=form_post`; flag `auth.providers.social.enabled`, `auth.providers.oidc.enabled`, `auth.providers.saml.enabled` |
| 111 | GET | `/auth/saml/{provider}/metadata` | none | SAML service provider metadata; XML; not built yet (SAML waits for an XML-signature library that passes `cargo deny`): 403 `feature_disabled` while the flag is off, 501 when on; flag `auth.providers.saml.enabled` |
| 112 | POST | `/auth/ldap/{provider}/login` | none | sign in with a directory password; 429 after 10 failures per user name or client address in 15 minutes; flag `auth.providers.ldap.enabled` |
| 113 | GET | `/v1/me/identities` | jwt | linked external sign-ins; flag `auth.providers.social.enabled`, `auth.providers.oidc.enabled`, `auth.providers.saml.enabled`, `auth.providers.ldap.enabled` |
| 114 | DELETE | `/v1/me/identities/{identity_id}` | jwt | unlink an external sign-in; 409 `last_sign_in_method` for the last sign-in method; flag `auth.providers.social.enabled`, `auth.providers.oidc.enabled`, `auth.providers.saml.enabled`, `auth.providers.ldap.enabled` |
| 115 | GET | `/admin/identity-providers` | admin | list identity providers (config and admin ones) |
| 116 | POST | `/admin/identity-providers` | admin | add an identity provider; secret stored sealed (403 `feature_disabled`, `param` `secrets.sealing_key`, without a key); settings are checked by building the provider (400 `invalid_body`); secrets in `settings` are refused; 409 `already_exists` for a taken slug; 501 `not_implemented` for `kind: saml` |
| 117 | GET | `/admin/identity-providers/{idp_id}` | admin | one identity provider |
| 118 | PATCH | `/admin/identity-providers/{idp_id}` | admin | change an identity provider; `secret` replaces, `clear_secret` removes; config providers: only `enabled` (else 409 `read_only_resource`) |
| 119 | DELETE | `/admin/identity-providers/{idp_id}` | admin | remove an identity provider; 409 `read_only_resource` for config providers |
| 120 | GET | `/v1/orgs` | jwt | own organisations; flag `orgs.enabled` |
| 121 | POST | `/v1/orgs` | jwt | create an organisation; flag `orgs.self_create` unless admin; flag `orgs.enabled` |
| 122 | GET | `/v1/orgs/{org_id}` | jwt | one organisation; viewer; flag `orgs.enabled` |
| 123 | PATCH | `/v1/orgs/{org_id}` | jwt | change an organisation; admin of the org; flag `orgs.enabled` |
| 124 | DELETE | `/v1/orgs/{org_id}` | jwt | delete an organisation; owner; flag `orgs.enabled` |
| 125 | GET | `/v1/orgs/{org_id}/members` | jwt | members; viewer; flag `orgs.enabled` |
| 126 | POST | `/v1/orgs/{org_id}/members` | jwt | add a member; admin; flag `orgs.enabled` |
| 127 | PATCH | `/v1/orgs/{org_id}/members/{user_id}` | jwt | change a member's role; admin; owners by owners; flag `orgs.enabled` |
| 128 | DELETE | `/v1/orgs/{org_id}/members/{user_id}` | jwt | remove a member; admin, or the member; 409 for the last owner; flag `orgs.enabled` |
| 129 | GET | `/v1/orgs/{org_id}/teams` | jwt | teams; flag `orgs.enabled` |
| 130 | POST | `/v1/orgs/{org_id}/teams` | jwt | create a team; admin; flag `orgs.enabled` |
| 131 | PATCH | `/v1/orgs/{org_id}/teams/{team_id}` | jwt | change a team; admin; flag `orgs.enabled` |
| 132 | DELETE | `/v1/orgs/{org_id}/teams/{team_id}` | jwt | delete a team; admin; flag `orgs.enabled` |
| 133 | GET | `/v1/orgs/{org_id}/teams/{team_id}/members` | jwt | team members; flag `orgs.enabled` |
| 134 | POST | `/v1/orgs/{org_id}/teams/{team_id}/members` | jwt | add a team member; admin; must be in the org; flag `orgs.enabled` |
| 135 | DELETE | `/v1/orgs/{org_id}/teams/{team_id}/members/{user_id}` | jwt | remove a team member; admin; flag `orgs.enabled` |
| 136 | GET | `/v1/orgs/{org_id}/usage` | jwt | organisation usage; admin; per team; flag `orgs.enabled` |
| 137 | GET | `/v1/orgs/{org_id}/scim-tokens` | jwt | sCIM tokens; admin; flag `orgs.scim.enabled` |
| 138 | POST | `/v1/orgs/{org_id}/scim-tokens` | jwt | create a SCIM token; admin; token shown once; flag `orgs.scim.enabled` |
| 139 | DELETE | `/v1/orgs/{org_id}/scim-tokens/{token_id}` | jwt | revoke a SCIM token; admin; flag `orgs.scim.enabled` |
| 140 | GET | `/admin/orgs` | admin | all organisations; flag `orgs.enabled` |
| 141 | POST | `/admin/orgs` | admin | create an organisation for someone; `owner_email` required; flag `orgs.enabled` |
| 142 | GET | `/scim/v2/ServiceProviderConfig` | scim token | sCIM capabilities; SCIM bodies and errors; flag `orgs.scim.enabled` |
| 143 | GET | `/scim/v2/ResourceTypes` | scim token | sCIM resource types; flag `orgs.scim.enabled` |
| 144 | GET | `/scim/v2/Schemas` | scim token | sCIM schemas; flag `orgs.scim.enabled` |
| 145 | GET | `/scim/v2/Users` | scim token | sCIM users of the org; `filter=userName eq "…"`; flag `orgs.scim.enabled` |
| 146 | POST | `/scim/v2/Users` | scim token | provision a user; flag `orgs.scim.enabled` |
| 147 | GET | `/scim/v2/Users/{scim_id}` | scim token | one SCIM user; flag `orgs.scim.enabled` |
| 148 | PUT | `/scim/v2/Users/{scim_id}` | scim token | replace a SCIM user; flag `orgs.scim.enabled` |
| 149 | PATCH | `/scim/v2/Users/{scim_id}` | scim token | change a SCIM user; `active: false` removes the membership; flag `orgs.scim.enabled` |
| 150 | DELETE | `/scim/v2/Users/{scim_id}` | scim token | deprovision a user; removes the membership, keeps the account; flag `orgs.scim.enabled` |
| 151 | GET | `/scim/v2/Groups` | scim token | sCIM groups (teams); flag `orgs.scim.enabled` |
| 152 | POST | `/scim/v2/Groups` | scim token | create a team from a group; flag `orgs.scim.enabled` |
| 153 | GET | `/scim/v2/Groups/{scim_id}` | scim token | one SCIM group; flag `orgs.scim.enabled` |
| 154 | PATCH | `/scim/v2/Groups/{scim_id}` | scim token | change a group's members; flag `orgs.scim.enabled` |
| 155 | DELETE | `/scim/v2/Groups/{scim_id}` | scim token | delete a team; flag `orgs.scim.enabled` |
| 156 | GET | `/v1/conversations` | jwt | own conversations; `q` needs `chat.search.enabled`; flag `features.web_chat_ui` |
| 157 | POST | `/v1/conversations` | jwt | start a conversation; flag `features.web_chat_ui` |
| 158 | GET | `/v1/conversations/{conversation_id}` | jwt | a conversation and its messages; flag `features.web_chat_ui` |
| 159 | PATCH | `/v1/conversations/{conversation_id}` | jwt | rename, pin, archive, move; flag `features.web_chat_ui` |
| 160 | DELETE | `/v1/conversations/{conversation_id}` | jwt | delete a conversation; also its shares and artifacts; flag `features.web_chat_ui` |
| 161 | POST | `/v1/conversations/{conversation_id}/messages` | jwt | send a message and get the answer; SSE `conversation` events; usage endpoint `web_chat`; flag `features.web_chat_ui` |
| 162 | POST | `/v1/conversations/{conversation_id}/messages/{message_id}/regenerate` | jwt | answer again (a new branch); flag `chat.branches.enabled` |
| 163 | POST | `/v1/conversations/{conversation_id}/stop` | jwt | stop the answer being written; flag `features.web_chat_ui` |
| 164 | GET | `/v1/conversations/{conversation_id}/export` | jwt | export a conversation; `format=markdown|json`; flag `chat.export.enabled` |
| 165 | GET | `/v1/conversations/{conversation_id}/artifacts` | jwt | artifacts of a conversation; every version; flag `chat.artifacts.enabled` |
| 166 | GET | `/v1/conversations/{conversation_id}/shares` | jwt | share links of a conversation; flag `chat.share.org.enabled`, `chat.share.public.enabled` |
| 167 | POST | `/v1/conversations/{conversation_id}/shares` | jwt | share a conversation; token shown once; flag `chat.share.org.enabled`, `chat.share.public.enabled` |
| 168 | DELETE | `/v1/shares/{share_id}` | jwt | revoke a share link; flag `chat.share.org.enabled`, `chat.share.public.enabled` |
| 169 | GET | `/public/shares/{token}` | none, or jwt for org shares | open a shared conversation; org shares need a member's JWT; 404 when revoked; flag `chat.share.org.enabled`, `chat.share.public.enabled` |
| 170 | GET | `/v1/projects` | jwt | own projects; flag `chat.projects.enabled` |
| 171 | POST | `/v1/projects` | jwt | create a project; flag `chat.projects.enabled` |
| 172 | GET | `/v1/projects/{project_id}` | jwt | one project; flag `chat.projects.enabled` |
| 173 | PATCH | `/v1/projects/{project_id}` | jwt | change a project; flag `chat.projects.enabled` |
| 174 | DELETE | `/v1/projects/{project_id}` | jwt | delete a project; its chats stay, outside any project; flag `chat.projects.enabled` |
| 175 | POST | `/v1/projects/{project_id}/files` | jwt | attach a file to a project; flag `chat.projects.enabled` |
| 176 | DELETE | `/v1/projects/{project_id}/files/{file_id}` | jwt | detach a file from a project; flag `chat.projects.enabled` |
| 177 | GET | `/v1/me/memory` | jwt | what the chat remembers; flag `chat.memory.enabled` |
| 178 | POST | `/v1/me/memory` | jwt | add a memory; flag `chat.memory.enabled` |
| 179 | DELETE | `/v1/me/memory` | jwt | forget everything; flag `chat.memory.enabled` |
| 180 | DELETE | `/v1/me/memory/{memory_id}` | jwt | forget one memory; flag `chat.memory.enabled` |
| 181 | GET | `/v1/me/chat-settings` | jwt | own chat settings; flag `features.web_chat_ui`. `theme` is deprecated: the account's choice (row 204), `system` until chosen |
| 182 | PATCH | `/v1/me/chat-settings` | jwt | change own chat settings; flag `features.web_chat_ui`. `theme` is deprecated: it sets the account's choice, as row 205 does |
| 183 | POST | `/v1/rerank` | key[inference]\|jwt | rerank documents; scope `inference`; usage endpoint `rerank`; flag `features.rerank` |
| 184 | POST | `/v1/audio/transcriptions` | key[inference]\|jwt | transcribe audio; multipart; usage endpoint `transcriptions`; flag `features.audio_transcriptions` |
| 185 | POST | `/v1/files` | key[inference]\|jwt | upload a file; multipart; `files.max_bytes`, `files.storage_per_user_mb`; flag `features.files` |
| 186 | GET | `/v1/files` | key[inference]\|jwt | own files; flag `features.files` |
| 187 | GET | `/v1/files/{file_id}` | key[inference]\|jwt | one file; flag `features.files` |
| 188 | DELETE | `/v1/files/{file_id}` | key[inference]\|jwt | delete a file; flag `features.files` |
| 189 | GET | `/v1/files/{file_id}/content` | key[inference]\|jwt | download a file; `Content-Disposition: attachment`, never rendered inline; flag `features.files` |
| 190 | POST | `/v1/responses` | key[inference]\|jwt | create a response; usage endpoint `responses`; flag `features.responses_api` |
| 191 | GET | `/v1/responses/{response_id}` | key[inference]\|jwt | a stored response; flag `features.responses_api` |
| 192 | DELETE | `/v1/responses/{response_id}` | key[inference]\|jwt | delete a stored response; flag `features.responses_api` |
| 193 | POST | `/v1/messages` | key[inference]\|jwt | anthropic-style messages; Anthropic error body; usage endpoint `messages`; flag `features.anthropic_messages` |
| 194 | POST | `/internal/workers/register` | worker token | register an inference worker; worker token; flag `ops.workers.registration` |
| 195 | POST | `/internal/workers/heartbeat` | worker token | worker heartbeat; flag `ops.workers.registration` |
| 196 | GET | `/admin/workers` | admin | inference workers, by name; a worker silent past `ops.workers.heartbeat_timeout` shows `down` |
| 197 | DELETE | `/admin/workers/{worker_id}` | admin | remove a worker (204); audited `worker.remove` |
| 198 | GET | `/admin/cluster` | admin | replicas and the shared store (`ClusterStatus`): mode, replicas seen recently with the jobs each leads, whether Valkey answers; one node on a single server |
| 199 | POST | `/v1/reports` | jwt | report abuse (sessions only, not API keys); `abuse.reports.per_day`; flag `abuse.reports.enabled` |
| 200 | GET | `/admin/reports` | admin | abuse reports (`status`, `kind`, `limit`, `after`); not gated by the flag, so earlier reports stay reachable |
| 201 | POST | `/admin/reports/{report_id}/resolve` | admin | resolve or dismiss, with action none/revoke_share/disable_user; audited `report.resolve`; 409 `already_decided`; not gated by the flag |
| 202 | GET | `/public/status` | none | public service status; flag `ops.status_page.enabled` |
| 203 | DELETE | `/v1/conversations` | jwt | delete all own personal conversations (not org ones); answers the count; flag `features.web_chat_ui` |
| 204 | GET | `/v1/me/preferences` | jwt | own preferences: `{"object":"preferences","theme":"light"\|"dark"\|"system"\|null}`; `null` until chosen (pages follow `ui.theme.mode`) |
| 205 | PATCH | `/v1/me/preferences` | jwt | change own preferences: `{"theme":"light"\|"dark"\|"system"}`; fields left out stay; anything else 400 `invalid_body`; answers like 204 |
| 206 | GET | `/admin/connectors` | admin | MCP connectors of the web chat (`Connector`), by name; secrets never returned (`has_secret`) |
| 207 | POST | `/admin/connectors` | admin | add a connector: `name`, `title`, `url` (Streamable HTTP), `auth` none/bearer/oauth_client_credentials, write-only `secret` (sealed; 403 `feature_disabled` `secrets.sealing_key` without a key), `oauth`, `allowed_plans`, `allowed_roles`, `read_only_tools`, `log_arguments`; audited `connector.create`; 409 `already_exists` for a taken name |
| 208 | GET | `/admin/connectors/{connector_id}` | admin | one connector |
| 209 | PATCH | `/admin/connectors/{connector_id}` | admin | change the given fields; a new `url` forgets the listed tools; `auth: none` removes the secret; audited `connector.update` |
| 210 | DELETE | `/admin/connectors/{connector_id}` | admin | remove; 204; audited `connector.delete` |
| 211 | POST | `/admin/connectors/{connector_id}/test` | admin | `initialize` + `tools/list` through the address guard; stores the tools; `ConnectorTest` with `ok` and `error` (an unreachable server is not an HTTP error); audited `connector.test` |
| 212 | POST | `/v1/conversations/{conversation_id}/tool-calls/{call_id}/approval` | jwt | `{"decision":"allow"\|"deny"}` for a connector tool call that waits (event `tool` with `status: waiting`); `{"object":"tool_call.approval","accepted":bool}`, false when none waits on this replica; flag `features.web_chat_ui` |
| 213 | POST | `/v1/me/export` | jwt | download own data as one JSON file (§ Own data); 5 per hour per person; audited `user.export`; flag `features.account_export` |
| 214 | POST | `/v1/me/delete` | jwt | delete and erase own account (§ Own data): `{"confirm": "<the account's email>", "current_password"}`; needs a recent sign-in; 409 `last_owner`; 422 `invalid_state_change` for the last admin; 204; audited `user.delete` and `user.anonymise`; flag `features.account_delete` |
| 215 | GET | `/v1/agent/policy` | key[flags:read]\|jwt | the coding agent's org settings: the flag `agent.policy` for the caller, a settings file as JSON (§ Agent policy) |
| 216 | POST | `/v1/agent/web_search` | key[inference]\|jwt | the coding agent's web search through the server's provider; 404 while `web_search.provider` is `off` or `chat.tools.web_search.enabled` is off for the caller (§ Agent web search) |

Still not planned: session listing, the Batch API.

---

## Health and meta

### `GET /healthz`
Is the process alive. Always 200 while the HTTP server runs: `{"status":"ok"}`. No dependencies are checked.

### `GET /readyz`
200 `{"status":"ready"}` when all of these hold: (1) the DB answers `SELECT 1` within 1 s; (2) every enabled model with `load_mode = always` is `ready`; (3) at least one enabled model exists and every enabled `on_demand` model is loadable (its file exists under `backends.models_dir`, or its remote URL is configured). Models served only by registered workers (`openai_compat` with neither `url` nor `path`) are left out of checks 2 and 3, because workers come and go; they still count toward "at least one enabled model". Otherwise 503 in the error format with code `not_ready`; `message` is only the name of the first failing check (`database`, `models`, `valkey`), never paths or model names. In cluster mode a fourth check asks Valkey (`PING` within 1 s) and fails as `valkey`. Admins see per-check detail in `GET /admin/stats`. The result is cached for 2 s, so a flood of `/readyz` cannot load the DB (GAP-21).

### `GET /metrics`
Prometheus text format (`text/plain; version=0.0.4`). Served on the **metrics listener** `telemetry.metrics.bind` (default loopback, which tunnels do not forward; optional bearer `telemetry.metrics.token`, compared in constant time; missing → 401 `missing_credentials`, wrong → 401 `invalid_access_token`; GAP-24). Without a token, the metrics listener also answers 421 `misdirected_request` unless `Host` is `localhost` or an IP address (with or without port), so a rebound DNS name cannot read it (T-NET-04; request 62). On the main listener, `/metrics` needs `admin`, so it **is not public**. The flag `ops.metrics.enabled` turns both off. Metric names are in ADR-0016 and [streaming.md](streaming.md#client-disconnect).

### `GET /openapi.json`
The OpenAPI 3.1 document generated from the code. Needs `jwt` unless the flag `api.openapi.public` is on (default off, so the route list is not advertised publicly). Its path list is the route table above (a CI test diffs the two). Request and response bodies are component schemas generated from the `manthan-protocol` types (`utoipa::ToSchema`, behind that crate's `openapi` feature): every `/v1` and `/auth` endpoint with a body, and the admin endpoints whose bodies are protocol types. Paged lists are inline `ListPage` objects, every operation's `default` response is `ErrorBody`, and streaming endpoints list their chunk type under `text/event-stream`. Open string enums are `string` with the known values as examples, and public ids are `string` with a prefix pattern. Bodies defined only in the gateway (admin model create, plan create/update, alias set, rule create, catalog) and the device endpoints' form encodings are described in this document only. Unknown-field maps (`extra`) are not in the schemas.

---

## OpenAI-compatible routes

These follow the OpenAI API reference (checked 2026-12-19), so the official SDKs work unchanged. Differences are listed explicitly. The Rust types are in `manthan_protocol::openai`.

### Model resolution (all model routes)
`model` is a model `name` or an alias. It is resolved to an enabled model that the caller's plan may use (the model is in the plan's `allowed_models` **and** the plan is in the flag `models.<name>.allowed_plans`). An unknown or disabled model → 404 `model_not_found`; known but not allowed → 403 `model_not_allowed`. A model without the needed capability (`chat`, `completions`, `embeddings`) → 400 `unsupported_parameter` with `param: "model"`. Responses carry `x-manthan-model: <resolved name>`, and the `model` field in the body is the resolved name.

### Priority
Optional request header `x-manthan-priority: interactive | agent | batch`. The default is the API key's `priority` (JWT callers: `interactive`). A value above the plan's `priority_max` is clamped, or rejected with `priority_not_allowed` if the flag `ops.queue.reject_priority_overreach` is on.

Optional request headers `x-manthan-org: org_…` and `x-manthan-team: team_…` (while `orgs.enabled` is on; ignored otherwise): the request acts in that organisation, under the org's plan when it has one, its monthly budget (`orgs.budgets.enabled`) and with `org_id`/`team_id` in its usage event. The caller must be a member whose role may use models (else 404, or 403 `org_role_required` for a viewer); the team must be one of the org's teams the caller is in (else 404); a team without an org is 400 `invalid_body`. An API key bound to an org always acts in it; naming another org is 404, and with `orgs.enabled` off such a key gets 403 `feature_disabled`. `GET /v1/models` lists what the acting org's plan allows. Over a monthly cap: 429 `tokens_per_day_exceeded` with `param` `tokens_per_month` (plan, `plans.monthly_quota.enabled`) or `budget_tokens_per_month` (org budget) and `Retry-After` until the next UTC month.

### Rate-limit headers
Model routes return the OpenAI header names, computed from the caller's plan:
`x-ratelimit-limit-requests`, `x-ratelimit-remaining-requests`, `x-ratelimit-reset-requests` (e.g. `"12s"`), `x-ratelimit-limit-tokens`, `x-ratelimit-remaining-tokens`, `x-ratelimit-reset-tokens` (the token values are per UTC day). Every 429 carries `retry-after` (seconds).

### Unknown fields
- **Requests:** unknown top-level fields are **accepted** (newer SDKs send new parameters). Fields named in the flag `api.extra_params_allowlist` (default `top_k`, `min_p`, `repeat_penalty`) are forwarded to the backend. That flag can only choose from a fixed list in the code (`manthan_protocol::openai::FORWARDABLE_PARAMS`: `top_k` 0–1000, `min_p` 0–1, `typical_p` 0–1, `repeat_penalty` 0–2, `repeat_last_n` 0–4096). Each value is checked for type and range, and a bad one → 400 `invalid_body` with `param` (R1-4). All others are dropped and their **names** logged at debug level. Unknown fields *inside* known objects (messages, tools, content parts) are dropped while parsing.
- **Backend control parameters never pass** (R1-2, R5-1 to R5-3): `n_predict`, `n_keep`, `ignore_eos`, `id_slot`, `slot_id`, `n_probs`, `t_max_predict_ms`, `cache_prompt`, `lora`, `grammar`, `samplers`, `chat_template_kwargs` and everything else not listed above. Request types never serialize `extra`; the backend body is built from typed fields, `backend_params()`, and the values the gateway owns ([config.md § Backend request body](config.md#backend-request-body-r1-2-r5-1)).
- **Parsing limits** (R1-1). Besides the body size, the parser itself refuses over-large requests before they use memory: at most 10 000 messages, 256 parts per message, 1000 tools, 64 unknown top-level fields, 32 768 JSON values in all schemas and unknown fields together, 2048 inputs and 1 048 576 token ids (`manthan_protocol::limits`). Over → 400 `invalid_body`. Duplicate keys are refused. Bodies are parsed only while holding one of `limits.max_concurrent_parses` permits, and after authentication.
- **Range checks** (R1-5). `validate()` on each request type checks the ranges in the tables below, and answers `invalid_body` or `unsupported_parameter` with `param`.
- **Responses:** fields the backend adds (for example llama-server `timings`) are passed through unchanged. SDKs ignore unknown fields.
- The protocol types keep unknown fields in an `extra` map (`#[serde(flatten)]`), so they round-trip. Request types keep unknown top-level fields in `extra` for logging their names only.

### `POST /v1/chat/completions`
Auth `key[inference]|jwt`; the email must be verified if `auth.email_verification.required`.

Request (supported fields; everything else follows "unknown fields" above):

| Field | Type | Notes |
|---|---|---|
| `model` | string | required |
| `messages` | array | required, 1 to `limits.max_messages` entries. Roles: `system`, `developer` (treated like system), `user`, `assistant`, `tool`. `function` (deprecated) and any other role → 400 `invalid_body` with `param: "messages[N].role"` and a message naming the role |
| `messages[].content` | string \| array of parts \| null | Parts: `{"type":"text","text"}`, `{"type":"image_url","image_url":{"url","detail"}}` (needs the model's `vision` capability and flag `features.vision`; `url` must be a `data:` URL with MIME type `image/png`, `image/jpeg`, `image/webp` or `image/gif` and valid base64; at most `limits.max_images` images per request and `limits.max_image_bytes` decoded bytes each (GAP-13); **http(s) URLs are rejected** unless the flag `features.vision_remote_urls` is on, and then the server fetches the image itself with the address checks of § Image URLs; every other scheme is rejected). `input_audio` and `file` → 400 `unsupported_content_part`. `content` may be null on assistant messages with `tool_calls` |
| `messages[].name` | string | optional |
| `messages[].tool_calls` | array | assistant only: `[{"id","type":"function","function":{"name","arguments"}}]` |
| `messages[].tool_call_id` | string | tool messages, required there |
| `messages[].refusal`, `reasoning_content` | string | assistant; accepted and passed on |
| `max_completion_tokens` / `max_tokens` | int | either one; `max_completion_tokens` wins if both are given. Default = plan `max_output_tokens`. Over the cap → 400 `max_tokens_too_large` |
| `temperature` | number 0–2 | |
| `top_p` | number 0–1 | |
| `n` | int | only `1`; other values → `unsupported_parameter` |
| `stop` | string \| array (≤ 4) | |
| `stream` | bool | default false |
| `stream_options` | `{"include_usage": bool}` | |
| `presence_penalty`, `frequency_penalty` | number −2..2 | |
| `seed` | int | |
| `logprobs` | bool | Flag `features.logprobs` (default off: `true` → 403 `feature_disabled`; R5-3) |
| `top_logprobs` | int 0–20 | needs `logprobs: true` |
| `logit_bias` | map token id → −100..100 | |
| `tools` | array ≤ `limits.max_tools` | `[{"type":"function","function":{"name","description","parameters","strict"}}]`. Names match `^[a-zA-Z0-9_-]{1,64}$`. Flag `features.tools`. Schema limits as for `response_format` |
| `tool_choice` | `"none"` \| `"auto"` \| `"required"` \| `{"type":"function","function":{"name"}}` | |
| `parallel_tool_calls` | bool | passed through |
| `response_format` | `{"type":"text"}` \| `{"type":"json_object"}` \| `{"type":"json_schema","json_schema":{"name","description","schema","strict"}}` | Flag `features.json_schema`. Enforced by the backend's grammar (llama-server converts JSON Schema to a grammar). This schema plus all tool `parameters` are limited to `limits.max_schema_bytes` in total and `limits.max_schema_depth` nesting, and `$ref` may only point inside the schema (`#/…`); otherwise 400 `invalid_response_format` / `invalid_tools` before the backend is called (GAP-12) |
| `user`, `metadata`, `store`, `service_tier`, `reasoning_effort`, `modalities`, `prediction`, `audio`, `web_search_options` | | accepted; `user` is logged (hashed) for abuse tracing. The others are ignored in Phase 1 (`reasoning_effort` is forwarded) |

Non-streaming response `200` (fields that OpenAI always sends, `logprobs` and `finish_reason` per choice and `content` in the message, are always present, possibly `null`; `refusal`, `tool_calls` and `reasoning_content` appear only when set). **`system_fingerprint` is always stripped**: llama-server fills it with its build id (`b11146-…`), which would tell any caller the exact backend version. Clients treat the field as optional, and Phase 3 may fill it with a Manthan-chosen value behind a flag:
```json
{
  "id": "chatcmpl-01jfz3k8w6e9taq4r5s7v8x0yz",
  "object": "chat.completion",
  "created": 1797638400,
  "model": "main-chat",
  "choices": [
    {
      "index": 0,
      "message": { "role": "assistant", "content": "Hello!" },
      "logprobs": null,
      "finish_reason": "stop"
    }
  ],
  "usage": {
    "prompt_tokens": 12, "completion_tokens": 3, "total_tokens": 15,
    "prompt_tokens_details": { "cached_tokens": 0 },
    "completion_tokens_details": { "reasoning_tokens": 0 }
  }
}
```
`usage.prompt_tokens_details.cached_tokens` is always reported as `0` unless the flag `privacy.expose_cached_tokens` is on, because prefix-cache hits would otherwise reveal other users' prompts (GAP-14).
With tool calls, `message.content` is `null`, `message.tool_calls` is `[{"id":"call_…","type":"function","function":{"name":"get_weather","arguments":"{\"city\":\"Pune\"}"}}]`, and `finish_reason` is `"tool_calls"`. Tool-call `id`s from the backend are kept; if the backend sends none, the gateway generates `call_<24 random alphanumerics>`.

**Malformed tool-call arguments pass through unchanged.** `function.arguments` is a string produced by the model and may be invalid JSON or may not match the tool's `parameters`. The gateway does not parse, repair, or reject it (OpenAI behaves the same way); validating it is the client's job. In streams the fragments are forwarded as they arrive ([streaming.md](streaming.md)). `MockBackend` can emit malformed arguments so 1.F tests this path.

Streaming: `200 text/event-stream` with `chat.completion.chunk` events, exactly as in [streaming.md](streaming.md).

Errors: 400 `invalid_json`, `invalid_body`, `unsupported_parameter`, `unsupported_content_part`, `context_length_exceeded`, `max_tokens_too_large`, `invalid_tools`, `invalid_response_format`; 401; 403 `insufficient_scope`, `email_not_verified`, `model_not_allowed`, `feature_disabled`, `priority_not_allowed`; 404 `model_not_found`; 413; 429 `rate_limit_exceeded`, `tokens_per_day_exceeded`, `concurrency_limit_exceeded`, `queue_full`; 502 `backend_error`; 503 `model_unavailable`, `maintenance`, `shutting_down`; 504 `queue_timeout`, `backend_timeout`.

### `POST /v1/completions`
Legacy text completion. Behind the flag `features.legacy_completions`; the model needs the `completions` capability.
Request: `model`, `prompt` (string, array of strings, array of token ids, or array of token-id arrays; batch arrays → only 1 element allowed in Phase 1, otherwise `unsupported_parameter`), `max_tokens` (default 16 as in OpenAI, capped like chat), `temperature`, `top_p`, `n` (=1), `stream`, `stream_options`, `stop`, `echo`, `logprobs` (int 0–5), `suffix` (→ `unsupported_parameter` unless the backend supports infill), `seed`, `presence_penalty`, `frequency_penalty`, `logit_bias`, `best_of` (=1), `user`.
Response `200`:
```json
{
  "id": "cmpl-01jfz3k8w6e9taq4r5s7v8x0yz",
  "object": "text_completion",
  "created": 1797638400,
  "model": "main-chat",
  "choices": [ { "text": " world", "index": 0, "logprobs": null, "finish_reason": "length" } ],
  "usage": { "prompt_tokens": 2, "completion_tokens": 16, "total_tokens": 18 }
}
```
Streaming chunks have the same shape with `object: "text_completion"` and partial `text`. Errors: as for chat.

### `POST /v1/embeddings`
Behind the flag `features.embeddings`; the model needs the `embeddings` capability. Not queued behind chat requests: embeddings have their own queue per model.
Request: `model`, `input` (string, array of strings, array of token ids, or array of token-id arrays; at most 2048 items), `encoding_format` (`float` default | `base64`), `dimensions` (only if the model supports it, otherwise `unsupported_parameter`), `user`.
Response `200`:
```json
{
  "object": "list",
  "data": [ { "object": "embedding", "index": 0, "embedding": [0.0023064255, -0.009327292] } ],
  "model": "embed-small",
  "usage": { "prompt_tokens": 8, "total_tokens": 8 }
}
```
With `encoding_format: "base64"`, `embedding` is a base64 string of little-endian f32 values.

### Image URLs (`features.vision_remote_urls`)
With the flag on, an `image_url` part may be an `http://` or `https://` URL. After admission the server fetches it once and hands the model a `data:` URL; the engine never fetches anything. Checks, in order (config `[images]`, config.md):
- no credentials in the URL; the host is resolved and **every** address must be public: loopback, private (RFC 1918, ULA), link-local, carrier-grade NAT, multicast, documentation, benchmark, broadcast, reserved and unspecified addresses are refused (IPv4 written as IPv6 is checked as IPv4) unless in `images.fetch_allowed_networks`;
- the connection goes to the checked address only (no second DNS lookup), with no proxy and no cookies; at most `images.fetch_max_redirects` redirects, each checked the same way; the whole fetch within `images.fetch_timeout`;
- the answer must be 200 with `Content-Type` PNG, JPEG, WebP or GIF, at most `limits.max_image_bytes`, and its first bytes must match that type.
Any failure → 400 `unsupported_content_part`, `param` = the part's `…image_url.url`, with a message that says why but carries no upstream text.

### `POST /v1/rerank`
Flag `features.rerank`; scope `inference`; a model with the `rerank` capability (llama-server `--reranking`, or an `openai_compat` engine with a `/rerank` route such as vLLM). Body limit `limits.max_request_bytes`.
Request: `{"model", "query", "documents": [string, 1–1000], "top_n"?: ≥1, "return_documents"?: bool}`. Empty `query`, no or too many `documents`, `top_n: 0` → 400 `invalid_body` with `param`. A model without `rerank` → 400 `unsupported_parameter`, `param` `model`.
Response: `{"id": "rerank-…", "model": <public name>, "results": [{"index", "relevance_score", "document"?: {"text"}}], "usage": {"total_tokens"}}`, best first (ties by position), cut to `top_n`. The engine is always asked for every score; `document` is filled from the request, never from the engine. Usage endpoint `rerank`; `total_tokens` counts as prompt tokens for quotas.

### `POST /v1/audio/transcriptions`
Flag `features.audio_transcriptions`; scope `inference`; `multipart/form-data` (any other content type → 415). Fields: `file` (required; at most `files.max_bytes`, else 413 `request_too_large` with `param` `files.max_bytes`), `model` (required; a model with the `transcription` capability, served by a whisper.cpp sidecar or an `openai_compat` engine's `/audio/transcriptions`), `language` (ISO 639-1; default: detected), `prompt`, `response_format` (`json` default, `text`, `verbose_json`, `srt`, `vtt`), `temperature` (0–1). `timestamp_granularities[]` and `include[]` are accepted and ignored; `stream=true` → 400 `unsupported_parameter`; any other field → 400 `invalid_body` with its name as `param`. The audio type comes from its first bytes: flac, mp3, mp4/m4a, ogg, wav, webm; anything else → 400 `invalid_body`, `param` `file`. Which of these the engine reads depends on it: whisper-server reads wav and mp3 directly (checked with whisper.cpp 1.9.4); for the others turn on `backends.whisper.convert` (ffmpeg).
Response: `json` → `{"text"}`; `verbose_json` → `{"text", "language", "duration", "segments": [{"id","start","end","text"}]}`; `text` → `text/plain`; `srt` → SubRip, `vtt` → `text/vtt`, one cue per segment. Usage endpoint `transcriptions`: seconds of audio (rounded up) as prompt tokens, so quotas apply.

### Files (`/v1/files`)
Flag `features.files`; scope `inference`. Metadata in `files`, bytes in the file store (config `[files]`) under a random key, never the file name; the SHA-256 is computed while the upload streams.
- `POST /v1/files` (multipart): `file` (required), `purpose` (required: `chat`, `project`, `vision`, `audio`, `user_data`), `expires_after_seconds` (optional, ≥1; the OpenAI SDKs' `expires_after[anchor]=created_at` with `expires_after[seconds]` means the same). With `files.default_ttl` above `0s` every file expires after at most that long; asking for longer gets the cap. Over `files.max_bytes` → 413 `request_too_large`, `param` `files.max_bytes`; over what is left of `files.storage_per_user_mb` (0 = no uploads) → 413 with `param` `files.storage_per_user_mb`. A refused upload keeps nothing. The file name is cut to its last path segment, without control characters, at most 255 chars. `content_type` is sniffed from the first bytes for known types (images, audio, PDF), else the declared type when it is a plain `type/subtype`, else `application/octet-stream`. 200 with the file object `{"id":"file_…","object":"file","bytes","created_at","expires_at","filename","purpose","status","content_type"}`.
- `GET /v1/files?limit=&after=&purpose=`: own files, newest first, the usual page.
- `GET /v1/files/{file_id}`, `DELETE /v1/files/{file_id}` (→ `{"id","object":"file","deleted":true}`): another person's file, a malformed id and an expired file all answer 404 `not_found`.
- `GET /v1/files/{file_id}/content`: the bytes, with `Content-Type` as stored, `Content-Disposition: attachment; filename="…"; filename*=UTF-8''…`, `X-Content-Type-Options: nosniff`, `Cache-Control: private, no-store`.
Expired files are deleted (bytes, then row) by a sweep every 5 minutes.

### `POST /v1/responses`, `GET` / `DELETE /v1/responses/{response_id}`
Flag `features.responses_api`; scope `inference`; body limit `limits.max_request_bytes`. Translated onto the chat path (same admission, quotas, queue and model checks; usage endpoint `responses`).
- Request: `model`, `input` (a string, or items: `message` with role `user`/`assistant`/`system`/`developer` and content a string or `input_text`/`output_text`/`input_image` parts; `function_call`; `function_call_output`; `reasoning` and `item_reference` are skipped), `instructions` (a system message, not carried to later turns), `previous_response_id`, `store` (default `true`), `stream`, `tools` (only `{"type":"function", name, description, parameters, strict}`; other types → 400 `unsupported_parameter`, `param` `tools[i].type`), `tool_choice`, `max_output_tokens` (→ `max_tokens`), `temperature`, `top_p`, `text.format` (`text`, `json_object`, `json_schema` → `response_format`), `metadata`. Anything else malformed → 400 `invalid_body` with `param`.
- Response: `{"id":"resp_<32 hex>","object":"response","created_at","status":"completed"|"incomplete","model","output":[{"type":"message","id":"msg_…","status","role":"assistant","content":[{"type":"output_text","text","annotations":[]}]} | {"type":"function_call","id":"fc_…","call_id","name","arguments","status"}],"previous_response_id","incomplete_details":{"reason":"max_output_tokens"}|null,"usage":{"input_tokens","output_tokens","total_tokens"},"metadata"}`.
- Stored responses (`stored_responses`, owner = the caller's user) keep the response and the conversation without instructions; `expires_at` = now + `api.responses.store_ttl`. `previous_response_id` of another user, unknown or expired → 404 `not_found`, `param` `previous_response_id`. `GET` answers the stored response; `DELETE` answers `{"id","object":"response","deleted":true}`; both 404 for anything not the caller's. Expired rows are purged hourly.
- Streaming (`stream: true`): `event: <type>` frames with JSON `{type, sequence_number, …}`: `response.created`, `response.in_progress`, `response.output_item.added`, `response.content_part.added`, `response.output_text.delta`, `response.output_text.done`, `response.content_part.done`, `response.function_call_arguments.delta` / `.done`, `response.output_item.done`, then `response.completed` or `response.incomplete`. No `[DONE]`. A mid-stream error is `event: error` with `{type:"error", code, message, param, sequence_number}`. A streamed response is stored when it ends.

### `POST /v1/messages`
Flag `features.anthropic_messages`; scope `inference`; the key may come as `x-api-key` (used when `Authorization` is absent); `anthropic-version` is accepted and ignored. Translated onto the chat path; usage endpoint `messages`.
- Request: `model`, `max_tokens`, `messages` (role `user`/`assistant`; content a string or blocks `text`, `image` (base64 or url source), `tool_use` (assistant), `tool_result` (user; `is_error` prefixes `Error: `), `thinking` skipped), `system` (string or text blocks), `stop_sequences`, `stream`, `temperature`, `top_p`, `top_k` (ignored), `tools` (custom tools `{name, description, input_schema}`; other types → 400 `unsupported_parameter`), `tool_choice` (`auto`, `any` → `required`, `none`, `tool`; `disable_parallel_tool_use`), `metadata.user_id` (→ `user`).
- Response: `{"id":"msg_…","type":"message","role":"assistant","model","content":[{"type":"text","text"} | {"type":"tool_use","id","name","input"}],"stop_reason":"end_turn"|"max_tokens"|"tool_use","stop_sequence":null,"usage":{"input_tokens","output_tokens"}}`.
- Streaming: `message_start`, `content_block_start`, `content_block_delta` (`text_delta`, `input_json_delta`), `content_block_stop`, `message_delta` (`stop_reason`, `usage`), `message_stop`; no `[DONE]`. A mid-stream error is `event: error` with the error body below.
- Errors (every status ≥ 400 of this route, the caller checks included): `{"type":"error","error":{"type","message"}}` with `type` from the status (400/405/415/422 `invalid_request_error`, 401 `authentication_error`, 403 `permission_error`, 404 `not_found_error`, 413 `request_too_large`, 429 `rate_limit_error`, 503 `overloaded_error`, else `api_error`), the Manthan code in `x-manthan-error-code`, and `Retry-After` as usual.

### Workers (`/internal/workers/*`, `/admin/workers*`)
Flag `ops.workers.registration` for the two worker routes. The bearer is a worker token from config `cluster.workers.tokens` (missing → 401 `missing_credentials`, unknown → 401 `invalid_credentials`); it is stored only as SHA-256.
- `POST /internal/workers/register` `{name, engine, base_url, models, version?, max_concurrency?}`: `name` 1–64 of letters, digits, `-_.:/@`; `base_url` must be covered by `cluster.workers.allowed_base_urls` and carry no user info (else 400 `invalid_body`, `param` `base_url`). A worker of the same name is replaced; a token held by another worker → 409 `already_exists`. 200 `{"worker_id":"wrk_…","heartbeat_interval_secs"}` (a third of `ops.workers.heartbeat_timeout`).
- `POST /internal/workers/heartbeat` `{worker_id, status, models, active, queued, kv_cache_usage?, kv_blocks_total?, kv_blocks_free?, kv_block_size?, max_concurrency?, loras?}` → 204. A `worker_id` that is not the token's worker → 404 `not_found`.
- `GET /admin/workers` → page of `{id, object:"worker", name, engine, base_url, status, models, active, queued, kv_cache_usage, loras, routable, version, registered_at, last_seen_at}`. `DELETE /admin/workers/{worker_id}` → 204.
- Every replica reads the `workers` table every third of the heartbeat timeout and marks workers silent for longer `down`; routing ignores a worker that is not `ready` or was not heard from within the timeout.

### `GET /v1/models`
Lists the models the caller may use, plus aliases when the flag `models.list_aliases` is on.
```json
{
  "object": "list",
  "data": [
    { "id": "main-chat", "object": "model", "created": 1797638400, "owned_by": "manthan" },
    { "id": "manthan-fast", "object": "model", "created": 1797638400, "owned_by": "manthan",
      "manthan": { "alias_of": "main-chat" } }
  ]
}
```
`created` = the model row's `created_at` (seconds). The `manthan` object is an extension (SDKs ignore it): `alias_of`, `capabilities`, `max_context`, `state` (`ready|loading|unloaded|error`).

### `GET /v1/models/{model}`
One model object as above. Unknown, disabled or not allowed → 404 `model_not_found` (no 403 here, so the endpoint cannot be used to probe models).

---

## Flags

### `GET /v1/flags`
Client-visible flags evaluated for the caller (ADR-0010). Supports `If-None-Match`.
```json
{
  "object": "flags",
  "etag": "\"f-1797638400-3\"",
  "flags": {
    "auth.signup.mode": "invite_only",
    "features.vision": true,
    "streaming.keepalive_interval": "15s",
    "ops.maintenance.enabled": false
  }
}
```
Durations are strings in flag syntax. Errors: 401, 403 `insufficient_scope`.

## Agent policy

### `GET /v1/agent/policy`
The coding agent's settings for the caller's organisation: the flag `agent.policy` evaluated for
the caller (so `plan`, `role` and `user` rules choose it), a settings file as JSON
([agent-settings.md](agent-settings.md)). `{}` when nothing is set. The agent caches it in
`<home>/policy.json`, refreshes it with the flags, and puts it in the `org` settings layer above
the person's own files; it refuses a body that is not a valid settings file and keeps the cached
one. Supports `If-None-Match` (the ETag hashes the body).
```json
{
  "permissions": { "deny": ["Bash(curl:*)", "WebFetch(domain:paste.example)"] },
  "deniedMcpServers": ["untrusted"],
  "allowManagedHooksOnly": true
}
```
Errors: 401, 403 `insufficient_scope`.

## Agent web search

### `POST /v1/agent/web_search`
One web search for the coding agent's `web_search` tool (config `web_search_provider =
"server"`), through the provider of `web_search.provider` (SearXNG at config
`web_search.searxng.base_url`). Answers 404 `not_found`, whatever the body, while
`web_search.provider` is `off`, while `chat.tools.web_search.enabled` is off for the caller, or
while no provider is configured; the agent shows that as "not enabled".
```json
{ "q": "tokio select cancel safety", "limit": 5, "language": "en", "safe": 1 }
```
`q` is required (1–400 characters after trimming). `limit` (1–20) is capped by
`web_search.max_results` and defaults to it; `safe` (0–2) is raised to `web_search.safe_search`
and defaults to it; `language` is a tag of letters, digits and `-` (at most 35). Answer, best
first, `http` and `https` pages only:
```json
{ "results": [ { "title": "…", "url": "https://…", "snippet": "…", "published": null } ] }
```
Each search takes one request from the plan's requests per minute (its own one-minute window,
per person, beside the model routes' bucket) and is refused while a monthly token quota or the
organisation's budget is used up ([server-v1.md](server-v1.md) § Organisations and tenancy). The query text is never logged.

Errors: 401; 403 `insufficient_scope` (keys need `inference`), `email_not_verified`; 400
`invalid_body` (`param` `q`, `limit`, `safe` or `language`); 429 `rate_limit_exceeded` (the
plan's limit, or `param` `web_search` when the provider itself limits; `Retry-After` from the
provider when it sent one), `tokens_per_day_exceeded` (`param` `tokens_per_month` or the
budget); 502 `upstream_error` (the provider failed or answered no JSON); 504 `backend_timeout`
(longer than `web_search.searxng.timeout`); 503 `shutting_down`.

---

## Me

User object (returned by `GET /v1/me` and inside token responses):
```json
{
  "id": "usr_01jfz3k8w6e9taq4r5s7v8x0yz",
  "object": "user",
  "email": "asha@example.com",
  "display_name": "Asha",
  "role": "member",
  "status": "active",
  "email_verified": true,
  "plan": {
    "id": "pln_01…", "name": "member", "display_name": "Member",
    "rpm": 30, "tokens_per_day": 300000, "concurrent_streams": 2,
    "max_context": 16384, "max_output_tokens": 4096, "allowed_models": ["*"], "priority_max": "interactive"
  },
  "usage_today": { "prompt_tokens": 1200, "completion_tokens": 3400, "total_tokens": 4600 },
  "created_at": 1797638400,
  "last_login_at": 1797640000,
  "prompt_logging": false
}
```
`prompt_logging` is the effective `privacy.log_prompts` for this user, so users can see when their prompts are logged (GAP-16).

### `GET /v1/me`
Auth `key[me:read]|jwt`. 200 User object.

### `GET /v1/me/api-keys`
Auth `jwt`, paginated. Items (the secret is never included):
```json
{ "id": "key_01…", "object": "api_key", "name": "laptop", "prefix": "mk_live_ab12cd34ef56", "scopes": ["inference","flags:read","me:read"],
  "priority": "interactive", "created_at": 1797638400, "expires_at": 1805414400, "last_used_at": null, "revoked_at": null }
```

### `POST /v1/me/api-keys`
Auth `jwt` (API keys get 403 `api_key_not_allowed`, so a leaked key cannot mint more keys; device sessions get 403 `device_session_not_allowed`). Email must be verified if required. **Needs a recent login** (R4-1): `auth_time` within `auth.session.reauth_window` (default 5 min), or a correct `current_password` in the body. Otherwise 403 `reauthentication_required`; a wrong password → 401 `invalid_credentials` and counts toward the login throttles. The user gets an email for every new key (name, prefix, time and IP; never the key).
Request: `{"name": "laptop", "scopes": ["inference"], "expires_in_days": 90, "priority": "agent", "current_password": "…"}`. All fields except `name` are optional. `scopes` defaults to all three. `expires_in_days` defaults to the flag `auth.api_keys.default_expiry`, and `0` means never (allowed only if `auth.api_keys.max_expiry` is `0s`). `priority` defaults to `interactive` and may not exceed the plan's `priority_max`. `org_id` (optional, with `orgs.enabled`) binds the key to an organisation: the caller must be a member who may create keys there (404 `not_found` with `param: org_id` otherwise, 403 `org_role_required` for a viewer). Such a key always acts in that org, and it is revoked when the person leaves or is removed. The API key object carries `org_id` when set.
Response `201`: the API key object plus `"key": "mk_live_…"` (**the only time it is shown**). Errors: 400 `invalid_body`; 401 `invalid_credentials`; 403 `reauthentication_required`, `device_session_not_allowed`, `email_not_verified`, `api_key_limit_reached`, `feature_disabled`. Audited `api_key.create`.

### `DELETE /v1/me/api-keys/{key_id}`
Auth `jwt`. 204. Another user's key or an unknown key → 404 `not_found`. Revoking twice is idempotent (204). Audited `api_key.revoke`.

### `GET /v1/me/invites`, `POST /v1/me/invites`, `DELETE /v1/me/invites/{invite_id}`
Auth `jwt`. Members may use these only when `auth.invites.enabled` is on **and** `auth.invites.who_can_invite = members` (otherwise 403 `invites_disabled`); admins may always use them. The email must be verified, always (403 `email_not_verified`); device sessions cannot create invites. POST body: `{"email": "optional lock", "max_uses": 1, "expires_in": "7d", "note": ""}`. Member-created invites always grant role `member` and plan `plans.invited`; at most `auth.invites.max_per_user` may be active at once (403 `invite_limit_reached`), and `max_uses` may be at most `auth.invites.member_max_uses` (default 1; more is 400 `invalid_body` with `param: max_uses`), so one member invite cannot admit any number of people. Invites made by members are never mailed by the server, even with an `email` lock: the member passes the link on. The response is the invite object (see admin), and on 201 it includes `code` and `url` once. Audited `invite.create` / `invite.revoke`.

### Own data: `POST /v1/me/export`, `POST /v1/me/delete`

Privacy requests the person makes on their own account (rows 213, 214), each behind its own global, client-visible flag, off by default: `features.account_export` and `features.account_delete` (otherwise 403 `feature_disabled` with `param` = the flag). Auth `jwt` only (API keys get 403 `api_key_not_allowed`).

**`POST /v1/me/export`** (body `{}`). 200 with `Content-Disposition: attachment; filename="account-export.json"` and `Cache-Control: private, no-store`:

```json
{
  "object": "account.export", "exported_at": 1767225600,
  "user": { "…": "User object, see GET /v1/me" },
  "preferences": { "theme": "dark" },
  "sign_in": { "identities": [{ "id": "idn_…", "provider": "idp_…", "provider_slug": "google", "provider_name": "Google", "email": "…", "email_verified": true, "groups": [], "created_at": 0, "last_login_at": 0 }],
               "passkeys": [{ "id": "pky_…", "name": "Laptop", "created_at": 0, "last_used_at": null }],
               "authenticator_app": false },
  "api_keys": [ "API key objects, as GET /v1/me/api-keys" ],
  "sessions": [{ "id": "ses_…", "client_kind": "browser", "user_agent": "…", "ip": "…", "created_at": 0, "expires_at": 0, "revoked_at": null }],
  "usage_by_model": [ "UsageBucket objects, grouped by model, since the start" ],
  "organizations": [{ "id": "org_…", "slug": "acme", "name": "Acme", "role": "member" }],
  "conversations": [{ "conversation": {}, "messages": [], "artifacts": [] }],
  "projects": [], "files": [ "File objects (metadata)" ], "memory": [], "chat_settings": { "custom_instructions": "", "memory_enabled": false, "settings": {} }
}
```

Only what is the person's alone: conversations, projects and files made in an organisation belong to it and are left out (its owners and admins export them, row 164). Never secrets: no password, key or token hash, passkey public key or authenticator secret. Sessions are one entry per session family (its first row), newest first, at most 1000 (`SessionRepo::families_of`). At most 5 exports per person per hour (a constant); past it 429 `too_many_attempts` with `Retry-After`. Audited `user.export`.

**`POST /v1/me/delete`** `{"confirm": "<the account's email address>", "current_password": "optional"}` (other fields 400 `invalid_body`). Device sessions get 403 `device_session_not_allowed`. Checks, in order: `confirm` equals the account's address, ignoring ASCII case and surrounding spaces (else 400 `invalid_body`, `param: confirm`); a **recent login** as for `POST /v1/me/api-keys` (`auth_time` within `auth.session.reauth_window`, or a correct `current_password`; else 403 `reauthentication_required`, a wrong password 401 `invalid_credentials`, counted like a failed login); not the only owner of any organisation (409 `last_owner`, the message names them); not the last active admin (422 `invalid_state_change`). Then: the account is soft-deleted with all sessions and API keys revoked and the credential caches told (audited `user.delete`, actor the person, `{"self_service": true}`); personal conversations (with messages, artifacts and share links), projects and files (rows and bytes) are deleted; and the account is erased as row 79 does (db-schema.md § users; audited `user.anonymise` with `{"self_service": true}`). 204, with `Set-Cookie` headers that clear the refresh and CSRF cookies. Usage history stays, without personal data.

---

## Web chat (`/v1/conversations*`, `/v1/projects*`, `/v1/shares/*`, `/v1/me/memory*`, `/v1/me/chat-settings`)

JWT only (the access token of the chat page). Rows made with `X-Manthan-Org` belong to that org
(server-v1.md § Web chat). Bodies are the types of `manthan_protocol::manthan::chat`; the generated
OpenAPI document (`/openapi.json`) has every field. The parts that need saying:

- `POST /v1/conversations/{id}/messages`: `content`, optional `file_ids`, `tools`, `model`,
  `stream` (default true), `parent_id` (missing = after the branch on screen; `null` = a new first
  message, i.e. editing the first one; an id = edit or continue from there) and `reasoning_effort`
  (`low`, `medium`, `high`; 400 `invalid_body` otherwise; ignored while `features.reasoning_content`
  is off). Streaming answers are `text/event-stream` with `event: conversation` frames whose `type`
  is `message`, `delta`, `reasoning`, `tool`, `artifact`, `done` or `error`; without streaming the
  answer is the conversation detail.
- `POST …/messages/{message_id}/regenerate`: optional `model`, `reasoning_effort`.
- A message's `status` is `complete`, `streaming`, `stopped`, `truncated` (cut at the length limit),
  `filtered` (content filter) or `error`; `finish_reason` is the model's own reason, `null` for
  people's messages. An answer's thinking is a first `content` part `{"type":"reasoning","text",
  "seconds"}`.
- `GET`/`PATCH /v1/me/chat-settings`: `memory_enabled`, `custom_instructions`, `default_model`,
  `theme` (`light`, `dark`, `system`; default `system`; anything else is 400), plus read-only
  `available_tools` and `retention_seconds`. `theme` is **deprecated**: it is another name for the
  account's choice of `/v1/me/preferences` (reads it, writes it) and is kept for older clients.
- `DELETE /v1/conversations`: deletes all the caller's personal chats (not org ones); answers the
  count.

## Auth

### `GET /auth/config`
Public, so that the sign-up and login pages can render. 200:
```json
{
  "signup_mode": "invite_only",
  "invites_enabled": true,
  "waitlist_enabled": true,
  "password_login": true,
  "email_verification_required": true,
  "password_min_length": 8,
  "password_max_length": 128,
  "captcha": { "provider": "off", "site_key": null, "script_url": null },
  "device_flow": true,
  "theme": {
    "product_name": "Acme AI",
    "accent": "#0A7F5A",
    "mode": "dark",
    "font": "system",
    "sign_in_headline": "Acme's private models.",
    "logo": { "light": "data:image/svg+xml;base64,PHN2Zy…", "dark": "/brand/logo-dark.svg" },
    "light": { "bg": "#F7F7F5", "fg": "#111111" },
    "dark": { "plate_fg": "#FAFAFA" }
  }
}
```

`theme` is the web UI's white-label theme, from the flags `ui.theme.*` (flags.md § `ui.*`). It is **absent** while every theme flag keeps its default, and inside it every field is optional: a field is absent when its flag keeps the default (an empty string, `system` for `mode`, `plex` for `font`), and the UI then keeps its built-in value. Keys are snake_case. `logo` has `light` and `dark`; `light` and `dark` are palettes with any of `bg`, `surface`, `fg`, `muted`, `line`, `field`, `plate`, `plate_fg`, `plate_muted`, `plate_line`, `ok`, `err`, `hl`. The values were checked when the flags were set (colours `#rgb`/`#rrggbb`; `product_name` ≤ 60 and `sign_in_headline` ≤ 120 characters of one-line text, trimmed; logos a same-origin path or a base64 `data:image/png|svg+xml|webp` URL of at most 60 000 characters), and a value that does not pass is never published. The UI checks them again (`parseTheme`) and keeps its default for anything it does not accept. The example shows every field; a real response has only those that were changed.

`captcha.provider` is what sign-up requires (flag `auth.signup.captcha`). `site_key` and `script_url` (`{auth.turnstile.script_origin}/turnstile/v0/api.js?render=explicit`) are set whenever a captcha is configured, whatever `provider` says, because a login may also ask for one; otherwise both are `null`.

### `POST /auth/signup`
Request:
```json
{ "email": "asha@example.com", "password": "…", "display_name": "Asha",
  "invite_code": "mki_…", "captcha_token": "…", "token_delivery": "cookie" }
```
Logic, following §12.2:
1. Run CAPTCHA (if `auth.signup.captcha != off`), the per-IP limit, and the email-domain allow/deny lists.
2. With `invite_code`: the invite must be valid (`auth.invites.enabled`, not expired, revoked or used up; email matches if locked). Mode `closed` refuses even with an invite. The account gets the invite's role and plan. `signup_source = invite`, or `waitlist` for the invite of an approved waitlist entry. An invite that grants `admin` works only while its creator is still an active admin; otherwise it is `invite_invalid` (request 44).
3. Without an invite: `open` creates a member on plan `plans.open_signup`. `approval` creates a waitlist entry and returns **202** `{"status":"waitlisted"}` (the password is discarded). `invite_only` / `closed` → 403 `signup_closed`.
4. If `auth.email_verification.required`, a verification email is sent.

**Hidden accounts** (flag `auth.signup.hide_existing_accounts`, default `true`; request 10, threat model T-AUTH-05). Sign-up never tells whether an address has an account:
- Every sign-up that gets past steps 1–3 answers **202** `{"status":"check_email"}`, with no session and no cookies. The password is hashed whether or not the address is taken, and all mail is sent off the request path (GAP-10), so the timing matches too.
- New address: the account is created as above and a verification email is always sent, whatever `auth.email_verification.required` says. A self sign-up (`signup_source` `open`, `invite` or `waitlist`) cannot log in until its address is verified: `/auth/login` answers the usual 401 `invalid_credentials` (audit reason `email_not_verified`), because a working login right after sign-up would tell that the address was free. Accounts made by an admin or the CLI are not affected.
- Taken address: nothing about the account changes. The owner is mailed "Someone tried to sign up with this address" with links to `{public_url}{ui.base_path}/login` and `/forgot-password` (no token), at most 3 times per address per 24 h; further attempts are answered the same but send nothing. Disabled accounts are not mailed. Audited `user.signup_existing` (actor anonymous, target the existing user, outcome `failure`, details `{source, invite_id}`; never the password).
- With an invite: the invite is checked first (step 2); its errors do not depend on the address. For a taken address a valid invite is **spent** (one use counted, no redemption row), as a real sign-up would spend it, so that neither the answer nor the invite's use count tells whether the address had an account. An email-locked invite for a taken address is spent the same way and its owner gets the notice.
- Mode `approval` keeps its 202 `{"status":"waitlisted"}` (already the same for every address).

With the flag off, the answers are as before: 201 token response, and 409 `email_taken` for a taken address.

Response `201` (flag off): the token response (the user is logged in), with `user.email_verified` = false when verification is pending. Response `202` (flag on): `{"status":"check_email"}`. Errors: 400 `invalid_email`, `password_policy`, `captcha_failed`; 403 `signup_closed`, `email_domain_not_allowed`, `invites_disabled`, `invite_invalid`; 409 `email_taken` (flag off only); 429 `too_many_attempts`. Audited `user.signup` and `invite.redeem`, or `user.signup_existing`.

### `POST /auth/login`
Request: `{"email", "password", "token_delivery": "cookie"|"body"}`. 200 token response. Throttling follows the `auth.login.*` flags and the semantics in [flags.md § Login throttling](flags.md#login-throttling-semantics-gap-23): during a backoff the answer is 429 without hashing, and success resets the account counter. An unknown email still verifies against a dummy hash (ADR-0008). A disabled account gets the same 401 `invalid_credentials` as a wrong password, even when the password is right; only the audit entry says `"reason": "disabled"` (R4-7). Past `auth.login.max_failures_per_account_global` the body must carry `captcha_token`. **202 `mfa_required`** (`MfaRequired`: `challenge_id`, `methods`, `expires_at`, `setup_required`) instead of tokens when the account has an authenticator app or a passkey, or when `auth.mfa.required` or one of its organisations' `require_mfa` applies; finish with `POST /auth/mfa/verify` (or a passkey through `/auth/passkeys/login/*` with `mfa_challenge_id`). Errors: 400 `captcha_failed`; 401 `invalid_credentials`; 403 `feature_disabled`; 429 `too_many_attempts`. Audited `auth.login.success` (with `method`) / `auth.login.failure`.

### `POST /auth/refresh`
Cookie mode: no body (or `{}`), with the refresh cookie and the CSRF checks. Body mode: `{"refresh_token": "…", "token_delivery": "body"}`. Rotates the refresh token (ADR-0007), with the idempotent replay described above. 200 token response (cookie mode also resets both cookies). Errors: 401 `invalid_refresh_token` (on reuse the family is revoked and `auth.refresh.reuse_detected` is audited; a disabled or deleted user gets the same code, so a refresh token cannot probe account state: R4-7), `missing_credentials`; 403 `csrf_failed`. An access token whose session this process has not seen (issued before a restart, or by another replica) is checked against the database once: a live session is accepted, a revoked one gets 401 `invalid_access_token`, and an unknown one 401 `access_token_expired`, so clients refresh once and go on (request 44).

### `POST /auth/logout`
Cookie mode (CSRF checks) or body `{"refresh_token"}`. Revokes the whole session family and clears the cookies. 204, even if the token was already invalid. Audited `auth.logout`.

### `POST /auth/verify-email`
`{"token": "…"}` → 200 `{"email_verified": true}`. Errors: 400 `invalid_token`. Audited `user.email_verified`.

### `POST /auth/verify-email/resend`
Auth `jwt`. 202 `{}`. Already verified → 202 (no-op). Throttled: 1 per minute, 5 per day per user → 429 `too_many_attempts`.

### `POST /auth/password/forgot`
`{"email"}` → **always 202** `{}`, whether or not the account exists (no enumeration). Throttled to 20 per client IP and 5 per email per hour (constants, no flags; request 44); past either, 429 `too_many_attempts`. If the account exists and is active, it is sent a reset link `{public_url}{ui.base_path}/reset-password#token=…`.

### `POST /auth/password/reset`
`{"token", "new_password"}` → 200 `{}`. Revokes **all** of the user's sessions (`revoked_reason = password_changed`) **and all of their API keys** (R4-1), in one transaction with the new hash, and marks the email verified (the user proved they own it). Errors: 400 `invalid_token`, `password_policy`. Audited `user.password_reset`.

### `POST /auth/password/change`
Auth `jwt`. `{"current_password", "new_password", "revoke_api_keys": true}` → 200 `{}`. Revokes all other session families, and all API keys unless `revoke_api_keys` is `false` (the UI shows the choice, on by default). Not for device sessions. Errors: 401 `invalid_credentials`; 400 `password_policy`.

### `POST /auth/waitlist`
`{"email", "display_name", "message", "captcha_token"}`. Allowed when `auth.signup.mode = approval`, or when `auth.waitlist.enabled` is on and the mode is `invite_only`/`closed`; otherwise 403 `feature_disabled`. **Always 202** `{"status":"waitlisted"}`, even for an existing account or a pending entry (no enumeration). Same anti-abuse checks as sign-up. Audited `waitlist.join`.

### `POST /auth/device/code` (RFC 8628 §3.1)
Flag `auth.device_flow.enabled`. The body may be JSON or `application/x-www-form-urlencoded` (RFC clients send forms; this is the one exception to the JSON-only rule): `client_id` (must be in `auth.device_flow.client_ids`), optional `scope` (space-separated; ignored in Phase 1, where tokens get full user access). 200:
```json
{
  "device_code": "GmRhmhcxhwAzkoEqiMEg_DnyEysNkuNhszIySk9eS",
  "user_code": "WDJB-MJHT",
  "verification_uri": "{public_url}{ui.base_path}/device",
  "verification_uri_complete": "{public_url}{ui.base_path}/device?user_code=WDJB-MJHT",
  "expires_in": 600,
  "interval": 5
}
```
Limits (GAP-21): at most `auth.device_flow.per_ip_limit` calls per client IP per hour and `auth.device_flow.max_pending_per_ip` unexpired pending codes per IP. Errors: 400 `invalid_request` and 401 `invalid_client` use the **RFC format** (RFC 8628 §3.2 refers to RFC 6749 §5.2), like `/auth/device/token`. 429 `too_many_attempts` and 403 `feature_disabled` have no RFC code and use the normal error body.

`verification_uri_complete` pre-fills the code for members only. For an admin the page ignores the pre-filled code and asks them to type the one shown on their device (R4-2).

### `POST /auth/device/token` (RFC 8628 §3.4)
JSON or form: `grant_type=urn:ietf:params:oauth:grant-type:device_code`, `device_code`, `client_id`. 200 token response in body mode (`access_token`, `token_type`, `expires_in`, `refresh_token`, `user`); the session's `client_kind` is `device`, and its `auth_time` is 0, so it never counts as a recent login. Errors use the **RFC format** ([errors.md](errors.md#device-token-errors-rfc-8628)). While `auth.device_flow.enabled` is off the answer is `access_denied`; after a server-side error (database down) it is `slow_down`, so the client keeps polling instead of giving up (request 44).

### `POST /auth/device/approve`
Auth `jwt` (the SPA's device page, after the user logs in). `{"user_code": "WDJB-MJHT", "decision": "approve" | "deny"}`. The user code is case-insensitive and the dash is optional. The page shows the lookup details with the warning "Only continue if you started this login yourself, on a device in front of you. Nobody from Manthan will ever send you a code." 200 `{"status": "approved"}`. Errors: 400 `invalid_user_code`; 409 `already_decided`; 429 `too_many_attempts` (at most 10 wrong codes per user **and** 30 per client IP per 10 min, counted across lookup and approve; GAP-07). Audited `device.approve` / `device.deny`.

### `GET /auth/device/lookup`
Auth `jwt`. Query `user_code` (case-insensitive, dash optional). Lets the device page show what is being approved before the user decides (GAP-07). 200:
```json
{ "user_code": "WDJB-MJHT", "client_id": "manthan-cli", "status": "pending",
  "ip": "198.51.100.7", "created_at": 1797638400, "expires_at": 1797639000 }
```
Unknown, expired or decided codes → 400 `invalid_user_code`. Wrong codes count toward the same limits as approve.

---

## Admin API (`/admin/*`, auth `admin` on every route)

Shared objects:

**AdminUser** = the User object + `signup_source`, `invited_by` (`usr_…`|null), `deleted_at`, `updated_at`, `active_api_keys` (int).

**Invite**:
```json
{ "id": "inv_01…", "object": "invite", "code_hint": "AbCd", "role": "member", "plan": "member",
  "max_uses": 1, "uses_count": 0, "email": null, "note": "", "source": "admin",
  "created_by": "usr_01…", "created_at": 1797638400, "expires_at": 1798243200, "revoked_at": null,
  "status": "active" }
```
`status` is derived: `active|expired|used_up|revoked`. Only the creation response adds `"code": "mki_…"` and `"url": "{public_url}{ui.base_path}/signup#invite=mki_…"`.

**WaitlistEntry**: `{id "wl_…", object "waitlist_entry", email, display_name, message, status, created_at, decided_at, decided_by, decision_note, invite_id}`.

**AdminModel**:
```json
{ "id": "mdl_01…", "object": "model", "name": "main-chat", "display_name": "Main chat", "source": "config",
  "backend": "llama_server", "capabilities": ["chat","completions","tools","json_schema"],
  "path": "main-chat-q4_k_m.gguf", "mmproj_path": null, "url": null, "ctx_size": 32768, "parallel": 4,
  "max_output_tokens": 4096, "memory_estimate_mb": 5200, "aliases": ["manthan-fast"], "owned_by": "manthan",
  "effective": { "enabled": true, "allowed_plans": ["*"], "load_mode": "always", "idle_unload": "10m", "max_context": 8192 },
  "runtime": { "state": "ready", "slots_total": 4, "slots_busy": 1, "queue_depth": 0, "loaded_at": 1797638400, "last_error": null },
  "created_at": 1797638400, "updated_at": 1797638400 }
```
`effective` holds the flag-resolved values. `runtime.state` ∈ `unloaded|loading|ready|unloading|error|disabled`.

**Plan**: the plan object from `/v1/me` + `description`, `builtin`, `users_count`, `created_at`, `updated_at`.

| # | Method | Path | Request | Response | Errors / notes |
|---|---|---|---|---|---|
| 35 | GET | `/admin/users` | query `q` (email/name substring), `role`, `status`, `plan`, `include_deleted`, pagination | list of AdminUser | |
| 36 | POST | `/admin/users` | `{email, display_name, role, plan, password?, send_reset_link?: bool, email_verified?: bool}` | 201 AdminUser | 409 `email_taken`; audited `user.create`, plus `user.admin_created` when `role` is `admin` |
| 37 | GET | `/admin/users/{user_id}` | | AdminUser | 404 |
| 38 | PATCH | `/admin/users/{user_id}` | any of `{display_name, role, plan, status, email_verified}` | AdminUser | 422 `invalid_state_change` (demoting/disabling the last active admin, or yourself); changing `role` or `status` revokes the user's sessions (GAP-06); promotion to admin also audits `user.admin_created`; audited `user.update` with the changed fields |
| 39 | DELETE | `/admin/users/{user_id}` | | 204 | soft delete; revokes sessions and keys; 422 for yourself or the last admin; audited `user.delete` |
| 40 | POST | `/admin/users/{user_id}/revoke-sessions` | | 200 `{"revoked": 3}` (sessions, not rotated tokens) | audited `user.sessions_revoked` |
| 41 | POST | `/admin/users/{user_id}/password-reset` | | 202 | mails a reset link; audited `user.password_reset` with `{"step": "link_sent"}` (no action of its own) |
| 42 | GET | `/admin/users/{user_id}/api-keys` | pagination | list of API key objects | |
| 43 | DELETE | `/admin/api-keys/{key_id}` | | 204 | audited `api_key.revoke` (actor = admin) |
| 44 | GET | `/admin/invites` | query `status`, `created_by`, pagination | list of Invite | |
| 45 | POST | `/admin/invites` | `{role, plan?, max_uses?: 1, expires_in?: "7d", email?, note?}` | 201 Invite + `code` + `url` | `role: admin` needs `email` and `max_uses` = 1, otherwise 400 `invalid_body` (R4-3; also a DB CHECK), and stops working when its creator is no longer an active admin; `expires_in` ≤ `auth.invites.max_expiry`; 403 `invites_disabled`; audited `invite.create` |
| 46 | GET | `/admin/invites/{invite_id}` | | Invite + `redemptions: [{user_id, redeemed_at}]` | |
| 47 | DELETE | `/admin/invites/{invite_id}` | | 204 | revoke; audited `invite.revoke` |
| 48 | GET | `/admin/waitlist` | query `status` (default `pending`), pagination | list of WaitlistEntry | |
| 49 | POST | `/admin/waitlist/{wl_id}/approve` | `{plan?, role?: "member", note?, expires_in?}` | 200 WaitlistEntry (with `invite_id`) | creates an email-locked, single-use invite and mails it; 409 `already_decided`; audited `waitlist.approve` |
| 50 | POST | `/admin/waitlist/{wl_id}/deny` | `{note?}` | 200 WaitlistEntry | no email sent; 409 `already_decided`; audited `waitlist.deny` |
| 51 | GET | `/admin/models` | query `include_deleted` | list of AdminModel (not paginated) | |
| 52 | POST | `/admin/models` | AdminModel static fields (`name`, `backend`, `capabilities`, `path`/`url`, `mmproj_path`, `sha256`, `ctx_size`, `parallel`, `max_output_tokens`, `load_mode`, `idle_unload`, `allowed_plans`, `pooling`, `settings`) | 201 AdminModel (`source: admin`) | 400 `invalid_model_path`; `backend` must be `llama_server` or `mock` (see ¹); `settings.extra_args` and `settings.api_key_env` are refused with 400 `invalid_body` (config only, GAP-02); 409 `already_exists`; audited `model.create` |
| 53 | GET | `/admin/models/{model_id}` | | AdminModel | |
| 54 | PATCH | `/admin/models/{model_id}` | `{enabled?, allowed_plans?, load_mode?, idle_unload?, max_context?}` → written as **flag overrides** `models.<name>.*`; plus `settings: {…}` holding static fields (names as in AdminModel) for `source: admin` models only | AdminModel | 409 `read_only_resource` for static fields of config models; `settings.extra_args` / `settings.api_key_env` → 400 `invalid_body`; audited `model.update` (+ `flag.override.set`) |
| 55 | DELETE | `/admin/models/{model_id}` | | 204 | `source: admin` only (config models: 409 `read_only_resource`); unloads first; audited |
| 56 | POST | `/admin/models/{model_id}/load` | | 202 AdminModel | 503 `model_unavailable` if the memory budget cannot fit it; audited `model.load` |
| 57 | POST | `/admin/models/{model_id}/unload` | `{"force": false}` | 202 AdminModel | without force, waits for in-flight requests; audited `model.unload` |
| 58 | GET | `/admin/model-aliases` | | `{"object":"list","data":[{"alias","model","source","created_at"}]}` | |
| 59 | PUT | `/admin/model-aliases/{alias}` | `{"model": "main-chat"}` | 200 alias object | creates or retargets; 409 `read_only_resource` for config aliases; 400 `invalid_body` unless the alias is lowercase; 422 `invalid_state_change` if alias = a model name; audited `model.alias.set` |
| 60 | DELETE | `/admin/model-aliases/{alias}` | | 204 | audited `model.alias.delete` |
| 61 | GET | `/admin/plans` | | list of Plan (not paginated) | |
| 62 | POST | `/admin/plans` | `{name, display_name, description?, rpm, tokens_per_day, concurrent_streams, max_context, max_output_tokens, allowed_models?, priority_max?}` | 201 Plan | 409 `already_exists`; audited `plan.create` |
| 63 | GET | `/admin/plans/{plan_id}` | | Plan | |
| 64 | PATCH | `/admin/plans/{plan_id}` | any field except `name` and `builtin` | Plan | takes effect on the next request; audited `plan.update` (old → new) |
| 65 | DELETE | `/admin/plans/{plan_id}` | | 204 | 409 `plan_in_use`, `plan_builtin`; audited |
| 66 | GET | `/admin/flags` | query `prefix` | `{"object":"list","data":[FlagView]}` (not paginated) | |
| 67 | GET | `/admin/flags/{key}` | | FlagView + `rules: [Rule]` | 404 `flag_not_found` |
| 68 | PUT | `/admin/flags/{key}/override` | `{"value": <json>, "note": ""}` | FlagView | 400 `invalid_flag_value`; audited `flag.override.set` with old → new; takes effect live (or `pending_restart: true`) |
| 69 | DELETE | `/admin/flags/{key}/override` | | FlagView | audited `flag.override.clear` |
| 70 | GET | `/admin/flags/{key}/explain` | query `user` (`usr_…` or email) | `{"key","value","source":"default\|file\|env\|override\|rule","rule_id":null,"layers":[{"source","value"}]}` | |
| 71 | POST | `/admin/flags/{key}/rules` | `{"match": {…}, "value": <json>, "priority": 100, "enabled": true, "description": ""}` | 201 Rule | 400 `invalid_flag_value` (also for disallowed scopes); audited `flag.rule.create` |
| 72 | PATCH | `/admin/flags/{key}/rules/{rule_id}` | any Rule field | Rule | `{rule_id}` is parsed as `RuleRef` first: a file rule (`rul_file_<n>`) → 409 `read_only_resource` (even if `n` is out of range); a malformed id → 404 `not_found`; audited `flag.rule.update` |
| 73 | DELETE | `/admin/flags/{key}/rules/{rule_id}` | | 204 | file rules (`rul_file_<n>`) → 409 `read_only_resource`, as for PATCH; audited `flag.rule.delete` |
| 74 | GET | `/admin/flags/{key}/history` | pagination | list of audit entries for this flag | |
| 75 | GET | `/admin/usage` | query `from`, `to` (Unix s; default the last 7 days), `group_by` = `day\|user\|model\|api_key\|org\|team` (default `day`), `user`, `model`, `org`, `team` | `{"object":"list","data":[{"bucket","requests","prompt_tokens","completion_tokens","errors","cancelled","rejected"}]}` | max range 366 days |
| 76 | GET | `/admin/usage/events` | query `user`, `model`, `status`, `from`, `to`, pagination (`after` = a `use_…` id) | list of `{id ("use_…"), request_id, user_id, api_key_id, model, requested_model, endpoint, stream, priority, status, error_code, prompt_tokens, completion_tokens, cached_tokens, queue_ms, ttft_ms, duration_ms, created_at}` | |
| 77 | GET | `/admin/audit` | query `actor`, `action` (prefix match), `target_kind`, `target_id`, `from`, `to`, pagination | list of `{id "aud_…", occurred_at, actor_kind, actor_user_id, actor_api_key_id, action, target_kind, target_id, outcome, ip, user_agent, request_id, details}` | |
| 78 | GET | `/admin/stats` | | `{"models":{"ready":1,"loading":0,"total":2},"active_streams":3,"queued":1,"tokens_today":120345,"requests_today":402,"users":{"total":12,"active_today":4},"checks":{"database":"ok","models":"ok"},"version":"0.1.0","uptime_s":3600}` | dashboard |
| 79 | POST | `/admin/users/{user_id}/anonymise` | | 204 | erasure (db-schema.md § users): an active user is soft-deleted first (sessions and keys revoked, audited `user.delete`), then email, name, password and other personal data are removed; usage and invite redemptions stay. 404; 422 `invalid_state_change` for yourself or the last active admin. Audited `user.anonymise`. Cannot be undone, so the SPA asks twice and names the address |
| 90 | GET | `/admin/email/status` | | `{"mailer":"smtp","from":"Manthan <no-reply@example.com>","reply_to":null,"host":"email-smtp.eu-west-1.amazonaws.com","port":587,"tls":"starttls","authenticated":true,"html":true,"sent":12,"failed":0,"last_success_at":1797638400,"last_failure_at":null,"last_error":null}` | from `[email]` and the counts since the server started. `host`, `port`, `tls` are null for the `log` mailer. Never carries the password or a recipient. `last_error` is an EmailErrorClass |
| 91 | POST | `/admin/email/test` | `{"to"?: "addr"}` (default: the signed-in admin's address) | `{"sent":true,"to":"addr","error":null,"hint":null}`; when the mail server refused: `{"sent":false,"to":"addr","error":"auth","hint":"The mail server refused the username or password. …"}` | One attempt now, no retries, within `email.send_timeout`. 400 `invalid_email` (`param: to`); 429 `too_many_attempts` past flag `email.test.per_hour` per admin; device-flow sessions refused like every admin route; audited `email.test` with `{"sent","error","to_self"}` (never the address). `log` mailer: written to `mail.log`, `sent: true` |

¹ **SSRF:** an `openai_compat` model has an outbound `url`. In Phase 1, such models can only be defined in `manthan.toml` (operator-controlled), never through the API: `POST /admin/models` with `backend = openai_compat` → 400 `invalid_body` (`param: backend`), and PATCH cannot change `url`.

**EmailErrorClass** (rows 90–91): `connect` (unreachable), `timeout`, `tls`, `auth` (530/534/535/538), `temporary` (other 4xx; mail is retried), `rejected` (5xx; never retried), `invalid` (the message could not be built). The mail server's own words are never returned or logged: they may quote the recipient.

**FlagView**:
```json
{ "key": "auth.signup.mode", "type": "enum", "allowed": ["open","approval","invite_only","closed"],
  "default": "invite_only", "value": "open", "source": "override",
  "override": { "value": "open", "note": "testing", "updated_by": "usr_01…", "updated_at": 1797638400 },
  "scopes": ["global"], "client_visible": true, "restart_required": false, "pending_restart": false,
  "description": "How people without an invite can join." }
```
`value` and `source` are the **global** evaluation (empty context). Use `explain` for one user.

**Rule**: `{ "id": "rul_…", "flag": "features.vision", "priority": 100, "match": {"roles": ["admin"]}, "value": true, "enabled": true, "description": "", "source": "db"|"file", "created_by": "usr_…", "created_at": 0, "updated_at": 0 }`.

## Model catalog (`/admin/catalog/*`, 1.K)

Admins browse Hugging Face for GGUF models and install one in one step (download, verify, register, optionally load), or import a model already pulled with Ollama from the local Ollama store. The engine stays `llama-server` (ADR-0004): Ollama's registry API is never called, and Ollama is never run. The routes are admin only like every `/admin/*` route; the writes are audited.

**Gates.** Rows 80–83 need flag `models.catalog.enabled` (default `false`: the feature makes outbound requests); rows 87–88 need `models.ollama.import_enabled` (default `false`); rows 84–86 (jobs of both kinds) need either. The flag is checked before the path, query or body is parsed, so a malformed request with the flag off also answers 403 `feature_disabled`. Off → 403 `feature_disabled` with `param` = the flag key, before any outbound request or file access. A download that is already running keeps running when the flag is turned off; a new one is refused.

**Where the catalog comes from.** Hugging Face at `catalog.hf.base_url` (config only, https only, default `https://huggingface.co/`). Metadata: `GET {base}/api/models?search=…&filter=gguf`, `GET {base}/api/models/{repo}/revision/{revision}` and `GET {base}/api/models/{repo}/tree/{sha}?recursive=true`. Files: `GET {base}/{repo}/resolve/{sha}/{path}`. A metadata answer is read only up to 32 MiB: refused up front by `Content-Length`, and while streaming otherwise (502 `upstream_error`). Redirects are followed by hand, at most `catalog.max_redirects` hops, and only to `https` hosts that match `catalog.hf.download_hosts` (the host of `base_url` always matches); any other target fails the request with 502 `upstream_error` (route) or the job with `redirect_refused`. The optional token (`catalog.hf.token`, for gated repos) is sent as `Authorization: Bearer` only to the origin of `base_url`, never to a redirect target, and is never logged, audited or returned.

**Names.** A repo is `owner/name`, each part `^[A-Za-z0-9][A-Za-z0-9._-]{0,95}$` without `..`; anything else → 400 `invalid_body` (`param: repo`) and nothing is fetched. A file is a relative path of at most 4 segments, each `^[A-Za-z0-9][A-Za-z0-9._-]{0,159}$` without `..`, ending in `.gguf`; it must be listed in the repo's tree at the pinned commit. A revision is a branch or tag name `^[A-Za-z0-9][A-Za-z0-9._/-]{0,127}$` without `..` (default `main`) or a 40-hex commit; it is always resolved to the commit `sha` first, and that sha is what is downloaded and recorded. Downloaded files land at `hf/<owner>/<name>/<file>` under `backends.models_dir`; imports at `ollama/<namespace>/<name>/<tag>/model.gguf` (and `mmproj.gguf` beside it): one directory per name part, so two Ollama names never share a target. Both pass `check_model_path` and, at load, `resolve_model_path` (T-SIDE-05).

**Model names** `catalog` and `ollama` are reserved (they would collide with the flags `models.catalog.*` and `models.ollama.*`): `POST /admin/models`, the catalog routes and `[[models]]` refuse them.

**Objects.**

**CatalogModel** (a search hit):
```json
{ "id": "ggml-org/Qwen3-0.6B-GGUF", "object": "catalog_model", "author": "ggml-org",
  "downloads": 1234, "likes": 5, "gated": false, "license": "apache-2.0",
  "tags": ["gguf", "text-generation"], "last_modified": "2026-05-01T10:00:00.000Z" }
```
`gated` is `false`, `"auto"` or `"manual"` as Hugging Face reports it. `license` comes from the `license:<id>` tag, or null.

**CuratedModel**: `{ "object": "curated_model", "repo", "file", "name", "display_name", "description", "capabilities": [...], "license", "size_mb" }`. The list is the data file `crates/manthan-catalog/data/curated.toml`, embedded at build time, or the file named by `catalog.curated_file`. Entries are suggestions only: `file` and `size_mb` are not trusted, the files route checks them.

**CatalogRepo** (row 82):
```json
{ "object": "catalog_repo", "repo": "ggml-org/Qwen3-0.6B-GGUF", "revision": "main",
  "sha": "<40 hex>", "gated": false, "license": "apache-2.0", "license_name": null, "license_link": null,
  "memory_budget_mb": 9216, "ctx_size": 8192,
  "variants": [
    { "id": "Qwen3-0.6B-Q8_0.gguf", "files": ["Qwen3-0.6B-Q8_0.gguf"], "quantization": "Q8_0",
      "size": 639447744, "sha256": ["<64 hex>"], "shards": 1, "memory_estimate_mb": 1003, "fits": true,
      "complete": true }
  ],
  "mmproj": [ { "path": "mmproj-Qwen3-0.6B-f16.gguf", "size": 1000, "sha256": "<64 hex>", "quantization": "F16" } ],
  "other_files": 3 }
```
A **variant** is one installable model: a single `.gguf` file, or a split model whose shards are named `<stem>-00001-of-0000N.gguf` (all `N` shards make one variant; `complete: false` when one is missing, and such a variant cannot be downloaded). `id` is the first file. `quantization` is parsed from the file name (`Q4_K_M`, `IQ4_XS`, `Q8_0`, `F16`, `BF16`, …) or null. Files whose name contains `mmproj` are vision projectors, listed apart. `memory_estimate_mb` = file size × 1.2 + the KV estimate for `ctx_size` (query parameter, default 8192) with one slot, the formula config.md gives for `memory_estimate_mb`; a model registered with `parallel` N needs the KV part N times, and the download job's estimate uses `ctx_size × parallel`; `fits` = `memory_estimate_mb ≤ models.memory_budget_mb`. Files without an LFS SHA-256 are not offered.

**Download** (rows 83–86; also the result of row 88):
```json
{ "id": "dl_01…", "object": "model_download", "source": "huggingface", "repo": "ggml-org/Qwen3-0.6B-GGUF",
  "revision": "<40 hex>", "files": [ { "path": "Qwen3-0.6B-Q8_0.gguf", "size": 639447744,
  "sha256": "<64 hex>", "target": "hf/ggml-org/Qwen3-0.6B-GGUF/Qwen3-0.6B-Q8_0.gguf", "kind": "model" } ],
  "model_name": "qwen3-0.6b", "status": "running", "bytes_total": 639447744, "bytes_done": 104857600,
  "error": null, "license": "apache-2.0", "license_accepted": true, "load": false, "model_id": null,
  "created_by": "usr_01…", "created_at": 1797638400, "updated_at": 1797638460, "finished_at": null }
```
`source` ∈ `huggingface|ollama` (for Ollama, `repo` is `name:tag` and `revision` the manifest's model-layer digest). `status` ∈ `queued|running|verifying|registering|done|failed|cancelled`. `error` is null or `{ "code", "message" }` with `code` ∈ `checksum_mismatch|not_gguf|redirect_refused|upstream_error|too_large|insufficient_storage|interrupted|cancelled|already_exists|register_failed|io_error|feature_disabled`; messages never hold a resolved path, a URL with a query, or the token. `kind` ∈ `model|mmproj`.

**Job rules.**
- A job is created `queued`, its audit entry (`catalog.download.start`, `catalog.ollama.import`) is written, and only then does it start, so no download runs before its entry. The API keeps its audit policy (one retry, then the error log; request 83). The CLI drops the job (`cancelled`, `io_error`) and fails when the entry cannot be written.
- At most `catalog.max_concurrent_downloads` jobs run at once (default 1); others wait as `queued`, in creation order.
- Bytes stream to `<models_dir>/.partial/<job uuid>/<n>.part` while being hashed, then the size and SHA-256 are compared with the tree's LFS `size` and `oid`, the first 4 bytes must be `GGUF`, and the file is moved into place (same filesystem, atomic) without ever replacing a file that appeared at the target meanwhile (that fails the job with `already_exists`). A mismatch deletes the partial file and fails the job. A regular file that is already at the target with the same SHA-256 is reused; a different one, or anything that is not a regular file (checked before it is read: a FIFO or device would block), fails the job with `already_exists`.
- An interrupted transfer resumes with `Range: bytes=<done>-`. A `206` is appended only when its `Content-Range` is `bytes <done>-<size-1>/<size>`; any other range deletes the partial file and the next attempt starts from zero, as does a `200`. No data for `catalog.read_timeout` fails the attempt; up to 3 attempts per file.
- **One runner per job.** The server and each `models` CLI process have a random runner id. A runner takes a job with a conditional update (`claim`) and renews its lease every third of `catalog.job_lease` (default 30 s). When a renewal fails (the job was cancelled from another process, or another runner took it after the lease expired), the runner stops at once without touching the row or the files. Partial files are opened under an exclusive lock, and truncated only once it is held, so two writers never share one.
- Jobs are rows in `model_downloads` (db-schema.md). At start, jobs left `queued`, `running`, `verifying` or `registering` whose lease has expired (or that have none) are resumed from their partial files when `models.catalog.enabled` (or, for Ollama, `models.ollama.import_enabled`) is on; otherwise they become `failed` with `interrupted` and their partial files are deleted. A job with a live lease belongs to another process and is left alone.
- When all files are in place the model is registered through the same validation as `POST /admin/models` (`source: admin`, `backend: llama_server`, `path`/`mmproj_path` relative to `models_dir`, `sha256` recorded, so `backends.verify_checksums` applies; for a split model every shard's SHA-256 is kept in `settings.shards`, and verifying the other shards at load is request 85), with `settings.origin` = `{kind, repo, revision, files, license, license_accepted_by, license_accepted_at, download_id}`, audited `model.create` with the same `origin`. A retried job (after a restart or a lease takeover) that finds a live model of its name whose `settings.origin.download_id` is this job uses that model and is marked `done`, instead of failing with `already_exists`. With `load: true` the model is then loaded as by `POST /admin/models/{id}/load`; a load failure does not fail the job (the model stays registered).
- Cancelling deletes the partial files. Only a `queued`, `running` or `verifying` job can be cancelled, decided by one conditional update; once it is `registering`, or finished (`done`, `failed`, `cancelled`), the answer is 409 `download_finished` (for `registering` the message says to delete the model instead). So a job that reads `cancelled` never has a registered model. If a job's final update finds it already finished, the model it registered is still recorded in `model_id`.

| # | Method | Path | Request | Response | Errors / notes |
|---|---|---|---|---|---|
| 80 | GET | `/admin/catalog/curated` | | `{"object":"list","data":[CuratedModel]}` | no outbound request |
| 81 | GET | `/admin/catalog/search` | query `q` (1–100 chars, required), `limit` (1–50, default 20) | `{"object":"list","data":[CatalogModel]}` sorted by downloads | 400 `invalid_body` (`q`, `limit`); 502 `upstream_error`; 504 `backend_timeout` after `catalog.api_timeout` |
| 82 | GET | `/admin/catalog/repos/{owner}/{repo}/files` | query `revision` (default `main`), `ctx_size` (256–1048576, default 8192) | CatalogRepo | 400 `invalid_body` (`repo`, `revision`); 404 `not_found` (Hugging Face 404); 502, 504 as row 81 |
| 83 | POST | `/admin/catalog/downloads` | `{repo, revision?: "main", files: [path, …], mmproj?: path, name, display_name?, capabilities?: ["chat","completions"], ctx_size?: 8192, parallel?: 1, max_output_tokens?: 4096, accept_license: true, load?: false}` | 202 Download | 400 `license_not_accepted` (`param: accept_license`) unless `true`; 400 `invalid_body` (name rules of `POST /admin/models`, `files` not one complete variant of the repo, unknown file, `mmproj` not a projector); 409 `already_exists` (the model name, or a live job for the same name; a partial unique index on live jobs settles a race between two requests); 422 `download_too_large` when the files add up to more than `models.catalog.max_download_bytes`; 507 `insufficient_storage` when the free space of the filesystem of `models_dir` (its nearest existing ancestor if it does not exist yet), minus the bytes still to write for this job and for every other live job, would drop below `models.catalog.min_free_disk_mb` (where free space cannot be read, the check is skipped and a warning is logged); the revision is resolved to its commit sha here; audited `catalog.download.start` with `{repo, sha, files, name, license, license_accepted: true}` |
| 84 | GET | `/admin/catalog/downloads` | query `status`, pagination | list of Download, newest first | |
| 85 | GET | `/admin/catalog/downloads/{download_id}` | | Download | 404 |
| 86 | DELETE | `/admin/catalog/downloads/{download_id}` | | 200 Download (`cancelled`) | 409 `download_finished` (already `registering` or finished); audited `catalog.download.cancel` |
| 87 | GET | `/admin/catalog/ollama` | | `{"object":"list","dir_found":true,"data":[OllamaModel]}` | reads only `<dir>/manifests` and the blobs they name; `dir_found: false` and an empty list when the store does not exist |
| 88 | POST | `/admin/catalog/ollama/import` | `{ollama_name, tag?: "latest", name, display_name?, capabilities?, ctx_size?, parallel?, max_output_tokens?, accept_license: true, load?: false}` | 202 Download (`source: ollama`) | 400 `license_not_accepted`; 400 `invalid_body` (names); 404 `not_found` (no such manifest); 422 `incompatible_model_file` (the blob is not GGUF, or uses a GGUF version llama.cpp cannot read); 409, 422, 507 as row 83; audited `catalog.ollama.import` |

**CLI.** `manthan-server models curated|search <q>|files <owner/name>|install <owner/name> <file>… --name N --accept-license|downloads|ollama-list|import-ollama <name[:tag]> --name N --accept-license` runs the same `Catalog` code with the same flags and checks. Jobs run in the CLI process (which waits for them), are audited with actor `cli`, and register straight into the database: a running server serves the new model after a restart.

**OllamaModel**: `{ "object": "ollama_model", "ollama_name": "qwen3", "tag": "0.6b", "namespace": "library", "size": 522653767, "digest": "sha256:<64 hex>", "projector": null | {"size", "digest"}, "license": "<first 200 chars>" | null, "format": "gguf", "gguf_version": 3, "architecture": "qwen3", "compatible": true, "note": null }`. `compatible` is false (with `note`) when the model layer is missing, its blob is missing, is not a regular file, does not start with `GGUF`, or has a GGUF version other than 2 or 3. Some models that Ollama runs with its own engine have architectures this llama.cpp build may not know; `architecture` is shown so the admin can check, and the load reports the failure if so.

**Ollama import.** The manifest is `<dir>/manifests/registry.ollama.ai/<namespace>/<name>/<tag>` (`namespace` defaults to `library`; `ollama_name` may be `ns/name`), every segment `^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$`. Its layer with `mediaType` `application/vnd.ollama.image.model` names the blob `<dir>/blobs/sha256-<64 hex>`; `application/vnd.ollama.image.projector` is imported as the `mmproj`; `application/vnd.ollama.image.license` is shown and recorded. Symlinks in the store are refused. The blob is copied into `models_dir` (as a job, with progress), opened without following links and checked as a regular file on the open handle. With `catalog.ollama.hard_link = true` (default `false`) it is hard-linked instead when both are on one filesystem, and the link is checked to be the same inode as a regular file; it is never a symlink. Then its SHA-256 is checked against the digest and the GGUF magic again, and the model is registered as for a download. Nothing is ever written to the Ollama store.

## Audit actions

`auth.login.success`, `auth.login.failure`, `auth.logout`, `auth.refresh.reuse_detected`, `user.signup`, `user.signup_existing`, `user.create`, `user.admin_created`, `user.update`, `user.delete`, `user.anonymise`, `user.export`, `user.email_verified`, `user.password_reset`, `user.password_changed`, `user.sessions_revoked`, `api_key.create`, `api_key.revoke`, `invite.create`, `invite.revoke`, `invite.redeem`, `waitlist.join`, `waitlist.approve`, `waitlist.deny`, `device.approve`, `device.deny`, `device.token_issued`, `model.create`, `model.update`, `model.delete`, `model.load`, `model.unload`, `model.alias.set`, `model.alias.delete`, `plan.create`, `plan.update`, `plan.delete`, `flag.override.set`, `flag.override.clear`, `flag.rule.create`, `flag.rule.update`, `flag.rule.delete`, `catalog.download.start`, `catalog.download.cancel`, `catalog.ollama.import`, `email.test`.
`user.admin_created` is an **alert**: it is written whenever a user becomes admin by any route (sign-up with an admin invite, create, update, CLI), logged at `warn`, and mailed to every other active, verified admin (R4-3).
`details` never contains passwords, tokens, keys, codes or prompt text. Login failures record the normalized email only when an account with that email exists (otherwise `"email": null`), so unknown addresses are not collected.

## Public info

The **front page** is what a visitor who is not signed in sees at `/`: the organisation's name, logo and one-line description, how to get access, the models, the base URL with code samples, and a status strip. It is a route of the SPA (`GET /` answers the SPA's `index.html` with the SPA CSP, `no-cache`), so it follows the runtime theme, and its data comes from `GET /public/info`. Flag `features.front_page` (default on); off: `/` is the 302 to `{ui.base_path}/` as before and `/public/info` answers 404. With `features.admin_ui` off, `/` is 404 either way.

**Signed-in visitors.** The refresh cookie is scoped to `/auth` (§ Browser sessions), so the server cannot tell at `/` whether the visitor is signed in. The SPA restores the session first, as on every page; when there is a user it replaces the address with `{ui.base_path}/` and the console opens (admins on the Overview, members on Keys); otherwise it shows the front page. `{ui.base_path}/welcome` shows the front page to anyone, as a preview.

### `GET /public/info`

Auth none. The same answer for every caller (a bearer changes nothing). Throttled to 60 requests per client IP per minute (a constant; IPv6 counts as its /64); past it 429 `too_many_attempts` with `Retry-After`. 404 `not_found` while `features.front_page` is off.

```json
{
  "object": "public_info",
  "description": "Private language models for the research group.",
  "signup_mode": "invite_only",
  "waitlist_enabled": true,
  "base_url": "https://manthan.example/v1",
  "docs_enabled": true,
  "show_powered_by": true,
  "models": [
    {"id": "qwen3-4b", "capabilities": ["chat", "tools"], "state": "ready"},
    {"id": "gemma-3-4b", "capabilities": ["chat"], "state": "unloaded"}
  ]
}
```

| Field | From |
|---|---|
| `description` | flag `ui.brand.description` (one line of plain text, may be `""`) |
| `signup_mode`, `waitlist_enabled` | the same values as `GET /auth/config` |
| `base_url` | `public_url` + `/v1` |
| `docs_enabled` | flag `features.docs` |
| `show_powered_by` | flag `ui.front_page.show_powered_by` |
| `models` | only while `ui.front_page.show_models` is on (absent otherwise): the models an account on the sign-up plan (`plans.open_signup`) would see in `GET /v1/models`, without aliases, with `id`, `capabilities` and `state` (`ready`, `loading`, `unloaded`, `error`; `unloaded` starts on the first request). `[]` if that plan cannot be read |

Nothing else: no secrets, no user data, no counts of users, no internal hosts, ports or paths, no context sizes or backend details. The name and logo are not here: they are part of the theme (`theme` in `GET /auth/config`), which the SPA already reads.

### Public status

`GET /public/status`: the built-in status page's data, flag `ops.status_page.enabled` (default off; off → 403 `feature_disabled` with `param` = the flag). Auth none, the same answer for every caller. Throttled like `/public/info` (60 per client IP per minute, its own counter; 429 `too_many_attempts` with `Retry-After`). `Cache-Control: public, max-age=15`.

```json
{
  "object": "status",
  "state": "operational",
  "models": [
    {"name": "qwen3-4b", "state": "operational"},
    {"name": "gemma-3-4b", "state": "degraded"}
  ],
  "updated_at": 1766880000,
  "message": "Slow answers since 10:00 while we add a GPU."
}
```

| Field | From |
|---|---|
| `state` | `maintenance` while `ops.maintenance.enabled` is on; else `down` when readiness fails on anything but the models (database, Valkey, shutting down) or every listed model is down; `degraded` when a model is not operational or the models readiness check fails; else `operational` |
| `models` | the models of `/public/info` (the sign-up plan's models, without aliases, by public name), whatever `ui.front_page.show_models` says. `operational` for `ready` and `unloaded` (it loads on the first request), `degraded` for `loading`, `down` for `error` |
| `updated_at` | Unix seconds of this answer |
| `message` | flag `ops.status_page.message` when set; else `ops.maintenance.message` during maintenance; absent otherwise |

Nothing else: no failing check names, hosts, queue numbers, error texts or counts.

## Documentation site

Served from `/docs` (a fixed path: the site is built for it), public, no sign-in, flag `features.docs` (default on; off → every `/docs` path answers 404 `not_found` in the error format). The pages come from `docs/site` (Astro Starlight), embedded in the binary at build time like the SPA; without a build `/docs/` serves a placeholder page.

- `GET /docs` → 302 to `/docs/`. `GET /docs/<page>` (no trailing slash) → 308 to `./<page>/` when that page exists. `GET /docs/<page>/` → the page. Anything else → 404 with the site's own HTML 404 page.
- Cache: `/docs/_astro/*`, `/docs/pagefind/fragment/*` and `/docs/pagefind/index/*` (content-hashed names) are `public, max-age=31536000, immutable`; everything else `no-cache`.
- Search runs in the browser from `/docs/pagefind/`; nothing is sent to the server but file requests.
- Links between the console and the docs are same-origin paths (`/docs/...`, and `/` back to the console).

## Browser pages (SPA, not JSON)

Served from `{ui.base_path}` (default `/ui`; ADR-0013, flag `features.admin_ui`). The base path keeps the SPA apart from the `/admin/*` JSON API. Routes: `/` (the front page, § Public info), `/ui/welcome` (the same page as a preview), `/ui/login`, `/ui/signup#invite=`, `/ui/verify-email#token=`, `/ui/reset-password#token=`, `/ui/device?user_code=`, `/ui/account` (own keys, own invites), `/ui/keys`, `/ui/orgs` (your organisations), `/ui/orgs/{org_id}` (members) with `…/teams`, `…/scim` and `…/settings` (shown while `orgs.enabled` is on; what a person can change follows their role in the organisation), `/ui/forgot-password`, `/ui/login/email` (email link and code sign-in), and under `/ui/admin` (request 125): `/` (overview), `models`, `models/catalog`, `models/workers`, `usage`, `people`, `people/invites`, `people/plans`, `people/reports`, `settings` (general), `settings/sign-in`, `settings/email`, `settings/appearance`, `settings/flags`, `settings/flags/{key}`, `settings/audit`, `settings/web-chat`, `settings/connectors`. The SPA redirects the old admin paths: `users` → `people`, `invites` and `waitlist` → `people/invites`, `plans` → `people/plans`, `catalog` → `models/catalog`, `flags` → `settings/flags`, `flags/{key}` → `settings/flags/{key}`, `audit` → `settings/audit`. Unknown paths under the base serve `index.html`, so these need no server change. Email links and `verification_uri` point here.

What the SPA does (request 71):
- **After login** it goes to the query parameter of `{base}/login?next=<path>`, but only to a same-origin path under the base; anything else goes to `{base}/`.
- **Refresh.** A request answered 401 `access_token_expired` or `invalid_access_token` refreshes once and is retried. Refreshes run one at a time per tab and across tabs under the Web Lock `manthan-refresh`. `x-csrf-token` is read by exact name from the cookie `__Host-manthan_csrf` on https, and from `manthan_csrf` only on plain http, and is sent as is (base64url); a malformed value counts as absent, and the `csrf_token` of the last token response is the fallback.
- **Forgot password** is its own page, `{base}/forgot-password`, linked from `{base}/login`.
- **Verify email** posts the token only after the user presses a button, so link scanners do not use it up.
- **Fragments** (`#token=`, `#invite=`) are removed from the address bar with `history.replaceState` once read.
- **Device page** pre-fills `user_code` only for members (R4-2).
- **CAPTCHA.** The widget loads only when `/auth/config` has a `site_key` and an absolute https `script_url`, from exactly that URL. Sign-up and the waitlist send `captcha_token` while `captcha.provider` is not `off`; login shows the widget after 400 `captcha_failed`.
