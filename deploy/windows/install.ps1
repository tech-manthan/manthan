<#
.SYNOPSIS
Manthan: run manthan-server in the background on Windows, started at boot and restarted after a
crash. See deploy/windows/README.md and docs/ops/windows.md.

.DESCRIPTION
Uses a Task Scheduler task (built into Windows, nothing to download), because manthan-server is a
console program: a Windows service registered with sc.exe/New-Service must answer the Service
Control Manager, which manthan-server does not do yet (docs/phases/requests.md), so the SCM would
stop it after about 30 seconds.

The task runs at startup as LOCAL SERVICE (or SYSTEM with -Account System), without a logged-in
user, in -WorkDir, with stdout and stderr appended to -LogDir\manthan-server.log. LOCAL SERVICE is
granted Modify on -WorkDir and Read on the config; nothing else changes.

Idempotent: re-running with the same options changes nothing; with new options it replaces the
task. -WhatIf (or -DryRun) prints what it would do and changes nothing. Run elevated for a real
install. Power settings are printed (read-only), never changed.

.EXAMPLE
deploy\windows\install.ps1 -BinPath C:\Manthan\manthan-server.exe -WhatIf
#>
[CmdletBinding(SupportsShouldProcess = $true)]
param(
    [string]$BinPath = '',
    [string]$ConfigPath = '',
    [string]$WorkDir = '',
    [string]$LogDir = '',
    [string]$TaskName = 'ManthanServer',
    [ValidateSet('LocalService', 'System')][string]$Account = 'LocalService',
    [string]$RustLog = 'info',
    [switch]$NoStart,
    [switch]$DryRun
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '..\..\scripts\lib\ops.ps1')
if ($DryRun) { $WhatIfPreference = $true }

$programData = if ($env:ProgramData) { $env:ProgramData } else { 'C:\ProgramData' }
if (-not $WorkDir) { $WorkDir = Join-Path $programData 'Manthan' }
if (-not $ConfigPath) { $ConfigPath = Join-Path $WorkDir 'manthan.toml' }
if (-not $LogDir) { $LogDir = Join-Path $WorkDir 'logs' }
$BinPath = Get-OpsBin $BinPath
if (-not $BinPath) { throw 'manthan-server.exe not found: pass -BinPath or set $env:MANTHAN_BIN' }
if ($TaskName -notmatch '^[A-Za-z0-9][A-Za-z0-9 _.-]*$') { throw "-TaskName '$TaskName' has unsupported characters" }
if ($RustLog -notmatch '^[A-Za-z0-9_=,:.-]+$') { throw "-RustLog '$RustLog' has unsupported characters" }

# The task runs cmd.exe to redirect output; cmd would expand % and choke on quotes, so refuse them.
foreach ($p in @($BinPath, $ConfigPath, $WorkDir, $LogDir)) {
    if (-not [IO.Path]::IsPathRooted($p)) { throw "paths must be absolute: $p" }
    if ($p -match '[%"^]') { throw "path has a character cmd.exe would interpret (% "" ^): $p" }
}
$problems = @()
if (-not (Test-Path -LiteralPath $BinPath -PathType Leaf)) { $problems += "$BinPath does not exist (cargo build --release -p manthan-server)" }
if (-not (Test-Path -LiteralPath $ConfigPath -PathType Leaf)) { $problems += "$ConfigPath does not exist (start from docs/ops/hosting.md)" }
foreach ($p in $problems) { Write-Warning $p }

$log = Join-Path $LogDir 'manthan-server.log'
$arguments = "/d /c `"set RUST_LOG=$RustLog&& `"$BinPath`" --config `"$ConfigPath`" serve >>`"$log`" 2>&1`""
$userId = if ($Account -eq 'System') { 'NT AUTHORITY\SYSTEM' } else { 'NT AUTHORITY\LOCAL SERVICE' }
$sid = if ($Account -eq 'System') { '*S-1-5-18' } else { '*S-1-5-19' }

Write-OpsLog "task: \Manthan\$TaskName, at startup as $userId"
Write-OpsLog "runs: cmd.exe $arguments"
Write-OpsLog "working directory: $WorkDir; log: $log"
Write-Host 'Power settings now (read-only; see docs/ops/windows.md):'
$powercfg = Get-Command 'powercfg.exe' -ErrorAction SilentlyContinue
if ($powercfg) { & powercfg.exe /getactivescheme }

$existing = $null
$sched = Get-Command 'Get-ScheduledTask' -ErrorAction SilentlyContinue
if ($sched) { $existing = Get-ScheduledTask -TaskPath '\Manthan\' -TaskName $TaskName -ErrorAction SilentlyContinue }
$same = $false
if ($existing) {
    $a = $existing.Actions | Select-Object -First 1
    $same = ($a.Execute -eq 'cmd.exe' -and $a.Arguments -eq $arguments -and $a.WorkingDirectory -eq $WorkDir -and
        $existing.Principal.UserId -match [regex]::Escape(($userId -split '\\')[-1]))
}
if ($same) {
    Write-OpsLog 'task is already up to date'
} else {
    if ($problems.Count -gt 0 -and -not $WhatIfPreference) { throw "$($problems.Count) check(s) failed; nothing was changed" }
    if ($PSCmdlet.ShouldProcess($WorkDir, "create the directory and grant $userId Modify")) {
        New-Item -ItemType Directory -Force -Path $WorkDir, $LogDir | Out-Null
        & icacls.exe $WorkDir /grant "${sid}:(OI)(CI)M" | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "icacls failed on $WorkDir" }
        & icacls.exe $ConfigPath /grant "${sid}:R" | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "icacls failed on $ConfigPath" }
    }
    if ($PSCmdlet.ShouldProcess("\Manthan\$TaskName", 'register the scheduled task (replacing an older one)')) {
        $action = New-ScheduledTaskAction -Execute 'cmd.exe' -Argument $arguments -WorkingDirectory $WorkDir
        $trigger = New-ScheduledTaskTrigger -AtStartup
        $principal = New-ScheduledTaskPrincipal -UserId $userId -LogonType ServiceAccount -RunLevel Limited
        $settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -StartWhenAvailable `
            -ExecutionTimeLimit ([TimeSpan]::Zero) -RestartCount 999 -RestartInterval (New-TimeSpan -Minutes 1) `
            -MultipleInstances IgnoreNew
        Register-ScheduledTask -TaskPath '\Manthan\' -TaskName $TaskName -Action $action -Trigger $trigger `
            -Principal $principal -Settings $settings -Description 'Manthan Server (manthan-server serve)' -Force | Out-Null
        Write-OpsLog "registered \Manthan\$TaskName"
    }
}
if (-not $NoStart) {
    $running = $existing -and $existing.State -eq 'Running' -and $same
    if (-not $running -and $PSCmdlet.ShouldProcess("\Manthan\$TaskName", 'start the task now')) {
        Start-ScheduledTask -TaskPath '\Manthan\' -TaskName $TaskName
        Write-OpsLog "started; status: Get-ScheduledTask -TaskPath '\Manthan\' -TaskName '$TaskName'"
    }
}
if ($WhatIfPreference) { Write-OpsLog 'DRY RUN: nothing was changed.' }
