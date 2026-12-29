# Feature flags (Phase 1 catalogue, contract)

Design: ARCHITECTURE-PLAN §12.3 and ADR-0010. This file is the **complete list of flags** (Phase 1, plus the Server v1 section). `manthan-flags` declares exactly these keys, and a test compares the registry against the tables below (1.A). Adding, removing or retyping a flag means editing this file in the same change.

**Config vs flags (ADR-0009):** boot-time infrastructure (bind address, database URL, paths, secrets, mailer transport) is **config** ([config.md](config.md)). Anything an admin may change at runtime or target at users is a **flag**. A setting is never both. Secrets are never flags.

## Resolution order

Later layers win:

1. **default**: declared in code (the `Default` column below). For templated model flags, the default is the model's own definition (config `[[models]]` or `models` row).
2. **file**: `manthan.toml` `[flags.*]` tables. Reloaded when the file changes, without a restart.
3. **env**: `MANTHAN_FLAG_<KEY>`, with dots written as `__` and letters uppercased: `MANTHAN_FLAG_AUTH__SIGNUP__MODE=open`. The value is parsed as a TOML value (`true`, `5`, `"7d"` or `7d`, `["a","b"]`). Read once at startup. Templated model flags cannot be set by env.
4. **override**: `flag_overrides` row (admin UI, `PUT /admin/flags/{key}/override`, `manthan-server flags set`).
5. **rule**: first matching enabled `flag_rules` row for the evaluation context, lowest `priority` first.

`explain(key, ctx)` returns the value, the layer that decided it (`default|file|env|override|rule`), and the rule id if a rule decided it. Unknown keys in any layer are rejected: a startup error for file and env, 404 `flag_not_found` for the API. So are values of the wrong type: a startup error, or 400 `invalid_flag_value`.

## Types and value syntax

| Type | JSON value | TOML / env | Notes |
|---|---|---|---|
| `bool` | `true` | `true` | |
| `int` | `5` | `5` | i64, with min/max per flag |
| `enum` | `"invite_only"` | `"invite_only"` | allowed values listed per flag |
| `string` | `"text"` | `"text"` | max 1000 chars |
| `duration` | `"15m"` | `"15m"` | `<n><unit>`, units `ms`, `s`, `m`, `h`, `d`; may combine (`"1h30m"`); `"0s"` allowed where noted |
| `list` | `["a","b"]` | `["a","b"]` | list of strings |
| `json` | any | inline table | Not used in Phase 1 |

## Scopes and targeting rules

`Scopes` says which rule conditions a flag accepts:
- `global`: overrides only. No rules, because there is no user context (for example sign-up runs before an account exists).
- `role`, `plan`, `user`: a rule can match on these.
- `percent`: % rollout, using a stable hash of `flag_key + ":" + user_id` (the public `usr_…` id) into 10 000 buckets (ADR-0010).
- The server polls the database every 2 s as well, so `manthan-server flags set` from another process reaches a running server.
- Typed accessors return `false` for `models.<name>.enabled` and no plans for `models.<name>.allowed_plans` when the model is not registered (fail closed); `StaticFlags` likewise knows only models given to `set_models` and validates like the service.
- A changed `manthan.toml` is applied only once two polls in a row read the same content, so a file caught half-written by an editor never resets flags to their defaults. At start the file is read at once.
- A `[flags.models."<name>"]` key for a model that is not registered is a warning and is ignored; it applies as soon as that model is registered. A wrong leaf (`models.<name>.nope`) is still an error.
- `0s` is refused for durations unless the range or description allows it. Email domains are lowercased. Unknown fields in a rule's `match` are refused, in the file and in the API.

An evaluation context is `{ user_id?, role?, plan? }`, built from the authenticated caller. Anonymous requests use an empty context, so only rules without conditions on these fields can match, and such rules are rejected (see below).

### Targeting rules

`flag_rules.match_json` (and the `match` field in the API and TOML) is an object. All fields present must match (AND):

```json
{ "users": ["usr_01jf..."], "roles": ["admin"], "plans": ["member", "free"], "percent": 2500 }
```

| Field | Type | Matches when |
|---|---|---|
| `users` | list of `usr_` ids | caller's id is in the list |
| `roles` | list of `admin`/`member` | caller's role is in the list |
| `plans` | list of plan names | caller's plan is in the list |
| `percent` | int 0–10000 (basis points) | caller's bucket < percent |

An empty object, or a rule using a field the flag's scopes do not allow, is rejected with 400 `invalid_flag_value`. TOML form:

```toml
[[flags.rules]]
flag = "features.vision"
match = { roles = ["admin"] }
value = true
priority = 10          # optional, default 100
```

File rules are evaluated after DB rules of the same priority. Each file rule has a stable id `rul_file_<index>` and cannot be edited through the API.

## Catalogue

Columns: **CV** = client-visible (returned by `GET /v1/flags`). **RR** = restart required: an override is accepted and stored but takes effect at the next start, and the admin UI shows "pending restart".

### `auth.*`

| Key | Type | Default | Scopes | CV | RR | Description |
|---|---|---|---|---|---|---|
| `auth.signup.mode` | enum `open` \| `approval` \| `invite_only` \| `closed` | `invite_only` | global | yes | no | How people without an invite can join. `open`: create an account. `approval`: join the waitlist and an admin approves. `invite_only`: invite required. `closed`: no sign-up, not even with an invite |
| `auth.signup.email_domains_allow` | list | `[]` | global | no | no | If non-empty, only these email domains may sign up (invites included). Exact domain match, lowercase |
| `auth.signup.email_domains_deny` | list | `[]` | global | no | no | Email domains refused at sign-up and waitlist. Checked after the allow list |
| `auth.signup.captcha` | enum `off` \| `turnstile` \| `hcaptcha` | `off` | global | yes | no | CAPTCHA on sign-up and waitlist. `turnstile` is supported; `hcaptcha` is reserved and rejected with `invalid_flag_value` for now. Needs config `auth.turnstile.site_key` + secret |
| `auth.signup.per_ip_limit` | int (0–10000) | `5` | global | no | no | Sign-up + waitlist attempts per client IP per window, including accounts made on a first sign-in with a social or company provider. 0 = unlimited |
| `auth.signup.per_ip_window` | duration | `1h` | global | no | no | Window for `per_ip_limit` |
| `auth.signup.hide_existing_accounts` | bool | `true` | global | no | no | Sign-up answers 202 `check_email` for every address, so it never tells whether one has an account. An existing owner gets a notice mail instead (rate-limited per address); self sign-ups get no session and cannot log in until they verify their email. Off: 201 with a session, and 409 `email_taken` for a taken address |
| `auth.waitlist.enabled` | bool | `true` | global | yes | no | Allow `POST /auth/waitlist` while mode is `invite_only` or `closed`. In `approval` mode sign-up always uses the waitlist |
| `auth.invites.enabled` | bool | `true` | global | yes | no | Invite links can be created and redeemed. Off: redemption fails with `invites_disabled` (except in `open` mode, where the invite is ignored and normal sign-up applies) |
| `auth.invites.who_can_invite` | enum `admins` \| `members` | `admins` | global | yes | no | Who may create invites. `members` enables `/v1/me/invites` for members (member invites always grant role `member` and plan `plans.invited`) |
| `auth.invites.max_per_user` | int (0–1000) | `5` | role, plan, user | no | no | Max active (unexpired, unrevoked, not used up) invites a member may hold. Admins are not limited |
| `auth.invites.member_max_uses` | int (1–1000) | `1` | role, plan, user | no | no | Largest `max_uses` of an invite a member creates; more is 400 `invalid_body`. Admins are not limited |
| `auth.invites.default_expiry` | duration | `7d` | global | no | no | Expiry when the creator gives none |
| `auth.invites.max_expiry` | duration | `30d` | global | no | no | Longest expiry a creator may set |
| `auth.email_verification.required` | bool | `true` | global | yes | no | Unverified users can log in but get `email_not_verified` on model calls and key creation |
| `auth.email_verification.token_ttl` | duration | `24h` | global | no | no | Verification link lifetime |
| `auth.password.min_length` | int (8–128) | `8` | global | yes | no | Minimum password length (NIST 800-63B) |
| `auth.password.max_length` | int (64–1024) | `128` | global | yes | no | Maximum length; bounds hashing work |
| `auth.password.breached_check` | bool | `true` | global | no | no | Refuse new passwords that are in the bundled list of common breached passwords |
| `auth.password.reset_token_ttl` | duration | `1h` | global | no | no | Password reset link lifetime |
| `auth.session.access_ttl` | duration (1m–15m) | `15m` | global | no | no | Access JWT lifetime; capped at 15 min |
| `auth.session.refresh_idle_ttl` | duration (1h–90d) | `30d` | global | no | no | Refresh token expires if unused this long |
| `auth.session.refresh_max_lifetime` | duration (1h–365d) | `90d` | global | no | no | Absolute lifetime of a refresh family |
| `auth.session.reauth_window` | duration (`0s`–1h) | `5m` | global | no | no | How recent `auth_time` must be to create an API key without `current_password`. `0s` = always ask |
| `auth.session.refresh_replay_window` | duration (`0s`–30s) | `10s` | global | no | no | The same client may repeat a refresh this long and get the same successor. `0s` = off |
| `auth.login.max_failures_per_account` | int (1–100) | `5` | global | no | no | Failed logins for one account before backoff starts |
| `auth.login.max_failures_per_account_global` | int (1–100000) | `50` | global | no | no | Failed logins for one account from **all** IPs per 24 h before every login to it needs a CAPTCHA. Never a lockout |
| `auth.login.lockout_base` | duration | `30s` | global | no | no | First backoff; doubles each further failure |
| `auth.login.lockout_max` | duration | `15m` | global | no | no | Backoff ceiling |
| `auth.login.max_failures_per_ip` | int (1–10000) | `20` | global | no | no | Failed logins per IP per `ip_window` before `too_many_attempts` |
| `auth.login.ip_window` | duration | `15m` | global | no | no | Window for the per-IP counter |
| `auth.login.backoff_scope` | enum `account_ip` \| `account` | `account_ip` | global | no | no | Key of the per-account backoff counter. `account_ip` (default) backs off only the IPs that failed for that account, so an attacker cannot lock the real user out. `account` backs off the account for everyone |
| `auth.providers.password.enabled` | bool | `true` | global | yes | no | Password login and sign-up. Off: `/auth/login`, `/auth/signup`, `/auth/password/*` return `feature_disabled` |
| `auth.device_flow.enabled` | bool | `true` | global | yes | no | RFC 8628 device login for the CLI |
| `auth.device_flow.allow_admin` | bool | `false` | global | no | no | Let device-flow sessions use `/admin/*` |
| `auth.device_flow.code_ttl` | duration (1m–30m) | `10m` | global | no | no | Device/user code lifetime |
| `auth.device_flow.poll_interval` | duration (1s–60s) | `5s` | global | no | no | Minimum polling interval given to clients |
| `auth.device_flow.per_ip_limit` | int (1–10000) | `10` | global | no | no | `POST /auth/device/code` calls per client IP per hour |
| `auth.device_flow.max_pending_per_ip` | int (1–1000) | `5` | global | no | no | Unexpired `pending` device codes per client IP; more → 429 `too_many_attempts` |
| `auth.api_keys.enabled` | bool | `true` | global | yes | no | Creating and using API keys. Off: existing keys get 401 `invalid_api_key` (kill switch) |
| `auth.api_keys.max_per_user` | int (0–1000) | `10` | role, plan, user | no | no | Active keys per user |
| `auth.api_keys.default_expiry` | duration | `90d` | global | no | no | Expiry when the creator gives none. `0s` = never |
| `auth.api_keys.max_expiry` | duration | `365d` | global | no | no | Longest allowed expiry. `0s` = unlimited (allows never-expiring keys) |

### `email.*`

| Key | Type | Default | Scopes | CV | RR | Description |
|---|---|---|---|---|---|---|
| `email.html` | bool | `true` | global | no | no | Every mail carries a branded HTML part next to its plain text (same content, no remote images or tracking). Off: plain text only |
| `email.test.per_hour` | int (1–100) | `5` | global | no | no | Test mails (`POST /admin/email/test`) one admin may send per hour; more is 429 `too_many_attempts` |

### `plans.*`

| Key | Type | Default | Scopes | CV | RR | Description |
|---|---|---|---|---|---|---|
| `plans.open_signup` | string (plan name) | `free` | global | no | no | Plan for open sign-ups and approved waitlist entries. Must name an existing plan |
| `plans.invited` | string (plan name) | `member` | global | no | no | Default plan pre-filled for new invites; member-created invites always use it |

### `limits.*` (global caps on top of the plan; see [db-schema.md § plans](db-schema.md#plans))

| Key | Type | Default | Scopes | CV | RR | Description |
|---|---|---|---|---|---|---|
| `limits.max_request_bytes` | int (1 KiB–8 MiB) | `2097152` | role, plan, user | yes | no | Max request body for `/v1/*` (other routes: fixed 64 KiB). Over → 413 |
| `limits.max_concurrent_parses` | int (1–256) | `4` | global | no | no | Model request bodies parsed at the same time; others wait (bounded by `server.body_read_timeout`). Bounds peak parse memory |
| `limits.max_output_tokens` | int (1–1000000) | `8192` | role, plan, user | yes | no | Hard cap on `max_tokens` whatever the plan says |
| `limits.max_concurrent_per_key` | int (0–1000) | `4` | role, plan, user | no | no | In-flight requests per API key (plan limit is per user). 0 = no per-key limit |
| `limits.request_timeout` | duration (1s–1h) | `10m` | role, plan, user | no | no | Total time a model request may take after leaving the queue |
| `limits.upstream_idle_timeout` | duration (1s–30m) | `120s` | global | no | no | Abort if the backend sends nothing for this long |
| `limits.max_messages` | int (1–10000) | `1000` | global | no | no | Max `messages` entries per chat request |
| `limits.max_tools` | int (0–1000) | `128` | global | no | no | Max `tools` entries per request |
| `limits.max_schema_bytes` | int (1 KiB–4 MiB) | `65536` | global | no | no | Total serialized size of `response_format.json_schema.schema` plus all tool `parameters`. Over → 400 `invalid_response_format` / `invalid_tools` |
| `limits.max_schema_depth` | int (1–256) | `32` | global | no | no | Max nesting depth of any of those schemas. Only local `$ref` (`#/…`) is allowed |
| `limits.max_images` | int (0–64) | `4` | role, plan, user | no | no | Image parts per request |
| `limits.max_image_bytes` | int (1 KiB–32 MiB) | `5242880` | global | no | no | Decoded size of one image. Over → 400 `unsupported_content_part` |
| `limits.stream_write_stall_timeout` | duration (1s–10m) | `30s` | global | no | no | If a streaming client accepts no bytes for this long, the stream is aborted and the slot freed (usage `cancelled`) |

### `models.*`

| Key | Type | Default | Scopes | CV | RR | Description |
|---|---|---|---|---|---|---|
| `models.memory_budget_mb` | int (256–1048576) | `9216` | global | no | no | Total estimated memory loaded models may use (9 GiB fits the 16 GB Mac, §9.4). Loading beyond it evicts the least recently used `on_demand` model, or fails with `model_unavailable` |
| `models.list_aliases` | bool | `true` | global | no | no | `GET /v1/models` also lists aliases as entries |
| `models.min_resident` | duration (`0s`–1h) | `60s` | global | no | no | A model loaded less than this long ago is never evicted to make room for another. If nothing can be evicted, the new request gets 503 `model_unavailable` + `Retry-After` (stops load thrashing) |
| `models.catalog.enabled` | bool | `false` | global | no | no | Model catalog routes `/admin/catalog/{curated,search,repos,downloads}` (api.md § Model catalog). Off → 403 `feature_disabled`. Default off: the catalog makes outbound requests to `catalog.hf.base_url` |
| `models.catalog.max_download_bytes` | int (1048576–1099511627776) | `21474836480` | global | no | no | Most bytes one catalog download may fetch (all its files). Over → 422 `download_too_large` |
| `models.catalog.min_free_disk_mb` | int (0–1048576) | `5120` | global | no | no | Free space that must remain in `backends.models_dir` after a download or import. Less → 507 `insufficient_storage` (checked at start and before each file) |
| `models.ollama.import_enabled` | bool | `false` | global | no | no | `/admin/catalog/ollama*`: list and import models from the local Ollama store (`catalog.ollama.dir`). Off → 403 `feature_disabled` |

#### Templated model flags

For every registered model `<name>` there are these keys: `models.<name>.enabled` etc. Model names may contain dots, so the parser treats the **first** segment (`models`) and the **last** segment (the leaf) as fixed and everything between as the model name. These keys can be set in the file (`[flags.models."qwen3-8b"]`), as overrides and as rules, but not by env. A key naming an unknown model is rejected. The fixed keys `models.catalog.*` and `models.ollama.*` win over templates, so the model names `catalog` and `ollama` are reserved.

| Key | Type | Default | Scopes | CV | RR | Description |
|---|---|---|---|---|---|---|
| `models.<name>.enabled` | bool | model definition (`true`) | role, plan, user | no | no | Kill switch. Off: the model and its aliases disappear from `/v1/models` and return `model_not_found`; in-flight requests finish |
| `models.<name>.allowed_plans` | list of plan names | model definition (`["*"]`) | global | no | no | Plans allowed to use the model. A caller may use it only if their plan is in this list **and** the model is in the plan's `allowed_models` |
| `models.<name>.load_mode` | enum `always` \| `on_demand` | model definition | global | no | no | `always` loads at start and never idles out |
| `models.<name>.idle_unload` | duration (`0s` = never) | model definition (`10m`) | global | no | no | Unload an `on_demand` model after this long without requests |
| `models.<name>.max_context` | int | model definition | role, plan, user | no | no | Context cap for this model, further limited by the plan's `max_context` and the backend `ctx_size` |

### `features.*`

| Key | Type | Default | Scopes | CV | RR | Description |
|---|---|---|---|---|---|---|
| `features.tools` | bool | `true` | role, plan, user, percent | yes | no | Accept `tools`/`tool_choice`. Off: requests with tools get `feature_disabled` |
| `features.json_schema` | bool | `true` | role, plan, user, percent | yes | no | Accept `response_format` `json_object`/`json_schema` |
| `features.vision` | bool | `true` | role, plan, user, percent | yes | no | Accept `image_url` content parts (only for models with the `vision` capability) |
| `features.embeddings` | bool | `true` | role, plan, user | yes | no | `POST /v1/embeddings` |
| `features.legacy_completions` | bool | `true` | role, plan, user | yes | no | `POST /v1/completions` |
| `features.reasoning_content` | bool | `true` | role, plan, user | yes | no | Pass the backend's `reasoning_content` (thinking text) through to clients; off = strip it |
| `features.logprobs` | bool | `false` | role, plan, user | yes | no | Accept `logprobs`/`top_logprobs`. Off: requests asking for them get `feature_disabled` |
| `features.admin_ui` | bool | `true` | global | no | yes | Serve the embedded SPA. The JSON API is unaffected |
| `features.docs` | bool | `true` | global | yes | no | Serve the embedded documentation site at /docs (public, no sign-in). Off: /docs answers 404 and the web console hides its Docs and Learn more links |
| `features.front_page` | bool | `true` | global | no | no | GET / serves the public front page (name, description, how to get access, models, base URL, status) to visitors who are not signed in; signed-in users go on to the console. Off: / redirects to the console as before and GET /public/info answers 404 |
| `features.account_export` | bool | `false` | global | yes | no | People can download their own data (profile, sign-ins, key metadata, usage, sessions, personal chats, projects and files) from the account page: `POST /v1/me/export` |
| `features.account_delete` | bool | `false` | global | yes | no | People can delete their own account from the account page (`POST /v1/me/delete`): needs a recent sign-in and the typed address; refused for the last owner of an organisation and the last admin |

### `api.*`

| Key | Type | Default | Scopes | CV | RR | Description |
|---|---|---|---|---|---|---|
| `api.extra_params_allowlist` | list | `["top_k", "min_p", "repeat_penalty"]` | global | no | no | Non-OpenAI top-level request fields forwarded to the backend. May only contain names from `FORWARDABLE_PARAMS` (`top_k`, `min_p`, `typical_p`, `repeat_penalty`, `repeat_last_n`); anything else, such as `n_predict` or `grammar`, → `invalid_flag_value`. Other unknown fields are accepted and dropped (see [api.md § Unknown fields](api.md#unknown-fields)) |
| `api.openapi.public` | bool | `false` | global | no | no | Serve `/openapi.json` without authentication. Off: it needs a logged-in user |

### `streaming.*`

| Key | Type | Default | Scopes | CV | RR | Description |
|---|---|---|---|---|---|---|
| `streaming.keepalive_interval` | duration (1s–60s) | `15s` | global | yes | no | Send `: keep-alive` if nothing else was sent for this long ([streaming.md](streaming.md)) |
| `streaming.queue_position_comments` | bool | `true` | global | no | no | Send `: queue position=…` comments while a stream waits |

### `ops.*`

| Key | Type | Default | Scopes | CV | RR | Description |
|---|---|---|---|---|---|---|
| `ops.maintenance.enabled` | bool | `false` | global | yes | no | Kill switch: all `/v1/*` model routes and sign-up/login answer 503 `maintenance`. Admin, `/auth/refresh` and health keep working |
| `ops.maintenance.message` | string | `"Manthan is down for maintenance."` | global | yes | no | Message used for `maintenance` errors and shown by clients |
| `ops.queue.max_depth` | int (0–10000) | `16` | global | no | no | Waiting requests per model before `queue_full` |
| `ops.queue.max_wait` | duration (1s–1h) | `120s` | global | no | no | Longest time in a queue before `queue_timeout` |
| `ops.queue.fair_share` | bool | `true` | global | no | no | Round robin across users inside a priority class, every user with weight 1; a lower class is served after 8 grants in a row to higher ones (interfaces.md § Router). Off = FIFO |
| `ops.queue.reject_priority_overreach` | bool | `false` | global | no | no | `x-manthan-priority` above the plan's `priority_max`: true = 403 `priority_not_allowed`, false = clamp |
| `ops.log_level` | string (tracing filter) | `"info"` | global | no | no | `tracing` env-filter directive, e.g. `info,manthan_router=debug`. Applied live via a reload handle. The dependency targets `hyper`, `h2`, `reqwest`, `rustls`, `sqlx` and `tower_http` are **clamped to `info`** whatever the directive says, because their debug output can contain headers and bodies |
| `ops.metrics.enabled` | bool | `true` | global | no | yes | Serve Prometheus metrics on the metrics listener ([config.md](config.md) `telemetry.metrics.bind`) |

### `privacy.*`

| Key | Type | Default | Scopes | CV | RR | Description |
|---|---|---|---|---|---|---|
| `privacy.log_prompts` | bool | `false` | user | no | no | Log prompt and completion text at debug level. Off: never logged anywhere. Enabling it is audited, and the user can see it (`prompt_logging` in `GET /v1/me`) |
| `privacy.expose_cached_tokens` | bool | `false` | global | no | no | Report `usage.prompt_tokens_details.cached_tokens` to clients. Off: always reported as 0, so prefix-cache hits do not reveal other users' prompts. Usage events always store the real value |
| `privacy.usage_retention_days` | int (1–3650) | `90` | global | no | no | Delete `usage_events` older than this |
| `privacy.audit_retention_days` | int (30–3650) | `365` | global | no | no | Delete `audit_log` entries older than this |

**Count:** 129 fixed keys + 5 templated per-model keys (so 5 per registered model). The 1.A registry test parses every catalogue row whose first cell is a dotted key, and asserts that the registry has exactly these 129 fixed keys and 5 templates, with the same type, default, scope and client-visible values. Rows in other tables (rule match fields, examples) are not counted.

### `ui.*` (the public front page, [api.md § Public info](api.md#get-publicinfo), and the web UI's theme, [api.md § GET /auth/config](api.md#get-authconfig))

| Key | Type | Default | Scopes | CV | RR | Description |
|---|---|---|---|---|---|---|
| `ui.brand.description` | string | `""` | global | no | no | One line under the name on the front page, e.g. what the server is for. Plain text, at most 200 characters. Empty: no line |
| `ui.front_page.show_models` | bool | `true` | global | no | no | The front page and GET /public/info list the names, capabilities and state of the models a new account gets. Off: no model names are public |
| `ui.front_page.show_powered_by` | bool | `true` | global | no | no | The small "Runs on Manthan" line in the front page footer. Admins may turn it off |
| `ui.theme.product_name` | string | `""` | global | no | no | The product name in the web UI: header, tab title and sign-in page. Plain text, at most 60 characters. Empty: Manthan |
| `ui.theme.accent` | string | `""` | global | no | no | Accent colour of the web UI (lamps, fills, progress), as #rgb or #rrggbb. Empty: the built-in orange |
| `ui.theme.mode` | enum `light` \| `dark` \| `system` | `system` | global | no | no | Light or dark web UI. light, dark: always. system: follow each device's own setting |
| `ui.theme.font` | enum `plex` \| `system` | `plex` | global | no | no | Fonts of the web UI. plex: IBM Plex Sans and Plex Mono, served by this server. system: the device's own fonts |
| `ui.theme.sign_in_headline` | string | `""` | global | no | no | Headline on the sign-in page. Plain text, at most 120 characters. Empty: the built-in line |
| `ui.theme.logo.light` | string | `""` | global | no | no | Logo on light backgrounds, also the tab icon: an absolute same-origin path such as /brand/logo.svg, or a base64 data:image/png, data:image/svg+xml or data:image/webp URL of at most 60000 characters. Empty: the Manthan mark |
| `ui.theme.logo.dark` | string | `""` | global | no | no | Logo on dark backgrounds, in the same form as ui.theme.logo.light. Empty: the light logo |
| `ui.theme.light.bg` | string | `""` | global | no | no | Light colour scheme: page ground, as #rgb or #rrggbb. Empty: the built-in colour |
| `ui.theme.light.surface` | string | `""` | global | no | no | Light colour scheme: cards, fields and dialogs, as #rgb or #rrggbb. Empty: the built-in colour |
| `ui.theme.light.fg` | string | `""` | global | no | no | Light colour scheme: text, primary buttons and rules, as #rgb or #rrggbb. Empty: the built-in colour |
| `ui.theme.light.muted` | string | `""` | global | no | no | Light colour scheme: secondary text, as #rgb or #rrggbb. Empty: the built-in colour |
| `ui.theme.light.line` | string | `""` | global | no | no | Light colour scheme: thin rules and borders, as #rgb or #rrggbb. Empty: the built-in colour |
| `ui.theme.light.field` | string | `""` | global | no | no | Light colour scheme: field borders, as #rgb or #rrggbb. Empty: the built-in colour |
| `ui.theme.light.plate` | string | `""` | global | no | no | Light colour scheme: the dark instrument plate, as #rgb or #rrggbb. Empty: the built-in colour |
| `ui.theme.light.plate_fg` | string | `""` | global | no | no | Light colour scheme: text on the plate, as #rgb or #rrggbb. Empty: the built-in colour |
| `ui.theme.light.plate_muted` | string | `""` | global | no | no | Light colour scheme: secondary text on the plate, as #rgb or #rrggbb. Empty: the built-in colour |
| `ui.theme.light.plate_line` | string | `""` | global | no | no | Light colour scheme: rules on the plate, as #rgb or #rrggbb. Empty: the built-in colour |
| `ui.theme.light.ok` | string | `""` | global | no | no | Light colour scheme: success text, as #rgb or #rrggbb. Empty: the built-in colour |
| `ui.theme.light.err` | string | `""` | global | no | no | Light colour scheme: error text, as #rgb or #rrggbb. Empty: the built-in colour |
| `ui.theme.light.hl` | string | `""` | global | no | no | Light colour scheme: code and highlight backgrounds, as #rgb or #rrggbb. Empty: the built-in colour |
| `ui.theme.dark.bg` | string | `""` | global | no | no | Dark colour scheme: page ground, as #rgb or #rrggbb. Empty: the built-in colour |
| `ui.theme.dark.surface` | string | `""` | global | no | no | Dark colour scheme: cards, fields and dialogs, as #rgb or #rrggbb. Empty: the built-in colour |
| `ui.theme.dark.fg` | string | `""` | global | no | no | Dark colour scheme: text, primary buttons and rules, as #rgb or #rrggbb. Empty: the built-in colour |
| `ui.theme.dark.muted` | string | `""` | global | no | no | Dark colour scheme: secondary text, as #rgb or #rrggbb. Empty: the built-in colour |
| `ui.theme.dark.line` | string | `""` | global | no | no | Dark colour scheme: thin rules and borders, as #rgb or #rrggbb. Empty: the built-in colour |
| `ui.theme.dark.field` | string | `""` | global | no | no | Dark colour scheme: field borders, as #rgb or #rrggbb. Empty: the built-in colour |
| `ui.theme.dark.plate` | string | `""` | global | no | no | Dark colour scheme: the dark instrument plate, as #rgb or #rrggbb. Empty: the built-in colour |
| `ui.theme.dark.plate_fg` | string | `""` | global | no | no | Dark colour scheme: text on the plate, as #rgb or #rrggbb. Empty: the built-in colour |
| `ui.theme.dark.plate_muted` | string | `""` | global | no | no | Dark colour scheme: secondary text on the plate, as #rgb or #rrggbb. Empty: the built-in colour |
| `ui.theme.dark.plate_line` | string | `""` | global | no | no | Dark colour scheme: rules on the plate, as #rgb or #rrggbb. Empty: the built-in colour |
| `ui.theme.dark.ok` | string | `""` | global | no | no | Dark colour scheme: success text, as #rgb or #rrggbb. Empty: the built-in colour |
| `ui.theme.dark.err` | string | `""` | global | no | no | Dark colour scheme: error text, as #rgb or #rrggbb. Empty: the built-in colour |
| `ui.theme.dark.hl` | string | `""` | global | no | no | Dark colour scheme: code and highlight backgrounds, as #rgb or #rrggbb. Empty: the built-in colour |

The organisation's name and logo come from the theme (`ui.theme.*`), not from separate brand flags; `ui.brand.description` stays its own flag because only the front page shows it. `ui.brand.description` refuses newlines and other control characters (`invalid_flag_value`).

**Theme flags (`ui.theme.*`).** The web console's Settings → Appearance page edits them; `GET /auth/config` publishes them as `theme`. An empty string (and `system` / `plex` for `mode` / `font`) means "keep the built-in value": such a field is left out of `theme`, and `theme` itself is left out while every theme flag keeps its default. A value is checked when it is set, with the same rules the web UI applies to what it receives, otherwise 400 `invalid_flag_value`:
- colours (`accent`, `light.*`, `dark.*`): `#rgb` or `#rrggbb` only, no colour names or other CSS;
- `product_name` (at most 60 characters) and `sign_in_headline` (at most 120): one line, no control or bidi-override characters, not only spaces;
- `logo.light` / `logo.dark`: an absolute same-origin path of URL-safe characters (`A–Z a–z 0–9 . _ ~ - /`, no `.` or `..` segment, not `//`), or `data:image/png;base64,…`, `data:image/svg+xml;base64,…` or `data:image/webp;base64,…`; at most 60 000 characters (about 44 kB of image, so the override fits the 64 KiB body limit of admin routes). Never another origin (the web UI's CSP allows `img-src 'self' data:` only).

### Organisations, sign-in methods, web chat, extra APIs and cluster (`auth.*`, `orgs.*`, `plans.*`, `features.*`, `files.*`, `api.*`, `chat.*`, `web_search.*`, `routing.*`, `ops.*`, `abuse.*`)

Added by the Server v1 contract ([server-v1.md](server-v1.md)). Every switch is off by default; the numbers only matter once their switch is on. Per-plan chat features are these flags targeted by `plan` rules, so an admin chooses them per plan in the flags screen. Infrastructure (Valkey, the file store, the SearXNG address, the sealing key, the moderation model, worker tokens) is config, not flags ([config.md](config.md)).

| Key | Type | Default | Scopes | CV | RR | Description |
|---|---|---|---|---|---|---|
| `auth.providers.passkey.enabled` | bool | `false` | global | yes | no | Passkey (WebAuthn) registration and sign-in. A passkey is bound to the host of public_url: after a domain change people sign in another way and register again |
| `auth.providers.magic_link.enabled` | bool | `false` | global | yes | no | Sign in with a one-time link sent by email. Needs a working mailer |
| `auth.providers.email_code.enabled` | bool | `false` | global | yes | no | Sign in with a one-time code sent by email. Needs a working mailer |
| `auth.providers.email_code.max_attempts` | int (1–10) | `5` | global | no | no | Wrong codes allowed before the code stops working |
| `auth.providers.email_login.ttl` | duration (1m–1h) | `15m` | global | no | no | Lifetime of a sign-in link or code |
| `auth.providers.email_login.per_address_per_hour` | int (1–100) | `5` | global | no | no | Sign-in links and codes one address may ask for per hour; more is 429 too_many_attempts |
| `auth.providers.social.enabled` | bool | `false` | global | yes | no | Social sign-in (Google, GitHub, Microsoft, Apple, GitLab). Each provider is also switched on by itself and needs its own client id and secret |
| `auth.providers.oidc.enabled` | bool | `false` | global | yes | no | Company sign-in through any OpenID Connect provider (Keycloak, Zitadel, Authentik, Entra and others) |
| `auth.providers.saml.enabled` | bool | `false` | global | yes | no | Company sign-in through SAML 2.0 |
| `auth.providers.ldap.enabled` | bool | `false` | global | yes | no | Sign-in with an LDAP or Active Directory user name and password |
| `auth.sso.jit_provisioning` | bool | `false` | global | no | no | Create an account at the first company or social sign-in when that provider allows it. Off: only people who already have an account (or an invite) get in |
| `auth.account_linking.by_verified_email` | bool | `false` | global | no | no | Link an external sign-in to the existing account with the same email, when the provider says the address is verified and the account's address is verified too. Off: signed-in people link other sign-ins themselves |
| `auth.mfa.totp.enabled` | bool | `false` | global | yes | no | Two-step sign-in with an authenticator app (TOTP) and recovery codes |
| `auth.mfa.required` | bool | `false` | role, plan, user | yes | no | Require a second step (authenticator app or passkey) for these people; they set one up at their next sign-in. An organisation can also require it for its members |
| `auth.mfa.recovery_codes` | int (5–20) | `10` | global | no | no | Recovery codes made when two-step sign-in is turned on |
| `auth.mfa.challenge_ttl` | duration (1m–15m) | `5m` | global | no | no | Time to complete the second step after the password |
| `orgs.enabled` | bool | `false` | global | yes | no | Organisations and teams: the /v1/orgs routes, organisation roles, and keys, chats and usage that belong to an organisation |
| `orgs.self_create` | bool | `false` | role, plan, user | yes | no | People may create organisations themselves. Off: only server admins create them |
| `orgs.max_owned` | int (0–100) | `5` | role, plan, user | no | no | Organisations one person may own |
| `orgs.scim.enabled` | bool | `false` | global | no | no | SCIM 2.0 user and group provisioning at /scim/v2 for organisations that made a SCIM token |
| `orgs.budgets.enabled` | bool | `false` | global | no | no | Monthly token budgets per organisation: requests stop at the budget, and passing the alert percentage is recorded once a month in the audit log |
| `orgs.budgets.alert_email` | bool | `false` | global | no | no | When an organisation passes its budget alert percentage, also email its owners and admins (once a month, with the audit entry). Needs orgs.budgets.enabled and a mailer |
| `plans.monthly_quota.enabled` | bool | `false` | global | no | no | Enforce each plan's tokens_per_month. Off: the value is kept but not enforced |
| `features.rerank` | bool | `false` | role, plan, user | yes | no | POST /v1/rerank, for models with the rerank capability |
| `features.audio_transcriptions` | bool | `false` | role, plan, user | yes | no | POST /v1/audio/transcriptions through a whisper.cpp sidecar |
| `features.files` | bool | `false` | role, plan, user | yes | no | Files API: upload with POST /v1/files and refer to the file by id |
| `features.vision_remote_urls` | bool | `false` | role, plan, user | yes | no | Accept http(s) image URLs in chat: the server fetches each image once, refusing private and local addresses. Off: images must be data: URLs |
| `features.responses_api` | bool | `false` | role, plan, user | yes | no | POST /v1/responses, the OpenAI Responses shape |
| `features.anthropic_messages` | bool | `false` | role, plan, user | yes | no | POST /v1/messages, the Anthropic Messages shape |
| `features.web_chat_ui` | bool | `false` | global | yes | no | Serve the web chat for signed-in people. Off: the chat pages answer 404; the API is unaffected |
| `files.max_bytes` | int (1 KiB–512 MiB) | `26214400` | role, plan, user | yes | no | Largest single upload, in bytes |
| `files.storage_per_user_mb` | int (0–1048576) | `1024` | role, plan, user | no | no | Upload storage per person, in MiB. 0 = no uploads |
| `files.default_ttl` | duration (`0s`–3650d) | `0s` | global | no | no | Uploads are deleted this long after upload. 0s = kept until deleted |
| `api.responses.store_ttl` | duration (1h–90d) | `30d` | global | no | no | How long stored /v1/responses objects are kept for previous_response_id |
| `chat.projects.enabled` | bool | `false` | role, plan, user | yes | no | Projects in the web chat: folders of chats with shared files and instructions |
| `chat.search.enabled` | bool | `false` | role, plan, user | yes | no | Search across one's own chats |
| `chat.export.enabled` | bool | `false` | role, plan, user | yes | no | Export a chat as Markdown or JSON |
| `chat.branches.enabled` | bool | `false` | role, plan, user | yes | no | Edit a sent message or regenerate an answer; earlier versions stay as branches |
| `chat.custom_instructions.enabled` | bool | `false` | role, plan, user | yes | no | Custom instructions per person and per project |
| `chat.artifacts.enabled` | bool | `false` | role, plan, user | yes | no | Code and documents in a side panel, with versions |
| `chat.uploads.enabled` | bool | `false` | role, plan, user | yes | no | Attach files and images to chat messages (uses the Files API limits) |
| `chat.slash_commands.enabled` | bool | `false` | role, plan, user | yes | no | Slash commands in the chat composer |
| `chat.quota_meter.enabled` | bool | `false` | role, plan, user | yes | no | Show the plan's token use in the chat |
| `chat.memory.enabled` | bool | `false` | role, plan, user | yes | no | Chat memory. Each person also has their own switch and can see and delete what is remembered |
| `chat.voice.mode` | enum `off` \| `server` \| `browser` | `off` | role, plan, user | yes | no | Voice input. server: transcribed by this server (needs features.audio_transcriptions). browser: by the browser's own speech recognition |
| `chat.tools.web_search.enabled` | bool | `false` | role, plan, user | yes | no | The web search tool in chat. Also needs web_search.provider |
| `chat.tools.fetch_page.enabled` | bool | `false` | role, plan, user | yes | no | The fetch page tool in chat: reads a public web page (robots.txt respected, size limited, no private network addresses) |
| `chat.tools.run_code.enabled` | bool | `false` | role, plan, user | yes | no | Run Python and JavaScript in a sandbox container from the chat (also needs the sandbox image) |
| `chat.tools.mcp.enabled` | bool | `false` | role, plan, user | yes | no | Tools of the MCP connectors an admin registered, in the chat (each enabled connector the caller's plan and role may use) |
| `chat.share.org.enabled` | bool | `false` | role, plan, user | yes | no | Share a chat as a read-only link for members of the same organisation |
| `chat.share.public.enabled` | bool | `false` | role, plan, user | yes | no | Share a chat as a read-only link anyone can open |
| `chat.retention` | duration (`0s`–3650d) | `0s` | global | no | no | Delete chats not changed for this long. 0s = keep until the person deletes them |
| `web_search.provider` | enum `off` \| `searxng` | `off` | global | no | no | The web search provider. off: no search. searxng: a self-hosted SearXNG set in config web_search.searxng |
| `web_search.max_results` | int (1–20) | `5` | global | no | no | Results per search given to the model |
| `web_search.safe_search` | int (0–2) | `1` | global | no | no | SafeSearch level sent to the provider: 0 off, 1 moderate, 2 strict |
| `routing.prefix_affinity` | bool | `false` | global | no | no | Send requests that share a prompt prefix to the worker that already holds it in its KV cache |
| `routing.fallbacks.enabled` | bool | `false` | global | no | no | When a model cannot serve, try the next model of its fallback chain |
| `ops.workers.registration` | bool | `false` | global | no | no | Inference workers (vLLM, SGLang, remote llama-server) may register themselves with a worker token |
| `ops.workers.heartbeat_timeout` | duration (5s–10m) | `30s` | global | no | no | A worker silent this long is marked down and gets no requests |
| `ops.workers.token_failures_per_ip` | int (0–10000) | `0` | global | no | no | Wrong worker tokens from one client IP within 15 minutes before it gets `too_many_attempts` for the rest of the 15 minutes. `0`: no lockout (wrong tokens are still counted and logged) |
| `ops.status_page.enabled` | bool | `false` | global | no | no | Serve the public status summary at GET /public/status |
| `ops.status_page.message` | string | `""` | global | no | no | A note on `GET /public/status`, e.g. the latest incident. Plain text, one line, at most 200 characters. Empty: none (during maintenance, `ops.maintenance.message` is shown) |
| `abuse.reports.enabled` | bool | `false` | role, plan, user | yes | no | People may report a chat, message, share link or person to the admins |
| `abuse.reports.per_day` | int (1–1000) | `10` | role, plan, user | no | no | Reports one person may file per day |
| `abuse.moderation.enabled` | bool | `false` | global | no | no | Check prompts with the moderation service set in config abuse.moderation before they reach a model. Flagged prompts are refused with content_flagged |
| `abuse.moderation.fail_open` | bool | `false` | global | no | no | When the moderation service cannot be reached, times out or answers with an error, let the prompt through (logged) instead of refusing it with moderation_unavailable |
| `api.tool_call_normalisation` | bool | `false` | global | no | no | Turn tool calls that a model writes as plain text (Hermes, Qwen, Llama and Mistral formats) into structured tool_calls |
| `api.think_tag_split` | bool | `true` | global | no | no | Move a <think>…</think> block that an OpenAI-compatible engine left at the start of content into reasoning_content |
| `routing.kv_admission` | bool | `false` | global | no | no | Admit a request to a worker only when it reports enough free KV cache for the prompt; otherwise the request waits in the queue |
| `routing.lora_adapters` | bool | `false` | global | no | no | Serve the LoRA adapters registered on a model as model names of their own (vLLM and SGLang workers) |
| `features.usage_dashboards` | bool | `false` | global | yes | no | Usage dashboards per person, team and model in the admin console and the organisation pages |
| `usage.rejections.aggregate` | bool | `true` | global | no | no | Count refused requests (rate limits, full queues, quotas: status `rejected`) per person, key, model, error and minute instead of storing one usage row each. A fix, so on by default: a flood of refusals can no longer fill the disk. Totals stay exact. Off: one `usage_events` row per refused request, as before |

### Agent policy (`agent.*`)

Read by the coding agent ([agent-settings.md § Server flags](agent-settings.md#server-flags-the-agent-reads)). The client-visible ones reach the agent through `GET /v1/flags`; `agent.policy` is served by `GET /v1/agent/policy` ([api.md](api.md#get-v1agentpolicy)). They are policy: they only tighten what the agent's own settings allow, except `agent.media.vision_model` and `agent.memory.org_memory`, which supply defaults. Organisations choose them with `plan`, `role` or `user` rules.

| Key | Type | Default | Scopes | CV | RR | Description |
|---|---|---|---|---|---|---|
| `agent.default_permission_mode` | enum `unset` \| `default` \| `accept-edits` \| `plan` \| `auto` \| `bypass` | `unset` | role, plan, user | yes | no | The permission mode agent sessions start in, above the person's own settings files (--mode on the command line still wins). unset: their settings decide |
| `agent.bypass_mode_allowed` | bool | `true` | role, plan, user | yes | no | The agent's bypass mode (no permission checks at all) may be chosen. Off: it is refused, whatever the local settings say |
| `agent.compaction.threshold` | int (0–100) | `0` | role, plan, user | yes | no | Percent of the context window at which the agent compacts the conversation. 0: the agent's own setting decides |
| `agent.auto_mode_allowed` | bool | `true` | role, plan, user | yes | no | The agent's auto mode (sandboxed commands and project edits without asking) may be chosen. It also needs the OS sandbox and the person's own switch. Off: refused |
| `agent.sandbox.required` | bool | `false` | role, plan, user | yes | no | The agent refuses shell commands when the OS sandbox is not available |
| `agent.sandbox.network_allowlist` | list | `[]` | role, plan, user | yes | no | Host names sandboxed agent commands may reach, added to every session's allowed domains (a leading *. covers subdomains). The server never connects to them |
| `agent.mcp.allowed_servers` | list | `[]` | role, plan, user | yes | no | MCP server names people may add to the agent. Empty: no limit |
| `agent.mcp.denied_servers` | list | `[]` | role, plan, user | yes | no | MCP server names the agent never starts, whatever the local settings say |
| `agent.hooks.managed_only` | bool | `false` | role, plan, user | yes | no | Only hooks from managed settings and the server policy run in the agent; the person's and the project's hooks are ignored |
| `agent.plugins.allowed_marketplaces` | list | `[]` | role, plan, user | yes | no | Plugin marketplace names or addresses the agent may install from. Empty: no limit. The server never connects to them |
| `agent.subagents.max_parallel` | int (1–64) | `4` | role, plan, user | yes | no | Most subagents one agent session runs at once (a cap on the local setting) |
| `agent.media.vision_model` | string | `""` | role, plan, user | yes | no | Default model, as provider/model, that describes images for agent sessions whose model cannot see them. Empty: none |
| `agent.memory.org_memory` | string | `""` | role, plan, user | yes | no | Text added to every agent session's memory, such as team conventions. Empty: none |
| `agent.policy` | json | `{}` | role, plan, user | no | no | The organisation's agent settings: a settings file as JSON (permissions, sandbox, hooks, MCP server lists), at most 64 KiB, served to each signed-in client at GET /v1/agent/policy and put above the person's own settings. Clients refuse a policy that is not a valid settings file |

## Login throttling semantics (GAP-23)

- **Per IP:** failures from one client IP within `auth.login.ip_window` are counted. At `max_failures_per_ip`, that IP gets 429 `too_many_attempts` (with `Retry-After`) until the window has passed.
- **IP key** (R4-4): every per-IP limit (login, sign-up, device flow, forgot, resend) counts IPv4 addresses as /32 and IPv6 addresses as their **/64**, because one IPv6 user owns at least 2^64 addresses. IPv4-mapped IPv6 counts as IPv4. `ip_key()` in `manthan-auth` is the only place that builds the key.
- **Per account, all IPs** (R4-4): at `max_failures_per_account_global` failures in 24 h, logins to that account need a valid `captcha_token` (400 `captcha_failed` without it; the answer is the same for unknown emails). This is not a lockout: a person who solves the CAPTCHA can log in. If `auth.signup.captcha` is `off` there is nothing to solve, so instead IP keys that have not logged in to this account in the last 90 days share one attempt per `lockout_base`; known IP keys are unaffected, and `doctor` warns when exposure is on without a CAPTCHA.
- **Breached passwords** (R4-4): sign-up, reset and change check new passwords against a bundled list of common breached passwords (offline; no network call) → 400 `password_policy`. Flag `auth.password.breached_check`; off skips the whole check. The list is compiled in (`crates/manthan-auth/src/`): about 540 handwritten stems (`common-passwords.txt`) plus the 100,000 most common passwords of the xato.net ten-million-password set as published in SecLists, 96,516 entries after lowercasing and removing duplicates (`passwords/xato-net-100k.txt`; public-domain data in an MIT-licensed compilation, provenance in `passwords/NOTICE.md`). The password is lowercased and refused when it, or it with look-alike characters swapped back (`p@ssw0rd` → `password`), is on either list; when its core from the first to the last letter is on either list and at most 6 digits or symbols surround it (`Dragon2024!`); or when it is a pattern (at most two distinct characters, a counting run, or a unit of up to 4 characters repeated). Cost: about 740 KiB of binary, a 380 KB index built on first use (about 2 ms), and about 1 µs per check.
- **Per account:** after `max_failures_per_account` failures, the backoff is `lockout_base × 2^(n − max)`, capped at `lockout_max`. With `backoff_scope = account_ip` the counter key is (account, IP), so only IPs that failed are slowed down. `account` keys it by the account alone.
- **During a backoff** the request is answered with 429 **without** running Argon2, so throttled attempts cost no hashing.
- A successful login resets the account counter for that key (not the per-IP counter).
- Counters live in the `AttemptLimiter` ([interfaces.md](interfaces.md#attemptlimiter-crate-manthan-auth)); they are in memory in Phase 1 and are lost on restart.

## Client view: `GET /v1/flags`

Returns only `CV = yes` flags, evaluated for the caller (see [api.md](api.md#get-v1flags)). The response is the same for every request with the same context and flag snapshot, and carries an `etag` so clients can poll cheaply (`If-None-Match` → 304).

## Example `manthan.toml` `[flags]` section

```toml
[flags.auth.signup]
mode = "invite_only"

[flags.auth.invites]
enabled = true
who_can_invite = "admins"
default_expiry = "7d"

[flags.features]
vision = true

[flags.models."qwen3-8b"]
idle_unload = "0s"

[[flags.rules]]
flag = "limits.max_output_tokens"
match = { roles = ["admin"] }
value = 32768
```

## CLI

`manthan-server flags list | get <key> | set <key> <value> [--note] | clear <key> | explain <key> [--user usr_…|email]`. The CLI writes overrides directly to the DB through the same repository and audit path as the API (`actor_kind = cli`).
