---
title: Run as a service
description: Start Manthan Server automatically with launchd on macOS, systemd on Linux or the Service Control Manager on Windows.
sidebar:
  order: 11
---

By the end of this page the server will start on its own, restart after a crash, and log to a
file or the system journal. Every installer has a dry run that prints what it would do and
changes nothing: run that first. Re-running an installer with the same options changes nothing.

Full operator detail for each OS is in `docs/ops/macos.md`, `docs/ops/linux.md` and
`docs/ops/windows.md` in the source repository.

## macOS: launchd user agent

The server runs as **your own user** in your login session (where Metal and your files are),
starts at login, restarts after a crash and keeps the Mac awake (`caffeinate`) while it runs.

```bash
deploy/macos/install.sh --dry-run --config <config>
deploy/macos/install.sh --config <config>
launchctl print gui/$(id -u)/local.manthan.server | head -20
```

- Restart: `launchctl kickstart -k gui/$(id -u)/local.manthan.server`
- Stop until next login: `launchctl bootout gui/$(id -u)/local.manthan.server`
- Logs: `~/Library/Logs/manthan/manthan-server.{out,err}.log` (not rotated; truncate them when
  they grow)
- Remove: `deploy/macos/uninstall.sh` (keeps config, data and logs)

It starts at **login**, not at boot. A MacBook also sleeps when the lid closes: keep the lid open,
and in System Settings → Battery → Options turn on "Prevent automatic sleeping on power adapter
when the display is off". The scripts never change power settings; `pmset -g` shows them.

## Linux: systemd system service

The service runs as a dedicated `manthan` user with `/var/lib/manthan` as its only writable path.

```bash
deploy/linux/install.sh --dry-run --config /etc/manthan/manthan.toml
sudo deploy/linux/install.sh --config /etc/manthan/manthan.toml --gpu-groups "video render"
systemctl status manthan-server
```

`--gpu-groups` names the groups that own the GPU device nodes (Vulkan or ROCm: usually
`video render`; CUDA: usually none). Run `migrate` and `admin create-user` as the service user,
from its working folder, so files get the right owner:

```bash
sudo -u manthan sh -c 'cd /var/lib/manthan && exec manthan-server --config /etc/manthan/manthan.toml migrate'
```

- Logs: `journalctl -u manthan-server -f`
- Remove: `sudo deploy/linux/uninstall.sh` (keeps the user, data and config)

## Windows: service

In an elevated PowerShell:

```powershell
deploy\windows\install.ps1 -BinPath C:\Manthan\manthan-server.exe -WhatIf
deploy\windows\install.ps1 -BinPath C:\Manthan\manthan-server.exe
Get-Service ManthanServer
```

This registers the service `ManthanServer`, which starts at boot as `LOCAL SERVICE` and runs
`manthan-server ... service run`. Its folder defaults to `%ProgramData%\Manthan` (config
`manthan.toml` there). On stop or shutdown it drains streams and stops the `llama-server`
processes; after a failure it is restarted after 10 s, 60 s and 5 min.

- Logs: `%ProgramData%\Manthan\logs\manthan-server.log` (not rotated)
- If scripts are blocked: `powershell -ExecutionPolicy Bypass -File deploy\windows\install.ps1 ...`
- Remove: `deploy\windows\uninstall.ps1` (keeps data, logs and config)

Set Windows to never sleep while plugged in (Settings → System → Power).

## After installing

Run `manthan-server --config <config> doctor` from the service's working folder: relative paths
resolve against it, so the check sees what the service sees.
