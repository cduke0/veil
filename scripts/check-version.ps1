<#
.SYNOPSIS
    Checks that every manifest carries the same version, that Cargo.lock and
    .release-please-manifest.json agree, and optionally that it matches a release tag.

.DESCRIPTION
    The version's source of truth is [workspace.package] in Cargo.toml; the crates
    inherit it. app/package.json, mod/package.json and browser/package.json carry
    their own copy (the extension's manifest.json gets it at build time), and a
    tauri.conf.json may carry one (without it, Tauri uses the Cargo version).
    scripts/lib/versions.ps1 finds them from the Cargo and pnpm workspace lists,
    so a new crate or package is covered without changing this script. Release
    Please bumps them all on its release pull request (release-please-config.json
    lists them) and records the version in .release-please-manifest.json.

    The version must also have its What's new in app/src/changelog.json. With
    -Tag, 'unreleased' notes left in it fail too: they belong to this version.

    CI runs it on every pull request; the release workflow runs it with -Tag.
    In GitHub Actions it also writes version, tag and prerelease to $GITHUB_OUTPUT.

.PARAMETER Tag
    A release tag such as v0.2.0 or v0.2.0-beta.1. The check fails unless the tag
    is "v" followed by exactly the manifest version.

.PARAMETER Root
    Repository root. Defaults to the folder above scripts\.

.EXAMPLE
    pwsh -File scripts\check-version.ps1

.EXAMPLE
    pwsh -File scripts\check-version.ps1 -Tag v0.2.0
#>
[CmdletBinding()]
param(
    [string]$Tag,
    [string]$Root
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 3.0
. (Join-Path $PSScriptRoot 'lib\versions.ps1')
if (-not $Root) { $Root = Split-Path -Parent $PSScriptRoot }

$problems = 0
function Report([bool]$Ok, [string]$What, [string]$Detail) {
    $mark = 'ok  '
    $color = 'Gray'
    if (-not $Ok) { $mark = 'FAIL'; $color = 'Red'; $script:problems++ }
    Write-Host ('  {0}  {1,-34} {2}' -f $mark, $What, $Detail) -ForegroundColor $color
}

$manifests = Get-VeilManifests $Root
$source = $manifests | Where-Object { $_.Rule -eq 'source' } | Select-Object -First 1
$version = $source.Version
if ($source.Kind -ne 'explicit' -or -not (Test-VeilVersion $version)) {
    Write-Host "Cargo.toml [workspace.package] has no usable version ('$version'). It must be SemVer like 0.2.0 or 0.2.0-beta.1, without '+build' metadata." -ForegroundColor Red
    exit 1
}

Write-Host "Veil $version (Cargo.toml [workspace.package])"
foreach ($m in $manifests) {
    $result = Test-VeilManifest $m $version
    Report $result.Ok $m.File $result.Detail
}

$lock = Get-CargoLockLocalVersions $Root
$crates = @($manifests | Where-Object { $_.Rule -eq 'crate' -and $_.Name })
$stale = @()
foreach ($crate in $crates) {
    if (-not $lock.ContainsKey($crate.Name)) { $stale += "$($crate.Name) (missing)" }
    elseif ($lock[$crate.Name] -cne $version) { $stale += "$($crate.Name) $($lock[$crate.Name])" }
}
if ($stale.Count -eq 0) {
    Report $true 'Cargo.lock' "$($crates.Count) workspace crates at $version"
} else {
    Report $false 'Cargo.lock' ("stale: $($stale -join ', '). Run: cargo update --workspace (on a release pull request, check the Cargo.lock entry in release-please-config.json)")
}

# Release Please's record of the last release; its release pull request moves it.
$rpVersion = $null
try {
    $rpVersion = [string]((Read-VeilTextFile (Join-Path $Root '.release-please-manifest.json')).Text | ConvertFrom-Json).'.'
} catch {
    $rpVersion = $null
}
if (-not $rpVersion) {
    Report $false '.release-please-manifest.json' 'missing, or not JSON with a "." version'
} elseif ($rpVersion -cne $version) {
    Report $false '.release-please-manifest.json' "has $rpVersion, expected $version"
} else {
    Report $true '.release-please-manifest.json' $rpVersion
}

# Every version ships with its What's new (docs/releasing.md#changelog).
$notes = Get-VeilChangelogVersions $Root
if ($null -eq $notes) {
    Report $false $script:VeilChangelogFile 'missing, or not JSON with a "releases" list'
} elseif ($notes -ccontains $version) {
    Report $true $script:VeilChangelogFile "What's new for $version"
} else {
    Report $false $script:VeilChangelogFile "no entry for ${version}: write what changed (docs/releasing.md#changelog)"
}
if ($Tag -and $null -ne $notes -and ($notes -ccontains $script:VeilUnreleased)) {
    Report $false $script:VeilChangelogFile "'$($script:VeilUnreleased)' notes left: move them into $version's entry"
}

if ($Tag) {
    if ($Tag -cnotmatch '^v[0-9A-Za-z.-]{1,64}$') {
        # Not echoed: it may come from a workflow_dispatch input.
        Report $false 'tag' "not a release tag (expected v$version)"
    } elseif ($Tag -cne "v$version") {
        Report $false 'tag' "'$Tag' does not match the manifests (expected v$version)"
    } else {
        Report $true 'tag' $Tag
    }
}

if ($problems -gt 0) {
    Write-Host "$problems problem(s). Versions change only on Release Please's release pull request (release-please-config.json lists the files); write missing notes in the 'unreleased' entry of app/src/changelog.json on main (docs/releasing.md)." -ForegroundColor Red
    exit 1
}

$prerelease = 'false'
if ($version.Contains('-')) { $prerelease = 'true' }
Write-Host "All manifests agree on $version (prerelease: $prerelease)." -ForegroundColor Green

if ($env:GITHUB_OUTPUT) {
    $out = "version=$version`ntag=v$version`nprerelease=$prerelease`n"
    [System.IO.File]::AppendAllText($env:GITHUB_OUTPUT, $out, (New-Object System.Text.UTF8Encoding($false)))
}
exit 0
