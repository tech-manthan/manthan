<#
.SYNOPSIS
Manthan: expose the server through a named Cloudflare Tunnel on Windows (ADR-0014). The
PowerShell twin of scripts/expose-cloudflare.sh; unused by default.

.DESCRIPTION
DRY RUN BY DEFAULT. Without -ExposePublicly yes-expose-publicly (typed out in full) it renders
the cloudflared config to a temporary file, validates it offline
(`cloudflared tunnel ingress validate`) and prints what it would run.

With the phrase it checks cert.pem exists in -CloudflaredDir, creates the tunnel if missing
(credentials to <CloudflaredDir>\<Tunnel>.json, or fetched for an existing tunnel), routes
-Hostname to it in DNS, writes the config (keeping a .bak of a changed one) and runs the tunnel in
the foreground unless -NoRun. Every path is passed to cloudflared explicitly (--origincert,
--credentials-file, credentials-file: and origincert: in the config).

.EXAMPLE
scripts\expose-cloudflare.ps1 -Hostname llm.example.org -Config C:\ProgramData\Manthan\manthan.toml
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
    [string]$ExposePublicly = ''
)
$ErrorActionPreference = 'Stop'
. (Join-Path (Join-Path $PSScriptRoot 'lib') 'ops.ps1')

if ($ExposePublicly -and $ExposePublicly -cne $OpsExposePhrase) { throw "-ExposePublicly must be exactly '$OpsExposePhrase'" }
$yes = ($ExposePublicly -ceq $OpsExposePhrase)
if ($Hostname -notmatch '^([A-Za-z0-9]([A-Za-z0-9-]{0,61}[A-Za-z0-9])?\.)+[A-Za-z]{2,63}$') { throw "-Hostname '$Hostname' is not a DNS name" }
if ($Tunnel -notmatch '^[A-Za-z0-9][A-Za-z0-9_.-]{0,62}$') { throw "-Tunnel '$Tunnel' is not a valid name" }
if (-not $CloudflaredDir) { $CloudflaredDir = Join-Path $HOME '.cloudflared' }
if (-not $CfConfig) { $CfConfig = Join-Path $CloudflaredDir 'manthan.yml' }
$cert = Join-Path $CloudflaredDir 'cert.pem'
$creds = Join-Path $CloudflaredDir "$Tunnel.json"
foreach ($p in @($CloudflaredDir, $CfConfig)) {
    if (-not [IO.Path]::IsPathRooted($p)) { throw "path must be absolute: $p" }
    if ($p -notmatch '^[A-Za-z0-9._/\\:+@ -]+$') { throw "path '$p' has characters this script will not put in YAML" }
}

$cf = $env:CLOUDFLARED
if (-not $cf) {
    $cmd = Get-Command 'cloudflared' -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($cmd) { $cf = $cmd.Source }
}
$Config = Get-OpsConfigPath $Config
$resolved = Resolve-OpsBind $Port $Bind $Config (Get-OpsBin $Bin)
$service = Get-OpsTcpOrigin $resolved.Bind

# Single-quoted YAML scalars: backslashes in Windows paths stay literal.
$yaml = @"
# cloudflared config for Manthan, written by scripts/expose-cloudflare.ps1.
# Only $Hostname reaches the server; every other hostname gets 404.
tunnel: $Tunnel
credentials-file: '$creds'
origincert: '$cert'
ingress:
  - hostname: $Hostname
    service: "$service"
  - service: http_status:404
"@

$problems = @()
if (-not $cf) { $problems += 'cloudflared is not installed, or set $env:CLOUDFLARED' }
else { Write-OpsLog "cloudflared: $cf" }
if (-not (Test-Path -LiteralPath $cert)) {
    $problems += "no ${cert}: run 'cloudflared tunnel login' first (interactive, picks the domain) and move cert.pem there"
}
$tmp = Join-Path ([IO.Path]::GetTempPath()) ("manthan-cf-" + [guid]::NewGuid().ToString('N') + '.yml')
try {
    [IO.File]::WriteAllText($tmp, $yaml + "`n")
    if ($cf) {
        Invoke-OpsNative $cf @('tunnel', '--config', $tmp, 'ingress', 'validate') | Out-Null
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

if (-not $yes) {
    Write-OpsLog "DRY RUN: nothing was changed. To create and start the tunnel (public internet), re-run with -ExposePublicly $OpsExposePhrase. It would run:"
    Write-Host "    $cfShown tunnel --origincert $cert info $Tunnel"
    Write-Host '    (if the tunnel does not exist:)'
    Write-Host "    $cfShown tunnel --origincert $cert create --credentials-file $creds $Tunnel"
    Write-Host "    (if it exists but $creds does not:)"
    Write-Host "    $cfShown tunnel --origincert $cert token --cred-file $creds $Tunnel"
    Write-Host "    $cfShown tunnel --origincert $cert route dns $Tunnel $Hostname"
    Write-Host "    write $CfConfig (the config above)"
    if (-not $NoRun) { Write-Host "    $cfShown tunnel --config $CfConfig run $Tunnel" }
    exit 0
}
if ($problems.Count -gt 0) { throw "$($problems.Count) check(s) failed; nothing was changed" }
Invoke-OpsNative $cf @('tunnel', '--origincert', $cert, 'info', $Tunnel) | Out-Null
if ($LASTEXITCODE -ne 0) {
    Write-OpsLog "creating tunnel $Tunnel"
    & $cf tunnel --origincert $cert create --credentials-file $creds $Tunnel
    if ($LASTEXITCODE -ne 0) { throw 'cloudflared tunnel create failed' }
} elseif (-not (Test-Path -LiteralPath $creds)) {
    Write-OpsLog "fetching credentials for the existing tunnel $Tunnel"
    & $cf tunnel --origincert $cert token --cred-file $creds $Tunnel
    if ($LASTEXITCODE -ne 0) { throw 'cloudflared tunnel token failed' }
}
Write-OpsLog "routing $Hostname to tunnel $Tunnel"
& $cf tunnel --origincert $cert route dns $Tunnel $Hostname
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
