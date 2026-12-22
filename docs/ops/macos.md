# Hosting on macOS

Read [hosting.md](hosting.md) first; this page adds what is specific to macOS. Inference runs
natively with the Metal build of `llama-server`, never in Docker (Docker on a Mac cannot use the
GPU).

## Prerequisites

```bash
scripts/setup-mac.sh                     # Homebrew: llama.cpp (Metal), just, sqlx-cli, node, ...
cargo build --release -p manthan-server
mkdir -p ~/.config/manthan && chmod 700 ~/.config/manthan
# write ~/.config/manthan/manthan.toml from hosting.md § 2, then:
target/release/manthan-server --config ~/.config/manthan/manthan.toml doctor
```

Memory on a 16 GB Mac: keep model + KV cache under about 8–9 GB (ARCHITECTURE-PLAN §9.4), so a
4–8B model at 4-bit with `parallel` 2–4. Load a second model `on_demand`.

## Install the service

A launchd **user agent** (`deploy/macos/`): it runs in your login session, where Metal and your
files are, starts at login, restarts after a crash and keeps the Mac awake while it runs.

```bash
deploy/macos/install.sh --dry-run --config ~/.config/manthan/manthan.toml   # prints the plist, changes nothing
deploy/macos/install.sh --config ~/.config/manthan/manthan.toml
launchctl print gui/$(id -u)/local.manthan.server | head -20
```

The service runs `manthan-server --config <file> serve` (the `--config` flag is global and goes
before the subcommand). Options (`--help` lists them): `--bin`, `--workdir` (where `data` and `models` resolve; default
the repo), `--log-dir`, `--label`, `--rust-log`, `--path`, `--no-caffeinate`, `--no-load`.
Re-running with the same options changes nothing. The plist is validated with `plutil -lint`.

Operate:

```bash
launchctl kickstart -k gui/$(id -u)/local.manthan.server   # restart
launchctl bootout gui/$(id -u)/local.manthan.server        # stop until next login or install
tail -f ~/Library/Logs/manthan/manthan-server.err.log
```

The agent starts at **login**, not at boot. If the Mac must come back unattended after a power
cut, turn on automatic login (System Settings → Users & Groups) and "Start up automatically after
a power failure" where the Mac offers it.

### Which account runs it

The server runs as **your own user**, as a LaunchAgent. That is the decision for now (GAP-28,
`docs/phases/requests.md` row 29): it is where Metal and your files are, and needs no `sudo`.
The cost: any app running as you can read the data directory (database, JWT key). A launchd
daemon under a dedicated hidden user would close that gap; it needs `sudo`, a user made with
`sysadminctl`/`dscl`, and a check that Metal works outside a login session. Revisit it before
exposing the server publicly; it is not built and not recommended now.

## Keep awake

The service runs the server under `caffeinate -ims`: no idle sleep, no disk sleep, and no system
sleep **while on AC power**. That is not enough on its own for a laptop:

- **Lid:** a MacBook sleeps when the lid closes unless an external display, keyboard and power are
  attached (clamshell mode). Keep the lid open.
- **Power adapter:** System Settings → Battery → Options → "Prevent automatic sleeping on power
  adapter when the display is off": on.
- **Display sleep** is fine; only system sleep matters.
- **Fanless Air:** long heavy load throttles it. Fine for testing.

Check the current values without changing anything: `pmset -g` (the installer prints them too).
`pmset -g assertions | grep -i caffeinate` shows the service's assertion. Changing them with
`sudo pmset ...` is your call; the scripts never do it.

## Exposure

`scripts/expose-tailscale.sh` or `scripts/expose-cloudflare.sh`, as in hosting.md § 5. With
`bind = "unix:data/run/manthan.sock"`, Tailscale's daemon (a system extension, runs as root) and
`cloudflared` (run as you) can open the socket. If Tailscale was installed from the Mac App Store,
its sandbox may not reach a socket inside your home folder; the standalone download or the
`tailscale` Homebrew formula avoids that (not verified on this Mac).

## Update, logs, backup

As in hosting.md § 7–9. Stop/start with `launchctl bootout` / `deploy/macos/install.sh` (or
`kickstart -k` after replacing the binary in place). Logs are not rotated by launchd: truncate
`~/Library/Logs/manthan/*.log` when they grow. Time Machine backs up the data directory if it is
under your home folder; exclude `models/`.

## Uninstall

```bash
scripts/expose-tailscale.sh --config ~/.config/manthan/manthan.toml --off --apply   # if exposed
deploy/macos/uninstall.sh --dry-run
deploy/macos/uninstall.sh            # removes the agent; keeps config, data and logs
```
