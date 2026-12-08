<#
.SYNOPSIS
    Sets Veil's version in every manifest that carries it.

.DESCRIPTION
    Updates [workspace.package] version in Cargo.toml (which every crate inherits),
    any crate or tauri.conf.json that has a version of its own, and the version of
    each pnpm workspace package.json (app, mod). Only the version strings change:
    formatting, line endings and BOMs stay as they were. The manifests are found
    the same way scripts\check-version.ps1 finds them, which runs at the end.

    The release's What's new must be written first, in app/src/changelog.json:
    the 'unreleased' entry is renamed to the new version. Without notes for the
    version, nothing is changed.

    It does not touch the lockfiles. Refresh them afterwards and commit them with
    the bump:
        cargo update --workspace
        pnpm install
    The whole release process is in docs/releasing.md.

.PARAMETER Version
    The new version: SemVer such as 0.2.0, or 0.2.0-beta.1 for a prerelease.
    A leading "v" is dropped.

.PARAMETER Root
    Repository root. Defaults to the folder above scripts\.

.EXAMPLE
    pwsh -File scripts\bump-version.ps1 0.2.0

.EXAMPLE
    pwsh -File scripts\bump-version.ps1 0.2.0-beta.1 -WhatIf
#>
[CmdletBinding(SupportsShouldProcess = $true)]
param(
    [Parameter(Mandatory = $true, Position = 0)]
    [string]$Version,
    [string]$Root
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 3.0
. (Join-Path $PSScriptRoot 'lib\versions.ps1')
if (-not $Root) { $Root = Split-Path -Parent $PSScriptRoot }

$Version = $Version.Trim()
if ($Version.StartsWith('v')) { $Version = $Version.Substring(1) }
if (-not (Test-VeilVersion $Version)) {
    Write-Host "'$Version' is not a version this project releases. Use SemVer without build metadata, e.g. 0.2.0 or 0.2.0-beta.1." -ForegroundColor Red
    exit 1
}

$manifests = Get-VeilManifests $Root
$blocked = @($manifests | Where-Object {
        $_.Kind -eq 'other' -or ($_.Kind -eq 'missing' -and $_.Rule -in 'source', 'crate', 'package')
    })
if ($blocked.Count -gt 0) {
    foreach ($m in $blocked) {
        Write-Host "  $($m.File): $((Test-VeilManifest $m $Version).Detail)" -ForegroundColor Red
    }
    Write-Host 'Fix these by hand first; nothing was changed.' -ForegroundColor Red
    exit 1
}

# Every version ships with its What's new: the notes must exist before the bump,
# either as an 'unreleased' entry (named here) or already under this version.
$notes = Get-VeilChangelogVersions $Root
if ($null -eq $notes) {
    Write-Host "$($script:VeilChangelogFile) is missing or not valid JSON. Nothing was changed." -ForegroundColor Red
    exit 1
}
$hasNotes = $notes -ccontains $Version
$hasUnreleased = $notes -ccontains $script:VeilUnreleased
if (-not $hasNotes -and -not $hasUnreleased) {
    Write-Host "$($script:VeilChangelogFile) has no notes for $Version. Add an entry at the top, with ""version"": ""$($script:VeilUnreleased)"" and a few highlights of what changed for users, then bump again (docs/releasing.md#changelog). Nothing was changed." -ForegroundColor Red
    exit 1
}

Write-Host "Setting Veil's version to $Version"
$changed = 0
if (-not $hasNotes) {
    if ($PSCmdlet.ShouldProcess($script:VeilChangelogFile, "name the $($script:VeilUnreleased) notes $Version")) {
        if (Rename-VeilUnreleased $Root $Version) {
            Write-Host ('  {0,-34} {1} -> {2}' -f $script:VeilChangelogFile, $script:VeilUnreleased, $Version)
            $changed++
        }
    }
} elseif ($hasUnreleased) {
    Write-Host ('  {0,-34} has notes for {1} and {2} ones: merge them before tagging' -f $script:VeilChangelogFile, $Version, $script:VeilUnreleased) -ForegroundColor Yellow
}
foreach ($m in $manifests) {
    if ($m.Kind -ne 'explicit') {
        Write-Host ('  {0,-34} {1}' -f $m.File, (Test-VeilManifest $m $Version).Detail) -ForegroundColor DarkGray
        continue
    }
    if ($m.Version -ceq $Version) {
        Write-Host ('  {0,-34} already {1}' -f $m.File, $Version) -ForegroundColor DarkGray
        continue
    }
    if ($PSCmdlet.ShouldProcess($m.File, "set version $($m.Version) -> $Version")) {
        Set-VeilManifestVersion $m $Version
        Write-Host ('  {0,-34} {1} -> {2}' -f $m.File, $m.Version, $Version)
        $changed++
    }
}

if ($WhatIfPreference) { exit 0 }

Write-Host ''
& (Join-Path $PSScriptRoot 'check-version.ps1') -Root $Root -SkipLockfile
if ($LASTEXITCODE -ne 0) { exit 1 }

Write-Host ''
Write-Host "$changed file(s) changed. Next:" -ForegroundColor Cyan
Write-Host '  cargo update --workspace        # Cargo.lock: the workspace crates move to the new version'
Write-Host '  pnpm install                    # pnpm-lock.yaml: commit it if it changed'
Write-Host '  pwsh -File scripts\check-version.ps1'
Write-Host "  then commit, merge to main and tag v$Version (docs/releasing.md)"
exit 0
