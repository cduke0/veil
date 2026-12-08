<#
.SYNOPSIS
    Names the 'unreleased' What's new in app/src/changelog.json after a version.

.DESCRIPTION
    The Release Please workflow runs this on the release pull request's branch,
    with the version release-please picked (from .release-please-manifest.json).
    release-please bumps every manifest itself, but its JSON updater only rewrites
    strings that already look like a version, so it can't name this entry.

    Changes nothing when the version already has notes, or when there are no
    'unreleased' notes. In the second case CI on the release pull request fails
    (scripts/check-version.ps1) until the notes are written on main.

.PARAMETER Version
    The release's version, such as 0.2.0. Defaults to the one in
    .release-please-manifest.json.

.PARAMETER Root
    Repository root. Defaults to the folder above scripts\.

.EXAMPLE
    pwsh -File scripts\name-release-notes.ps1
#>
[CmdletBinding()]
param(
    [string]$Version,
    [string]$Root
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 3.0
. (Join-Path $PSScriptRoot 'lib\versions.ps1')
if (-not $Root) { $Root = Split-Path -Parent $PSScriptRoot }

if (-not $Version) {
    $manifest = (Read-VeilTextFile (Join-Path $Root '.release-please-manifest.json')).Text | ConvertFrom-Json
    $Version = [string]$manifest.'.'
}
if (-not (Test-VeilVersion $Version)) {
    Write-Host "Not a release version: '$Version'." -ForegroundColor Red
    exit 1
}

$notes = Get-VeilChangelogVersions $Root
if ($null -eq $notes) {
    Write-Host "$($script:VeilChangelogFile) is missing or isn't valid." -ForegroundColor Red
    exit 1
}
if ($notes -ccontains $Version) {
    Write-Host "$($script:VeilChangelogFile) already has What's new for $Version."
} elseif (Rename-VeilUnreleased $Root $Version) {
    Write-Host "Named the '$($script:VeilUnreleased)' notes $Version."
} else {
    Write-Host "No '$($script:VeilUnreleased)' notes to name ${Version}: write them on main (docs/releasing.md#changelog)." -ForegroundColor Yellow
}
exit 0
