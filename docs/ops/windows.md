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
startup as `LOCAL SERVICE` (no login needed). The task runs a small PowerShell loop, printed in
full by the installer, that starts `manthan-server` with output appended to
`%ProgramData%\Manthan\logs\manthan-server.log`. What restarts what:

- the server exits with an error: the loop starts it again after 10 s, doubling up to 5 min
  (back to 10 s after a run of 10 minutes or more);
- the server exits cleanly (code 0): the task ends; start it again with `Start-ScheduledTask`;
- the task itself fails to launch: Task Scheduler retries 3 times, a minute apart;
- the loop is killed: nothing restarts it until the next boot or `Start-ScheduledTask`.

Stopping the task kills the process instead of asking it to shut down, so in-flight streams are
cut. A proper Windows service with a graceful stop waits for request 78 (Service Control Manager
support in `manthan-server`); deploy/windows/README.md explains why it is not an `sc.exe` service
yet.

```powershell
deploy\windows\install.ps1 -BinPath C:\Manthan\manthan-server.exe -WhatIf   # changes nothing
# in an elevated PowerShell:
deploy\windows\install.ps1 -BinPath C:\Manthan\manthan-server.exe
Get-ScheduledTask -TaskPath '\Manthan\' | Format-List TaskName, State
```

If scripts are blocked, run them with `powershell -ExecutionPolicy Bypass -File ...` for that
call only. Options: `-ConfigPath`, `-WorkDir`, `-LogDir`, `-Account LocalService|System`,
`-TaskName`, `-RustLog`, `-NoStart`. Re-running with the same options changes nothing; with
changed options it stops the task, replaces it and starts it again.

**Directories and permissions.** The working and log directories get an explicit ACL with
inheritance removed: SYSTEM and Administrators full control, `LOCAL SERVICE` Modify, nobody else.
The installer refuses drive roots, anything under `C:\Users`, UNC paths, and existing non-empty
directories it did not create (it marks its own with a `.manthan-installer` file). `LOCAL
SERVICE` also gets Read on the config. The server's own owner-only file modes (0700 data
directory, 0600 database and key files, config.md GAP-17) are Unix modes and **do not apply on
Windows** until the portability workstream adds owner-only ACLs; until then this directory ACL
is the only protection, so keep the data directory inside the working directory.

**`-Account System` is a last resort.** It runs the server, and every `llama-server` it starts,
with full control of the machine, so a bug in either is a full compromise. Use it only if the
GPU is not usable as `LOCAL SERVICE`, and not on an exposed server.

## Keep awake

- Settings → System → Power: "When plugged in, put my device to sleep after": **Never**.
- Lid: Control Panel → Power Options → "Choose what closing the lid does" → "When plugged in: Do
  nothing".
- Check without changing anything: `powercfg /getactivescheme`, `powercfg /requests`,
  `powercfg /a`. Changing them with `powercfg /change standby-timeout-ac 0` is your call; the
  scripts never do it.

## Exposure

```powershell
scripts\expose-tailscale.ps1 -Config $env:ProgramData\Manthan\manthan.toml              # dry run
scripts\expose-tailscale.ps1 -Config $env:ProgramData\Manthan\manthan.toml -ExposePublicly yes-expose-publicly
scripts\expose-cloudflare.ps1 -Hostname <llm.your-domain> -Config $env:ProgramData\Manthan\manthan.toml
```

Both are dry runs unless `-ExposePublicly yes-expose-publicly` is typed out in full (a prefix
such as `-Y` is refused), and they refuse non-loopback binds. With a TCP bind and a tunnel
provider, `serve` needs the proxy secret, which neither client adds (hosting.md § 5); this is an
open item in `docs/phases/requests.md` (row 77). `cloudflared service install` would run the tunnel
as a LocalSystem service with its own config; prefer running
`cloudflared tunnel --config <dir>\manthan.yml run manthan` as the same account as the server.

## Update, logs, backup

- Update: `Stop-ScheduledTask -TaskPath '\Manthan\' -TaskName ManthanServer`, check that no
  `manthan-server`/`llama-server` process is left (`Get-Process`), replace the exe, run `migrate`,
  `Start-ScheduledTask ...`, `doctor`.
- Logs: `Get-Content -Wait "$env:ProgramData\Manthan\logs\manthan-server.log"`. Not rotated: truncate
  it when it grows.
- Backup: hosting.md § 9 with `robocopy "$env:ProgramData\Manthan\data" <dest> /E /COPYALL` while
  the task is stopped.

## Uninstall

```powershell
deploy\windows\uninstall.ps1 -WhatIf
deploy\windows\uninstall.ps1         # removes the task; keeps data, logs and config
```
