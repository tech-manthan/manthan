# Hosting on Windows

Read [hosting.md](hosting.md) first; this page adds what is specific to Windows 10/11. CI builds
and tests `manthan-server` on Windows (`windows-latest`) and dry-runs the installer there under
Windows PowerShell 5.1 and PowerShell 7 (`scripts/test-tooling.ps1`); a real install on a GPU
machine has not been tried yet.

## Prerequisites

- A `llama-server.exe` build for the GPU: CUDA for NVIDIA, Vulkan for AMD/Intel/NVIDIA, or CPU
  (llama.cpp GitHub releases). Check with `llama-server.exe --list-devices`. Set
  `backends.llama_server.binary` to its full path.
- `manthan-server.exe` (`cargo build --release -p manthan-server`), for example in
  `C:\Manthan\manthan-server.exe`.
- Config at `%ProgramData%\Manthan\manthan.toml` (hosting.md § 2) with
  `server.bind = "127.0.0.1:<port>"`: no Unix sockets on Windows.

## Install the service

`deploy\windows\install.ps1` registers a Windows service `ManthanServer` (`-Mode Service`, the
default) that starts at boot as `LOCAL SERVICE` (no login needed) and runs

```
"<BinPath>" --config "<ConfigPath>" service run --name ManthanServer --work-dir "<WorkDir>" --log-file "<LogDir>\manthan-server.log"
```

`service run` answers the Service Control Manager. What happens when:

- `Stop-Service ManthanServer`, or Windows shuts down: the server reports *stop pending*, stops
  accepting, gives streams `server.shutdown_grace`, stops the `llama-server` sidecars, flushes
  usage and closes the database, then reports *stopped* (exit code 0);
- the server fails (startup error, crash, or a stop with a non-zero exit code): the recovery
  actions start it again after 10 s, 60 s and 5 min; the count resets after a day;
- the server process is killed (Task Manager, `Stop-Process`): its sidecars die with it, because
  each runs in a Job Object with *kill on close*; recovery starts the server again.

The log is appended to `%ProgramData%\Manthan\logs\manthan-server.log` (a service has no
console). `RUST_LOG` (`-RustLog`) is set in the service's own environment.

`-Mode Task` installs the older Task Scheduler task `\Manthan\ManthanServer` instead: a small
PowerShell loop, printed in full by the installer, that runs `manthan-server serve` and starts it
again after a non-zero exit (10 s, doubling up to 5 min). Stopping the task kills the process
instead of asking it to shut down, so in-flight streams are cut. Use one mode at a time;
`uninstall.ps1` removes either.

```powershell
deploy\windows\install.ps1 -BinPath C:\Manthan\manthan-server.exe -WhatIf   # changes nothing
# in an elevated PowerShell:
deploy\windows\install.ps1 -BinPath C:\Manthan\manthan-server.exe
Get-Service ManthanServer
```

If scripts are blocked, run them with `powershell -ExecutionPolicy Bypass -File ...` for that
call only. Options: `-Mode Service|Task`, `-ConfigPath`, `-WorkDir`, `-LogDir`,
`-Account LocalService|System`, `-ServiceName`, `-TaskName`, `-RustLog`, `-NoStart`. Re-running
with the same options changes nothing; with changed options it stops the service (or task),
updates it and starts it again.

**Directories and permissions.** The working and log directories get an explicit ACL with
inheritance removed: SYSTEM and Administrators full control, `LOCAL SERVICE` Modify, nobody else.
The installer refuses drive roots, anything under `C:\Users`, UNC paths, and existing non-empty
directories it did not create (it marks its own with a `.manthan-installer` file). `LOCAL
SERVICE` also gets Read on the config. The server itself makes its private files owner-only, as
it does with modes 0700/0600 on Unix (config.md GAP-17): `data.dir`, the database, the JWT key,
`mail.log`, sidecar logs and pid files get a protected ACL that grants full control to the
account the server runs as, SYSTEM and Administrators only. `doctor` checks these ACLs and prints
the `icacls` command that fixes one.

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

- Update: `Stop-Service ManthanServer` (task mode: `Stop-ScheduledTask -TaskPath '\Manthan\'
  -TaskName ManthanServer`, then check that no `manthan-server`/`llama-server` process is left
  with `Get-Process`), replace the exe, run `migrate`, `Start-Service ManthanServer`, `doctor`.
- Logs: `Get-Content -Wait "$env:ProgramData\Manthan\logs\manthan-server.log"`. Not rotated: truncate
  it when it grows.
- Backup: hosting.md § 9 with `robocopy "$env:ProgramData\Manthan\data" <dest> /E /COPYALL` while
  the service (or task) is stopped.

## Uninstall

```powershell
deploy\windows\uninstall.ps1 -WhatIf
deploy\windows\uninstall.ps1         # removes the service or task; keeps data, logs and config
```
