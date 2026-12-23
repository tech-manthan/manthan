<#
.SYNOPSIS
Manthan: remove the service or scheduled task installed by deploy/windows/install.ps1.

.DESCRIPTION
Idempotent. Removes whichever of the two is installed:
- the service -ServiceName: Stop-Service (manthan-server drains streams and stops its sidecars),
  then sc.exe delete;
- the task \Manthan\-TaskName: stops and unregisters it, then stops a manthan-server process left
  running from the task's binary.
Then warns about any llama-server still running. The working directory (data, logs, ACLs) and the
config are kept. -WhatIf (or -DryRun) prints what it would do and changes nothing. Run elevated.
#>
[CmdletBinding(SupportsShouldProcess = $true)]
param(
    [string]$ServiceName = 'ManthanServer',
    [string]$TaskName = 'ManthanServer',
    [switch]$DryRun
)
$ErrorActionPreference = 'Stop'
. (Join-Path (Join-Path (Join-Path (Join-Path $PSScriptRoot '..') '..') 'scripts') (Join-Path 'lib' 'ops.ps1'))
if ($DryRun) { $WhatIfPreference = $true }

$removed = $false
$service = $null
if (Get-Command 'Get-CimInstance' -ErrorAction SilentlyContinue) {
    $service = Get-CimInstance -ClassName Win32_Service -Filter "Name='$ServiceName'" -ErrorAction SilentlyContinue
}
if ($service) {
    if ($PSCmdlet.ShouldProcess($ServiceName, 'stop (graceful) and delete the service')) {
        if ($service.State -ne 'Stopped') { Stop-Service -Name $ServiceName }
        Invoke-OpsNative 'sc.exe' @('delete', $ServiceName) | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "sc.exe delete $ServiceName failed (exit $LASTEXITCODE)" }
        Write-OpsLog "removed the service $ServiceName"
    }
    $removed = $true
}

$task = $null
if (Get-Command 'Get-ScheduledTask' -ErrorAction SilentlyContinue) {
    $task = Get-ScheduledTask -TaskPath '\Manthan\' -TaskName $TaskName -ErrorAction SilentlyContinue
}
if ($task) {
    $workDir = ($task.Actions | Select-Object -First 1).WorkingDirectory
    $binDir = ''
    $encoded = [regex]::Match(($task.Actions | Select-Object -First 1).Arguments, '-EncodedCommand (\S+)').Groups[1].Value
    if ($encoded) {
        $loop = [Text.Encoding]::Unicode.GetString([Convert]::FromBase64String($encoded))
        $m = [regex]::Match($loop, "MSRV_BIN = '([^']+)'")
        if ($m.Success) { $binDir = Split-Path -Parent $m.Groups[1].Value }
    }
    if ($PSCmdlet.ShouldProcess("\Manthan\$TaskName", 'stop and unregister the task')) {
        if ($task.State -eq 'Running') { Stop-ScheduledTask -TaskPath '\Manthan\' -TaskName $TaskName }
        Unregister-ScheduledTask -TaskPath '\Manthan\' -TaskName $TaskName -Confirm:$false
        # Stopping the task ends its PowerShell loop; make sure the server it started is gone too.
        if ($binDir) {
            Get-Process -Name 'manthan-server' -ErrorAction SilentlyContinue |
                Where-Object { $_.Path -and (Split-Path -Parent $_.Path) -eq $binDir } |
                Stop-Process -Force
        }
        Write-OpsLog "removed \Manthan\$TaskName. Kept: $workDir (data, logs) and the config."
    }
    $removed = $true
}

if (-not $removed) {
    Write-OpsLog "neither the service $ServiceName nor \Manthan\$TaskName is installed; nothing to do"
    exit 0
}
if (-not $WhatIfPreference) {
    $left = @(Get-Process -Name 'llama-server' -ErrorAction SilentlyContinue)
    if ($left.Count -gt 0) { Write-Warning "llama-server is still running (PID $($left.Id -join ', ')); stop it with Stop-Process if it was the server's" }
}
if ($WhatIfPreference) { Write-OpsLog 'DRY RUN: nothing was changed.' }
