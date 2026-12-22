# Shared helpers for the Windows ops scripts (scripts/expose-*.ps1, deploy/windows/*.ps1).
# Dot-source it; do not run it. Works in Windows PowerShell 5.1 and PowerShell 7.
# Nothing here changes the system: these functions only read config and print.
#
# Where the server listens comes from, in this order (as in scripts/lib/ops.sh):
#   1. -Port N or -Bind ADDR
#   2. `manthan-server --config FILE config show`, when the binary is known
#   3. $env:MANTHAN_SERVER__BIND
#   4. `[server] bind = "..."` in the config file
# There is no built-in fallback port.

Set-StrictMode -Version 3.0

# A property of a parsed JSON object, or $null; safe under Set-StrictMode.
function Get-OpsProperty($Object, [string]$Name) {
    if ($null -eq $Object) { return $null }
    $prop = $Object.PSObject.Properties[$Name]
    if ($prop) { return $prop.Value }
    return $null
}

function Write-OpsLog([string]$Message) { Write-Host "==> $Message" }

function Get-OpsConfigPath([string]$Config) {
    if ($Config) { return $Config }
    if ($env:MANTHAN_CONFIG) { return $env:MANTHAN_CONFIG }
    return (Join-Path (Get-Location) 'manthan.toml')
}

function Get-OpsBin([string]$Bin) {
    if ($Bin) { return $Bin }
    if ($env:MANTHAN_BIN) { return $env:MANTHAN_BIN }
    $cmd = Get-Command 'manthan-server' -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($cmd) { return $cmd.Source }
    return ''
}

# `[server] bind` from a TOML file without a TOML parser. Empty if absent.
function Get-OpsTomlServerBind([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) { return '' }
    $inServer = $false
    foreach ($line in Get-Content -LiteralPath $Path) {
        if ($line -match '^\s*\[') {
            $inServer = (($line -replace '\s', '') -eq '[server]')
            continue
        }
        if ($inServer -and $line -match '^\s*bind\s*=\s*(["''])([^"'']*)\1') { return $Matches[2] }
    }
    return ''
}

# Returns @{ Bind; Source }. Throws when nothing gives an answer.
function Resolve-OpsBind([string]$Port, [string]$Bind, [string]$Config, [string]$Bin) {
    if ($Port -and $Bind) { throw 'give -Port or -Bind, not both' }
    if ($Port) { return @{ Bind = "127.0.0.1:$Port"; Source = '-Port' } }
    if ($Bind) { return @{ Bind = $Bind; Source = '-Bind' } }
    if ($Bin -and (Test-Path -LiteralPath $Bin -PathType Leaf)) {
        $shown = & $Bin --config $Config config show 2>$null
        if ($LASTEXITCODE -eq 0) {
            foreach ($line in $shown) {
                if ($line -match '^server\.bind = "(.*)"\s*#') {
                    return @{ Bind = $Matches[1]; Source = "$Bin config show ($Config)" }
                }
            }
        }
    }
    if ($env:MANTHAN_SERVER__BIND) { return @{ Bind = $env:MANTHAN_SERVER__BIND; Source = 'MANTHAN_SERVER__BIND' } }
    $fromFile = Get-OpsTomlServerBind $Config
    if ($fromFile) { return @{ Bind = $fromFile; Source = "$Config [server] bind" } }
    throw ("cannot tell where the server listens: no [server] bind in $Config and no manthan-server binary to ask. " +
        'Pass -Port N, -Bind ADDR, or -Bin PATH.')
}

# Returns the http origin for a loopback TCP bind. Refuses Unix sockets (the Windows tunnel
# clients cannot use them) and anything that is not loopback (ADR-0014).
function Get-OpsTcpOrigin([string]$Bind) {
    if ($Bind -like 'unix:*') {
        throw "server.bind '$Bind' is a Unix socket; on Windows bind to 127.0.0.1:<port> instead"
    }
    if ($Bind -match '^\[([0-9A-Fa-f:.]+)\]:(\d+)$' -or $Bind -match '^([^:]+):(\d+)$') {
        $hostPart = $Matches[1]; $portPart = [int]$Matches[2]
    } else {
        throw "server.bind '$Bind' is not host:port"
    }
    if ($portPart -lt 1 -or $portPart -gt 65535) { throw "port $portPart is out of range" }
    if (-not ($hostPart -like '127.*' -or $hostPart -eq 'localhost' -or $hostPart -eq '::1')) {
        throw "server.bind '$Bind' is not a loopback address; a tunnel must forward to 127.0.0.1 or ::1 (ADR-0014)"
    }
    if ($hostPart -like '*:*') { return "http://[${hostPart}]:$portPart" }
    return "http://${hostPart}:$portPart"
}

function Write-OpsExposureChecklist {
    Write-Host @'
Before exposing the server, confirm (ARCHITECTURE-PLAN 9.4, ADR-0014):
  - `manthan-server doctor` passes with the new public_url in the config
  - sign-up mode is invite_only (or closed) and the first admin exists
  - API keys are required, per-key limits are low, max_tokens and body size are capped
  - the server binds to loopback, never 0.0.0.0

Note (docs/specs/config.md, R4-5): with a tunnel provider and a TCP bind the server only trusts the
forwarded client IP when x-manthan-proxy-secret is sent, which neither tunnel client adds.
'@
}
