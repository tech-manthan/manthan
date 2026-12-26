# Errors (Phase 1 contract)

Every error response on `/v1/*`, `/auth/*`, `/admin/*` and the health routes uses the OpenAI-compatible body from ADR-0012:

```json
{
  "error": {
    "message": "The model 'gpt-9' does not exist or you do not have access to it.",
    "type": "not_found_error",
    "code": "model_not_found",
    "param": "model"
  }
}
```

- `message`: safe to show end users. Never contains stack traces, SQL, file paths, upstream bodies or secrets. 5xx messages are generic and end with `(request id: req_…)`.
- `type`: one of the fixed set below. OpenAI SDKs pick their exception class from the HTTP **status**, not from `type`, so the set can stay small.
- `code`: a stable `snake_case` string from the table below. It is never `null` for errors that Manthan itself produces; clients may branch on it.
- `param`: the offending request field as a JSON path (`messages[2].content`, `tools[0].function.parameters`), or `null`.
- Every response, success or error, carries `x-request-id: req_…`.
- Every 429 and every 503 caused by load carries `Retry-After` in seconds (integer). 429s also carry the `x-ratelimit-*` headers described in [api.md](api.md#rate-limit-headers).
- The two exceptions to this body are the RFC 8628 device-flow endpoints, which answer in the RFC 6749 §5.2 format (`{"error": "authorization_pending", "error_description": "..."}`) so that standard OAuth device-flow clients work:
  - `POST /auth/device/code`: `invalid_request` (400) and `invalid_client` (401) only. Its 429 `too_many_attempts` and 403 `feature_disabled` have no RFC code and use the normal body.
  - `POST /auth/device/token`: every error.

  The codes are listed [at the end](#device-token-errors-rfc-8628).
- Mid-stream errors (after SSE headers are sent) use the same object inside one `data:` event; see [streaming.md](streaming.md#errors-after-the-stream-started).

## Types

| `type` | HTTP status | Meaning |
|---|---|---|
| `invalid_request_error` | 400, 405, 413, 415, 421, 422 | The request is malformed or fails validation |
| `authentication_error` | 401 | Missing, invalid or expired credentials |
| `permission_error` | 403 | Authenticated, but not allowed |
| `not_found_error` | 404 | Unknown route, resource or model |
| `conflict_error` | 409 | State conflict (duplicate, in use, already decided) |
| `rate_limit_error` | 429 | Rate, quota, concurrency or queue limit hit |
| `server_error` | 500, 502, 504, 507 | Manthan or the backend failed |
| `service_unavailable_error` | 503 | Maintenance, not ready, model not available right now |

`conflict_error` and `service_unavailable_error` are Manthan additions (ADR-0012 allows them where no OpenAI type fits).

## Codes

### Request shape and validation

| Status | Type | Code | When |
|---|---|---|---|
| 400 | invalid_request_error | `invalid_json` | Body is not valid JSON, or not a JSON object |
| 400 | invalid_request_error | `invalid_body` | A field has the wrong type, is missing, or is out of range; `param` names it |
| 400 | invalid_request_error | `unsupported_parameter` | A parameter that Manthan does not support with this value, e.g. `n > 1`, `best_of > 1`, `logit_bias` on a backend without it |
| 400 | invalid_request_error | `unsupported_content_part` | A message content part the model cannot take (image without the `vision` capability, `input_audio`, `file`) |
| 400 | invalid_request_error | `context_length_exceeded` | Prompt tokens + `max_tokens` exceed the model's or the plan's `max_context` (OpenAI uses the same code) |
| 400 | invalid_request_error | `max_tokens_too_large` | `max_tokens` / `max_completion_tokens` above the plan's `max_output_tokens` or flag `limits.max_output_tokens` |
| 400 | invalid_request_error | `invalid_response_format` | `response_format.json_schema.schema` is not a valid JSON Schema, or uses features the backend cannot constrain |
| 400 | invalid_request_error | `invalid_tools` | Tool definitions invalid: duplicate names, bad name, `parameters` not a JSON Schema object, `tool_choice` names an unknown tool |
| 400 | invalid_request_error | `invalid_cursor` | Pagination cursor (`after`) is malformed |
| 400 | invalid_request_error | `invalid_flag_value` | Flag override/rule value does not match the flag's type or allowed values |
| 400 | invalid_request_error | `invalid_email` | Email address syntactically invalid |
| 400 | invalid_request_error | `password_policy` | Password shorter than `auth.password.min_length` or longer than `auth.password.max_length` |
| 400 | invalid_request_error | `captcha_failed` | CAPTCHA token missing or rejected while `auth.signup.captcha != off` (sign-up, waitlist, and login past `auth.login.max_failures_per_account_global`) |
| 400 | invalid_request_error | `invalid_token` | Email verification / password reset token unknown, used or expired (one code on purpose) |
| 400 | invalid_request_error | `invalid_user_code` | Device user code unknown, expired or already decided |
| 400 | invalid_request_error | `invalid_model_path` | Admin model `path`/`mmproj_path` absolute, contains `..`, escapes `backends.models_dir`, or does not exist |
| 405 | invalid_request_error | `method_not_allowed` | Route exists but not with this method |
| 421 | invalid_request_error | `misdirected_request` | `Host` header not in the allow-list (host of `public_url`, loopback names and addresses, hosts of `exposure.extra_origins`; GAP-05) |
| 413 | invalid_request_error | `request_too_large` | Body larger than flag `limits.max_request_bytes` |
| 415 | invalid_request_error | `unsupported_media_type` | `POST`/`PUT`/`PATCH` without `Content-Type: application/json` (also the first CSRF defence) |
| 400 | invalid_request_error | `license_not_accepted` | Catalog download or Ollama import without `accept_license: true` (api.md § Model catalog) |
| 422 | invalid_request_error | `download_too_large` | The files of a catalog download add up to more than flag `models.catalog.max_download_bytes` |
| 422 | invalid_request_error | `incompatible_model_file` | An Ollama blob is not GGUF, or has a GGUF version llama.cpp cannot read |
| 422 | invalid_request_error | `invalid_state_change` | Semantically invalid admin change: demoting the last admin, disabling yourself, alias equals a model name |
| 400 | invalid_request_error | `content_flagged` | The moderation check (flag `abuse.moderation.enabled`) flagged the newest user turn; the model was not asked |

### Authentication (401)

| Status | Type | Code | When |
|---|---|---|---|
| 401 | authentication_error | `missing_credentials` | No `Authorization` header (or, on cookie routes, no refresh cookie) |
| 401 | authentication_error | `invalid_api_key` | `mk_live_…` key unknown, revoked or expired (OpenAI uses the same code) |
| 401 | authentication_error | `invalid_access_token` | JWT malformed, bad signature, wrong `iss`/`aud`, or session revoked |
| 401 | authentication_error | `access_token_expired` | JWT `exp` passed: the client should call `/auth/refresh` |
| 401 | authentication_error | `invalid_credentials` | Login failed, including a correct password for a disabled or deleted account. Also a wrong `current_password`. Message is always "Invalid email or password." whatever the cause (ADR-0012) |
| 401 | authentication_error | `invalid_refresh_token` | Refresh token unknown, expired, revoked, or reused (reuse also revokes the family), or its user is disabled or deleted (R4-7) |

### Permission (403)

| Status | Type | Code | When |
|---|---|---|---|
| 403 | permission_error | `insufficient_scope` | API key lacks the scope the route needs (`inference`, `flags:read`, `me:read`) |
| 403 | permission_error | `api_key_not_allowed` | Route does not accept API keys at all (managing keys or invites, all `/admin/*`) |
| 403 | permission_error | `admin_required` | Caller is not an admin |
| 403 | permission_error | `device_session_not_allowed` | The session came from the device flow (`client_kind = device`) and the route refuses those: `/admin/*` (unless flag `auth.device_flow.allow_admin`), creating API keys or invites, password change, device approve |
| 403 | permission_error | `reauthentication_required` | `POST /v1/me/api-keys` without `current_password` while the session's `auth_time` is more than 5 minutes ago |
| 403 | permission_error | `account_disabled` | A still-valid bearer credential of a user with `status = disabled`. **Never returned by `/auth/login` or `/auth/refresh`**: login answers `invalid_credentials`, so it does not confirm a guessed password, and refresh answers 401 `invalid_refresh_token` (R4-7) |
| 403 | permission_error | `email_not_verified` | `auth.email_verification.required` and the user's email is not verified; blocks model calls and key creation. On `/admin/*` and `/v1/me/invites` it is returned for every unverified user, whatever the flag says (R4-3) |
| 403 | permission_error | `model_not_allowed` | The model exists but the caller's plan may not use it |
| 403 | permission_error | `signup_closed` | `auth.signup.mode` is `closed` or `invite_only` and no valid invite was given |
| 403 | permission_error | `email_domain_not_allowed` | Email domain fails `auth.signup.email_domains_allow` / `_deny` |
| 403 | permission_error | `invites_disabled` | `auth.invites.enabled = false`, or caller not allowed by `auth.invites.who_can_invite` |
| 403 | permission_error | `invite_invalid` | Invite code unknown, expired, used up, revoked, or locked to a different email. One code for all. For an existing code, `message` names the reason ("expired", "used up", "revoked", "for a different email"); for an **unknown** code it is the generic "This invite link is not valid." (T-SIGN-02) |
| 403 | permission_error | `invite_limit_reached` | Member already has `auth.invites.max_per_user` active invites |
| 403 | permission_error | `api_key_limit_reached` | User already has `auth.api_keys.max_per_user` active keys |
| 403 | permission_error | `feature_disabled` | A route or capability is turned off by a flag (`features.embeddings`, `features.legacy_completions`, `auth.device_flow.enabled`, `auth.api_keys.enabled`, ...); `param` = flag key |
| 403 | permission_error | `csrf_failed` | Cookie route without a matching `x-csrf-token` header or with a foreign `Origin` |
| 403 | permission_error | `org_role_required` | The caller is a member of the organisation, but their role there does not allow the action (`manthan_auth::org_authz`): for example a viewer sending a model request in the org, or a member managing teams. Callers who are not members get 404 `not_found` instead |
| 403 | permission_error | `priority_not_allowed` | `x-manthan-priority` above the plan's `priority_max` (only when flag `ops.queue.reject_priority_overreach = true`; otherwise it is clamped silently) |

### Not found and conflict

| Status | Type | Code | When |
|---|---|---|---|
| 404 | not_found_error | `not_found` | Unknown route, or a resource id that does not exist / has the wrong prefix / belongs to another user |
| 404 | not_found_error | `model_not_found` | `model` names no enabled model or alias visible to the caller (OpenAI uses the same code) |
| 404 | not_found_error | `flag_not_found` | Unknown flag key |
| 409 | conflict_error | `email_taken` | Admin create with an email that already has an account; sign-up only while `auth.signup.hide_existing_accounts` is off (otherwise sign-up answers 202 `check_email` for every address: request 10, threat model T-AUTH-05) |
| 409 | conflict_error | `already_exists` | Duplicate name: plan, model, alias, waitlist entry already pending |
| 409 | conflict_error | `plan_in_use` | Deleting a plan that users or unexpired invites reference |
| 409 | conflict_error | `plan_builtin` | Deleting a builtin plan |
| 409 | conflict_error | `already_decided` | Waitlist entry or device code already approved/denied |
| 409 | conflict_error | `download_finished` | Cancelling a catalog download that is already `registering` (its files are in place; delete the model instead), `done`, `failed` or `cancelled` |
| 409 | conflict_error | `last_sign_in_method` | Removing a passkey or unlinking a provider that is the account's only way to sign in; add another first |
| 409 | conflict_error | `last_owner` | Removing or demoting the last owner of an organisation, or the last owner leaving it; make someone else owner first |
| 409 | conflict_error | `read_only_resource` | Editing static fields of a `source = config` model or alias (change `manthan.toml` instead) |

### Limits (429)

All carry `Retry-After`.

| Status | Type | Code | When |
|---|---|---|---|
| 429 | rate_limit_error | `rate_limit_exceeded` | Plan `rpm` exceeded (OpenAI uses the same code) |
| 429 | rate_limit_error | `tokens_per_day_exceeded` | Plan `tokens_per_day` used up; `Retry-After` = seconds to next UTC midnight. Also, with `param` = `tokens_per_month`, the plan's monthly tokens (flag `plans.monthly_quota.enabled`), and with `param` = `budget_tokens_per_month`, the organisation's monthly budget (flag `orgs.budgets.enabled`); then `Retry-After` = seconds to the next UTC month |
| 429 | rate_limit_error | `concurrency_limit_exceeded` | Plan `concurrent_streams` or flag `limits.max_concurrent_per_key` reached |
| 429 | rate_limit_error | `queue_full` | Model queue has `ops.queue.max_depth` waiting requests |
| 429 | rate_limit_error | `too_many_attempts` | Login, sign-up, waitlist, password-forgot, verify-resend, device-code or device-approve throttles (`auth.login.*`, `auth.signup.per_ip_*`, `auth.device_flow.*`), abuse reports past `abuse.reports.per_day` (`param` = that flag), or the password-hash queue waited longer than `auth.password.hash_queue_timeout` |

### Server and availability

| Status | Type | Code | When |
|---|---|---|---|
| 500 | server_error | `internal_error` | Bug or unexpected failure; details only in logs under the request id |
| 502 | server_error | `upstream_error` | Hugging Face (or a download host) failed, answered with something unexpected, or redirected to a host outside `catalog.hf.download_hosts` |
| 507 | server_error | `insufficient_storage` | A catalog download would leave less than flag `models.catalog.min_free_disk_mb` free in `backends.models_dir` |
| 501 | server_error | `not_implemented` | The route is in the API and its flag is on, but this server version does not do it yet. Routes of the Server v1 contract answer this until their feature lands ([server-v1.md](server-v1.md)); with the flag off they answer 403 `feature_disabled` |
| 502 | server_error | `backend_error` | Backend returned an error or malformed data, or the sidecar crashed mid-request |
| 503 | service_unavailable_error | `maintenance` | `ops.maintenance.enabled = true`; `message` = `ops.maintenance.message`. Admin and health routes still work |
| 503 | service_unavailable_error | `model_unavailable` | Model failed to load, is unloading, or the memory budget cannot fit it right now; `Retry-After` set |
| 503 | service_unavailable_error | `not_ready` | `/readyz` failing checks; also any route during startup before the DB is reachable |
| 503 | service_unavailable_error | `shutting_down` | Server is draining for shutdown; new requests are refused |
| 503 | service_unavailable_error | `moderation_unavailable` | The moderation check could not be made (endpoint not set up, unreachable, too slow, or answered an error) and `abuse.moderation.fail_open` is off; `Retry-After` set |
| 504 | server_error | `queue_timeout` | Waited longer than `ops.queue.max_wait` in the queue |
| 504 | server_error | `backend_timeout` | Backend sent nothing for `limits.upstream_idle_timeout`, or the request ran past `limits.request_timeout` |

### Mid-stream codes
After SSE headers are sent, only these codes can appear (in a `data: {"error": …}` event): `queue_timeout`, `backend_error`, `backend_timeout`, `model_unavailable`, `shutting_down`, `internal_error`. The HTTP status stays 200; the `code` is what clients branch on.

## Device token errors (RFC 8628)

`POST /auth/device/token` (all rows) and `POST /auth/device/code` (`invalid_request`, `invalid_client`). Body: `{"error": "<code>", "error_description": "<text>"}`.

| Status | `error` | When |
|---|---|---|
| 400 | `authorization_pending` | User has not approved yet; keep polling at `interval` |
| 400 | `slow_down` | Polled faster than `interval`; the interval grows by 5 s |
| 400 | `access_denied` | User denied the request |
| 400 | `expired_token` | Device code expired (`auth.device_flow.code_ttl`) |
| 400 | `invalid_grant` | Device code unknown or already consumed |
| 400 | `invalid_request` | Missing `device_code`/`client_id` or malformed body |
| 400 | `unsupported_grant_type` | `grant_type` is not `urn:ietf:params:oauth:grant-type:device_code` |
| 401 | `invalid_client` | `client_id` not in config `auth.device_flow.client_ids` |

## Rust mapping

`manthan_protocol::error` defines `ErrorType`, `ErrorCode` (one variant per row above, serialised as the `code` string), `ErrorObject`, `ErrorBody`, and `ErrorCode::status()` / `ErrorCode::error_type()` giving the HTTP status and type for each code. The gateway's `ApiError` (Phase 1.F) converts into `ErrorBody` + status + headers via `IntoResponse`. A test in `manthan-protocol` checks every code in this file against the enum.
