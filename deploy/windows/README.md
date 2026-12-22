# deploy/windows

Runs `manthan-server serve` in the background on Windows. The step-by-step guide is
[docs/ops/windows.md](../../docs/ops/windows.md).

| File | Purpose |
|---|---|
| `install.ps1` | Registers a Task Scheduler task `\Manthan\ManthanServer`: at startup, as `LOCAL SERVICE`, a loop that starts the server again after a non-zero exit, output appended to a log file. Sets an owner-only ACL on the work and log directories. Idempotent; `-WhatIf` / `-DryRun` changes nothing |
| `uninstall.ps1` | Stops and removes the task and stops the server process it started. Keeps data, logs and config. Idempotent; `-WhatIf` / `-DryRun` |

```powershell
deploy\windows\install.ps1 -BinPath C:\Manthan\manthan-server.exe -WhatIf     # look first
deploy\windows\install.ps1 -BinPath C:\Manthan\manthan-server.exe             # elevated
deploy\windows\uninstall.ps1
```

| Parameter | Default |
|---|---|
| `-BinPath` | `$env:MANTHAN_BIN`, else `manthan-server` on `PATH` (required otherwise) |
| `-WorkDir` | `%ProgramData%\Manthan` (relative config paths such as `data` and `models` resolve here) |
| `-ConfigPath` | `<WorkDir>\manthan.toml` |
| `-LogDir` | `<WorkDir>\logs` (file `manthan-server.log`) |
| `-Account` | `LocalService` (or `System`) |
| `-TaskName` | `ManthanServer` |
| `-RustLog` | `info` |

## Why a scheduled task and not a Windows service

A service registered with `sc.exe create` or `New-Service` must talk to the Service Control
Manager (report "running", handle "stop"). `manthan-server` is a plain console program and does
not do that yet, so the SCM would kill it after about 30 seconds. Task Scheduler is built into
Windows, runs a console program at boot without a logged-in user and restarts it on failure, so it
needs nothing downloaded. Native service support in the binary (for example with the MIT/Apache
`windows-service` crate) is requested in `docs/phases/requests.md`; once it lands, `install.ps1`
can switch to `New-Service`. A documented stop-gap with a permissive licence is
[WinSW](https://github.com/winsw/winsw) (MIT), which wraps a console program as a service; it is not
bundled.

Limits of the task (exact behaviour in docs/ops/windows.md): stopping it terminates the process
rather than sending a graceful shutdown, so in-flight streams are cut; check that no
`llama-server` is left behind (`Get-Process llama-server`). No Unix socket binds on Windows: bind
to `127.0.0.1:<port>`. `-Account System` is a last resort.
