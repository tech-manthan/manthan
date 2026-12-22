<#
.SYNOPSIS
Manthan: expose the server through Tailscale Funnel on Windows (ADR-0014). The PowerShell twin of
scripts/expose-tailscale.sh.

.DESCRIPTION
DRY RUN BY DEFAULT. Without -ExposePublicly yes-expose-publicly (typed out in full) it only
checks and prints what it would run.
Enabling Funnel makes the server reachable by anyone on the internet: do it only after the
checklist it prints, and only with the owner's approval. -Off turns Funnel off (dry run unless
-Apply). Windows binds must be loopback TCP (no Unix sockets).

.EXAMPLE
scripts\expose-tailscale.ps1 -Config C:\ProgramData\Manthan\manthan.toml
.EXAMPLE
scripts\expose-tailscale.ps1 -Config C:\ProgramData\Manthan\manthan.toml -ExposePublicly yes-expose-publicly
#>
[CmdletBinding()]
param(
    [string]$Port,
    [string]$Bind,
    [string]$Config,
    [string]$Bin,
    [string]$HttpsPort = '',
    [string]$ExposePublicly = '',
    [switch]$Off,
    [switch]$Apply,
    [switch]$Status
)
$ErrorActionPreference = 'Stop'
. (Join-Path (Join-Path $PSScriptRoot 'lib') 'ops.ps1')

if ($Port -and $Port -notmatch '^\d+$') { throw '-Port must be a number' }
if ($HttpsPort -and @('443', '8443', '10000') -notcontains $HttpsPort) { throw "-HttpsPort must be 443, 8443 or 10000 (Funnel's allowed ports)" }
if ($ExposePublicly -and $ExposePublicly -cne $OpsExposePhrase) { throw "-ExposePublicly must be exactly '$OpsExposePhrase'" }
$yes = ($ExposePublicly -ceq $OpsExposePhrase)
if ($yes -and ($Off -or $Status)) { throw '-ExposePublicly only goes with enabling' }
if ($Apply -and -not $Off) { throw "-Apply only goes with -Off; enabling needs -ExposePublicly $OpsExposePhrase" }

$ts = $env:TAILSCALE
if (-not $ts) {
    $cmd = Get-Command 'tailscale' -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($cmd) { $ts = $cmd.Source }
    elseif ($env:ProgramFiles -and (Test-Path (Join-Path $env:ProgramFiles 'Tailscale\tailscale.exe'))) {
        $ts = Join-Path $env:ProgramFiles 'Tailscale\tailscale.exe'
    }
}
if ($Status) {
    if (-not $ts) { throw 'tailscale is not installed' }
    & $ts funnel status
    exit $LASTEXITCODE
}

$Config = Get-OpsConfigPath $Config
$resolved = Resolve-OpsBind $Port $Bind $Config (Get-OpsBin $Bin)
$target = Get-OpsTcpOrigin $resolved.Bind

$problems = @()
$dnsName = ''
if (-not $ts) {
    $problems += 'tailscale is not installed (https://tailscale.com/download), or set $env:TAILSCALE'
} else {
    Write-OpsLog "tailscale: $ts"
    $json = Invoke-OpsNative $ts @('status', '--json')
    if ($LASTEXITCODE -ne 0) {
        $problems += "'tailscale status' failed; is Tailscale running and are you logged in?"
    } else {
        $st = ($json -join "`n") | ConvertFrom-Json
        $state = Get-OpsProperty $st 'BackendState'
        if ($state -ne 'Running') { $problems += "tailscale is not logged in (state: $state); run 'tailscale up'" }
        $dnsName = ([string](Get-OpsProperty (Get-OpsProperty $st 'Self') 'DNSName')).TrimEnd('.')
        if (-not $dnsName) { $problems += 'no MagicDNS name for this machine; enable MagicDNS and HTTPS certificates in the tailnet' }
    }
}
foreach ($p in $problems) { Write-Warning $p }

$hostName = if ($dnsName) { $dnsName } else { '<machine>.<tailnet>.ts.net' }
$publicUrl = "https://$hostName"
if ($HttpsPort -and $HttpsPort -ne '443') { $publicUrl = "${publicUrl}:$HttpsPort" }
$tsArgs = @('funnel', '--bg')
if ($HttpsPort) { $tsArgs += "--https=$HttpsPort" }
$tsArgs += $target
$tsShown = if ($ts) { $ts } else { 'tailscale' }

Write-OpsLog "server listens on: $($resolved.Bind) (from $($resolved.Source))"
Write-OpsLog "Funnel would forward: $publicUrl -> $target"

if ($Off) {
    $offArgs = $tsArgs + 'off'
    if (-not $Apply) {
        Write-OpsLog 'dry run; to turn Funnel off, re-run with -Off -Apply, which runs:'
        Write-Host "    $tsShown $($offArgs -join ' ')"
        exit 0
    }
    if (-not $ts) { throw 'tailscale is not installed' }
    & $ts @offArgs
    exit $LASTEXITCODE
}

Write-OpsExposureChecklist
Write-Host ''
Write-Host "Then set in ${Config}:"
Write-Host ''
Write-Host '  [exposure]'
Write-Host '  provider = "tailscale-funnel"'
Write-Host "  public_url = `"$publicUrl`""
Write-Host ''

if (-not $yes) {
    Write-OpsLog 'DRY RUN: nothing was changed. To enable Funnel (public internet), re-run with -ExposePublicly yes-expose-publicly. It would run:'
    Write-Host "    $tsShown $($tsArgs -join ' ')"
    exit 0
}
if ($problems.Count -gt 0) { throw "$($problems.Count) check(s) failed; nothing was changed" }
Write-OpsLog 'enabling Tailscale Funnel'
& $ts @tsArgs
if ($LASTEXITCODE -ne 0) { throw "tailscale funnel failed ($LASTEXITCODE)" }
Write-OpsLog "public URL: $publicUrl"
