<#
.SYNOPSIS
Manthan: remove the scheduled task installed by deploy/windows/install.ps1.

.DESCRIPTION
Idempotent. Stops and unregisters the task, then stops a manthan-server process left running
from the task's binary and warns about any llama-server still running. The working directory (data, logs, ACLs) and the config are
kept. -WhatIf (or -DryRun) prints what it would do and changes nothing. Run elevated.
#>
[CmdletBinding(SupportsShouldProcess = $true)]
param(
    [string]$TaskName = 'ManthanServer',
    [switch]$DryRun
)
$ErrorActionPreference = 'Stop'
. (Join-Path (Join-Path (Join-Path (Join-Path $PSScriptRoot '..') '..') 'scripts') (Join-Path 'lib' 'ops.ps1'))
if ($DryRun) { $WhatIfPreference = $true }

$task = Get-ScheduledTask -TaskPath '\Manthan\' -TaskName $TaskName -ErrorAction SilentlyContinue
if (-not $task) {
    Write-OpsLog "\Manthan\$TaskName is not installed; nothing to do"
    exit 0
}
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
    $left = @(Get-Process -Name 'llama-server' -ErrorAction SilentlyContinue)
    if ($left.Count -gt 0) { Write-Warning "llama-server is still running (PID $($left.Id -join ', ')); stop it with Stop-Process if it was the server's" }
    Write-OpsLog "removed \Manthan\$TaskName. Kept: $workDir (data, logs) and the config."
}
if ($WhatIfPreference) { Write-OpsLog 'DRY RUN: nothing was changed.' }
