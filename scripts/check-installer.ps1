<#
.SYNOPSIS
    Checks the installer that scripts\package.ps1 built.

.DESCRIPTION
    package.ps1 still produces dist\VeilSetup.exe when the Veil app fails to
    build: it warns and ships the engine, CLI and Discord mod only. That is handy
    on a dev machine but must never reach a release, so CI and the release
    workflow run this right after package.ps1. It fails unless:
      - every payload file is staged (Veil.exe, veil-engine.exe, veil-cli.exe,
        veil-browser-host.exe, the payload-less VeilSetup.exe, the mod's
        main/preload/renderer JS and the browser extension);
      - dist\VeilSetup.exe is a Windows executable larger than the payload-less
        one, i.e. the payload really is embedded;
      - with -Version, veil-engine.exe and veil-cli.exe report that version.

.PARAMETER Dist
    The folder package.ps1 wrote to. Defaults to dist under the repo root.

.PARAMETER Version
    The version the binaries must report (e.g. 0.2.0).

.EXAMPLE
    pwsh -File scripts\check-installer.ps1 -Version 0.2.0
#>
[CmdletBinding()]
param(
    [string]$Dist,
    [string]$Version
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 3.0
if (-not $Dist) { $Dist = Join-Path (Split-Path -Parent $PSScriptRoot) 'dist' }
$payload = Join-Path $Dist 'payload'
$setup = Join-Path $Dist 'VeilSetup.exe'

$problems = @()
$required = @(
    'Veil.exe',
    'veil-engine.exe',
    'veil-cli.exe',
    'veil-browser-host.exe',
    'VeilSetup.exe',
    'mod\main.js',
    'mod\preload.js',
    'mod\renderer.js',
    'browser\manifest.json',
    'browser\background.js',
    'browser\content.js',
    'browser\popup.html',
    'browser\popup.js',
    'browser\icon-128.png'
)
foreach ($rel in $required) {
    $path = Join-Path $payload $rel
    if (Test-Path -LiteralPath $path -PathType Leaf) {
        Write-Host ('  ok    payload\{0} ({1:N0} KB)' -f $rel, ((Get-Item -LiteralPath $path).Length / 1KB))
    } else {
        $problems += "payload\$rel is missing"
    }
}

if (-not (Test-Path -LiteralPath $setup -PathType Leaf)) {
    $problems += "$setup is missing"
} else {
    $stream = [System.IO.File]::OpenRead($setup)
    try {
        $head = New-Object byte[] 2
        [void]$stream.Read($head, 0, 2)
    } finally {
        $stream.Dispose()
    }
    $size = (Get-Item -LiteralPath $setup).Length
    $bare = Join-Path $payload 'VeilSetup.exe'
    if ($head[0] -ne 0x4D -or $head[1] -ne 0x5A) {
        $problems += 'dist\VeilSetup.exe is not a Windows executable'
    } elseif ((Test-Path -LiteralPath $bare) -and $size -le (Get-Item -LiteralPath $bare).Length) {
        $problems += 'dist\VeilSetup.exe is no larger than the payload-less setup, so the payload is not embedded'
    } else {
        Write-Host ('  ok    VeilSetup.exe ({0:N1} MB)' -f ($size / 1MB))
    }
}

if ($Version) {
    foreach ($exe in 'veil-engine.exe', 'veil-cli.exe') {
        $path = Join-Path $payload $exe
        if (-not (Test-Path -LiteralPath $path)) { continue }
        $out = (& $path --version | Out-String).Trim()
        if ($LASTEXITCODE -ne 0 -or $out -notmatch ('(^|\s)' + [regex]::Escape($Version) + '(\s|$)')) {
            $problems += "$exe --version printed '$out', expected $Version"
        } else {
            Write-Host "  ok    $exe --version: $out"
        }
    }
}

if ($problems.Count -gt 0) {
    foreach ($p in $problems) { Write-Host "  FAIL  $p" -ForegroundColor Red }
    exit 1
}
Write-Host 'The installer and its payload look complete.' -ForegroundColor Green
exit 0
