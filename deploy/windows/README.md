# deploy/windows

Runs `manthan-server` in the background on Windows, as a Windows service (default) or a Task
Scheduler task. The step-by-step guide is [docs/ops/windows.md](../../docs/ops/windows.md).

| File | Purpose |
|---|---|
| `install.ps1` | `-Mode Service` (default): registers the service `ManthanServer` that runs `manthan-server service run` at boot as `LOCAL SERVICE`, with recovery actions and a graceful stop. `-Mode Task`: the Task Scheduler task `\Manthan\ManthanServer` (a loop that starts `serve` again after a non-zero exit; stopping it kills the process). Both append output to a log file and set an owner-only ACL on the work and log directories. Idempotent; `-WhatIf` / `-DryRun` changes nothing |
| `uninstall.ps1` | Stops and removes the service or the task (whichever is installed). Keeps data, logs and config. Idempotent; `-WhatIf` / `-DryRun` |

```powershell
deploy\windows\install.ps1 -BinPath C:\Manthan\manthan-server.exe -WhatIf     # look first
deploy\windows\install.ps1 -BinPath C:\Manthan\manthan-server.exe             # elevated
deploy\windows\uninstall.ps1
```

| Parameter | Default |
|---|---|
| `-Mode` | `Service` (or `Task`) |
| `-BinPath` | `$env:MANTHAN_BIN`, else `manthan-server` on `PATH` (required otherwise) |
| `-WorkDir` | `%ProgramData%\Manthan` (relative config paths such as `data` and `models` resolve here) |
| `-ConfigPath` | `<WorkDir>\manthan.toml` |
| `-LogDir` | `<WorkDir>\logs` (file `manthan-server.log`) |
| `-Account` | `LocalService` (or `System`) |
| `-ServiceName` | `ManthanServer` (service mode) |
| `-TaskName` | `ManthanServer` (task mode) |
| `-RustLog` | `info` |

## Service or task

The service is the default since `manthan-server service run` answers the Service Control
Manager (through the `windows-service` crate): `Stop-Service` and a system shutdown ask the server
to stop, it drains streams for `server.shutdown_grace`, stops its `llama-server` sidecars and exits.
Sidecars run in a Job Object, so they die with the server even if it is killed. The task mode is
kept for machines where a service is not wanted; stopping the task kills the process, so in-flight
streams are cut.

No Unix socket binds on Windows: bind to `127.0.0.1:<port>` (`serve` refuses `unix:<path>` with a
config error). `-Account System` is a last resort.
