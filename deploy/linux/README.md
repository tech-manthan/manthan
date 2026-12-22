# deploy/linux

Runs `manthan-server serve` as a hardened **systemd system service** on Linux. The step-by-step
guide is [docs/ops/linux.md](../../docs/ops/linux.md).

| File | Purpose |
|---|---|
| `manthan-server.service.template` | systemd unit: dedicated user, restart on failure, journald logs, sandboxing |
| `install.sh` | Fills in the template, checks it (`systemd-analyze verify` when present, else a syntax check), creates the user and working directory, enables and starts the service. Idempotent; `--dry-run` changes nothing and runs on any OS |
| `uninstall.sh` | Stops, disables and removes the unit. Keeps the user, data and config. Idempotent; `--dry-run` |

```bash
deploy/linux/install.sh --dry-run --config /etc/manthan/manthan.toml      # look first
sudo deploy/linux/install.sh --config /etc/manthan/manthan.toml --gpu-groups "video render"
sudo deploy/linux/uninstall.sh
```

## Placeholders (filled by install.sh)

| Placeholder | Flag | Default |
|---|---|---|
| `@@USER@@` / `@@GROUP@@` | `--user` / `--group` | `manthan` (created as a system user with no login shell) |
| `@@SUPPLEMENTARY_GROUPS@@` | `--gpu-groups` | none; CUDA usually needs none, Vulkan/ROCm usually `video render` |
| `@@WORK_DIR@@` | `--workdir` | `/var/lib/manthan`, the only writable path; relative config paths (`data`, `models`) resolve here. Must be under `/var/lib/` or `/srv/` (`--allow-any-workdir` to insist otherwise), without `.`/`..`; an existing directory must be empty or owned by `--user`, and only a directory the installer creates gets its owner and mode |
| `@@MANTHAN_BIN@@` | `--bin` | `MANTHAN_BIN`, `manthan-server` on `PATH`, else `/usr/local/bin/manthan-server` |
| `@@CONFIG_FILE@@` | `--config` | `/etc/manthan/manthan.toml` |
| `@@PATH@@` | `--path` | the directory of `llama-server`, then system dirs |
| `@@RUST_LOG@@` | `--rust-log` | `info` |
| `@@STOP_TIMEOUT@@` | `--stop-timeout` | `45` seconds (keep it above `server.shutdown_grace`) |

Values are restricted to plain characters (letters, digits, `. _ / @ + = , : -`) instead of being
escaped, because a unit file interprets spaces, `%`, quotes, `$` and `\`.

## Hardening and its limits

`ProtectSystem=strict` makes the whole file system read-only except `--workdir`;
`ProtectHome=read-only` lets the service read models under `/home` only if the `manthan` user may
(better: keep models under the working directory or `/srv`). `PrivateDevices` and
`MemoryDenyWriteExecute` are **off** on purpose: CUDA and Vulkan builds of llama-server need the
GPU device nodes and their drivers generate code at run time. Check the result with
`systemd-analyze security manthan-server`.

A Unix socket bind (`server.bind = "unix:data/run/manthan.sock"`) is created 0600 for the
`manthan` user: `tailscaled` runs as root and can reach it; run `cloudflared` as the `manthan` user
(not root, see docs/ops/linux.md).
