<#
.SYNOPSIS
Manthan: remove the scheduled task installed by deploy/windows/install.ps1.

.DESCRIPTION
Idempotent. Stops and unregisters the task. The working directory (data, logs) and the config are
kept. -WhatIf (or -DryRun) prints what it would do and changes nothing. Run elevated.
#>
[CmdletBinding(SupportsShouldProcess = $true)]
param(
    [string]$TaskName = 'ManthanServer',
    [switch]$DryRun
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '..\..\scripts\lib\ops.ps1')
if ($DryRun) { $WhatIfPreference = $true }

$task = Get-ScheduledTask -TaskPath '\Manthan\' -TaskName $TaskName -ErrorAction SilentlyContinue
if (-not $task) {
    Write-OpsLog "\Manthan\$TaskName is not installed; nothing to do"
    exit 0
}
$workDir = ($task.Actions | Select-Object -First 1).WorkingDirectory
if ($PSCmdlet.ShouldProcess("\Manthan\$TaskName", 'stop and unregister the task')) {
    if ($task.State -eq 'Running') { Stop-ScheduledTask -TaskPath '\Manthan\' -TaskName $TaskName }
    Unregister-ScheduledTask -TaskPath '\Manthan\' -TaskName $TaskName -Confirm:$false
    Write-OpsLog "removed \Manthan\$TaskName. Kept: $workDir (data, logs) and the config."
}
if ($WhatIfPreference) { Write-OpsLog 'DRY RUN: nothing was changed.' }
