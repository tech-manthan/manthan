# Hosting on Windows

Read [hosting.md](hosting.md) first; this page adds what is specific to Windows 10/11. Not yet
tried on real hardware: the scripts are checked for syntax only, and the `manthan-server` binary
itself is still being made portable (a separate workstream), so treat this page as the plan.

## Prerequisites

- A `llama-server.exe` build for the GPU: CUDA for NVIDIA, Vulkan for AMD/Intel/NVIDIA, or CPU
  (llama.cpp GitHub releases). Check with `llama-server.exe --list-devices`. Set
  `backends.llama_server.binary` to its full path.
- `manthan-server.exe` (`cargo build --release -p manthan-server`), for example in
  `C:\Manthan\manthan-server.exe`.
- Config at `%ProgramData%\Manthan\manthan.toml` (hosting.md § 2) with
  `server.bind = "127.0.0.1:<port>"`: no Unix sockets on Windows.

## Install the service

`deploy\windows\install.ps1` registers a Task Scheduler task `\Manthan\ManthanServer` that runs at
startup as `LOCAL SERVICE` (no login needed), restarts after a crash and appends output to
`%ProgramData%\Manthan\logs\manthan-server.log`. See deploy/windows/README.md for why this is a
scheduled task and not an `sc.exe` service yet.

```powershell
deploy\windows\install.ps1 -BinPath C:\Manthan\manthan-server.exe -WhatIf   # changes nothing
# in an elevated PowerShell:
deploy\windows\install.ps1 -BinPath C:\Manthan\manthan-server.exe
Get-ScheduledTask -TaskPath '\Manthan\' | Format-List TaskName, State
```

If scripts are blocked, run them with `powershell -ExecutionPolicy Bypass -File ...` for that
call only. Options: `-ConfigPath`, `-WorkDir`, `-LogDir`, `-Account LocalService|System`,
`-TaskName`, `-RustLog`, `-NoStart`. `LOCAL SERVICE` gets Modify on the working directory and Read
on the config. If the GPU is not visible to `LOCAL SERVICE`, try `-Account System`.

## Keep awake

- Settings → System → Power: "When plugged in, put my device to sleep after": **Never**.
- Lid: Control Panel → Power Options → "Choose what closing the lid does" → "When plugged in: Do
  nothing".
- Check without changing anything: `powercfg /getactivescheme`, `powercfg /requests`,
  `powercfg /a`. Changing them with `powercfg /change standby-timeout-ac 0` is your call; the
  scripts never do it.

## Exposure

```powershell
scripts\expose-tailscale.ps1 -Config C:\ProgramData\Manthan\manthan.toml              # dry run
scripts\expose-tailscale.ps1 -Config C:\ProgramData\Manthan\manthan.toml -YesExposePublicly
scripts\expose-cloudflare.ps1 -Hostname <llm.your-domain> -Config C:\ProgramData\Manthan\manthan.toml
```

Both are dry runs without the flag and refuse non-loopback binds. With a TCP bind and a tunnel
provider, `serve` needs the proxy secret, which neither client adds (hosting.md § 5); this is an
open item in `docs/phases/requests.md`. `cloudflared service install` runs the tunnel as a Windows
service.

## Update, logs, backup

- Update: `Stop-ScheduledTask -TaskPath '\Manthan\' -TaskName ManthanServer`, check that no
  `manthan-server`/`llama-server` process is left (`Get-Process`), replace the exe, run `migrate`,
  `Start-ScheduledTask ...`, `doctor`.
- Logs: `Get-Content -Wait %ProgramData%\Manthan\logs\manthan-server.log`. Not rotated: truncate
  it when it grows.
- Backup: hosting.md § 9 with `robocopy %ProgramData%\Manthan\data <dest> /E /COPYALL` while the
  task is stopped.

## Uninstall

```powershell
deploy\windows\uninstall.ps1 -WhatIf
deploy\windows\uninstall.ps1         # removes the task; keeps data, logs and config
```
