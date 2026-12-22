# Hosting on Linux

Read [hosting.md](hosting.md) first; this page adds what is specific to Linux with systemd. Not
yet tried on real hardware: the installer is checked by dry runs and lint only.

## Prerequisites

- A `llama-server` build for the GPU: CUDA for NVIDIA (driver installed, `nvidia-smi` works),
  Vulkan or ROCm for AMD/Intel, or CPU. Check with `llama-server --list-devices`. Point
  `backends.llama_server.binary` at it; if the CUDA libraries need variables, list them in
  `backends.llama_server.env_passthrough` (for example `CUDA_VISIBLE_DEVICES`).
- `manthan-server` built for the host (`cargo build --release -p manthan-server`), copied to
  `/usr/local/bin/manthan-server` (or pass `--bin`).
- Config at `/etc/manthan/manthan.toml` (hosting.md § 2), owned by root, mode 0640, group
  `manthan` once the user exists. Models under `/var/lib/manthan/models` (or another path the
  `manthan` user can read; `ProtectHome=read-only` blocks writes, not reads).

## Install the service

A hardened systemd **system service** (`deploy/linux/`) running as a dedicated `manthan` user,
with `/var/lib/manthan` as its only writable path.

```bash
deploy/linux/install.sh --dry-run --config /etc/manthan/manthan.toml        # prints the unit, changes nothing
sudo deploy/linux/install.sh --config /etc/manthan/manthan.toml --gpu-groups "video render"
systemctl status manthan-server
sudo systemd-analyze security manthan-server                               # exposure score
```

`--gpu-groups` adds the groups that own the GPU device nodes (`ls -l /dev/dri /dev/nvidia*`):
Vulkan/ROCm usually `video render`, CUDA usually none. Other options: `--bin`, `--workdir`,
`--user`, `--group`, `--rust-log`, `--path`, `--stop-timeout`, `--unit`, `--no-start`.
Re-running with the same options changes nothing. Values with spaces, `%`, quotes, `$` or `\`
are refused rather than escaped. `systemd-analyze verify` runs when available.

Run `migrate` and `admin create-user` as the service user so files get the right owner:
`sudo -u manthan manthan-server --config /etc/manthan/manthan.toml migrate` (from
`/var/lib/manthan`).

## Keep awake

Servers do not sleep by default; laptops do. On a laptop used as a server:

- **Lid:** in `/etc/systemd/logind.conf` set `HandleLidSwitch=ignore` (and
  `HandleLidSwitchExternalPower=ignore`), then `sudo systemctl restart systemd-logind`.
- **Suspend:** `sudo systemctl mask sleep.target suspend.target hibernate.target hybrid-sleep.target`
  turns suspend off for the whole machine; undo with `unmask`. Desktop environments have their
  own power settings too (GNOME: Settings → Power).
- Check without changing anything: `systemctl status sleep.target`, `loginctl show-session`,
  `systemd-inhibit --list`.

The scripts never change these.

## Exposure

`scripts/expose-tailscale.sh` or `scripts/expose-cloudflare.sh`, as in hosting.md § 5, run with
`--workdir /var/lib/manthan` so a relative socket path resolves like the service's.
`tailscaled` runs as root and can open the `manthan` user's 0600 socket; run `cloudflared` as root
or as the `manthan` user (`cloudflared service install` creates a root service with its own config
in `/etc/cloudflared`).

## Update, logs, backup

- Update: `sudo systemctl stop manthan-server`, replace the binary, `migrate` as the service user,
  `sudo systemctl start manthan-server`, `doctor`.
- Logs: `journalctl -u manthan-server -f`; journald rotates them.
- Backup: hosting.md § 9, with `/var/lib/manthan/data` (`sudo rsync -a`).

## Uninstall

```bash
sudo deploy/linux/uninstall.sh --dry-run
sudo deploy/linux/uninstall.sh       # removes the unit; keeps the user, data and config
```

## Not covered yet

Distribution packages (deb/rpm), containers (Phase 3: Docker/Helm), SELinux/AppArmor profiles and
non-systemd init systems.
