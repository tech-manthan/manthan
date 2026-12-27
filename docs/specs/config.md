# Configuration: `manthan.toml` (Phase 1 contract)

Loading rules (ADR-0009): built-in defaults → `manthan.toml` → `MANTHAN_*` env → CLI flags; later wins. The file path comes from `--config <path>`, else `MANTHAN_CONFIG`, else `./manthan.toml`. A missing file is fine; an unreadable or invalid one stops startup. **Unknown keys are rejected**, and the error names the key and its source (file:line or env var). All validation errors are reported together.

- **Env names:** `MANTHAN_` + the key path in uppercase, with `__` between levels: `exposure.public_url` → `MANTHAN_EXPOSURE__PUBLIC_URL`. Lists in env use TOML syntax: `MANTHAN_EXPOSURE__EXTRA_ORIGINS='["https://a.example"]'`. `[[models]]` cannot be set from env.
- **Reserved:** `MANTHAN_FLAG_*` belongs to feature flags ([flags.md](flags.md)), `MANTHAN_CONFIG` is the file path, `MANTHAN_DOCTOR_*` and `MANTHAN_CLI_*` belong to tools (request 87; `doctor` reads its SSE key from `MANTHAN_DOCTOR_API_KEY` by default), and `MANTHAN_BASE_URL`, `MANTHAN_API_KEY` and `MANTHAN_URL` belong to the client libraries and the docs' examples (request 183). The config loader ignores all of them, so they are never config keys and never refused as unknown.
- **Restart:** every key in this file needs a restart, except `[flags]`, which is watched and hot-reloaded. Runtime-changeable behaviour lives in flags, never here, and a setting is never in both places.
- **No hard-coded hosts, ports or model names in code.** The defaults below are the only place they appear, and every one can be overridden.
- `manthan-server config show` prints the merged config with each value's source; secrets are shown as `"<redacted>"`.

## `public_url` lives in `[exposure]`

`exposure.public_url` is the single source of every externally visible URL. It sits in `[exposure]`, next to `provider` and `extra_origins`, as in ARCHITECTURE-PLAN §12.1 and ADR-0014: the public URL is a property of how the server is exposed (tunnel vs reverse proxy), not of the listener. ARCHITECTURE-PLAN §1.4's `[server] public_url` is superseded, and `server.public_url` is an unknown key.

Derived values (computed by `manthan-config`, never configured separately):

| Derived | Value |
|---|---|
| JWT `iss` | `public_url` without a trailing slash |
| Email links | `{public_url}{ui.base_path}/verify-email#token=…`, `{public_url}{ui.base_path}/reset-password#token=…`, invites `{public_url}{ui.base_path}/signup#invite=…`. Secrets go in the URL **fragment**, which browsers never send to the server or put in `Referer` (GAP-08) |
| Device flow `verification_uri` | `{public_url}{ui.base_path}/device` |
| CORS allowed origins | origin of `public_url` + `extra_origins` |
| Cookie attributes | host-only (no `Domain` attribute). `Secure` is set **unless** the scheme is `http` **and** the host is loopback (`localhost`, `127.0.0.0/8`, `::1`), where some browsers (Safari) drop a `Secure` cookie set over plain http. Any non-loopback `http` `public_url` is refused at startup and by `doctor` (below), so a cookie never travels without `Secure` off the machine |
| OAuth redirect / passkey RP id (Phase 3) | `{public_url}/auth/callback/{provider}` / host of `public_url` |

### Client IP per provider (GAP-03)

| `exposure.provider` | `auto` resolves to | Notes |
|---|---|---|
| `none` | `none` (peer address) | Direct connections only |
| `tailscale-funnel` | `x-forwarded-for` | `tailscaled` connects from loopback and adds the client IP. **1.I must confirm** against the installed `tailscaled` whether it appends to or overwrites a client-sent XFF, and record the result here |
| `cloudflare-tunnel` | `cf-connecting-ip` | Set by Cloudflare's edge and not client-controllable. **1.I verifies** with `cloudflared` |
| `reverse-proxy` | `x-forwarded-for` | The proxy must be in `trusted_proxies` |

If a trusted peer sends **no** client-IP header, the peer address is used and a warning is logged once per process. `doctor` checks end to end that a request through `public_url` arrives with a non-loopback client IP (test `doctor_checks_forwarded_client_ip`). 
**Who may set the client IP (R4-5).** On loopback TCP, any process of any local user looks like the tunnel. So with `exposure.provider` other than `none`, or an explicit `server.client_ip_header` other than `none`, the forwarding header is believed only when the request (a) arrives on the Unix socket (`server.bind = "unix:…"`), or (b) carries the right `x-manthan-proxy-secret`. `serve` refuses to start in either case when neither is configured. With a secret configured, a request without it is handled as a direct local connection: its forwarding headers are ignored and the peer address is used. **1.I must confirm** that the installed `tailscaled` and `cloudflared` can forward to a Unix socket. If one cannot, put a small reverse proxy that adds the secret in front and record it here.

If `public_url` is empty, `serve` uses `http://<server.bind>` and logs a warning; `doctor` reports it as an error when `exposure.provider != "none"`.

**Scheme rules (provisional, confirm in the 0.X review):**
- `http` is allowed only for a loopback host. `serve` refuses to start, and `doctor` reports an error, for an `http` `public_url` whose host is not loopback.
- When `exposure.provider` is `tailscale-funnel` or `cloudflare-tunnel`, `public_url` **must** be `https` (both terminate TLS at the edge). `reverse-proxy` may use `http` only with a loopback host, like `none`.
- An empty `public_url` falls back to `http://<server.bind>` only for a loopback TCP bind. With a Unix socket or a non-loopback bind it is a startup error.

**Loader details (1.A).** An explicitly set `auth.jwt.key_file` and every `previous_key_files` entry must exist. A missing variable named by `api_key_env` and a missing config file are warnings. `max_context` above `ctx_size` is accepted (the request is still capped at `ctx_size`).

## Keys

### `[server]`

| Key | Type | Default | Env | Description |
|---|---|---|---|---|
| `server.bind` | socket address or `unix:<path>` | `"127.0.0.1:8080"` | `MANTHAN_SERVER__BIND` | Main HTTP listener. `unix:<path>` listens on a Unix socket, created 0600 in a 0700 directory; refused as a config error on Windows (no Unix sockets there). Must be a loopback address when `exposure.provider` is a tunnel (ADR-0014) |
| `server.shutdown_grace` | duration | `"30s"` | `MANTHAN_SERVER__SHUTDOWN_GRACE` | How long to drain in-flight streams on SIGTERM |
| `server.trusted_proxies` | list of CIDR | `["127.0.0.1/32", "::1/128"]` | `MANTHAN_SERVER__TRUSTED_PROXIES` | Peers whose forwarding header is believed |
| `server.proxy_secret_file` | path (**secret**) | `""` | `MANTHAN_SERVER__PROXY_SECRET_FILE` | Shared secret the proxy sends as `x-manthan-proxy-secret` (constant-time check). The header is always removed before logging and handling |
| `server.trust_loopback_proxy` | bool | `false` | `MANTHAN_SERVER__TRUST_LOOPBACK_PROXY` | Believe the forwarding header from a loopback peer in `trusted_proxies` without `x-manthan-proxy-secret`, for tunnel clients that cannot send it (`cloudflared`, `tailscale serve`; request 77). Any local process can then set its client IP (T-NET-03, accepted risk): the server logs a warning at start. Prefer `server.bind = "unix:<path>"`. Satisfies the TCP-bind-with-tunnel rule in place of `proxy_secret_file` |
| `server.client_ip_header` | enum `auto` \| `none` \| `x-forwarded-for` \| `cf-connecting-ip` | `"auto"` | `MANTHAN_SERVER__CLIENT_IP_HEADER` | Where the client IP comes from when the peer is in `trusted_proxies`. `auto` picks it from `exposure.provider` (table below). For `x-forwarded-for` the **rightmost entry that is not a trusted proxy** is used; other headers are ignored. Used for per-IP limits and audit |
| `server.header_read_timeout` | duration | `"10s"` | `MANTHAN_SERVER__HEADER_READ_TIMEOUT` | Close connections that have not sent complete request headers in this time (slowloris, GAP-04) |
| `server.body_read_timeout` | duration | `"60s"` | `MANTHAN_SERVER__BODY_READ_TIMEOUT` | Max time to receive the request body |
| `server.max_connections` | int | `512` | `MANTHAN_SERVER__MAX_CONNECTIONS` | Open connections on the main listener; more are refused at accept |
| `server.http2_max_concurrent_streams` | int | `32` | `MANTHAN_SERVER__HTTP2_MAX_CONCURRENT_STREAMS` | Per HTTP/2 connection |
| `server.http2` | bool | `true` | `MANTHAN_SERVER__HTTP2` | Accept h2c / HTTP/2 |
| `server.internal_hosts` | list of host names or IP addresses | `[]` | `MANTHAN_SERVER__INTERNAL_HOSTS` | Extra `Host` names the main listener answers besides the host of `public_url`, the hosts of `exposure.extra_origins` and loopback names, compared without case and port: for example the pod or Service name that probes and in-cluster workers call (`manthan`, `manthan.default.svc`). No scheme, port or `*`. Every other host still gets 421 `misdirected_request`. These names never build a URL: links and cookies still come from `public_url` |

### `[exposure]`

| Key | Type | Default | Env | Description |
|---|---|---|---|---|
| `exposure.provider` | enum `none` \| `tailscale-funnel` \| `cloudflare-tunnel` \| `reverse-proxy` | `"none"` | `MANTHAN_EXPOSURE__PROVIDER` | How the server is reached from outside. Manthan does not start the tunnel (ADR-0014); this drives checks in `doctor` and the bind check |
| `exposure.public_url` | URL | `""` | `MANTHAN_EXPOSURE__PUBLIC_URL` | External base URL, e.g. `https://<machine>.<tailnet>.ts.net`. No path, no trailing slash. Must be `https` for the tunnel providers; `http` only with a loopback host (scheme rules above) |
| `exposure.extra_origins` | list of origins | `[]` | `MANTHAN_EXPOSURE__EXTRA_ORIGINS` | Extra CORS origins (e.g. the Vite dev server during UI work) |

### `[ui]` (embedded SPA, ADR-0013)

| Key | Type | Default | Env | Description |
|---|---|---|---|---|
| `ui.base_path` | path | `"/ui"` | `MANTHAN_UI__BASE_PATH` | Where the SPA is mounted. Must not be `/`, `/v1`, `/auth`, `/admin`, `/docs`, `/healthz`, `/readyz`, `/metrics`, `/openapi.json` or under them. Admin pages are at `{base_path}/admin/…`, user pages at `{base_path}/login`, `/signup`, `/verify-email`, `/reset-password`, `/device`, `/account`. `GET /` redirects to it. Whether the SPA is served at all is the flag `features.admin_ui` |
| `ui.chat_base_path` | path | `"/chat"` | `MANTHAN_UI__CHAT_BASE_PATH` | Where the web chat is mounted (served while the flag `features.web_chat_ui` is on; otherwise its pages answer 404). Same shape rules as `base_path`; must not be a reserved path (also `/public`, `/scim`, `/internal`), nor under or above `ui.base_path`. The console's sign-in page sends people back here after sign-in |
| `ui.dev_proxy` | URL | `""` | `MANTHAN_UI__DEV_PROXY` | **Deferred** (request 73): accepted and checked as an `http(s)` URL, but ignored with a startup warning; the gateway always serves the SPA embedded at build time. Planned: debug builds only, proxy `{base_path}` to a Vite dev server. Why deferred: the Vite dev server needs a WebSocket for hot reload and injects scripts that the SPA CSP forbids, so a proxy in the gateway would need a weaker CSP in debug builds; the reverse already works, as `npm run dev` in `web/admin` with `MANTHAN_DEV_API` set proxies the API to the server (add the Vite origin to `exposure.extra_origins`). The embedded `dist` is read at compile time: after `just web`, rebuild the server |

### `[database]`

| Key | Type | Default | Env | Description |
|---|---|---|---|---|
| `database.url` | URL (**secret if it holds a password**) | `"sqlite://data/manthan.db?mode=rwc"` | `MANTHAN_DATABASE__URL` | `sqlite://…` or `postgres://…`. A URL with a password in the TOML is refused; use env or `url_file` |
| `database.url_file` | path | `""` | `MANTHAN_DATABASE__URL_FILE` | Read the URL from this file (wins over `url`) |
| `database.max_connections` | int | `8` | `MANTHAN_DATABASE__MAX_CONNECTIONS` | Pool size |
| `database.min_connections` | int | `0` | `MANTHAN_DATABASE__MIN_CONNECTIONS` | Connections the pool keeps open even when idle (Postgres); at most `max_connections` |
| `database.acquire_timeout` | duration | `"5s"` | `MANTHAN_DATABASE__ACQUIRE_TIMEOUT` | Pool acquire timeout |
| `database.idle_timeout` | duration | `"10m"` | `MANTHAN_DATABASE__IDLE_TIMEOUT` | Close a connection idle this long (above `min_connections`); `"0s"` = never |
| `database.max_lifetime` | duration | `"30m"` | `MANTHAN_DATABASE__MAX_LIFETIME` | Replace a connection this old, so a failover or a pooler restart is picked up; `"0s"` = never |
| `database.sqlite_busy_timeout` | duration | `"5s"` | `MANTHAN_DATABASE__SQLITE_BUSY_TIMEOUT` | SQLite `busy_timeout`; WAL mode is always on |
| `database.auto_migrate` | bool | `false` | `MANTHAN_DATABASE__AUTO_MIGRATE` | Apply pending migrations at `serve` start; otherwise refuse to start |

### `[data]`

| Key | Type | Default | Env | Description |
|---|---|---|---|---|
| `data.dir` | path | `"data"` | `MANTHAN_DATA__DIR` | Writable state: SQLite file, generated JWT key, sidecar logs, `mail.log`. Created with mode 0700. The SQLite file and its `-wal`/`-shm`, the JWT key, `mail.log` and sidecar logs are created **0600 regardless of umask** (GAP-17). On Windows "0700/0600" means a protected ACL granting full control to the server's account, SYSTEM and Administrators only (`manthan-os`) |

### `[auth]`

| Key | Type | Default | Env | Description |
|---|---|---|---|---|
| `auth.jwt.key_file` | path (**secret**) | `""` → `{data.dir}/jwt-ed25519.pem` | `MANTHAN_AUTH__JWT__KEY_FILE` | Ed25519 private key (PKCS#8 PEM). If empty and the default file is missing, `serve` generates one (mode 0600) and logs that it did |
| `auth.jwt.previous_key_files` | list of paths | `[]` | `MANTHAN_AUTH__JWT__PREVIOUS_KEY_FILES` | Old keys still accepted for verification during rotation (ADR-0007, by `kid`) |
| `auth.jwt.audience` | string | `"manthan"` | `MANTHAN_AUTH__JWT__AUDIENCE` | JWT `aud` |
| `auth.jwt.leeway` | duration (0s–5m) | `"30s"` | `MANTHAN_AUTH__JWT__LEEWAY` | Clock-skew allowance |
| `auth.password.argon2_m_kib` | int ≥ 19456 | `19456` | `MANTHAN_AUTH__PASSWORD__ARGON2_M_KIB` | Argon2id memory (ADR-0008). Values below 19456 KiB are rejected at startup |
| `auth.password.argon2_t` | int ≥ 1 | `2` | `MANTHAN_AUTH__PASSWORD__ARGON2_T` | Iterations |
| `auth.password.argon2_p` | int | `1` | `MANTHAN_AUTH__PASSWORD__ARGON2_P` | Parallelism |
| `auth.password.max_concurrent_hashes` | int | `4` | `MANTHAN_AUTH__PASSWORD__MAX_CONCURRENT_HASHES` | Semaphore around hashing (ADR-0008) |
| `auth.password.hash_queue_timeout` | duration | `"5s"` | `MANTHAN_AUTH__PASSWORD__HASH_QUEUE_TIMEOUT` | Waiting longer than this for the hash semaphore → 429 `too_many_attempts` with `Retry-After` (GAP-27) |
| `auth.turnstile.site_key` | string | `""` | `MANTHAN_AUTH__TURNSTILE__SITE_KEY` | Public site key, returned by `GET /auth/config` |
| `auth.turnstile.secret` | string (**secret**) | — | `MANTHAN_AUTH__TURNSTILE__SECRET` / `…__SECRET_FILE` | Required when flag `auth.signup.captcha = turnstile` |
| `auth.turnstile.script_origin` | https origin | `"https://challenges.cloudflare.com"` | `MANTHAN_AUTH__TURNSTILE__SCRIPT_ORIGIN` | Where the widget script and frame come from. Added to the SPA CSP (`script-src`, `frame-src`) only while a captcha is configured, and used for `script_url` in `GET /auth/config` |
| `auth.device_flow.client_ids` | list | `["manthan-cli"]` | `MANTHAN_AUTH__DEVICE_FLOW__CLIENT_IDS` | Accepted `client_id` values (public clients, no secret) |

#### `[auth.identity_providers.<slug>]` (sign-in providers from config)

One table per provider; `<slug>` is lowercase letters, digits and dashes and is part of the redirect URL `{public_url}/auth/callback/<slug>`. At start these are copied into `identity_providers` with `source = "config"`; the console and API may then change only `enabled`. Set-up guides: docs site, Administration › Identity providers.

| Key | Type | Default | Env | Notes |
|---|---|---|---|---|
| `kind` | `oidc` \| `oauth` \| `ldap` \| `saml` | — (required) | — | `saml` is refused at start while SAML waits for a library |
| `preset` | `google` \| `github` \| `microsoft` \| `apple` \| `gitlab` \| `keycloak` \| `zitadel` \| `authentik` \| `entra` | none | — | Defaults and the flag the provider needs |
| `display_name` | string | the slug | — | Button text on the sign-in page |
| `enabled` | bool | `false` | — | Used when the row is first made; afterwards the console switches it |
| `jit_provisioning` | bool | `false` | — | Also needs flag `auth.sso.jit_provisioning` |
| `settings` | table | `{}` | — | Provider settings (`client_id`, `issuer`, `tenant`, `team_id`, `key_id`, `allowed_orgs`, `allowed_email_domains`, `claims`, `scopes`, `trust_email`, `group_roles`; LDAP `url`, `bind_dn`, `search_base`, `user_filter`, `*_attribute`, `starttls`, `tls_ca_pem`). Never secrets |
| `client_secret` | string (**secret**) | — | per slug: `MANTHAN_AUTH__IDENTITY_PROVIDERS__<SLUG>__CLIENT_SECRET` / `…__CLIENT_SECRET_FILE` | OIDC and OAuth client secret; Apple: the `.p8` key. Also `client_secret_file` in TOML |
| `bind_password` | string (**secret**) | — | per slug: `MANTHAN_AUTH__IDENTITY_PROVIDERS__<SLUG>__BIND_PASSWORD` / `…__BIND_PASSWORD_FILE` | LDAP service account password. Also `bind_password_file` in TOML |

### `[cluster]` (several replicas, server-v1.md § Cluster mode)

| Key | Type | Default | Env | Description |
|---|---|---|---|---|
| `cluster.mode` | enum `single` \| `cluster` | `"single"` | `MANTHAN_CLUSTER__MODE` | `single`: one server, everything in process. `cluster`: several replicas behind one URL; needs a `postgres://` `database.url`, `cluster.valkey_url` and an explicit `auth.jwt.key_file` (the same key on every replica), and warns about `files.store = "local"` and a missing `secrets.sealing_key` |
| `cluster.node_id` | string | `""` | `MANTHAN_CLUSTER__NODE_ID` | Name of this replica in logs, leases and `doctor` (letters, digits, `_-.`, at most 64). Empty = a random id per process. A restarted replica is a new lease holder either way |
| `cluster.valkey_url` | URL (**secret**) | — | `MANTHAN_CLUSTER__VALKEY_URL` / `MANTHAN_CLUSTER__VALKEY_URL_FILE` | `redis://[:password@]host:port/db` or `rediss://` for TLS (`valkey://`, `valkeys://` too). Shared rate limits, the credential-cache invalidations, login throttles and flag changes go through it. Required in cluster mode; ignored in single mode |
| `cluster.valkey_url_file` | path | — | `MANTHAN_CLUSTER__VALKEY_URL_FILE` | File holding the URL (first line) |
| `cluster.key_prefix` | string | `"manthan:"` | `MANTHAN_CLUSTER__KEY_PREFIX` | Put before every Valkey key and channel, so several installations can share one Valkey |
| `cluster.rate_limit_unavailable` | enum `closed` \| `open` | `"closed"` | `MANTHAN_CLUSTER__RATE_LIMIT_UNAVAILABLE` | While Valkey cannot be reached: `closed` refuses inference with 429 (`Retry-After: 1`), `open` lets requests through without the shared rate limit. Token counters read as 0 either way, and `/readyz` reports `valkey` |
| `cluster.valkey_timeout` | duration | `"2s"` | `MANTHAN_CLUSTER__VALKEY_TIMEOUT` | Connect and command timeout for Valkey |
| `cluster.leader_lease` | duration | `"30s"` | `MANTHAN_CLUSTER__LEADER_LEASE` | Lease of a background job's leader (at least 2s); renewed every third of it. If the leader dies, another replica takes over after at most this long |
| `cluster.job_interval` | duration | `"5m"` | `MANTHAN_CLUSTER__JOB_INTERVAL` | How often the leader runs each background job (expired uploads, sign-in challenges, usage and audit retention). Used in single mode too |
| `cluster.flags_poll_interval` | duration | `"2s"` | `MANTHAN_CLUSTER__FLAGS_POLL_INTERVAL` | How often each replica re-reads flag overrides from the database. In cluster mode a change also arrives through Valkey at once; the poll only catches a lost message |
| `cluster.stream_slot_lease` | duration | `"60s"` | `MANTHAN_CLUSTER__STREAM_SLOT_LEASE` | Cluster mode: each request holds a slot of its user's (plan `concurrent_streams`) and its API key's (`limits.max_concurrent_per_key`) concurrency count in Valkey, so the limits hold across every replica. The slot is renewed every third of this while the request runs and given back when it ends; a slot of a replica that died comes back after at most this long (at least 2s) |

### `[secrets]`

| Key | Type | Default | Env | Notes |
|---|---|---|---|---|
| `secrets.sealing_key` | string (**secret**) | — | `MANTHAN_SECRETS__SEALING_KEY` / `MANTHAN_SECRETS__SEALING_KEY_FILE` | One or more base64 32-byte keys separated by commas or white space (`openssl rand -base64 32`). The first seals new values (XChaCha20-Poly1305, `v1:<key id>:<b64>`); the others still open old ones, for rotation. Needed for authenticator apps, provider sign-in and secrets stored through the console; without it those answer 403 `feature_disabled` with `param` `secrets.sealing_key` |
| `secrets.sealing_key_file` | path | — | `MANTHAN_SECRETS__SEALING_KEY_FILE` | File with the key(s); `doctor` checks it is 0600 |

### `[email]`

| Key | Type | Default | Env | Description |
|---|---|---|---|---|
| `email.mailer` | enum `log` \| `smtp` | `"log"` | `MANTHAN_EMAIL__MAILER` | `log` appends each message (with its link) to `{data.dir}/mail.log` (mode 0600), **not** to the main log, for development (GAP-18). `doctor` warns when `log` is used with a tunnel provider. **Switching to `smtp` with real recipients needs the user's approval** (CLAUDE.md) |
| `email.from` | string | `""` | `MANTHAN_EMAIL__FROM` | Sender, `Name <addr>` or `addr`; required for `smtp`. Checked at startup. The address's domain is also the domain of every `Message-ID`, so use a domain you have verified with your provider (SPF, DKIM) |
| `email.reply_to` | string | `""` | `MANTHAN_EMAIL__REPLY_TO` | Optional `Reply-To`, `Name <addr>` or `addr`, for a mailbox that people read. Empty: no `Reply-To` |
| `email.product_name` | string | `"Manthan"` | `MANTHAN_EMAIL__PRODUCT_NAME` | Name in subjects, texts and the wordmark of the HTML part. 1–60 characters |
| `email.accent` | string | `"#FF5B1F"` | `MANTHAN_EMAIL__ACCENT` | `#rrggbb`: the thin rule at the top of the HTML part (the only use of colour) |
| `email.send_timeout` | duration | `"60s"` | `MANTHAN_EMAIL__SEND_TIMEOUT` | Longest time one delivery attempt may take, connection included |
| `email.retry.attempts` | int | `4` | `MANTHAN_EMAIL__RETRY__ATTEMPTS` | Tries per mail, the first included (1–10). Only transient failures are tried again: no connection, a timeout, or a 4xx answer. A 5xx answer (rejected recipient, wrong password) is never retried |
| `email.retry.initial_backoff` | duration | `"5s"` | `MANTHAN_EMAIL__RETRY__INITIAL_BACKOFF` | Wait before the second try; doubled for each further try |
| `email.retry.max_backoff` | duration | `"2m"` | `MANTHAN_EMAIL__RETRY__MAX_BACKOFF` | Longest wait between tries; not shorter than `initial_backoff` |
| `email.smtp.host` | string | `""` | `MANTHAN_EMAIL__SMTP__HOST` | Provider's SMTP host, e.g. `email-smtp.<region>.amazonaws.com` for Amazon SES |
| `email.smtp.port` | int | `587` | `MANTHAN_EMAIL__SMTP__PORT` | `587` with `starttls`, `465` with `tls` |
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
| `backends.llama_server.extra_args` | list | `[]` | `MANTHAN_BACKENDS__LLAMA_SERVER__EXTRA_ARGS` | Appended to every sidecar's arguments. Reserved flags are rejected (see below) |
| `backends.llama_server.env_passthrough` | list of env var names | `[]` | `MANTHAN_BACKENDS__LLAMA_SERVER__ENV_PASSTHROUGH` | Extra variables copied into the sidecar's otherwise empty environment (e.g. `CUDA_VISIBLE_DEVICES` on Linux). `LLAMA_*` and `MANTHAN_*` names are rejected (see below) |
| `backends.verify_checksums` | enum `startup` \| `load` \| `off` | `"load"` | `MANTHAN_BACKENDS__VERIFY_CHECKSUMS` | When to check `sha256` of model files: the model, its projector and, for a split model, every entry of `settings.shards` |
| `backends.vllm.binary` | path | `"vllm"` | `MANTHAN_BACKENDS__VLLM__BINARY` | The vLLM launcher for managed vLLM models (`engine = "vllm"` with a `path` and no `url`). Resolved via `PATH` if not absolute |
| `backends.vllm.launcher_args` | list | `["serve"]` | `MANTHAN_BACKENDS__VLLM__LAUNCHER_ARGS` | Arguments before the model path |
| `backends.vllm.startup_timeout` | duration | `"15m"` | `MANTHAN_BACKENDS__VLLM__STARTUP_TIMEOUT` | Wait for `/health`; the first start downloads and compiles |
| `backends.vllm.extra_args` | list | `[]` | `MANTHAN_BACKENDS__VLLM__EXTRA_ARGS` | Appended to every vLLM sidecar's arguments. The flags Manthan sets (`--host`, `--port`, `--api-key`, `--served-model-name`, `--max-model-len`, `--max-num-seqs`, `--enable-lora`, `--lora-modules`, ...) are rejected |
| `backends.vllm.env_passthrough` | list of env var names | `[]` | `MANTHAN_BACKENDS__VLLM__ENV_PASSTHROUGH` | Extra variables copied into the sidecar's environment (e.g. `CUDA_VISIBLE_DEVICES`, `HF_HOME`) |
| `backends.sglang.binary` | path | `"python3"` | `MANTHAN_BACKENDS__SGLANG__BINARY` | The Python that has SGLang installed, for managed SGLang models (`engine = "sglang"`) |
| `backends.sglang.launcher_args` | list | `["-m", "sglang.launch_server"]` | `MANTHAN_BACKENDS__SGLANG__LAUNCHER_ARGS` | Arguments before Manthan's own |
| `backends.sglang.startup_timeout` | duration | `"15m"` | `MANTHAN_BACKENDS__SGLANG__STARTUP_TIMEOUT` | Wait for `/health` |
| `backends.sglang.extra_args` | list | `[]` | `MANTHAN_BACKENDS__SGLANG__EXTRA_ARGS` | As for vLLM; the key goes in a private `--config` file, never on the command line |
| `backends.sglang.env_passthrough` | list of env var names | `[]` | `MANTHAN_BACKENDS__SGLANG__ENV_PASSTHROUGH` | As for vLLM |
| `backends.whisper.binary` | path | `"whisper-server"` | `MANTHAN_BACKENDS__WHISPER__BINARY` | whisper.cpp's HTTP server, for models with the `transcription` capability. Resolved via `PATH` if not absolute |
| `backends.whisper.startup_timeout` | duration | `"60s"` | `MANTHAN_BACKENDS__WHISPER__STARTUP_TIMEOUT` | Wait for its `/health` after spawn |
| `backends.whisper.threads` | int | `0` | `MANTHAN_BACKENDS__WHISPER__THREADS` | `--threads`; 0 = whisper-server's default |
| `backends.whisper.convert` | bool | `false` | `MANTHAN_BACKENDS__WHISPER__CONVERT` | Pass `--convert`, so whisper-server converts any audio format with ffmpeg. Off: WAV, MP3, FLAC and OGG only |
| `backends.whisper.ffmpeg` | path | `"ffmpeg"` | `MANTHAN_BACKENDS__WHISPER__FFMPEG` | With `convert`: the ffmpeg binary, resolved via `PATH` if not absolute. Only its directory is on the sidecar's `PATH` |
| `backends.whisper.extra_args` | list | `[]` | `MANTHAN_BACKENDS__WHISPER__EXTRA_ARGS` | Extra whisper-server arguments; only the decoding options listed in § Whisper sidecar are allowed |

#### Sidecar hardening (GAP-01, GAP-02)

The launch contract for every `llama-server` sidecar. 1.D implements it in `SidecarSpec` ([interfaces.md § Backends](interfaces.md#backends-crate-manthan-backends)); flag behaviour was checked against build 11146 ([test-models.md § 5](test-models.md#5-llama-server-flags-and-endpoints-we-rely-on)).

- **Per-spawn API key, env only.** For each spawn the manager generates a random 32-byte key (base64url) and passes it in the environment variable **`LLAMA_API_KEY`**. It is never on argv (where `ps` shows it) and never in a file (`--api-key` and `--api-key-file` are reserved). Every call to the sidecar sends `Authorization: Bearer <key>`.
- **Clean environment.** The child is spawned with `env_clear()` and then only these variables: `LLAMA_API_KEY` (above), `HOME`, `TMPDIR`, `LANG`, `LC_ALL` (on Windows instead: `USERPROFILE`, `LOCALAPPDATA`, `TEMP`, `TMP`, `SystemRoot`, `SystemDrive`, `WINDIR`), plus the names listed in `backends.llama_server.env_passthrough`. `PATH` is not passed: the binary is resolved to an absolute path before spawning. This matters because `llama-server` reads `LLAMA_ARG_*` variables as flags (`LLAMA_ARG_HOST`, `LLAMA_ARG_MODEL`, ...), so an inherited variable could rebind the host or swap the model. Names starting with `LLAMA_` or `MANTHAN_` are rejected in `env_passthrough` at startup.
- **Fixed arguments**, set by the manager and never by config:
  - always: `--host 127.0.0.1 --port <port> -m <path> --alias <model name> --no-webui --metrics --fit off --ctx-size <ctx_size × parallel> --parallel <parallel> --n-gpu-layers <gpu_layers>`. llama-server splits `--ctx-size` evenly over the slots, so every slot gets the whole `ctx_size`. `--alias` keeps local file paths out of the `model` field; `--fit off` stops llama-server from silently changing context or offload to fit memory.
  - chat and completions models: `--jinja` when `jinja = true` (the default), `--no-jinja` when `jinja = false`. `--mmproj <mmproj_path>` when set. `--cache-type-k/-v` when set.
  - embedding models (`capabilities` contains `embeddings`): `--embedding --pooling <pooling>`. An embedding sidecar serves **only** `/v1/embeddings`; a model cannot have `embeddings` together with `chat` or `completions` (startup error), so the router never sends chat to it.
- **Reserved flags** are rejected at startup in both `backends.llama_server.extra_args` and `[[models]].extra_args`, in their short, long and `--flag=value` forms. The list is a deny-list, so 1.D re-checks it against `llama-server --help` whenever the pinned build changes:
  - Owned by the manager: `--host`, `--port`, `-m`/`--model`, `-a`/`--alias`, `-c`/`--ctx-size`, `-np`/`--parallel`, `-ngl`/`--gpu-layers`/`--n-gpu-layers`, `--mmproj`/`-mm`, `--metrics`, `-fit`/`--fit`, `-fitc`/`--fit-ctx`, `--jinja`/`--no-jinja`, `--embedding`/`--embeddings`, `--pooling`, `--api-key`, `--api-key-file`, `--webui`, `--no-webui`.
  - Load other files or code: `-hf`/`--hf-repo`, `-hff`/`--hf-file`, `--hf-token`, `-mu`/`--model-url`, `-md`/`--model-draft`/`--spec-draft-model`, `-hfd`/`-hfrd`/`--hf-repo-draft`/`--spec-draft-hf`, `--lora`, `--lora-scaled`, `--control-vector`, `--control-vector-scaled`, `--control-vector-layer-range`, `--chat-template`, `--chat-template-file`, `--grammar-file`, `--media-path`, `--models-dir`, `--models-preset`, `--path`, `--slot-save-path`.
  - Widen exposure or enable risky features: `--tools`, `--tools-runtime`, `--props`, `--cors-origins`, `--cors-methods`, `--cors-headers`, `--cors-credentials`/`--no-cors-credentials`, `--api-prefix`, `--reuse-port`, `--ssl-key-file`, `--ssl-cert-file`.
  - Logging: `--log-file`, `-v`/`--verbose`, `-lv`/`--log-verbosity`.
- **Health.** The manager polls `GET /health` (which needs no key). Connection refused or `503` → `BackendHealth::Loading` until `backends.llama_server.startup_timeout`, after which the spawn fails and the process is killed. `200` → `Ready`.
- **Key check.** After `Ready`, the manager calls `GET /props` (or `/v1/models`) **without** the key and expects `401`; anything else is a startup error (test `sidecar_rejects_request_without_api_key`). `/health` cannot be used for this check because it is unauthenticated.
- Sidecar stdout and stderr go to `{data.dir}/sidecars/<model>.log` (mode 0600) and are mirrored into tracing at debug level, with prompt-bearing lines dropped unless `privacy.log_prompts` is on.

#### Whisper sidecar

A model with the `transcription` capability and `backend = "llama_server"` is a local sidecar too, but Manthan runs whisper.cpp's `whisper-server` for it instead of llama-server (`path` is the whisper model, e.g. `ggml-base.en.bin`, relative to `backends.models_dir`; it is not GGUF). The backend kind says that Manthan manages the process; a separate kind would need the `models` table rebuilt. It is managed exactly like a llama-server sidecar: memory budget, `load_mode`, idle unload, port range, crash restarts with backoff, the sidecar log, and orphan clean-up.

- Fixed arguments: `--host 127.0.0.1 --port <port> -m <path> --inference-path /v1/audio/transcriptions --public <empty private directory>`, plus `--threads <n>` when `threads` > 0 and `--convert --tmp-dir <private directory>` when `convert` is on.
- whisper-server has no API key. It listens on loopback only, so the only other callers can be processes of this machine; run the server under its own account if that matters (T-LOCAL-01).
- Clean environment as for llama-server, without `LLAMA_API_KEY`; with `convert`, `PATH` holds only the directory of the resolved ffmpeg.
- `extra_args` (global and per model) may only hold these decoding options, each with its value where it takes one: `-p`/`--processors`, `-bo`/`--best-of`, `-bs`/`--beam-size`, `-ac`/`--audio-ctx`, `-wt`/`--word-thold`, `-et`/`--entropy-thold`, `-lpt`/`--logprob-thold`, `-nf`/`--no-fallback`, `-sns`/`--suppress-nst`, `-nth`/`--no-speech-thold`, `-fa`/`--flash-attn`, `-nfa`/`--no-flash-attn`, `-ng`/`--no-gpu`, `-dev`/`--device`, `-mc`/`--max-context`, `-ml`/`--max-len`, `-sow`/`--split-on-word`. Anything else is a startup error (an allow-list, because whisper-server can also load and write files).
- Health: `GET /health` → 200 is ready. One request at a time (whisper-server serialises them), whatever `parallel` says.
- A transcription model can also be `openai_compat`: Manthan posts the audio to `{url}/audio/transcriptions` (vLLM, or a whisper-server started with `--inference-path /v1/audio/transcriptions`).

#### Backend request body (R1-2, R5-1)

`LlamaServerBackend` builds every request body itself; it never forwards the client's JSON. The body holds the typed OpenAI fields, the checked `backend_params()`, and these gateway-owned values, which always win:

| Field | Value | Why |
|---|---|---|
| `max_tokens` and `n_predict` | the effective `max_tokens`, ≤ plan and `limits.max_output_tokens`; never absent, never negative | `-1` generates until the context is full |
| `ignore_eos` | `false` | otherwise a request always runs to the cap |
| `n_keep` | `0` | a huge value disables context handling |
| `t_max_predict_ms` | remaining `limits.request_timeout` | second line of defence only: llama-server checks it after a newline, so the gateway **also** enforces the wall clock itself and drops the upstream request |
| `n_probs` / `logprobs` | only from typed `logprobs`/`top_logprobs`, and only with flag `features.logprobs` | R5-3 |

`id_slot`, `slot_id` (slot choice belongs to the sidecar: a tenant could pin or evict a slot, R5-2), `lora`, `grammar`, `samplers`, `cache_prompt` and `chat_template_kwargs` are never sent. When a stream is abandoned or times out, dropping the upstream request frees the slot ([streaming.md](streaming.md#client-disconnect)).

#### Sidecar facts to rely on (R5-4 to R5-6)

- `/props`, `/slots`, `/metrics` and the raw `/v1/models` are internal. `/props` shows the local model path, build and template.
- llama-server also accepts the key as `X-Api-Key` and as a bare `Authorization: <key>`. This is harmless while the gateway is the only caller; the gateway sends only `Bearer`.
- The environment hides `LLAMA_API_KEY` from **other** users only. On macOS `ps eww` shows it to the same user, so isolation from your own apps needs the dedicated service account (GAP-28, T-LOCAL-01).

### `[[models]]` (array; not settable by env)

Each entry is upserted into the `models` table at start (`source = 'config'`). The key names match the `models` columns and the admin API (`mmproj_path`, `load_mode`, `allowed_plans`). Fields that are also flags (`enabled`, `allowed_plans`, `load_mode`, `idle_unload`, `max_context`) are the flag default ([flags.md § Templated](flags.md#templated-model-flags)).

| Key | Type | Default | Description |
|---|---|---|---|
| `name` | string `^[a-z0-9][a-z0-9._-]{0,63}$` | required | OpenAI-visible model id. `catalog` and `ollama` are reserved (flags.md) |
| `display_name` | string | `name` | |
| `backend` | enum `llama_server` \| `openai_compat` \| `mock` | required | |
| `capabilities` | list of `chat` \| `completions` \| `embeddings` \| `tools` \| `vision` \| `json_schema` \| `rerank` \| `transcription` \| `reasoning` | `["chat", "completions"]` (same default as the `models.capabilities` column) | What the model can serve; requests needing a missing one fail with `unsupported_parameter`/`unsupported_content_part`. `embeddings` cannot be combined with `chat` or `completions`. `rerank` (a llama-server sidecar started with `--reranking`, serving only `/v1/rerank`) and `transcription` (a whisper-server sidecar, § Whisper sidecar) stand alone. `reasoning` marks a thinking model: clients such as the Manthan CLI then offer a reasoning effort, which the server passes to the engine as `reasoning_effort` |
| `path` | path | — | GGUF file relative to `backends.models_dir` (required for `llama_server`) |
| `sha256` | hex | — | Expected checksum of `path` |
| `mmproj_path` | path | — | Vision projector relative to `backends.models_dir` (adds `--mmproj`) |
| `mmproj_sha256` | hex | — | |
| `url` | URL | — | Base URL for `openai_compat` |
| `api_key_env` | env var name (**secret by reference**) | — | Env var holding the upstream key for `openai_compat`. Config only |
| `ctx_size` | int | `8192` | Context window of one request; llama-server gets `--ctx-size ctx_size × parallel` so every slot holds it |
| `parallel` | int | `2` | `--parallel` slots |
| `max_context` | int | `ctx_size` | Per-request context cap (never above `ctx_size` for llama.cpp) |
| `max_output_tokens` | int | `4096` | Model-level cap on `max_tokens` |
| `gpu_layers` | `"auto"` \| `"all"` \| int | `"all"` | `--n-gpu-layers` |
| `cache_type_k` / `cache_type_v` | string | — | `--cache-type-k/v` (e.g. `q8_0`) |
| `jinja` | bool | `true` | `true` → `--jinja` (needed for tool calls), `false` → `--no-jinja` |
| `pooling` | enum `none` \| `mean` \| `cls` \| `last` \| `rank` | required for embedding models | `--pooling` for an embedding sidecar (Qwen3-Embedding uses `last`). A rerank model takes only `rank` (or nothing: `--reranking` implies it). Rejected for other models |
| `extra_args` | list | `[]` | Extra `llama-server` args for this model; reserved flags rejected (see above). Config only: the admin API cannot set it |
| `engine` | enum `llama_server` \| `vllm` \| `sglang` \| `openai` | — | For `openai_compat` models: the engine behind it. With `url`: a remote server of that engine. Without `url`, with `path`: a managed vLLM or SGLang sidecar on this machine (`path` = a directory under `backends.models_dir` or a Hugging Face repo id). Without `url` and `path`: served by registered workers that announce this model's name (§ `[cluster.workers]`). `vllm`, `sglang` and `llama_server` add the `json_schema` capability |
| `tool_call_format` | enum `auto` \| `hermes` \| `qwen` \| `llama3` \| `mistral` | `"auto"` | How the model writes tool calls as text; with flag `api.tool_call_normalisation` they are turned into OpenAI `tool_calls`. Managed vLLM and SGLang sidecars also get the matching `--tool-call-parser` |
| `fallbacks` | list of model names or aliases | `[]` | With flag `routing.fallbacks.enabled`: models tried in order when this one fails with a 5xx, a timeout or overload before anything was streamed. At most 8, not the model itself. The caller must be allowed to use the fallback |
| `lora_adapters` | list of names | `[]` | `openai_compat` only. LoRA adapters of this model, requested by their name as `model` when flag `routing.lora_adapters` is on. Workers are chosen among those that report the adapter; a managed sidecar loads `<path>.lora/<name>` |
| `load_mode` | enum `always` \| `on_demand` | `"on_demand"` | Flag default for `models.<name>.load_mode` |
| `idle_unload` | duration | `"10m"` | Flag default |
| `memory_estimate_mb` | int | from file size × 1.2 + KV estimate for `ctx_size × parallel` tokens | Used against `models.memory_budget_mb` |
| `aliases` | list | `[]` | Upserted into `model_aliases` (`source = 'config'`) |
| `allowed_plans` | list of plan names | `["*"]` | Flag default for `models.<name>.allowed_plans` |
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
load_mode = "always"
aliases = ["manthan-fast"]

[[models]]
name = "embed"
backend = "llama_server"
path = "embed-q8_0.gguf"
capabilities = ["embeddings"]
pooling = "last"
ctx_size = 8192
parallel = 4
```

### `[cluster.workers]` (registered inference workers, server-v1.md § Engines and workers)

| Key | Type | Default | Env | Description |
|---|---|---|---|---|
| `cluster.workers.tokens` | secret list (commas or spaces) | — | `MANTHAN_CLUSTER__WORKERS__TOKENS` | Worker tokens, one per worker, at least 32 characters each. A worker registers with one as its bearer; it is stored only as SHA-256. Unset = no worker can register |
| `cluster.workers.tokens_file` | path | — | `MANTHAN_CLUSTER__WORKERS__TOKENS_FILE` | File holding `tokens` |
| `cluster.workers.allowed_base_urls` | list of `scheme://host[:port][/path]` | `[]` | `MANTHAN_CLUSTER__WORKERS__ALLOWED_BASE_URLS` | The base URLs a worker may announce; the host may start with `*.` (any name under that domain). The server never connects to a worker URL that is not covered. Empty = none |
| `cluster.workers.engine_key` | secret | — | `MANTHAN_CLUSTER__WORKERS__ENGINE_KEY` | Bearer the server sends to every worker engine (start vLLM or SGLang with the same `--api-key`). Unset = none |
| `cluster.workers.engine_key_file` | path | — | `MANTHAN_CLUSTER__WORKERS__ENGINE_KEY_FILE` | File holding `engine_key` |
| `cluster.workers.allowed_networks` | list of CIDR | `[]` | `MANTHAN_CLUSTER__WORKERS__ALLOWED_NETWORKS` | Client networks that may call `/internal/workers/*`, for example only the tailnet (`["100.64.0.0/10", "fd7a:115c:a1e0::/48"]`). The client IP is resolved as in § Client IP, so a call through a tunnel carries the visitor's address, not the tunnel's. A call from elsewhere, or with no known client IP (a Unix-socket peer without a forwarding header), gets 404 `not_found` before the token is looked at. Empty = any network; the worker token decides |

Workers also need flag `ops.workers.registration` on. A worker silent for `ops.workers.heartbeat_timeout` gets no requests and is marked `down`.

Refused calls to the worker routes are counted in `manthan_worker_auth_failures_total{reason}` (`missing` bearer, `invalid` token, `network` outside `allowed_networks`, `locked`), and each is logged at `warn` with the client IP. The address is never a metric label. Flag `ops.workers.token_failures_per_ip` (default `0` = off) refuses an address with 429 `too_many_attempts` for 15 minutes once it sent that many wrong tokens within 15 minutes.

### `[files]` (Files API, api.md § Files)

| Key | Type | Default | Env | Description |
|---|---|---|---|---|
| `files.store` | enum `local` \| `s3` | `"local"` | `MANTHAN_FILES__STORE` | Where upload bytes live. `local`: a private directory on this machine. `s3`: an S3-compatible bucket (`[files.s3]`), which every replica of a cluster shares |
| `files.dir` | path | `""` | `MANTHAN_FILES__DIR` | The local store's directory; empty = `{data.dir}/files`. Created private (0700). Keep it on the same disk as the database backups |
| `files.s3.bucket` | string | `""` | `MANTHAN_FILES__S3__BUCKET` | Bucket name (3–63 lowercase letters, digits, `-`, `.`). Required with `files.store = "s3"`. Create it first; the server never creates or deletes buckets |
| `files.s3.region` | string | `"us-east-1"` | `MANTHAN_FILES__S3__REGION` | Signing region: the AWS region, `auto` for Cloudflare R2, the region of a Backblaze B2 endpoint (`us-west-004`), anything for MinIO and Garage (`garage` by default there) |
| `files.s3.endpoint` | URL | `""` | `MANTHAN_FILES__S3__ENDPOINT` | Empty = AWS (`https://s3.<region>.amazonaws.com`). Otherwise the provider's S3 endpoint without a path, e.g. `https://<account>.r2.cloudflarestorage.com`. `http` only for a loopback host |
| `files.s3.path_style` | bool | `false` | `MANTHAN_FILES__S3__PATH_STYLE` | `https://endpoint/bucket/key` instead of `https://bucket.endpoint/key`. MinIO and Garage need `true`; R2, B2 and AWS work either way |
| `files.s3.prefix` | string | `""` | `MANTHAN_FILES__S3__PREFIX` | Put before every object key, e.g. `manthan/`, to share a bucket |
| `files.s3.access_key_id` | string | `""` | `MANTHAN_FILES__S3__ACCESS_KEY_ID` | Access key id. Empty = `AWS_ACCESS_KEY_ID` from the environment (with `AWS_SECRET_ACCESS_KEY` and `AWS_SESSION_TOKEN`) |
| `files.s3.secret_access_key` | string (**secret**) | — | `MANTHAN_FILES__S3__SECRET_ACCESS_KEY` / `MANTHAN_FILES__S3__SECRET_ACCESS_KEY_FILE` | The secret of `access_key_id` |
| `files.s3.secret_access_key_file` | path | — | `MANTHAN_FILES__S3__SECRET_ACCESS_KEY_FILE` | File holding the secret (first line); `doctor` checks it is 0600 |
| `files.s3.timeout` | duration | `"60s"` | `MANTHAN_FILES__S3__TIMEOUT` | Longest one request to the bucket may take (an upload part, a download start, a delete) |

Metadata is in the `files` table; the bytes are stored under a random key (never the file name), written to `{dir}/.tmp` first and renamed when complete. Size limits are flags (`files.max_bytes`, `files.storage_per_user_mb`).

With `s3`, objects are written with one `PUT` up to 8 MiB and as a multipart upload above that (8 MiB parts, aborted when the upload fails or passes `files.max_bytes`), signed with AWS Signature Version 4. The credentials need `s3:PutObject`, `s3:GetObject`, `s3:DeleteObject` and `s3:AbortMultipartUpload` on the bucket (or the prefix); nothing else. Set-up guides for AWS S3, Cloudflare R2, Backblaze B2, MinIO and Garage: docs site, *Admin → Files in a bucket*.

### `[chat]` (web chat, server-v1.md § Web chat)

| Key | Type | Default | Env | Description |
|---|---|---|---|---|
| `chat.fetch_allowed_networks` | list of CIDRs | `[]` | `MANTHAN_CHAT__FETCH_ALLOWED_NETWORKS` | Private or local networks the chat's `fetch_page` tool may still read pages from. Empty = public addresses only (the same guard as `[images]`) |
| `chat.fetch_timeout` | duration | `"10s"` | `MANTHAN_CHAT__FETCH_TIMEOUT` | Time for one page fetch, redirects included |
| `chat.fetch_max_bytes` | int | `2097152` | `MANTHAN_CHAT__FETCH_MAX_BYTES` | Largest page read; the model gets at most 20 000 characters of it as Markdown |
| `chat.fetch_max_redirects` | int | `3` | `MANTHAN_CHAT__FETCH_MAX_REDIRECTS` | Redirects followed; every target is checked again |
| `chat.run_code.container_cli` | string | `"docker"` | `MANTHAN_CHAT__RUN_CODE__CONTAINER_CLI` | The container command: `docker` or `podman`, a name on `PATH` or a full path |
| `chat.run_code.image` | string | `"manthan-sandbox:latest"` | `MANTHAN_CHAT__RUN_CODE__IMAGE` | The runner image, built from `deploy/docker/sandbox` (`just sandbox-image`). Never pulled: it must exist locally |
| `chat.run_code.runtime` | string | `""` | `MANTHAN_CHAT__RUN_CODE__RUNTIME` | Container runtime, e.g. `runsc` for gVisor on Linux. Empty = the engine's default |
| `chat.run_code.timeout` | duration | `"20s"` | `MANTHAN_CHAT__RUN_CODE__TIMEOUT` | Wall-clock limit of one run; then the container is killed and removed |
| `chat.run_code.memory_mb` | int | `256` | `MANTHAN_CHAT__RUN_CODE__MEMORY_MB` | Memory limit of one run (swap off) |
| `chat.run_code.cpus` | float | `1.0` | `MANTHAN_CHAT__RUN_CODE__CPUS` | CPU limit of one run |
| `chat.run_code.pids_limit` | int | `64` | `MANTHAN_CHAT__RUN_CODE__PIDS_LIMIT` | Most processes and threads in one run |
| `chat.run_code.work_mb` | int | `64` | `MANTHAN_CHAT__RUN_CODE__WORK_MB` | Size of the writable work directory (tmpfs); the rest of the file system is read-only |
| `chat.run_code.max_code_bytes` | int | `102400` | `MANTHAN_CHAT__RUN_CODE__MAX_CODE_BYTES` | Largest program the model may send |
| `chat.run_code.max_input_files` | int | `10` | `MANTHAN_CHAT__RUN_CODE__MAX_INPUT_FILES` | Most files the model may pass in |
| `chat.run_code.max_input_bytes` | int | `1048576` | `MANTHAN_CHAT__RUN_CODE__MAX_INPUT_BYTES` | Largest total of the files passed in |
| `chat.run_code.max_output_bytes` | int | `65536` | `MANTHAN_CHAT__RUN_CODE__MAX_OUTPUT_BYTES` | Kept of stdout and of stderr each; the rest is cut and marked |
| `chat.run_code.max_files` | int | `5` | `MANTHAN_CHAT__RUN_CODE__MAX_FILES` | Most files returned from `out/` |
| `chat.run_code.max_file_bytes` | int | `524288` | `MANTHAN_CHAT__RUN_CODE__MAX_FILE_BYTES` | Largest file returned; larger ones are listed without their bytes |
| `chat.run_code.max_concurrent` | int | `4` | `MANTHAN_CHAT__RUN_CODE__MAX_CONCURRENT` | Runs at once on this server; more get a "busy" error |
| `chat.run_code.max_concurrent_per_user` | int | `1` | `MANTHAN_CHAT__RUN_CODE__MAX_CONCURRENT_PER_USER` | Runs at once per person |
| `chat.mcp.allowed_networks` | list of CIDRs | `[]` | `MANTHAN_CHAT__MCP__ALLOWED_NETWORKS` | Private or local networks connectors may still be reached on. Empty = public addresses only (the same guard as `fetch_page`) |
| `chat.mcp.timeout` | duration | `"20s"` | `MANTHAN_CHAT__MCP__TIMEOUT` | Time for one connector request (the session start, a tool list or a call) |
| `chat.mcp.max_response_bytes` | int | `1048576` | `MANTHAN_CHAT__MCP__MAX_RESPONSE_BYTES` | Largest answer read from a connector |
| `chat.mcp.max_tools` | int | `32` | `MANTHAN_CHAT__MCP__MAX_TOOLS` | Most connector tools offered to the model in one answer |
| `chat.mcp.approval_timeout` | duration | `"5m"` | `MANTHAN_CHAT__MCP__APPROVAL_TIMEOUT` | How long a tool call waits for Allow once; then it counts as denied |
| `chat.mcp.max_result_chars` | int | `20000` | `MANTHAN_CHAT__MCP__MAX_RESULT_CHARS` | Most characters of a tool result given to the model |

### `[web_search.searxng]` (the chat's web search tool)

| Key | Type | Default | Env | Description |
|---|---|---|---|---|
| `web_search.searxng.base_url` | URL | `""` | `MANTHAN_WEB_SEARCH__SEARXNG__BASE_URL` | The SearXNG instance the `web_search` tool asks (its JSON format must be on). Empty = no provider: the tool is not offered even when `web_search.provider` is `searxng` |
| `web_search.searxng.timeout` | duration | `"8s"` | `MANTHAN_WEB_SEARCH__SEARXNG__TIMEOUT` | Time for one search |

### `[abuse.moderation]` (the moderation hook, flag `abuse.moderation.enabled`)

| Key | Type | Default | Env | Description |
|---|---|---|---|---|
| `abuse.moderation.url` | URL | `""` | `MANTHAN_ABUSE__MODERATION__URL` | Full URL of an OpenAI-compatible moderation endpoint, e.g. `http://127.0.0.1:8090/v1/moderations`. It gets `{"input": [texts], "model"}` and answers `{"results": [{"flagged", "categories"}]}`. Empty = not set up: while the flag is on, every check counts as failed (see `abuse.moderation.fail_open`) |
| `abuse.moderation.api_key_env` | env var name | — | `MANTHAN_ABUSE__MODERATION__API_KEY_ENV` | Name of the environment variable that holds the endpoint's API key, sent as `Authorization: Bearer`. `doctor` and `config check` warn when it is not set |
| `abuse.moderation.model` | string | `""` | `MANTHAN_ABUSE__MODERATION__MODEL` | Sent as `model`; empty = left out |
| `abuse.moderation.timeout` | duration | `"3s"` | `MANTHAN_ABUSE__MODERATION__TIMEOUT` | Time for one check; past it the check counts as failed |

### `[images]` (image URLs in chat, api.md § Images)

| Key | Type | Default | Env | Description |
|---|---|---|---|---|
| `images.fetch_allowed_networks` | list of CIDRs | `[]` | `MANTHAN_IMAGES__FETCH_ALLOWED_NETWORKS` | Private or local networks the server may still fetch image URLs from, e.g. a LAN image host. Empty = public addresses only |
| `images.fetch_timeout` | duration | `"10s"` | `MANTHAN_IMAGES__FETCH_TIMEOUT` | Time for one image fetch, redirects included |
| `images.fetch_max_redirects` | int | `3` | `MANTHAN_IMAGES__FETCH_MAX_REDIRECTS` | Redirects followed; every target is checked again |

With the flag `features.vision_remote_urls` on, an `image_url` may be an `http(s)` URL. The server resolves the host and refuses loopback, private (RFC 1918, ULA), link-local, carrier-grade NAT, multicast, documentation, benchmark, broadcast and unspecified addresses unless they are in `fetch_allowed_networks`; it connects only to the address it checked (no second lookup), sends no cookies or credentials, uses no proxy, and checks each redirect the same way. The answer must be `200` with an image type the data: rule allows (PNG, JPEG, WebP, GIF), its first bytes must match that type, and it may be at most `limits.max_image_bytes`. The image is then passed to the model as a data: URL; the model engine never fetches anything.

### `[catalog]` (model catalog, 1.K; api.md § Model catalog)

Config only: the outbound endpoints and the token are operator choices, never flags. The switches and limits are flags (`models.catalog.*`, `models.ollama.import_enabled`).

| Key | Type | Default | Env | Description |
|---|---|---|---|---|
| `catalog.hf.base_url` | URL | `"https://huggingface.co/"` | `MANTHAN_CATALOG__HF__BASE_URL` | Hugging Face API and file base. Must be `https` (startup error otherwise), no path, query or user info |
| `catalog.hf.download_hosts` | list of host patterns | `["huggingface.co", "*.huggingface.co", "hf.co", "*.hf.co"]` | `MANTHAN_CATALOG__HF__DOWNLOAD_HOSTS` | Hosts a download may be redirected to (Hugging Face sends LFS and Xet files to `cdn-lfs*.hf.co` and `cas-bridge.xethub.hf.co`). `*.x` matches any subdomain of `x`, not `x` itself. The host of `base_url` always matches. Only `https` targets |
| `catalog.hf.token` | string (**secret**) | — | `MANTHAN_CATALOG__HF__TOKEN` / `…__TOKEN_FILE` | Hugging Face access token for gated repos. Sent only to the origin of `base_url`, never to redirect targets; never logged |
| `catalog.curated_file` | path | `""` | `MANTHAN_CATALOG__CURATED_FILE` | TOML list of curated models; empty = the built-in list (`crates/manthan-catalog/data/curated.toml`) |
| `catalog.api_timeout` | duration | `"30s"` | `MANTHAN_CATALOG__API_TIMEOUT` | Whole-request timeout for metadata calls |
| `catalog.connect_timeout` | duration | `"10s"` | `MANTHAN_CATALOG__CONNECT_TIMEOUT` | |
| `catalog.read_timeout` | duration | `"60s"` | `MANTHAN_CATALOG__READ_TIMEOUT` | A download that receives no bytes for this long fails the attempt (resumed up to 3 times) |
| `catalog.max_redirects` | int (0–10) | `5` | `MANTHAN_CATALOG__MAX_REDIRECTS` | |
| `catalog.max_concurrent_downloads` | int (1–4) | `1` | `MANTHAN_CATALOG__MAX_CONCURRENT_DOWNLOADS` | Jobs beyond this wait as `queued` |
| `catalog.job_lease` | duration (3s–1h) | `"30s"` | `MANTHAN_CATALOG__JOB_LEASE` | A job belongs to one runner (the server or a `models` CLI process) while its lease is fresh; the runner renews it every third of this. `serve` resumes only jobs whose lease has expired |
| `catalog.ollama.dir` | path | `""` | `MANTHAN_CATALOG__OLLAMA__DIR` | Ollama store. Empty = `$OLLAMA_MODELS`, else `.ollama/models` in the home directory (`HOME`, else `USERPROFILE` on Windows). Read only |
| `catalog.ollama.hard_link` | bool | `false` | `MANTHAN_CATALOG__OLLAMA__HARD_LINK` | Hard-link Ollama blobs into `models_dir` instead of copying them. Saves disk, but the store and the model then share one inode: a later change to the blob changes the model (threat-model.md T-CAT-06) |

### `[telemetry]`

| Key | Type | Default | Env | Description |
|---|---|---|---|---|
| `telemetry.log_format` | enum `auto` \| `pretty` \| `json` | `"auto"` | `MANTHAN_TELEMETRY__LOG_FORMAT` | The log goes to stderr. `auto` = pretty on a TTY, JSON otherwise. The level is the flag `ops.log_level` |
| `telemetry.otlp.endpoint` | URL | `""` | `MANTHAN_TELEMETRY__OTLP__ENDPOINT` | Empty = tracing export off (ADR-0016). With `protocol = "http"`, an endpoint without a path gets `/v1/traces`. Prompts are never exported, even with `privacy.log_prompts` on |
| `telemetry.otlp.protocol` | enum `grpc` \| `http` | `"grpc"` | `MANTHAN_TELEMETRY__OTLP__PROTOCOL` | `http://` and `https://` endpoints work with both; TLS is rustls (aws-lc) with the system's root certificates for `grpc` and the workspace reqwest (rustls) for `http` |
| `telemetry.service_name` | string | `"manthan-server"` | `MANTHAN_TELEMETRY__SERVICE_NAME` | |
| `telemetry.metrics.bind` | socket address | `"127.0.0.1:9464"` | `MANTHAN_TELEMETRY__METRICS__BIND` | **Separate listener** for `GET /metrics`. Tunnels only forward `server.bind`, so metrics are not public. Must be loopback unless `telemetry.metrics.token` is set. Empty = only the admin-authenticated `/metrics` on the main listener |
| `telemetry.metrics.token` | string (**secret**) | — | `MANTHAN_TELEMETRY__METRICS__TOKEN` / `…__TOKEN_FILE` | If set, the metrics listener requires `Authorization: Bearer <token>`, compared in constant time. Missing or wrong → 401 `missing_credentials` / `invalid_access_token` (GAP-24) |

### `[flags]`

Flag values and rules, hot-reloaded. Syntax in [flags.md](flags.md#example-manthantoml-flags-section). Not settable through `MANTHAN_*` (use `MANTHAN_FLAG_*`).

## Secrets

Secrets come **only** from env vars or `*_file` paths and are never read from the TOML. If a TOML file contains a secret key, startup fails with "secret `<key>` must come from env or a file". Values are wrapped in a redacting type (`Secret<String>`) that prints as `<redacted>`. Error messages never repeat a refused value, whatever its key: they name the key, the source and what is expected. So `MANTHAN_DATABASE=postgres://…`, which gives a section a value, does not print the password.

| Secret | Env | File variant |
|---|---|---|
| JWT signing key (Ed25519 PEM) | — | `auth.jwt.key_file` / `MANTHAN_AUTH__JWT__KEY_FILE` (path is config; the content is the secret) |
| Database URL with password | `MANTHAN_DATABASE__URL` | `MANTHAN_DATABASE__URL_FILE` |
| SMTP password | `MANTHAN_EMAIL__SMTP__PASSWORD` | `MANTHAN_EMAIL__SMTP__PASSWORD_FILE` |
| Turnstile secret | `MANTHAN_AUTH__TURNSTILE__SECRET` | `MANTHAN_AUTH__TURNSTILE__SECRET_FILE` |
| Proxy shared secret | — | `server.proxy_secret_file` / `MANTHAN_SERVER__PROXY_SECRET_FILE` |
| Hugging Face token | `MANTHAN_CATALOG__HF__TOKEN` | `MANTHAN_CATALOG__HF__TOKEN_FILE` |
| Metrics bearer token | `MANTHAN_TELEMETRY__METRICS__TOKEN` | `MANTHAN_TELEMETRY__METRICS__TOKEN_FILE` |
| Sealing key | `MANTHAN_SECRETS__SEALING_KEY` | `MANTHAN_SECRETS__SEALING_KEY_FILE` |
| Valkey URL with password | `MANTHAN_CLUSTER__VALKEY_URL` | `cluster.valkey_url_file` / `MANTHAN_CLUSTER__VALKEY_URL_FILE` |
| S3 secret access key | `MANTHAN_FILES__S3__SECRET_ACCESS_KEY` (or `AWS_SECRET_ACCESS_KEY` when `files.s3.access_key_id` is empty) | `files.s3.secret_access_key_file` / `MANTHAN_FILES__S3__SECRET_ACCESS_KEY_FILE` |
| Worker tokens | `MANTHAN_CLUSTER__WORKERS__TOKENS` | `MANTHAN_CLUSTER__WORKERS__TOKENS_FILE` |
| Worker engine key | `MANTHAN_CLUSTER__WORKERS__ENGINE_KEY` | `MANTHAN_CLUSTER__WORKERS__ENGINE_KEY_FILE` |
| Identity provider client secret / bind password | `MANTHAN_AUTH__IDENTITY_PROVIDERS__<SLUG>__CLIENT_SECRET`, `…__BIND_PASSWORD` | `…__CLIENT_SECRET_FILE`, `…__BIND_PASSWORD_FILE` |
| Upstream API keys for `openai_compat` models | the env var named by `[[models]].api_key_env` | — |

`*_FILE` contents are trimmed of a trailing newline.

**File permissions (GAP-17).** `doctor` checks and reports: `data.dir` (0700), the DB file and its `-wal`/`-shm`, the JWT key, every `*_FILE`, `mail.log` (0600), `manthan.toml` (not world-writable), and `models_dir` (not writable by other users: the sidecar loads whatever files it finds there). On Windows the same checks read ACLs: other entries than the server's account, SYSTEM and Administrators count as other users.

## CLI flags (highest layer)

`manthan-server [--config PATH] serve [--bind ADDR] [--public-url URL] [--database-url URL] [--log-format auto|pretty|json]`. Each maps to the key of the same name. `manthan-server [--config PATH] migrate [--database-url URL]`. `manthan-server [--config PATH] db copy [--from URL|PATH | --from-file PATH] (--to URL | --to-file PATH) [--dry-run] [--batch-rows N]` copies a SQLite database (default: `database.url` of the config) into a new, empty PostgreSQL database (no tables, or migrated by this version with only the seeded rows). It holds SQLite's write lock for the whole run and refuses while another program writes; refuses unless the source has every migration with the same checksum; migrates the target; copies every table (derived from the source schema, parents first, self-referencing rows parents first) in one transaction; and compares row counts and a SHA-256 of every row per table before committing. URLs are never printed; `--to-file`/`--from-file` read the first line of a file. `--config` is a **global** flag: it works before or after any subcommand, and every ops file (launchd plist, systemd unit, Windows task, `ops.sh`/`ops.ps1`) uses the form `manthan-server --config <file> <subcommand>` (request 81).

`manthan-server config show` prints one line per setting, `<key> = <value>  # <source>` (for example `server.bind = "unix:data/run/manthan.sock"  # manthan.toml:3`; the source is `default`, `<file>:<line>`, the env variable or the CLI flag), with secrets as `"<redacted>"`. The ops scripts parse these lines (`server.bind` above all) and stop when the line is missing, so the format is stable: change it only together with `docs/ops/`.

## Example (Mac test setup)

```toml
[server]
bind = "unix:data/run/manthan.sock"   # or a loopback address plus proxy_secret_file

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
