# deploy/macos

Runs `manthan-server serve` as a launchd **user agent** on a Mac. The step-by-step guide is
[docs/ops/macos.md](../../docs/ops/macos.md); background in ARCHITECTURE-PLAN.md §9.

| File | Purpose |
|---|---|
| `manthan-server.plist.template` | launchd agent: runs the server under `caffeinate`, restarts it after a crash, logs to files |
| `install.sh` | Fills in the template, lints it with `plutil -lint`, writes it to `~/Library/LaunchAgents` and loads it. Idempotent; `--dry-run` changes nothing |
| `uninstall.sh` | Stops the agent and removes the plist. Keeps config, data and logs. Idempotent; `--dry-run` |

There is **no plist for `llama-server`**: `manthan-server` starts, health-checks and stops its
llama-server sidecars itself (ADR-0004). Tailscale Funnel persists by itself (`--bg`); a Cloudflare
tunnel is run by `cloudflared` (see `scripts/expose-cloudflare.sh`).

```bash
deploy/macos/install.sh --dry-run --config ~/.config/manthan/manthan.toml   # look first
deploy/macos/install.sh --config ~/.config/manthan/manthan.toml
deploy/macos/uninstall.sh
```

## Placeholders (filled by install.sh)

| Placeholder | Flag | Default |
|---|---|---|
| `@@LABEL@@` | `--label` | `local.manthan.server` |
| `@@MANTHAN_BIN@@` | `--bin` | `MANTHAN_BIN`, `manthan-server` on `PATH`, else `<repo>/target/release/manthan-server` |
| `@@CONFIG_FILE@@` | `--config` | `${XDG_CONFIG_HOME:-~/.config}/manthan/manthan.toml` |
| `@@WORK_DIR@@` | `--workdir` | `<repo>` (relative paths in the config, such as `data` and `models`, resolve here) |
| `@@PATH@@` | `--path` | the directory of `llama-server`, then `/opt/homebrew/bin` and `/usr/local/bin` if present, then system dirs |
| `@@LOG_DIR@@` | `--log-dir` | `~/Library/Logs/manthan` |
| `@@RUST_LOG@@` | `--rust-log` | `info` |

Values are set with `plutil -insert`, so a path containing `&`, `|` or `<` stays data
(`scripts/test-tooling.sh` checks this). Ports, bind address, model files and URLs are **not** in
the plist: they come from the config file, so changing them never requires editing the service.

## Notes

- **User agent, not a daemon.** It runs in your login session, which is where Metal GPU access,
  your Homebrew `PATH` and your files are. It starts when you log in, not at boot; enable automatic
  login if the Mac must come back unattended after a reboot.
- **Sleep.** `caffeinate -ims` stops idle and system sleep while the server runs (system sleep only
  on AC power). A MacBook still sleeps when the lid is closed without an external display; see
  ARCHITECTURE-PLAN.md §9.4. `--no-caffeinate` drops the wrapper. The installer prints the current
  `pmset -g` values and never changes them.
- **ProcessType Interactive** keeps macOS from deprioritising the server and the llama-server
  children it spawns as background work.
- **Logs** are not rotated by launchd. Truncate the two files if they grow.
