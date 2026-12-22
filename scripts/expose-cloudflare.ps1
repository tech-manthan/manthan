<#
.SYNOPSIS
Manthan: expose the server through a named Cloudflare Tunnel on Windows (ADR-0014). The
PowerShell twin of scripts/expose-cloudflare.sh; unused by default.

.DESCRIPTION
DRY RUN BY DEFAULT. Without -YesExposePublicly it renders the cloudflared config to a temporary
file, validates it offline (`cloudflared tunnel ingress validate`) and prints what it would run.
With -YesExposePublicly it checks `cloudflared tunnel login` was done (cert.pem), creates the
tunnel if missing, routes -Hostname to it in DNS, writes the config (keeping a .bak of a changed
one) and runs the tunnel in the foreground unless -NoRun.

.EXAMPLE
scripts\expose-cloudflare.ps1 -Hostname llm.example.org -Port 8080
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$Hostname,
    [string]$Port,
    [string]$Bind,
    [string]$Config,
    [string]$Bin,
    [string]$Tunnel = 'manthan',
    [string]$CloudflaredDir = '',
    [string]$CfConfig = '',
    [switch]$NoRun,
    [switch]$YesExposePublicly
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'lib\ops.ps1')

if ($Port -and $Port -notmatch '^\d+$') { throw '-Port must be a number' }
if ($Hostname -notmatch '^([A-Za-z0-9]([A-Za-z0-9-]{0,61}[A-Za-z0-9])?\.)+[A-Za-z]{2,63}$') { throw "-Hostname '$Hostname' is not a DNS name" }
if ($Tunnel -notmatch '^[A-Za-z0-9][A-Za-z0-9_.-]{0,62}$') { throw "-Tunnel '$Tunnel' is not a valid name" }
if (-not $CloudflaredDir) {
    $CloudflaredDir = if ($env:CLOUDFLARED_DIR) { $env:CLOUDFLARED_DIR } else { Join-Path $HOME '.cloudflared' }
}
if (-not $CfConfig) { $CfConfig = Join-Path $CloudflaredDir 'manthan.yml' }

$cf = $env:CLOUDFLARED
if (-not $cf) {
    $cmd = Get-Command 'cloudflared' -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($cmd) { $cf = $cmd.Source }
}
$Config = Get-OpsConfigPath $Config
$resolved = Resolve-OpsBind $Port $Bind $Config (Get-OpsBin $Bin)
$service = Get-OpsTcpOrigin $resolved.Bind

$yaml = @"
# cloudflared config for Manthan, written by scripts/expose-cloudflare.ps1.
# Only $Hostname reaches the server; every other hostname gets 404.
tunnel: $Tunnel
ingress:
  - hostname: $Hostname
    service: "$service"
  - service: http_status:404
"@

$problems = @()
if (-not $cf) { $problems += 'cloudflared is not installed, or set $env:CLOUDFLARED' }
else { Write-OpsLog "cloudflared: $cf" }
if (-not (Test-Path -LiteralPath (Join-Path $CloudflaredDir 'cert.pem'))) {
    $problems += "no $CloudflaredDir\cert.pem: run 'cloudflared tunnel login' first (interactive, picks the domain)"
}
$tmp = Join-Path ([IO.Path]::GetTempPath()) ("manthan-cf-" + [guid]::NewGuid().ToString('N') + '.yml')
try {
    [IO.File]::WriteAllText($tmp, $yaml + "`n")
    if ($cf) {
        & $cf tunnel --config $tmp ingress validate *> $null
        if ($LASTEXITCODE -eq 0) { Write-OpsLog "rendered config passes 'cloudflared tunnel ingress validate'" }
        else { $problems += 'cloudflared rejects the rendered config' }
    }
} finally {
    Remove-Item -LiteralPath $tmp -ErrorAction SilentlyContinue
}
foreach ($p in $problems) { Write-Warning $p }

$publicUrl = "https://$Hostname"
$cfShown = if ($cf) { $cf } else { 'cloudflared' }
Write-OpsLog "server listens on: $($resolved.Bind) (from $($resolved.Source))"
Write-OpsLog "the tunnel would forward: $publicUrl -> $service"
Write-OpsLog "config file: $CfConfig"
Write-Host ''
Write-Host (($yaml -split "`n" | ForEach-Object { "    $_" }) -join "`n")
Write-Host ''
Write-OpsExposureChecklist
Write-Host ''
Write-Host "Then set in ${Config}:"
Write-Host ''
Write-Host '  [exposure]'
Write-Host '  provider = "cloudflare-tunnel"'
Write-Host "  public_url = `"$publicUrl`""
Write-Host ''

if (-not $YesExposePublicly) {
    Write-OpsLog 'DRY RUN: nothing was changed. To create and start the tunnel (public internet), re-run with -YesExposePublicly. It would run:'
    Write-Host "    $cfShown tunnel info $Tunnel"
    Write-Host '    (if that fails:)'
    Write-Host "    $cfShown tunnel create $Tunnel"
    Write-Host "    $cfShown tunnel route dns $Tunnel $Hostname"
    Write-Host "    write $CfConfig (the config above)"
    if (-not $NoRun) { Write-Host "    $cfShown tunnel --config $CfConfig run $Tunnel" }
    exit 0
}
if ($problems.Count -gt 0) { throw "$($problems.Count) check(s) failed; nothing was changed" }
& $cf tunnel info $Tunnel *> $null
if ($LASTEXITCODE -ne 0) {
    Write-OpsLog "creating tunnel $Tunnel"
    & $cf tunnel create $Tunnel
    if ($LASTEXITCODE -ne 0) { throw 'cloudflared tunnel create failed' }
}
Write-OpsLog "routing $Hostname to tunnel $Tunnel"
& $cf tunnel route dns $Tunnel $Hostname
if ($LASTEXITCODE -ne 0) { Write-Warning "DNS route failed; if a record for $Hostname exists, point it at the tunnel in the Cloudflare dashboard" }
New-Item -ItemType Directory -Force -Path (Split-Path -Parent $CfConfig) | Out-Null
if ((Test-Path -LiteralPath $CfConfig) -and ([IO.File]::ReadAllText($CfConfig) -ne ($yaml + "`n"))) {
    Copy-Item -LiteralPath $CfConfig -Destination "$CfConfig.bak" -Force
    Write-OpsLog "kept the old config as $CfConfig.bak"
}
[IO.File]::WriteAllText($CfConfig, $yaml + "`n")
& $cf tunnel --config $CfConfig ingress validate
if ($LASTEXITCODE -ne 0) { throw 'cloudflared rejects the written config' }
Write-OpsLog "public URL: $publicUrl"
if (-not $NoRun) {
    Write-OpsLog 'starting the tunnel in the foreground (Ctrl-C stops it)'
    & $cf tunnel --config $CfConfig run $Tunnel
    exit $LASTEXITCODE
}
Write-OpsLog "start it with: $cfShown tunnel --config $CfConfig run $Tunnel"
