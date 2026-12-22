<#
.SYNOPSIS
Manthan: run manthan-server in the background on Windows, started at boot and restarted after it
exits with an error. See deploy/windows/README.md and docs/ops/windows.md.

.DESCRIPTION
Uses a Task Scheduler task (built into Windows, nothing to download), because manthan-server is a
console program: a Windows service registered with sc.exe/New-Service must answer the Service
Control Manager, which manthan-server does not do yet (docs/phases/requests.md row 78), so the SCM
would stop it after about 30 seconds.

The task runs at startup as LOCAL SERVICE (or SYSTEM with -Account System, a last resort), without
a logged-in user. Its action is a small PowerShell loop (shown in full when you run this script)
that starts manthan-server in -WorkDir with output appended to -LogDir\manthan-server.log, and
starts it again after a non-zero exit, waiting 10 s and doubling up to 5 min. A clean exit (0)
ends the task.

-WorkDir and -LogDir get an explicit ACL with inheritance removed: SYSTEM and Administrators full
control, the service account Modify, nobody else. The installer refuses drive roots, anything
under C:\Users, UNC paths, and existing non-empty directories it did not create (it leaves a
.manthan-installer marker in the ones it takes). The service account gets Read on the config.

Idempotent: re-running with the same options changes nothing; with new options it stops the task,
replaces it and starts it again. -WhatIf (or -DryRun) prints what it would do and changes nothing.
Run elevated for a real install. Power settings are printed (read-only), never changed.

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
. (Join-Path (Join-Path (Join-Path (Join-Path $PSScriptRoot '..') '..') 'scripts') (Join-Path 'lib' 'ops.ps1'))
if ($DryRun) { $WhatIfPreference = $true }

$taskPath = '\Manthan\'
$marker = '.manthan-installer'
$definitionVersion = 2   # bump when the task's shape changes, so old tasks are replaced

$programData = if ($env:ProgramData) { $env:ProgramData } else { 'C:\ProgramData' }
if (-not $WorkDir) { $WorkDir = Join-Path $programData 'Manthan' }
if (-not $ConfigPath) { $ConfigPath = Join-Path $WorkDir 'manthan.toml' }
if (-not $LogDir) { $LogDir = Join-Path $WorkDir 'logs' }
$BinPath = Get-OpsBin $BinPath
if (-not $BinPath) { throw 'manthan-server.exe not found: pass -BinPath or set $env:MANTHAN_BIN' }
if ($TaskName -notmatch '^[A-Za-z0-9][A-Za-z0-9_.-]*$') { throw "-TaskName '$TaskName' may only use letters, digits and _ . -" }
if ($RustLog -notmatch '^[A-Za-z0-9_=,:.-]+$') { throw "-RustLog '$RustLog' has unsupported characters" }
if ($Account -eq 'System') {
    Write-Warning '-Account System runs the server with full control of this machine. Use it only if the GPU is not usable as LOCAL SERVICE.'
}

# The paths end up in a PowerShell literal and a cmd.exe line: refuse what either would interpret.
function Get-CheckedPath([string]$Path, [string]$Name) {
    if (-not [IO.Path]::IsPathRooted($Path)) { throw "$Name must be absolute: $Path" }
    if ($Path -match '[%"^''`\r\n]') { throw "$Name has a character the task line would interpret (% "" ^ ' backtick): $Path" }
    if (($Path -split '[\\/]') -contains '..') { throw "$Name must not contain '..': $Path" }
    if ($Path -match '^(\\\\|//)') { throw "$Name must be a local path, not UNC: $Path" }
    return [IO.Path]::GetFullPath($Path).TrimEnd('\')
}
$BinPath = Get-CheckedPath $BinPath '-BinPath'
$ConfigPath = Get-CheckedPath $ConfigPath '-ConfigPath'
$WorkDir = Get-CheckedPath $WorkDir '-WorkDir'
$LogDir = Get-CheckedPath $LogDir '-LogDir'
foreach ($d in @($WorkDir, $LogDir)) {
    if ($d -match '^[A-Za-z]:$') { throw "refusing a drive root as a service directory: $d\" }
    if ($d -match '^[A-Za-z]:\\Users(\\|$)') { throw "refusing a directory under C:\Users (user profiles): $d" }
}

# 'new' = will be created; 'ours' = has our marker or is empty; refuses anything else.
function Get-DirState([string]$Dir) {
    if (-not (Test-Path -LiteralPath $Dir)) { return 'new' }
    if (-not (Test-Path -LiteralPath $Dir -PathType Container)) { throw "$Dir exists and is not a directory" }
    if (Test-Path -LiteralPath (Join-Path $Dir $marker)) { return 'ours' }
    $entries = @(Get-ChildItem -LiteralPath $Dir -Force -ErrorAction Stop)
    if ($entries.Count -eq 0) { return 'ours' }
    throw "$Dir already exists, is not empty and was not created by this installer; pick another directory"
}
$workState = Get-DirState $WorkDir
$logState = Get-DirState $LogDir

$problems = @()
if (-not (Test-Path -LiteralPath $BinPath -PathType Leaf)) { $problems += "$BinPath does not exist (cargo build --release -p manthan-server)" }
if (-not (Test-Path -LiteralPath $ConfigPath -PathType Leaf)) { $problems += "$ConfigPath does not exist (start from docs/ops/hosting.md)" }
foreach ($p in $problems) { Write-Warning $p }

$log = Join-Path $LogDir 'manthan-server.log'
$userId = if ($Account -eq 'System') { 'NT AUTHORITY\SYSTEM' } else { 'NT AUTHORITY\LOCAL SERVICE' }
$sid = if ($Account -eq 'System') { '*S-1-5-18' } else { '*S-1-5-19' }

# The task's action. cmd.exe does the output redirection (Windows PowerShell 5.1 would wrap
# every stderr line in an error record); it reads the paths from environment variables so no
# path is ever re-quoted. The MSRV_* names stay clear of MANTHAN_*, which the config loader reads.
$loop = @"
`$ErrorActionPreference = 'Continue'
`$env:RUST_LOG = '$RustLog'
`$env:MSRV_BIN = '$BinPath'
`$env:MSRV_CONFIG = '$ConfigPath'
`$env:MSRV_LOG = '$log'
`$delay = 10
while (`$true) {
    `$started = Get-Date
    & cmd.exe --% /d /s /c ""%MSRV_BIN%" --config "%MSRV_CONFIG%" serve >>"%MSRV_LOG%" 2>&1"
    `$code = `$LASTEXITCODE
    if (`$code -eq 0) { exit 0 }
    Add-Content -LiteralPath `$env:MSRV_LOG -Value ((Get-Date -Format o) + " manthan-server exited with code `$code; starting again in `$delay s")
    Start-Sleep -Seconds `$delay
    if (((Get-Date) - `$started).TotalMinutes -ge 10) { `$delay = 10 } else { `$delay = [Math]::Min(`$delay * 2, 300) }
}
"@
$encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($loop))
$arguments = "-NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand $encoded"

# Everything the task is made of, hashed into its description: a re-run compares this, so a
# change to the action, account, trigger or settings below replaces the task.
$definition = "v$definitionVersion|$arguments|$WorkDir|$userId|AtStartup|NoTimeLimit|Batteries|IgnoreNew|Restart3x1m"
$sha = [Security.Cryptography.SHA256]::Create()
$hash = -join ($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes($definition)) | ForEach-Object { $_.ToString('x2') })
$description = "Manthan Server (manthan-server serve) [definition $($hash.Substring(0, 16))]"

Write-OpsLog "task: $taskPath$TaskName, at startup as $userId"
Write-OpsLog "working directory: $WorkDir ($workState); log: $log ($logState directory)"
Write-OpsLog 'the task runs powershell.exe -EncodedCommand with this loop:'
Write-Host (($loop -split "`n" | ForEach-Object { "    $_" }) -join "`n")
Write-Host 'Power settings now (read-only; see docs/ops/windows.md):'
if (Get-Command 'powercfg.exe' -ErrorAction SilentlyContinue) { Invoke-OpsNative 'powercfg.exe' @('/getactivescheme') }

function Set-ServiceDirAcl([string]$Dir, [string]$State) {
    if (-not $PSCmdlet.ShouldProcess($Dir, "create if missing, mark, and set the ACL (SYSTEM and Administrators full, $userId Modify, inheritance removed)")) { return }
    if ($State -eq 'new') { New-Item -ItemType Directory -Force -Path $Dir | Out-Null }
    $markerPath = Join-Path $Dir $marker
    if (-not (Test-Path -LiteralPath $markerPath)) { Set-Content -LiteralPath $markerPath -Value 'created or taken over by deploy/windows/install.ps1' }
    $grants = @('*S-1-5-18:(OI)(CI)F', '*S-1-5-32-544:(OI)(CI)F')
    if ($sid -ne '*S-1-5-18') { $grants += "${sid}:(OI)(CI)M" }
    Invoke-OpsNative 'icacls.exe' (@($Dir, '/inheritance:r', '/grant:r') + $grants) | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "icacls failed on $Dir" }
}

$existing = $null
if (Get-Command 'Get-ScheduledTask' -ErrorAction SilentlyContinue) {
    $existing = Get-ScheduledTask -TaskPath $taskPath -TaskName $TaskName -ErrorAction SilentlyContinue
}
$same = $false
if ($existing) {
    $triggers = @($existing.Triggers)
    $same = ($existing.Description -eq $description -and $triggers.Count -eq 1 -and
        $triggers[0].CimClass.CimClassName -eq 'MSFT_TaskBootTrigger' -and
        $existing.Principal.UserId -match [regex]::Escape(($userId -split '\\')[-1]))
}

if ($same) {
    Write-OpsLog 'task is already up to date'
} else {
    if ($problems.Count -gt 0 -and -not $WhatIfPreference) { throw "$($problems.Count) check(s) failed; nothing was changed" }
    Set-ServiceDirAcl $WorkDir $workState
    if ($LogDir -ne $WorkDir) { Set-ServiceDirAcl $LogDir $logState }
    if ($PSCmdlet.ShouldProcess($ConfigPath, "grant $userId Read")) {
        Invoke-OpsNative 'icacls.exe' @($ConfigPath, '/grant', "${sid}:R") | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "icacls failed on $ConfigPath" }
    }
    if ($existing -and $existing.State -eq 'Running' -and $PSCmdlet.ShouldProcess("$taskPath$TaskName", 'stop the running task before replacing it')) {
        Stop-ScheduledTask -TaskPath $taskPath -TaskName $TaskName
    }
    if ($PSCmdlet.ShouldProcess("$taskPath$TaskName", 'register the scheduled task (replacing an older one)')) {
        $action = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument $arguments -WorkingDirectory $WorkDir
        $trigger = New-ScheduledTaskTrigger -AtStartup
        $principal = New-ScheduledTaskPrincipal -UserId $userId -LogonType ServiceAccount -RunLevel Limited
        # RestartCount covers the task failing to launch; the loop above covers the server exiting.
        $settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -StartWhenAvailable `
            -ExecutionTimeLimit ([TimeSpan]::Zero) -RestartCount 3 -RestartInterval (New-TimeSpan -Minutes 1) `
            -MultipleInstances IgnoreNew
        Register-ScheduledTask -TaskPath $taskPath -TaskName $TaskName -Action $action -Trigger $trigger `
            -Principal $principal -Settings $settings -Description $description -Force | Out-Null
        Write-OpsLog "registered $taskPath$TaskName"
    }
}
if (-not $NoStart) {
    $running = $same -and $existing.State -eq 'Running'
    if (-not $running -and $PSCmdlet.ShouldProcess("$taskPath$TaskName", 'start the task now')) {
        Start-ScheduledTask -TaskPath $taskPath -TaskName $TaskName
        Write-OpsLog "started; status: Get-ScheduledTask -TaskPath '$taskPath' -TaskName '$TaskName'"
    }
}
if ($WhatIfPreference) { Write-OpsLog 'DRY RUN: nothing was changed.' }
