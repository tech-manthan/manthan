# Configuration: `manthan.toml` (Phase 1 contract)

Loading rules (ADR-0009): built-in defaults → `manthan.toml` → `MANTHAN_*` env → CLI flags; later wins. The file path comes from `--config <path>`, else `MANTHAN_CONFIG`, else `./manthan.toml`. A missing file is fine; an unreadable or invalid one stops startup. **Unknown keys are rejected**, and the error names the key and its source (file:line or env var). All validation errors are reported together.

- **Env names:** `MANTHAN_` + the key path in uppercase, with `__` between levels: `exposure.public_url` → `MANTHAN_EXPOSURE__PUBLIC_URL`. Lists in env use TOML syntax: `MANTHAN_EXPOSURE__EXTRA_ORIGINS='["https://a.example"]'`. `[[models]]` cannot be set from env.
- **Reserved:** `MANTHAN_FLAG_*` belongs to feature flags ([flags.md](flags.md)) and `MANTHAN_CONFIG` is the file path. The config loader ignores both.
- **Restart:** every key in this file needs a restart, except `[flags]`, which is watched and hot-reloaded. Runtime-changeable behaviour lives in flags, never here, and a setting is never in both places.
- **No hard-coded hosts, ports or model names in code.** The defaults below are the only place they appear, and every one can be overridden.
- `manthan-server config show` prints the merged config with each value's source; secrets are shown as `"<redacted>"`.

## `public_url` lives in `[exposure]`

`exposure.public_url` is the single source of every externally visible URL. It sits in `[exposure]`, next to `provider` and `extra_origins`, as in ARCHITECTURE-PLAN §12.1 and ADR-0014: the public URL is a property of how the server is exposed (tunnel vs reverse proxy), not of the listener. ARCHITECTURE-PLAN §1.4's `[server] public_url` is superseded, and `server.public_url` is an unknown key.

Derived values (computed by `manthan-config`, never configured separately):

| Derived | Value |
|---|---|
| JWT `iss` | `public_url` without a trailing slash |
| Email links | `{public_url}{ui.base_path}/verify-email?token=…`, `{public_url}{ui.base_path}/reset-password?token=…`, invites `{public_url}{ui.base_path}/signup?invite=…` |
| Device flow `verification_uri` | `{public_url}{ui.base_path}/device` |
| CORS allowed origins | origin of `public_url` + `extra_origins` |
| Cookie attributes | host-only (no `Domain` attribute), `Secure` when the scheme is `https` or the host is loopback |
| OAuth redirect / passkey RP id (Phase 3) | `{public_url}/auth/callback/{provider}` / host of `public_url` |

If `public_url` is empty, `serve` uses `http://<server.bind>` and logs a warning; `doctor` reports it as an error when `exposure.provider != "none"`.

## Keys

### `[server]`

| Key | Type | Default | Env | Description |
|---|---|---|---|---|
| `server.bind` | socket address | `"127.0.0.1:8080"` | `MANTHAN_SERVER__BIND` | Main HTTP listener. Must be a loopback address when `exposure.provider` is a tunnel (ADR-0014) |
| `server.shutdown_grace` | duration | `"30s"` | `MANTHAN_SERVER__SHUTDOWN_GRACE` | How long to drain in-flight streams on SIGTERM |
| `server.trusted_proxies` | list of CIDR | `["127.0.0.1/32", "::1/128"]` | `MANTHAN_SERVER__TRUSTED_PROXIES` | Peers whose forwarding header is believed |
| `server.client_ip_header` | enum `none` \| `x-forwarded-for` \| `cf-connecting-ip` | `"x-forwarded-for"` | `MANTHAN_SERVER__CLIENT_IP_HEADER` | Where the client IP comes from when the peer is a trusted proxy (rightmost untrusted entry of XFF). Used for per-IP limits and audit |
| `server.http2` | bool | `true` | `MANTHAN_SERVER__HTTP2` | Accept h2c / HTTP/2 |

### `[exposure]`

| Key | Type | Default | Env | Description |
|---|---|---|---|---|
| `exposure.provider` | enum `none` \| `tailscale-funnel` \| `cloudflare-tunnel` \| `reverse-proxy` | `"none"` | `MANTHAN_EXPOSURE__PROVIDER` | How the server is reached from outside. Manthan does not start the tunnel (ADR-0014); this drives checks in `doctor` and the bind check |
| `exposure.public_url` | URL | `""` | `MANTHAN_EXPOSURE__PUBLIC_URL` | External base URL, e.g. `https://<machine>.<tailnet>.ts.net`. No path, no trailing slash |
| `exposure.extra_origins` | list of origins | `[]` | `MANTHAN_EXPOSURE__EXTRA_ORIGINS` | Extra CORS origins (e.g. the Vite dev server during UI work) |

### `[ui]` (embedded SPA, ADR-0013)

| Key | Type | Default | Env | Description |
|---|---|---|---|---|
| `ui.base_path` | path | `"/ui"` | `MANTHAN_UI__BASE_PATH` | Where the SPA is mounted. Must not be `/`, `/v1`, `/auth`, `/admin`, `/healthz`, `/readyz`, `/metrics`, `/openapi.json` or under them. Admin pages are at `{base_path}/admin/…`, user pages at `{base_path}/login`, `/signup`, `/verify-email`, `/reset-password`, `/device`, `/account`. `GET /` redirects to it. Whether the SPA is served at all is the flag `features.admin_ui` |
| `ui.dev_proxy` | URL | `""` | `MANTHAN_UI__DEV_PROXY` | Debug builds only: proxy `{base_path}` to a Vite dev server |

### `[database]`

| Key | Type | Default | Env | Description |
|---|---|---|---|---|
| `database.url` | URL (**secret if it holds a password**) | `"sqlite://data/manthan.db?mode=rwc"` | `MANTHAN_DATABASE__URL` | `sqlite://…` or `postgres://…`. A URL with a password in the TOML is refused; use env or `url_file` |
| `database.url_file` | path | `""` | `MANTHAN_DATABASE__URL_FILE` | Read the URL from this file (wins over `url`) |
| `database.max_connections` | int | `8` | `MANTHAN_DATABASE__MAX_CONNECTIONS` | Pool size |
| `database.acquire_timeout` | duration | `"5s"` | `MANTHAN_DATABASE__ACQUIRE_TIMEOUT` | Pool acquire timeout |
| `database.sqlite_busy_timeout` | duration | `"5s"` | `MANTHAN_DATABASE__SQLITE_BUSY_TIMEOUT` | SQLite `busy_timeout`; WAL mode is always on |
| `database.auto_migrate` | bool | `false` | `MANTHAN_DATABASE__AUTO_MIGRATE` | Apply pending migrations at `serve` start; otherwise refuse to start |

### `[data]`

| Key | Type | Default | Env | Description |
|---|---|---|---|---|
| `data.dir` | path | `"data"` | `MANTHAN_DATA__DIR` | Writable state: SQLite file, generated JWT key, sidecar logs. Created with mode 0700 |

### `[auth]`

| Key | Type | Default | Env | Description |
|---|---|---|---|---|
| `auth.jwt.key_file` | path (**secret**) | `""` → `{data.dir}/jwt-ed25519.pem` | `MANTHAN_AUTH__JWT__KEY_FILE` | Ed25519 private key (PKCS#8 PEM). If empty and the default file is missing, `serve` generates one (mode 0600) and logs that it did |
| `auth.jwt.previous_key_files` | list of paths | `[]` | `MANTHAN_AUTH__JWT__PREVIOUS_KEY_FILES` | Old keys still accepted for verification during rotation (ADR-0007, by `kid`) |
| `auth.jwt.audience` | string | `"manthan"` | `MANTHAN_AUTH__JWT__AUDIENCE` | JWT `aud` |
| `auth.jwt.leeway` | duration | `"30s"` | `MANTHAN_AUTH__JWT__LEEWAY` | Clock-skew allowance |
| `auth.password.argon2_m_kib` | int ≥ 19456 | `19456` | `MANTHAN_AUTH__PASSWORD__ARGON2_M_KIB` | Argon2id memory (ADR-0008); lower values are rejected unless `t` compensates per the OWASP table |
| `auth.password.argon2_t` | int ≥ 1 | `2` | `MANTHAN_AUTH__PASSWORD__ARGON2_T` | Iterations |
| `auth.password.argon2_p` | int | `1` | `MANTHAN_AUTH__PASSWORD__ARGON2_P` | Parallelism |
| `auth.password.max_concurrent_hashes` | int | `4` | `MANTHAN_AUTH__PASSWORD__MAX_CONCURRENT_HASHES` | Semaphore around hashing (ADR-0008) |
| `auth.turnstile.site_key` | string | `""` | `MANTHAN_AUTH__TURNSTILE__SITE_KEY` | Public site key, returned by `GET /auth/config` |
| `auth.turnstile.secret` | string (**secret**) | — | `MANTHAN_AUTH__TURNSTILE__SECRET` / `…__SECRET_FILE` | Required when flag `auth.signup.captcha = turnstile` |
| `auth.device_flow.client_ids` | list | `["manthan-cli"]` | `MANTHAN_AUTH__DEVICE_FLOW__CLIENT_IDS` | Accepted `client_id` values (public clients, no secret) |

### `[email]`

| Key | Type | Default | Env | Description |
|---|---|---|---|---|
| `email.mailer` | enum `log` \| `smtp` | `"log"` | `MANTHAN_EMAIL__MAILER` | `log` writes the message (with its link) to the log at info level, for development. **Switching to `smtp` with real recipients needs the user's approval** (CLAUDE.md) |
| `email.from` | string | `""` | `MANTHAN_EMAIL__FROM` | `Name <addr>`; required for `smtp` |
| `email.smtp.host` | string | `""` | `MANTHAN_EMAIL__SMTP__HOST` | |
| `email.smtp.port` | int | `587` | `MANTHAN_EMAIL__SMTP__PORT` | |
| `email.smtp.tls` | enum `starttls` \| `tls` \| `none` | `"starttls"` | `MANTHAN_EMAIL__SMTP__TLS` | `none` only allowed for loopback hosts |
| `email.smtp.username` | string | `""` | `MANTHAN_EMAIL__SMTP__USERNAME` | |
| `email.smtp.password` | string (**secret**) | — | `MANTHAN_EMAIL__SMTP__PASSWORD` / `…__PASSWORD_FILE` | |
| `email.smtp.timeout` | duration | `"10s"` | `MANTHAN_EMAIL__SMTP__TIMEOUT` | |

### `[backends]`

| Key | Type | Default | Env | Description |
|---|---|---|---|---|
| `backends.models_dir` | path | `"models"` | `MANTHAN_BACKENDS__MODELS_DIR` | Root for model files; model paths are relative to it and may not escape it |
| `backends.llama_server.binary` | path | `"llama-server"` | `MANTHAN_BACKENDS__LLAMA_SERVER__BINARY` | Resolved via `PATH` if not absolute |
| `backends.llama_server.host` | IP | `"127.0.0.1"` | `MANTHAN_BACKENDS__LLAMA_SERVER__HOST` | Must be loopback (ADR-0004); anything else is a startup error |
| `backends.llama_server.port_range` | string `"lo-hi"` | `""` | `MANTHAN_BACKENDS__LLAMA_SERVER__PORT_RANGE` | Empty = ask the OS for a free port per sidecar |
| `backends.llama_server.startup_timeout` | duration | `"180s"` | `MANTHAN_BACKENDS__LLAMA_SERVER__STARTUP_TIMEOUT` | Wait for `/health` after spawn |
| `backends.llama_server.health_interval` | duration | `"5s"` | `MANTHAN_BACKENDS__LLAMA_SERVER__HEALTH_INTERVAL` | |
| `backends.llama_server.restart_backoff_max` | duration | `"60s"` | `MANTHAN_BACKENDS__LLAMA_SERVER__RESTART_BACKOFF_MAX` | Crash restart backoff ceiling |
| `backends.llama_server.extra_args` | list | `[]` | `MANTHAN_BACKENDS__LLAMA_SERVER__EXTRA_ARGS` | Appended to every sidecar's arguments |
| `backends.verify_checksums` | enum `startup` \| `load` \| `off` | `"load"` | `MANTHAN_BACKENDS__VERIFY_CHECKSUMS` | When to check `sha256` of model files |

### `[[models]]` (array; not settable by env)

Each entry is upserted into the `models` table at start (`source = 'config'`). Fields that are also flags (`enabled`, `plans`, `load_mode`, `idle_unload`, `max_context`) are the flag default ([flags.md § Templated](flags.md#templated-model-flags)).

| Key | Type | Default | Description |
|---|---|---|---|
| `name` | string `^[a-z0-9][a-z0-9._-]{0,63}$` | required | OpenAI-visible model id |
| `display_name` | string | `name` | |
| `backend` | enum `llama_server` \| `openai_compat` \| `mock` | required | |
| `capabilities` | list of `chat` \| `completions` \| `embeddings` \| `tools` \| `vision` \| `json_schema` | `["chat", "completions"]` | What the model can serve; requests needing a missing one fail with `unsupported_parameter`/`unsupported_content_part` |
| `path` | path | — | GGUF file relative to `backends.models_dir` (required for `llama_server`) |
| `sha256` | hex | — | Expected checksum of `path` |
| `mmproj` | path | — | Vision projector (adds `--mmproj`) |
| `mmproj_sha256` | hex | — | |
| `url` | URL | — | Base URL for `openai_compat` |
| `api_key_env` | env var name (**secret by reference**) | — | Env var holding the upstream key for `openai_compat` |
| `ctx_size` | int | `8192` | `--ctx-size` (total, split across `parallel` slots) |
| `parallel` | int | `2` | `--parallel` slots |
| `max_context` | int | `ctx_size / parallel` | Per-request context cap |
| `max_output_tokens` | int | `4096` | Model-level cap on `max_tokens` |
| `gpu_layers` | `"auto"` \| `"all"` \| int | `"all"` | `--n-gpu-layers` |
| `cache_type_k` / `cache_type_v` | string | — | `--cache-type-k/v` (e.g. `q8_0`) |
| `jinja` | bool | `true` | `--jinja` (needed for tool calls) |
| `extra_args` | list | `[]` | Extra `llama-server` args for this model |
| `load` | enum `always` \| `on_demand` | `"on_demand"` | Flag default for `load_mode` |
| `idle_unload` | duration | `"10m"` | Flag default |
| `memory_estimate_mb` | int | from file size × 1.2 + KV estimate | Used against `models.memory_budget_mb` |
| `aliases` | list | `[]` | Upserted into `model_aliases` (`source = 'config'`) |
| `plans` | list | `["*"]` | Flag default for `models.<name>.plans` |
| `enabled` | bool | `true` | Flag default |
| `owned_by` | string | `"manthan"` | `owned_by` in `/v1/models` |

Example (model names are examples, not defaults; the real choices come from `docs/specs/test-models.md`):

```toml
[[models]]
name = "main-chat"
backend = "llama_server"
path = "main-chat-q4_k_m.gguf"
capabilities = ["chat", "completions", "tools", "json_schema"]
ctx_size = 32768
parallel = 4
load = "always"
aliases = ["manthan-fast"]
```

### `[telemetry]`

| Key | Type | Default | Env | Description |
|---|---|---|---|---|
| `telemetry.log_format` | enum `auto` \| `pretty` \| `json` | `"auto"` | `MANTHAN_TELEMETRY__LOG_FORMAT` | `auto` = pretty on a TTY, JSON otherwise. The level is the flag `ops.log_level` |
| `telemetry.otlp.endpoint` | URL | `""` | `MANTHAN_TELEMETRY__OTLP__ENDPOINT` | Empty = tracing export off (ADR-0016) |
| `telemetry.otlp.protocol` | enum `grpc` \| `http` | `"grpc"` | `MANTHAN_TELEMETRY__OTLP__PROTOCOL` | |
| `telemetry.service_name` | string | `"manthan-server"` | `MANTHAN_TELEMETRY__SERVICE_NAME` | |
| `telemetry.metrics.bind` | socket address | `"127.0.0.1:9464"` | `MANTHAN_TELEMETRY__METRICS__BIND` | **Separate listener** for `GET /metrics`. Tunnels only forward `server.bind`, so metrics are not public. Must be loopback unless `telemetry.metrics.token` is set. Empty = only the admin-authenticated `/metrics` on the main listener |
| `telemetry.metrics.token` | string (**secret**) | — | `MANTHAN_TELEMETRY__METRICS__TOKEN` / `…__TOKEN_FILE` | If set, the metrics listener requires `Authorization: Bearer <token>` |

### `[flags]`

Flag values and rules, hot-reloaded. Syntax in [flags.md](flags.md#example-manthantoml-flags-section). Not settable through `MANTHAN_*` (use `MANTHAN_FLAG_*`).

## Secrets

Secrets come **only** from env vars or `*_file` paths and are never read from the TOML. If a TOML file contains a secret key, startup fails with "secret `<key>` must come from env or a file". Values are wrapped in a redacting type (`Secret<String>`) that prints as `<redacted>`.

| Secret | Env | File variant |
|---|---|---|
| JWT signing key (Ed25519 PEM) | — | `auth.jwt.key_file` / `MANTHAN_AUTH__JWT__KEY_FILE` (path is config; the content is the secret) |
| Database URL with password | `MANTHAN_DATABASE__URL` | `MANTHAN_DATABASE__URL_FILE` |
| SMTP password | `MANTHAN_EMAIL__SMTP__PASSWORD` | `MANTHAN_EMAIL__SMTP__PASSWORD_FILE` |
| Turnstile secret | `MANTHAN_AUTH__TURNSTILE__SECRET` | `MANTHAN_AUTH__TURNSTILE__SECRET_FILE` |
| Metrics bearer token | `MANTHAN_TELEMETRY__METRICS__TOKEN` | `MANTHAN_TELEMETRY__METRICS__TOKEN_FILE` |
| Upstream API keys for `openai_compat` models | the env var named by `[[models]].api_key_env` | — |

`*_FILE` contents are trimmed of a trailing newline. The files must not be world-readable (`doctor` warns about mode > 0600).

## CLI flags (highest layer)

`manthan-server serve [--config PATH] [--bind ADDR] [--public-url URL] [--database-url URL] [--log-format auto|pretty|json]`. Each maps to the key of the same name. `manthan-server migrate [--database-url URL]`.

## Example (Mac test setup)

```toml
[server]
bind = "127.0.0.1:8080"

[exposure]
provider = "tailscale-funnel"
public_url = "https://manthan.example-tailnet.ts.net"   # replace with your Funnel URL

[database]
url = "sqlite://data/manthan.db?mode=rwc"

[email]
mailer = "log"

[backends]
models_dir = "models"

[flags.auth.signup]
mode = "invite_only"
```
