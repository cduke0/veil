<#
.SYNOPSIS
    Builds Veil and packs it into a single dist\VeilSetup.exe.

.DESCRIPTION
    1. Builds the Discord mod and the browser extension (pnpm) -> mod\dist, browser\dist
    2. Builds the Veil app (Tauri) if present    -> target\release\Veil.exe (optional)
    3. Builds veil-engine.exe, veil-cli.exe and veil-browser-host.exe (release)
    4. Builds a payload-less VeilSetup.exe       -> the installed uninstaller
    5. Stages the payload                        -> dist\payload\
    6. Builds VeilSetup.exe with the payload     -> dist\VeilSetup.exe

    Nothing is installed and nothing is run: the script only builds files.
    It works before the app exists; the installer then ships without Veil.exe.

.PARAMETER OutDir
    Output folder (default: dist under the repo root).

.PARAMETER SkipMod
    Use the existing mod\dist and browser\dist instead of rebuilding them.

.PARAMETER SkipApp
    Don't build the Veil app; ship target\release\Veil.exe only if it already exists.

.EXAMPLE
    pwsh scripts\package.ps1
#>
[CmdletBinding()]
param(
    [string]$OutDir,
    [switch]$SkipMod,
    [switch]$SkipApp
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
if (-not $OutDir) { $OutDir = Join-Path $repo 'dist' }
$release = Join-Path $repo 'target\release'
$payload = Join-Path $OutDir 'payload'

function Step([string]$text) { Write-Host "==> $text" -ForegroundColor Cyan }
function Warn([string]$text) { Write-Host "    warning: $text" -ForegroundColor Yellow }

function Invoke-Native([string]$exe, [string[]]$arguments) {
    & $exe @arguments
    if ($LASTEXITCODE -ne 0) {
        throw "$exe $($arguments -join ' ') failed with exit code $LASTEXITCODE"
    }
}

Push-Location $repo
$oldPayloadVar = $env:VEIL_SETUP_PAYLOAD
try {
    # 1. Discord mod -------------------------------------------------------
    $modDist = Join-Path $repo 'mod\dist'
    if ($SkipMod) {
        Step 'Using the existing mod build'
    } else {
        Step 'Building the Discord mod'
        if (-not (Test-Path (Join-Path $repo 'node_modules'))) {
            Invoke-Native 'pnpm' @('install', '--frozen-lockfile')
        }
        Invoke-Native 'pnpm' @('--filter', '@veil/mod', 'build')
        Invoke-Native 'pnpm' @('--filter', '@veil/browser', 'build')
    }
    foreach ($f in 'main.js', 'preload.js', 'renderer.js') {
        if (-not (Test-Path (Join-Path $modDist $f))) {
            throw "mod\dist\$f is missing; the mod build didn't produce it"
        }
    }
    $browserDist = Join-Path $repo 'browser\dist'
    foreach ($f in 'manifest.json', 'background.js', 'content.js', 'popup.html', 'popup.js', 'icon-128.png') {
        if (-not (Test-Path (Join-Path $browserDist $f))) {
            throw "browser\dist\$f is missing; the extension build didn't produce it"
        }
    }

    # 2. Veil app (optional) ----------------------------------------------
    $appExe = Join-Path $release 'Veil.exe'
    $tauriConf = Join-Path $repo 'app\src-tauri\tauri.conf.json'
    if ($SkipApp) {
        Step 'Skipping the Veil app build'
    } elseif (-not (Test-Path $tauriConf)) {
        Step 'The Veil app is not set up yet (no app\src-tauri\tauri.conf.json); skipping it'
    } else {
        Step 'Building the Veil app'
        $built = $false
        try {
            # The Tauri CLI builds the frontend and the exe with production settings.
            Invoke-Native 'pnpm' @('--filter', '@veil/app', 'exec', 'tauri', 'build', '--no-bundle')
            $built = $true
        } catch {
            Warn "tauri build failed ($($_.Exception.Message)); trying cargo directly"
        }
        if (-not $built) {
            try {
                Invoke-Native 'pnpm' @('--filter', '@veil/app', 'build')
                Invoke-Native 'cargo' @('build', '--release', '-p', 'veil-app', '--features', 'tauri/custom-protocol')
                $built = $true
            } catch {
                Warn "the app didn't build ($($_.Exception.Message)); packaging without it"
            }
        }
    }
    $haveApp = Test-Path $appExe
    if (-not $haveApp) { Warn 'no Veil.exe: the installer will contain the engine, CLI and Discord mod only' }

    # 3. Engine and CLI ----------------------------------------------------
    Step 'Building veil-engine.exe, veil-cli.exe and veil-browser-host.exe'
    Invoke-Native 'cargo' @('build', '--release', '-p', 'veil-engine', '-p', 'veil-cli', '-p', 'veil-browser-host')

    # 4. Payload-less setup (the installed uninstaller) ---------------------
    Step 'Building the uninstaller (VeilSetup.exe without a payload)'
    Remove-Item Env:\VEIL_SETUP_PAYLOAD -ErrorAction SilentlyContinue
    Invoke-Native 'cargo' @('build', '--release', '-p', 'veil-setup')

    # 5. Stage the payload -------------------------------------------------
    Step "Staging the payload in $payload"
    if (Test-Path $payload) { Remove-Item -Recurse -Force $payload }
    New-Item -ItemType Directory -Force (Join-Path $payload 'mod') | Out-Null
    New-Item -ItemType Directory -Force (Join-Path $payload 'browser') | Out-Null
    Copy-Item (Join-Path $release 'veil-engine.exe') $payload
    Copy-Item (Join-Path $release 'veil-cli.exe') $payload
    Copy-Item (Join-Path $release 'veil-browser-host.exe') $payload
    Get-ChildItem -File $browserDist | Where-Object { $_.Extension -in '.js', '.json', '.png', '.html', '.css' } |
        Copy-Item -Destination (Join-Path $payload 'browser')
    Copy-Item (Join-Path $release 'VeilSetup.exe') $payload
    if ($haveApp) { Copy-Item $appExe $payload }
    Get-ChildItem -File $modDist | Where-Object { $_.Extension -in '.js', '.css' } |
        Copy-Item -Destination (Join-Path $payload 'mod')

    # 6. Final installer ---------------------------------------------------
    Step 'Building dist\VeilSetup.exe with the payload'
    $env:VEIL_SETUP_PAYLOAD = (Resolve-Path $payload).Path
    Invoke-Native 'cargo' @('build', '--release', '-p', 'veil-setup')
    $setup = Join-Path $OutDir 'VeilSetup.exe'
    Copy-Item (Join-Path $release 'VeilSetup.exe') $setup -Force

    $size = [math]::Round((Get-Item $setup).Length / 1MB, 1)
    $hash = (Get-FileHash -Algorithm SHA256 $setup).Hash
    Step 'Done'
    Write-Host "    $setup ($size MB)"
    Write-Host "    SHA-256 $hash"
    Write-Host '    Contents:'
    Get-ChildItem -Recurse -File $payload | ForEach-Object {
        Write-Host ('      ' + $_.FullName.Substring($payload.Length + 1))
    }
} finally {
    if ($null -eq $oldPayloadVar) {
        Remove-Item Env:\VEIL_SETUP_PAYLOAD -ErrorAction SilentlyContinue
    } else {
        $env:VEIL_SETUP_PAYLOAD = $oldPayloadVar
    }
    Pop-Location
}
