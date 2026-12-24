# Hosting Manthan Server

The steps here are the same on every OS. Each OS page adds the service, power and log details:

| OS | Page | Service | GPU backend for llama-server |
|---|---|---|---|
| macOS | [macos.md](macos.md) | launchd user agent (`deploy/macos/`) | Metal |
| Linux | [linux.md](linux.md) | systemd system service (`deploy/linux/`) | CUDA (NVIDIA), Vulkan or ROCm (AMD/Intel), CPU |
| Windows | [windows.md](windows.md) | Windows service (`deploy/windows/`; a Task Scheduler task with `-Mode Task`) | CUDA (NVIDIA), Vulkan, CPU |

The MacBook is only the test machine; the real server goes on another laptop whose OS is not
decided yet. Nothing in Manthan is tied to one OS: **which GPU is used is decided by which
`llama-server` build you install and point the config at** (`backends.llama_server.binary`), not by
Manthan.

Background: ARCHITECTURE-PLAN.md §9, ADR-0004 (llama-server sidecar), ADR-0014 (exposure),
`docs/specs/config.md` (every key used below).

![Hosting overview](img/hosting-1.png)

<details><summary>Mermaid source</summary>

```mermaid
flowchart TB
    U["Clients on the internet<br/>browser · manthan CLI · OpenAI SDK"]
    U -- "https://public_url" --> EDGE["Tunnel edge<br/>Tailscale Funnel or Cloudflare<br/>(TLS ends here)"]
    EDGE <-- "outbound tunnel, no open router ports" --> TD
    subgraph HOST["Host machine (macOS, Linux or Windows)"]
        TD["tailscaled or cloudflared"]
        TD -- "Unix socket (macOS/Linux)<br/>or 127.0.0.1:port" --> MS["manthan-server serve<br/>run by launchd / systemd / Windows service"]
        MS --> LS["llama-server sidecars on 127.0.0.1<br/>Metal · CUDA · Vulkan · CPU build"]
        MS --> DB[("data dir<br/>SQLite · JWT key · logs")]
    end
```

</details>

## 1. Get the pieces

1. **manthan-server**: build it with `cargo build --release -p manthan-server` (the binary is
   `target/release/manthan-server`, `.exe` on Windows), or copy a build to the host.
2. **llama-server** from llama.cpp, the build that matches the GPU:
   - macOS: `brew install llama.cpp` (Metal), or `scripts/setup-mac.sh`.
   - Linux/Windows with NVIDIA: a CUDA build; AMD/Intel: a Vulkan (or ROCm) build; otherwise CPU.
     Release archives are on the llama.cpp GitHub releases page; distro packages also exist.
   - Check it: `llama-server --version` and `llama-server --list-devices` show the GPU.
3. **Model files** (GGUF): `scripts/download-models.sh` (or `just models`) fetches the test set
   with SHA-256 checks; put them under the directory `backends.models_dir` points at.
4. A tunnel client if the server must be public: Tailscale or `cloudflared` (section 5).

## 2. Write the config

Copy this to the config path of your OS page and fill in the `<...>` parts. Every key is in
`docs/specs/config.md`; relative paths resolve against the service's working directory.

```toml
[server]
# macOS/Linux: a Unix socket, so the tunnel's forwarded client IP is trusted (config.md, R4-5).
# Windows: a loopback address such as "127.0.0.1:<port>".
bind = "unix:data/run/manthan.sock"

[exposure]
provider = "none"          # set by step 5: "tailscale-funnel" or "cloudflare-tunnel"
public_url = ""            # set by step 5: the https URL the expose script prints

[database]
url = "sqlite://data/manthan.db?mode=rwc"

[data]
dir = "data"

[email]
mailer = "log"             # links are written to data/mail.log; switch to smtp later

[backends]
models_dir = "models"
llama_server.binary = "<path to the llama-server build for this GPU>"

[[models]]
name = "<model-name>"
backend = "llama_server"
path = "<file>.gguf"
sha256 = "<sha256 of the file>"

[flags.auth.signup]
mode = "invite_only"
```

Secrets never go in this file: they come from env vars or `*_file` paths (config.md § Secrets).
Keep the file readable only by you and the service account.

## 3. First run, in a terminal

```bash
manthan-server --config <config> migrate
manthan-server --config <config> admin create-user --email <you@example.org> --admin --password-stdin
manthan-server --config <config> doctor          # no [FAIL] lines
manthan-server --config <config> serve           # Ctrl-C to stop
```

`manthan-server --config <config> config show` prints the merged configuration and where each
value came from. Fix everything `doctor` reports before going further.

### What `doctor` checks

`doctor` is read-only: it opens the database read-only (SQLite `mode=ro`), runs no migration,
and starts, stops or changes nothing. It runs only `llama-server --version` and the tunnel
client's status command. Each line is `[ok  ]`, `[warn]`, `[FAIL]` or `[skip]`, with a
`(fix: ...)` hint when something is wrong. The exit code is non-zero if any check fails.

| Check | What it looks at |
|---|---|
| `config` | the file loaded and not writable by group or others (Unix), loader warnings, flags valid, settings that clash (tunnel without `public_url`, log mailer with a tunnel), and where the client IP comes from and who may set it (a warning with `server.trust_loopback_proxy`) |
| `files` | the running user and the owner of `data.dir` (a warning when they differ, or when a login account runs an exposed server); `data.dir` is 0700, the database, JWT key and `mail.log` are 0600 (modes Unix only) |
| `database` | reachable read-only, migrations current |
| `llama-server` | the binary is found, and its version; a warning when `backends.llama_server.binary` is not absolute (looked up in `PATH`) |
| `models` | every file of every model (all shards, the projector) is inside `backends.models_dir` |
| `checksums` | every file with a `sha256` hashes to it (slow for large models: `--skip checksums`) |
| `memory` | always-loaded models plus each on-demand model fit `models.memory_budget_mb`, and the budget leaves a quarter of RAM free |
| `disk` | free space under `backends.models_dir` (against `models.catalog.min_free_disk_mb`) and `data.dir` (Unix only) |
| `listener` | `server.bind` is free, or a Manthan server answers `/healthz` on it |
| `exposure` | the provider's state, read only: Funnel handler and target for Tailscale, `~/.cloudflared/manthan.yml` for Cloudflare |
| `public-url` | `public_url` resolves, its TLS certificate is valid, `/healthz` answers through it |
| `sse` | one 8-token streaming chat completion through `public_url` reaches `[DONE]` |

Options: `--json` (one JSON object), `--offline` (skips `public-url` and `sse`),
`--skip <check>` (repeatable), `--timeout <secs>` (each probe, default 10) and
`--sse-timeout <secs>` (default 120; a model may load first). The `sse` check needs an API key
and is skipped without one. It reads the key from the `MANTHAN_DOCTOR_API_KEY` environment
variable, another variable named with `--api-key-env NAME`, or the first line of
`--api-key-file PATH`. There is no option that takes the key itself, and the key is never
printed. `--model <name>` picks the model (default: the first enabled chat model). Relative
paths in the config are relative to the working directory, so run `doctor` from the same
directory as the service.

## 4. Run it as a service

Follow the OS page: [macOS](macos.md#install-the-service) ·
[Linux](linux.md#install-the-service) · [Windows](windows.md#install-the-service). Each installer
has a dry run that prints what it would do and changes nothing. Run that first.

## 5. Make it reachable (optional, needs the owner's approval)

**Exposing the server is an outward-facing action.** Both scripts are dry runs unless you pass
the explicit flag, and they print the checklist below. Do it only when all of it holds:
`doctor` passes, sign-up is `invite_only`, API keys are required with low per-key limits, and
`max_tokens` and body size are capped (ARCHITECTURE-PLAN §9.4).

The scripts read `server.bind` from the configuration: `manthan-server --config <config> config
show` when the binary is found (an error there stops the script), else `MANTHAN_SERVER__BIND`,
else `[server] bind` in the file. `--bind`/`--port` may name the target, but must match the
configuration when it is readable. Only `unix:<path>`, `127.x.x.x`, `[::1]` or `localhost` with a
port are accepted. They never guess a port.

### Tailscale Funnel (default, no domain needed)

1. Install Tailscale, run `tailscale up`, and in the tailnet admin console enable MagicDNS,
   HTTPS certificates and Funnel for this machine.
2. Dry run, then enable. On Windows the phrase `yes-expose-publicly` must be typed out in full
   (a PowerShell switch would also accept a prefix such as `-Y`):

   ```bash
   scripts/expose-tailscale.sh --config <config>                        # macOS / Linux
   scripts/expose-tailscale.sh --config <config> --yes-expose-publicly
   ```

   ```powershell
   scripts\expose-tailscale.ps1 -Config <config>                        # Windows
   scripts\expose-tailscale.ps1 -Config <config> -ExposePublicly yes-expose-publicly
   ```

3. Put the printed `[exposure]` block (`provider = "tailscale-funnel"`, `public_url =
   "https://<machine>.<tailnet>.ts.net"`) in the config, restart the service, run `doctor`.
4. Turn it off: `scripts/expose-tailscale.sh --config <config> --off --apply`
   (`-Off -Apply` on Windows). Funnel set with `--bg` survives reboots until turned off.

### Cloudflare Tunnel (own domain, unused by default)

1. Install `cloudflared`. As the user that runs the server (Linux: `sudo -u manthan -H ...`;
   not root), run `cloudflared tunnel login` (pick the domain). It writes `cert.pem` to
   `~/.cloudflared`; the script reads it from `--cf-dir` (default `~/.cloudflared`) and passes
   every path to cloudflared explicitly: `--origincert`, `--credentials-file <cf-dir>/<tunnel>.json`,
   and `credentials-file:`/`origincert:` in the config it writes (`<cf-dir>/manthan.yml`).
2. Dry run, then create, route and run (as the same user):

   ```bash
   scripts/expose-cloudflare.sh --hostname <llm.your-domain> --config <config>
   scripts/expose-cloudflare.sh --hostname <llm.your-domain> --config <config> --yes-expose-publicly
   ```

   (`scripts\expose-cloudflare.ps1 -Hostname ... -ExposePublicly yes-expose-publicly` on
   Windows.) The dry run
   validates the generated ingress config offline with `cloudflared tunnel ingress validate`.
3. Set `provider = "cloudflare-tunnel"` and `public_url = "https://<llm.your-domain>"`, restart,
   run `doctor`.
4. **Cloudflare sees the traffic in plaintext**: TLS ends at Cloudflare's edge, so prompts,
   completions, passwords and API keys pass through Cloudflare unencrypted inside its network.
   This is an accepted property of `cloudflare-tunnel` (ADR-0014, threat model T-NET-01); use
   Tailscale Funnel, where TLS ends on the host, if that is not acceptable.
5. To keep the tunnel running after logout, run `cloudflared tunnel --config <cf-dir>/manthan.yml
   run <name>` under the OS service manager **as the server's user**, so it can open the 0600
   socket and nothing else runs as root. Avoid `cloudflared service install`: it runs as root and
   reads a different config path (`/etc/cloudflared/config.yml` on Linux).

### What was checked about the tunnel clients (config.md asks 1.I to confirm)

| Question | Tailscale | cloudflared |
|---|---|---|
| Can it forward to a Unix socket? | Not in the current CLI docs, which list only `http://127.0.0.1` proxies. A change adding `unix:` targets to `tailscale serve` exists upstream; the script checks `tailscale serve --help` for `unix:` and refuses a socket bind when it is missing. **Not confirmed here: Tailscale is not installed on the test Mac** | Yes: `service: unix:/path` passes `cloudflared tunnel ingress validate` (cloudflared 2026.9.3 on the test Mac). End to end not run (no exposure on this Mac) |
| Client IP header | `X-Forwarded-For`; whether it appends to or replaces a client-sent value is **not confirmed** (no tailscaled here). Manthan takes the rightmost untrusted entry, which is right in both cases | `CF-Connecting-IP`, set by Cloudflare's edge |
| Can it add `x-manthan-proxy-secret`? | No | Not in cloudflared; only through a Cloudflare request-header rule at the edge |

So with a TCP bind and a tunnel provider, `serve` refuses to start (R4-5) unless something adds
the proxy secret. Use the Unix socket on macOS and Linux. On Windows the tunnel clients cannot
use one; this gap is recorded in `docs/phases/requests.md`.

## 6. Keep the host awake

A server that sleeps drops every connection. Per OS: [macOS](macos.md#keep-awake) ·
[Linux](linux.md#keep-awake) · [Windows](windows.md#keep-awake). None of the scripts change power
settings; they only print the current ones.

## 7. Update

1. Build or copy the new `manthan-server` (and, if wanted, a new `llama-server`).
2. Back up the data directory (section 9).
3. Stop the service (OS page), replace the binary, run
   `manthan-server --config <config> migrate`, start the service.
4. `manthan-server --config <config> doctor`.

Re-running an installer with the same options changes nothing; run it again only when paths or
options change.

## 8. Logs

| OS | Where |
|---|---|
| macOS | `~/Library/Logs/manthan/manthan-server.{out,err}.log` (`--log-dir`) |
| Linux | journald: `journalctl -u manthan-server -f` |
| Windows | `%ProgramData%\Manthan\logs\manthan-server.log` (`-LogDir`) |

Sidecar logs and `mail.log` are in the data directory. Logs never contain secrets, and contain
no prompt or completion text while the flag `privacy.log_prompts` is off (the default). Turning it
on (per user, audited, visible to the user in `GET /v1/me`) logs that text at debug level, so the
log files then need the same care as the database.

## 9. Back up the data directory

The data directory (`data.dir`) holds the SQLite database (with its `-wal`/`-shm` files), the JWT
signing key and `mail.log`. Back up the data directory and the config; models can be downloaded
again.

- Safest: stop the service, copy the whole directory (keep permissions: `cp -a` / `rsync -a`, or
  `robocopy /COPYALL` on Windows), start it again.
- Without stopping: `sqlite3 data/manthan.db ".backup '<backup-dir>/manthan.db'"` gives a
  consistent copy of the database; copy the JWT key separately.
- Keep backups private: they hold password hashes and the signing key. Restoring = stop, put the
  files back with the same owner and modes (0700 dir, 0600 files), start, run `doctor`.
- With Postgres (`database.url = postgres://…`) use `pg_dump` instead.

## 10. Rotate the JWT signing key

The key signs access tokens (ADR-0007); its default path is `{data.dir}/jwt-ed25519.pem`
(config.md `auth.jwt.key_file`).

- **Planned rotation:** generate a new key
  (`openssl genpkey -algorithm ed25519 -out <data dir>/jwt-<date>.pem`, then `chmod 600` it and
  give it to the service user), set `auth.jwt.key_file` to it and add the old file to
  `auth.jwt.previous_key_files`, restart. Remove the old file from the list after the access-token
  lifetime (15 minutes) has passed, and restart again.
- **Suspected theft:** do the same **without** keeping the old key in `previous_key_files`. Every
  session has to log in again. Then look at the audit log for what the key could have been used
  for.

## 11. Which account runs the server

File modes (0700 data dir, 0600 files) keep other users out, not processes of the same user
(threat model T-LOCAL-01, GAP-28; decided by the user, `docs/phases/requests.md` row 29).

| OS | What the installer does now |
|---|---|
| Linux | dedicated `manthan` system user, no login shell; the working directory (under `/var/lib/` or `/srv/`) is the only writable path |
| Windows | `LOCAL SERVICE`. The working and log directories get an explicit ACL with inheritance removed: SYSTEM and Administrators full control, `LOCAL SERVICE` Modify, nobody else. The server's own 0600/0700 modes do not apply on Windows yet (see windows.md) |
| macOS | **your own user**, as a launchd *user agent*: the decision for now (GAP-28). Any app you run can read the data directory. A launchd *daemon* under a dedicated hidden user would close that; it needs `sudo`, a user created with `sysadminctl`/`dscl`, and a check that Metal works outside a login session. It is an option to revisit before public exposure, not built and not recommended now |

## 12. Uninstall

1. Turn exposure off (section 5).
2. Run the OS uninstaller (`deploy/<os>/uninstall.*`, dry run first). It removes the service only.
3. Delete the data directory, logs and config by hand if you want them gone (back them up first).
