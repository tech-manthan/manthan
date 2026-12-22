# Shared helpers for the Windows ops scripts (scripts/expose-*.ps1, deploy/windows/*.ps1).
# Dot-source it; do not run it. Works in Windows PowerShell 5.1 and PowerShell 7.
# Nothing here changes the system: these functions only read config and print.
#
# Where the server listens (as in scripts/lib/ops.sh):
#   -Config FILE [-Bin PATH]   `manthan-server --config FILE config show` when the binary is known,
#                              else $env:MANTHAN_SERVER__BIND, else `[server] bind` in the file
#   -Bind ADDR | -Port N       name it; must match the configuration when that is readable
# There is no built-in fallback port.

Set-StrictMode -Version 3.0

# The phrase the exposure scripts require, typed out in full: a switch would also bind to any
# unambiguous prefix (-Y, -Yes), which is too easy to pass by accident.
$OpsExposePhrase = 'yes-expose-publicly'

# A property of a parsed JSON object, or $null; safe under Set-StrictMode.
function Get-OpsProperty($Object, [string]$Name) {
    if ($null -eq $Object) { return $null }
    $prop = $Object.PSObject.Properties[$Name]
    if ($prop) { return $prop.Value }
    return $null
}

function Write-OpsLog([string]$Message) { Write-Host "==> $Message" }

# Runs a native program and returns its stdout lines; stderr goes to $StderrFile (or is dropped).
# Windows PowerShell 5.1 turns native stderr into error records, which $ErrorActionPreference =
# 'Stop' makes terminating; this keeps stderr out of the error stream. Check $LASTEXITCODE after.
function Invoke-OpsNative([string]$Exe, [string[]]$Arguments, [string]$StderrFile = '') {
    $old = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        if ($StderrFile) { & $Exe @Arguments 2> $StderrFile } else { & $Exe @Arguments 2> $null }
    } finally {
        $ErrorActionPreference = $old
    }
}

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

# What the configuration says about server.bind: @{ Bind; Source }, Bind empty when unknown.
# When the binary is there, `config show` is authoritative and any failure is an error.
function Get-OpsConfiguredBind([string]$Config, [string]$Bin) {
    if ($Bin -and (Test-Path -LiteralPath $Bin -PathType Leaf)) {
        $err = [IO.Path]::GetTempFileName()
        try {
            $shown = Invoke-OpsNative $Bin @('--config', $Config, 'config', 'show') $err
            if ($LASTEXITCODE -ne 0) {
                throw "'$Bin --config $Config config show' failed: $((Get-Content -LiteralPath $err -TotalCount 5) -join ' ')"
            }
        } finally {
            Remove-Item -LiteralPath $err -ErrorAction SilentlyContinue
        }
        # Format (1.F, crates/manthan-server/src/commands.rs): `server.bind = "<value>"  # <source>`.
        foreach ($line in @($shown)) {
            if ($line -match '^server\.bind = "([^"\\]*)"  # ') { return @{ Bind = $Matches[1]; Source = "$Bin config show ($Config)" } }
        }
        throw "'$Bin config show' printed no server.bind line in the expected form (server.bind = `"...`"  # source)"
    }
    if ($env:MANTHAN_SERVER__BIND) { return @{ Bind = $env:MANTHAN_SERVER__BIND; Source = 'MANTHAN_SERVER__BIND' } }
    $fromFile = Get-OpsTomlServerBind $Config
    if ($fromFile) { return @{ Bind = $fromFile; Source = "$Config [server] bind" } }
    return @{ Bind = ''; Source = '' }
}

# Returns @{ Bind; Source }. Throws when nothing gives an answer or -Port/-Bind disagree with
# the configuration (a tunnel to a port the server does not own would expose whatever is there).
function Resolve-OpsBind([string]$Port, [string]$Bind, [string]$Config, [string]$Bin) {
    if ($Port -and $Bind) { throw 'give -Port or -Bind, not both' }
    if ($Port -and $Port -notmatch '^\d{1,5}$') { throw '-Port must be a number' }
    $cfg = Get-OpsConfiguredBind $Config $Bin
    if (-not $Port -and -not $Bind) {
        if (-not $cfg.Bind) {
            throw ("cannot tell where the server listens: no [server] bind in $Config and no manthan-server binary to ask. " +
                'Pass -Bind ADDR (or -Port N), or -Bin PATH.')
        }
        return $cfg
    }
    $how = if ($Port) { '-Port' } else { '-Bind' }
    $explicit = if ($Port) { "127.0.0.1:$Port" } else { $Bind }
    if (-not $cfg.Bind) {
        Write-Warning "$how could not be checked against the configuration (no binary, env or [server] bind in $Config)"
    } elseif ($Port) {
        if ($cfg.Bind -like 'unix:*' -or $cfg.Bind -notmatch (':' + $Port + '$')) {
            throw "-Port $Port does not match server.bind '$($cfg.Bind)' (from $($cfg.Source))"
        }
        $explicit = $cfg.Bind
    } elseif ($Bind -cne $cfg.Bind) {
        throw "-Bind '$Bind' does not match server.bind '$($cfg.Bind)' (from $($cfg.Source))"
    }
    return @{ Bind = $explicit; Source = $how }
}

# Returns the http origin for a loopback TCP bind. Accepts only 127.D.D.D, [::1] or localhost
# with a port 1-65535 (ADR-0014). Refuses Unix sockets: the Windows tunnel clients cannot use them.
function Get-OpsTcpOrigin([string]$Bind) {
    if ($Bind -like 'unix:*') {
        throw "server.bind '$Bind' is a Unix socket; on Windows bind to 127.0.0.1:<port> instead"
    }
    if ($Bind -cmatch '^127\.(\d{1,3})\.(\d{1,3})\.(\d{1,3}):(\d{1,5})$') {
        foreach ($o in @($Matches[1], $Matches[2], $Matches[3])) {
            if ([int]$o -gt 255) { throw "server.bind '$Bind' is not an IPv4 address" }
        }
        $hostPart = '127.{0}.{1}.{2}' -f [int]$Matches[1], [int]$Matches[2], [int]$Matches[3]
        $portPart = [int]$Matches[4]
    } elseif ($Bind -cmatch '^(\[::1\]|localhost):(\d{1,5})$') {
        $hostPart = $Matches[1]; $portPart = [int]$Matches[2]
    } else {
        throw "server.bind '$Bind' is not a loopback address (127.x.x.x, [::1], localhost) with a port (ADR-0014)"
    }
    if ($portPart -lt 1 -or $portPart -gt 65535) { throw "port $portPart is out of range" }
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
