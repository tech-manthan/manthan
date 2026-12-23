<#
.SYNOPSIS
Manthan: run manthan-server in the background on Windows, started at boot and restarted after it
exits with an error. See deploy/windows/README.md and docs/ops/windows.md.

.DESCRIPTION
Two modes:

-Mode Service (default): a Windows service (-ServiceName, default ManthanServer) that runs
`manthan-server service run` as LOCAL SERVICE (or SYSTEM with -Account System, a last resort),
started automatically at boot. manthan-server answers the Service Control Manager: Stop-Service,
and a system shutdown, drain streams and stop the llama-server sidecars before it exits. The log
is appended to -LogDir\manthan-server.log. Recovery actions restart it 10 s, 60 s and 5 min after
a failure (the count resets after a day).

-Mode Task: the Task Scheduler task \Manthan\-TaskName, whose action is a small PowerShell loop
(shown in full when you run this script) that starts `manthan-server serve` in -WorkDir with
output appended to the same log, and starts it again after a non-zero exit, waiting 10 s and
doubling up to 5 min. A clean exit (0) ends the task. Stopping the task kills the process (no
graceful stop).

-WorkDir and -LogDir get an explicit ACL with inheritance removed: SYSTEM and Administrators full
control, the service account Modify, nobody else. The installer refuses drive roots, anything
under C:\Users, UNC paths, and existing non-empty directories it did not create (it leaves a
.manthan-installer marker in the ones it takes). The service account gets Read on the config.
One mode at a time: switching needs uninstall.ps1 first.

Idempotent: re-running with the same options changes nothing; with new options it stops the
service or task, updates it and starts it again. -WhatIf (or -DryRun) prints what it would do and
changes nothing. Run elevated for a real install. Power settings are printed (read-only), never
changed.

.EXAMPLE
deploy\windows\install.ps1 -BinPath C:\Manthan\manthan-server.exe -WhatIf
#>
[CmdletBinding(SupportsShouldProcess = $true)]
param(
    [string]$BinPath = '',
    [string]$ConfigPath = '',
    [string]$WorkDir = '',
    [string]$LogDir = '',
    [ValidateSet('Service', 'Task')][string]$Mode = 'Service',
    [string]$ServiceName = 'ManthanServer',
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
if ($ServiceName -notmatch '^[A-Za-z0-9][A-Za-z0-9_.-]*$') { throw "-ServiceName '$ServiceName' may only use letters, digits and _ . -" }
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

$serviceAccount = if ($Account -eq 'System') { 'LocalSystem' } else { 'NT AUTHORITY\LocalService' }

function Get-InstalledTask {
    if (-not (Get-Command 'Get-ScheduledTask' -ErrorAction SilentlyContinue)) { return $null }
    return Get-ScheduledTask -TaskPath $taskPath -TaskName $TaskName -ErrorAction SilentlyContinue
}
function Get-InstalledService {
    if (-not (Get-Command 'Get-CimInstance' -ErrorAction SilentlyContinue)) { return $null }
    return Get-CimInstance -ClassName Win32_Service -Filter "Name='$ServiceName'" -ErrorAction SilentlyContinue
}

if ($Mode -eq 'Service') {
    if (Get-InstalledTask) { throw "the scheduled task $taskPath$TaskName exists: run deploy\windows\uninstall.ps1 first" }
    # The Service Control Manager splits this line itself (no shell): every path is quoted.
    $binaryLine = "`"$BinPath`" --config `"$ConfigPath`" service run --name $ServiceName --work-dir `"$WorkDir`" --log-file `"$log`""
    $existing = Get-InstalledService
    $same = $existing -and $existing.PathName -eq $binaryLine -and $existing.StartName -eq $serviceAccount -and $existing.StartMode -eq 'Auto'
    Write-OpsLog "service: $ServiceName, automatic start as $serviceAccount"
    Write-OpsLog "command: $binaryLine"
    Write-OpsLog "working directory: $WorkDir ($workState); log: $log ($logState directory)"
    Write-Host 'Power settings now (read-only; see docs/ops/windows.md):'
    if (Get-Command 'powercfg.exe' -ErrorAction SilentlyContinue) { Invoke-OpsNative 'powercfg.exe' @('/getactivescheme') }
    if ($same) {
        Write-OpsLog 'service is already up to date'
    } else {
        if ($problems.Count -gt 0 -and -not $WhatIfPreference) { throw "$($problems.Count) check(s) failed; nothing was changed" }
        Set-ServiceDirAcl $WorkDir $workState
        if ($LogDir -ne $WorkDir) { Set-ServiceDirAcl $LogDir $logState }
        if ($PSCmdlet.ShouldProcess($ConfigPath, "grant $userId Read")) {
            Invoke-OpsNative 'icacls.exe' @($ConfigPath, '/grant', "${sid}:R") | Out-Null
            if ($LASTEXITCODE -ne 0) { throw "icacls failed on $ConfigPath" }
        }
        $verb = if ($existing) { 'config' } else { 'create' }
        if ($existing -and $existing.State -eq 'Running' -and $PSCmdlet.ShouldProcess($ServiceName, 'stop the running service before changing it')) {
            Stop-Service -Name $ServiceName
        }
        if ($PSCmdlet.ShouldProcess($ServiceName, "sc.exe $verb (automatic start as $serviceAccount)")) {
            $scArgs = @($verb, $ServiceName, 'binPath=', $binaryLine, 'start=', 'auto', 'obj=', $serviceAccount)
            if (-not $existing) { $scArgs += @('DisplayName=', 'Manthan Server') }
            Invoke-OpsNative 'sc.exe' $scArgs | Out-Null
            if ($LASTEXITCODE -ne 0) { throw "sc.exe $verb $ServiceName failed (exit $LASTEXITCODE)" }
            Invoke-OpsNative 'sc.exe' @('description', $ServiceName, 'Manthan Server (manthan-server service run)') | Out-Null
            # Restart after a crash, and after a stop with a non-zero exit code (failureflag 1).
            Invoke-OpsNative 'sc.exe' @('failure', $ServiceName, 'reset=', '86400', 'actions=', 'restart/10000/restart/60000/restart/300000') | Out-Null
            if ($LASTEXITCODE -ne 0) { throw "sc.exe failure $ServiceName failed" }
            Invoke-OpsNative 'sc.exe' @('failureflag', $ServiceName, '1') | Out-Null
            if ($LASTEXITCODE -ne 0) { throw "sc.exe failureflag $ServiceName failed" }
            # The service's own environment: the log filter, as the task sets it.
            $key = "HKLM:\SYSTEM\CurrentControlSet\Services\$ServiceName"
            New-ItemProperty -Path $key -Name 'Environment' -PropertyType MultiString -Value @("RUST_LOG=$RustLog") -Force | Out-Null
            Write-OpsLog "registered service $ServiceName"
        }
    }
    if (-not $NoStart) {
        $running = $same -and $existing.State -eq 'Running'
        if (-not $running -and $PSCmdlet.ShouldProcess($ServiceName, 'start the service now')) {
            Start-Service -Name $ServiceName
            Write-OpsLog "started; status: Get-Service $ServiceName"
        }
    }
    if ($WhatIfPreference) { Write-OpsLog 'DRY RUN: nothing was changed.' }
    exit 0
}

if (Get-InstalledService) { throw "the service $ServiceName exists: run deploy\windows\uninstall.ps1 first" }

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

$existing = Get-InstalledTask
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
