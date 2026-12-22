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
`--user`, `--group`, `--rust-log`, `--path`, `--stop-timeout`, `--unit`, `--no-start`,
`--allow-any-workdir`. The working directory must be under `/var/lib/` or `/srv/` (unless
`--allow-any-workdir`), and an existing one must be empty or already owned by the service user;
the installer sets owner and mode only on a directory it creates. Re-running with the same options changes nothing. Values with spaces, `%`, quotes, `$` or `\`
are refused rather than escaped. `systemd-analyze verify` runs when available.

Run `migrate` and `admin create-user` as the service user, in the service's working directory,
so relative paths resolve as they do for the service and files get the right owner:

```bash
sudo -u manthan sh -c 'cd /var/lib/manthan && exec manthan-server --config /etc/manthan/manthan.toml migrate'
# or, with the unit's sandbox and environment:
sudo systemd-run --pty --wait --collect -p User=manthan -p WorkingDirectory=/var/lib/manthan \
  manthan-server --config /etc/manthan/manthan.toml migrate
```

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
`tailscaled` runs as root and can open the `manthan` user's 0600 socket.

Run `cloudflared` as the `manthan` user, not root: it can open the socket and keeps the tunnel
credentials out of root's home. Use one directory for everything, for example
`/var/lib/manthan/cloudflared` (mode 0700, owned by `manthan`):

```bash
sudo -u manthan -H cloudflared tunnel login        # then move ~manthan/.cloudflared/cert.pem there
sudo -u manthan -H scripts/expose-cloudflare.sh --hostname <llm.your-domain> \
  --config /etc/manthan/manthan.toml --workdir /var/lib/manthan --cf-dir /var/lib/manthan/cloudflared
```

To keep it running, give it its own unit with `User=manthan` and
`ExecStart=/usr/bin/cloudflared tunnel --config /var/lib/manthan/cloudflared/manthan.yml run manthan`
(adjust the cloudflared path). Do not use `cloudflared service install`: it runs as root and reads
`/etc/cloudflared/config.yml`, a different file from the one the script writes.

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
