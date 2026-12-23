<#
.SYNOPSIS
Windows half of scripts/test-tooling.sh (request 79): checks the PowerShell scripts on a real
Windows machine, under both Windows PowerShell 5.1 and PowerShell 7. Changes nothing.

.DESCRIPTION
- every .ps1 is ASCII and parses;
- deploy/windows/install.ps1 -WhatIf (service and task mode) and uninstall.ps1 -WhatIf run to
  the end, print the service command line, and register nothing.
Run from the repository root: pwsh -File scripts/test-tooling.ps1
#>
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')

function Fail([string]$Message) { Write-Host "FAIL: $Message"; exit 1 }

$scripts = @(Get-ChildItem -Recurse -Filter '*.ps1' -Path 'scripts', 'deploy' | ForEach-Object { $_.FullName })
foreach ($f in $scripts) {
    $bytes = [IO.File]::ReadAllBytes($f)
    if (@($bytes | Where-Object { $_ -gt 126 -or ($_ -lt 32 -and $_ -notin 9, 10, 13) }).Count -gt 0) {
        Fail "$f is not ASCII (Windows PowerShell 5.1 reads BOM-less files as ANSI)"
    }
    $errors = $null
    [void][System.Management.Automation.Language.Parser]::ParseFile($f, [ref]$null, [ref]$errors)
    if ($errors) { Fail "$f does not parse: $($errors -join '; ')" }
}

# A work directory that does not exist (outside C:\Users, which the installer refuses).
$work = Join-Path $env:SystemDrive ("manthan-tooling-" + [guid]::NewGuid().ToString('N').Substring(0, 8))
$name = 'ManthanToolingCheck'
$shells = @('powershell.exe', 'pwsh.exe') | Where-Object { Get-Command $_ -ErrorAction SilentlyContinue }
foreach ($shell in $shells) {
    foreach ($mode in 'Service', 'Task') {
        $out = & $shell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File deploy\windows\install.ps1 `
            -Mode $mode -ServiceName $name -TaskName $name -WorkDir $work -BinPath "$work\manthan-server.exe" -WhatIf *>&1 | Out-String
        if ($LASTEXITCODE -ne 0) { Fail "$shell install.ps1 -Mode $mode -WhatIf failed: $out" }
        if ($out -notmatch 'DRY RUN') { Fail "$shell install.ps1 -Mode $mode -WhatIf did not finish: $out" }
        if ($mode -eq 'Service' -and $out -notmatch [regex]::Escape("service run --name $name --work-dir")) {
            Fail "$shell install.ps1 did not print the service command: $out"
        }
    }
    $out = & $shell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File deploy\windows\uninstall.ps1 `
        -ServiceName $name -TaskName $name -WhatIf *>&1 | Out-String
    if ($LASTEXITCODE -ne 0) { Fail "$shell uninstall.ps1 -WhatIf failed: $out" }
    foreach ($bad in '-ServiceName "a b"', '-TaskName "x;y"') {
        $cmd = "& deploy\windows\install.ps1 -WorkDir '$work' -BinPath '$work\m.exe' -WhatIf $bad"
        & $shell -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command $cmd *>&1 | Out-Null
        if ($LASTEXITCODE -eq 0) { Fail "$shell install.ps1 accepted $bad" }
    }
}
if (Test-Path -LiteralPath $work) { Fail "a dry run created $work" }
if (Get-Service -Name $name -ErrorAction SilentlyContinue) { Fail 'a dry run registered a service' }
Write-Host "PowerShell tooling checks passed ($($shells -join ', '))"
# The last native call above was meant to fail; CI's shell wrapper exits with $LASTEXITCODE.
exit 0
