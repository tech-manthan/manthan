# deploy/macos

Files for running Manthan on the test Mac (MacBook Air M4, 16 GB) as a
background service. Background: ARCHITECTURE-PLAN.md §9.

| File | Purpose |
|---|---|
| `manthan-server.plist.template` | launchd **user agent** that runs `manthan-server serve`, restarts it after a crash, and keeps the Mac awake while it runs. |

There is **no plist for `llama-server`**: `manthan-server` starts, health-checks
and stops its llama-server sidecars itself (ADR-0004). The tunnel
(`tailscale funnel` / `cloudflared`) gets its own service when exposure is
switched on, which is a separate, user-approved step.

Not usable until `manthan-server` exists (Phase 1). The template is here so the
shape of the service is settled now.

## Placeholders

| Placeholder | Meaning | Documented default |
|---|---|---|
| `@@LABEL@@` | launchd label, also the plist file name | `local.manthan.server` |
| `@@MANTHAN_BIN@@` | absolute path of the `manthan-server` binary | `<repo>/target/release/manthan-server` |
| `@@CONFIG_FILE@@` | absolute path of the server config (holds `public_url`, bind address, port, models) | `~/.config/manthan/server.toml` |
| `@@WORK_DIR@@` | working directory (relative paths in the config resolve from here) | `<repo>` |
| `@@LOG_DIR@@` | directory for stdout/stderr logs; must exist | `~/Library/Logs/manthan` |
| `@@RUST_LOG@@` | log filter | `info` |

Ports, bind address, model files and URLs are **not** in the plist: they come
from the config file, so changing them never requires editing the service.
Keep the server bound to `127.0.0.1`; public traffic arrives through the tunnel.

## Install (user agent, no sudo)

```bash
LABEL=local.manthan.server
REPO="$(git rev-parse --show-toplevel)"
LOG_DIR="$HOME/Library/Logs/manthan"
mkdir -p "$LOG_DIR" "$HOME/Library/LaunchAgents"

sed -e "s|@@LABEL@@|$LABEL|g" \
    -e "s|@@MANTHAN_BIN@@|$REPO/target/release/manthan-server|g" \
    -e "s|@@CONFIG_FILE@@|$HOME/.config/manthan/server.toml|g" \
    -e "s|@@WORK_DIR@@|$REPO|g" \
    -e "s|@@LOG_DIR@@|$LOG_DIR|g" \
    -e "s|@@RUST_LOG@@|info|g" \
    deploy/macos/manthan-server.plist.template > "$HOME/Library/LaunchAgents/$LABEL.plist"

plutil -lint "$HOME/Library/LaunchAgents/$LABEL.plist"
launchctl bootstrap "gui/$(id -u)" "$HOME/Library/LaunchAgents/$LABEL.plist"
launchctl print "gui/$(id -u)/$LABEL" | head -20
```

Operate:

```bash
launchctl kickstart -k "gui/$(id -u)/local.manthan.server"   # restart
launchctl bootout "gui/$(id -u)/local.manthan.server"         # stop and unload
tail -f ~/Library/Logs/manthan/manthan-server.err.log
```

## Notes

- **User agent, not a daemon.** It runs in your login session, which is where
  Metal GPU access, your Homebrew `PATH` and your files are. It starts when you
  log in, not at boot; enable automatic login if the Mac must come back
  unattended after a reboot.
- **Sleep.** `caffeinate -ims` stops idle and system sleep while the server runs
  (system sleep only on AC power). A MacBook still sleeps when the lid is
  closed without an external display; see ARCHITECTURE-PLAN.md §9.4.
- **ProcessType Interactive** keeps macOS from deprioritising the server and
  the llama-server children it spawns as background work.
- **Logs** are not rotated by launchd. The server should keep its own logs
  small; truncate these two files if they grow.
