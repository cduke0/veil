# Shared by bump-version.ps1 and check-version.ps1: finds every manifest that
# carries Veil's version, reads it, and rewrites it in place. Dot-source it.
#
# Where the version lives:
#   Cargo.toml              [workspace.package] version (the source of truth)
#   each workspace crate    [package] version, normally version.workspace = true
#   tauri*.conf.json        optional "version" next to a crate; without one,
#                           Tauri uses the crate's Cargo version
#   package.json            the pnpm workspace packages (app, mod); the private
#                           root package.json may leave it out
#
# Works in Windows PowerShell 5.1 and PowerShell 7. Keep this file ASCII.

# SemVer 2.0 without build metadata ("+..."). Cargo, npm and Tauri all accept
# it, and a release tag is "v" followed by exactly this string.
$script:VeilVersionPattern = '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-(0|[1-9][0-9]*|[0-9]*[A-Za-z-][0-9A-Za-z-]*)(\.(0|[1-9][0-9]*|[0-9]*[A-Za-z-][0-9A-Za-z-]*))*)?$'

function Test-VeilVersion([string]$Version) {
    return [bool]($Version -cmatch $script:VeilVersionPattern)
}

# --- text files: keep the encoding, BOM and line endings exactly ----------------

function Read-VeilTextFile([string]$Path) {
    $bytes = [System.IO.File]::ReadAllBytes($Path)
    $bom = ($bytes.Length -ge 3 -and $bytes[0] -eq 0xEF -and $bytes[1] -eq 0xBB -and $bytes[2] -eq 0xBF)
    $skip = 0
    if ($bom) { $skip = 3 }
    $utf8 = New-Object System.Text.UTF8Encoding($false, $true)
    return [pscustomobject]@{
        Path = $Path
        Text = $utf8.GetString($bytes, $skip, $bytes.Length - $skip)
        Bom  = $bom
    }
}

function Write-VeilTextFile($File, [string]$Text) {
    $encoding = New-Object System.Text.UTF8Encoding($File.Bom)
    [System.IO.File]::WriteAllText($File.Path, $Text, $encoding)
}

function Split-VeilLines([string]$Text) {
    # Keeps each line's own terminator, so joining with '' gives the text back.
    return , ([regex]::Split($Text, '(?<=\n)'))
}

# --- TOML (just enough for Cargo manifests) -------------------------------------

function Get-TomlTableName([string]$Line) {
    if ($Line -match '^\s*\[\[\s*([^\]]+?)\s*\]\]') { return '[[' + ($Matches[1] -replace '\s', '') + ']]' }
    if ($Line -match '^\s*\[\s*([^\]]+?)\s*\]') { return ($Matches[1] -replace '\s', '') }
    return $null
}

# The version key of one table: Kind is 'explicit' (Version, Line, Start,
# Length set), 'workspace' (inherited), 'other' (a form we don't edit) or
# 'missing'.
function Find-TomlVersion([string]$Text, [string]$Table) {
    $lines = Split-VeilLines $Text
    $current = ''
    for ($i = 0; $i -lt $lines.Count; $i++) {
        $line = $lines[$i]
        $name = Get-TomlTableName $line
        if ($null -ne $name) { $current = $name; continue }
        if ($current -ne $Table) { continue }
        $m = [regex]::Match($line, '^(\s*version\s*=\s*)(["''])([^"'']*)\2')
        if ($m.Success) {
            return [pscustomobject]@{
                Kind = 'explicit'; Version = $m.Groups[3].Value
                Line = $i; Start = $m.Groups[3].Index; Length = $m.Groups[3].Length
            }
        }
        if ($line -match '^\s*version\s*\.\s*workspace\s*=\s*true\b' -or
            $line -match '^\s*version\s*=\s*\{\s*workspace\s*=\s*true\s*\}') {
            return [pscustomobject]@{ Kind = 'workspace'; Version = $null }
        }
        if ($line -match '^\s*version\b') {
            return [pscustomobject]@{ Kind = 'other'; Version = $null }
        }
    }
    return [pscustomobject]@{ Kind = 'missing'; Version = $null }
}

function Find-TomlString([string]$Text, [string]$Table, [string]$Key) {
    $current = ''
    foreach ($line in (Split-VeilLines $Text)) {
        $name = Get-TomlTableName $line
        if ($null -ne $name) { $current = $name; continue }
        if ($current -eq $Table -and $line -match ('^\s*' + [regex]::Escape($Key) + '\s*=\s*"([^"]*)"')) {
            return $Matches[1]
        }
    }
    return $null
}

function Get-TomlTableText([string]$Text, [string]$Table) {
    $current = ''
    $sb = New-Object System.Text.StringBuilder
    foreach ($line in (Split-VeilLines $Text)) {
        $name = Get-TomlTableName $line
        if ($null -ne $name) { $current = $name; continue }
        if ($current -eq $Table) { [void]$sb.Append($line) }
    }
    return $sb.ToString()
}

# --- JSON: find a top-level key without touching formatting ---------------------

function Find-JsonStringEnd([string]$Text, [int]$Open) {
    $i = $Open + 1
    while ($i -lt $Text.Length) {
        $c = $Text[$i]
        if ($c -eq '\') { $i += 2; continue }
        if ($c -eq '"') { return $i }
        $i++
    }
    throw 'unterminated JSON string'
}

function Skip-JsonSpace([string]$Text, [int]$Index) {
    while ($Index -lt $Text.Length -and [char]::IsWhiteSpace($Text[$Index])) { $Index++ }
    return $Index
}

# The string value of a key of the root object (never a nested key such as a
# dependency's), as Start/Length into the text; Kind 'missing' or 'other'
# (present but not a string) otherwise.
function Find-JsonTopLevelString([string]$Text, [string]$Key) {
    $depth = 0
    $i = 0
    while ($i -lt $Text.Length) {
        $c = $Text[$i]
        if ($c -eq '"') {
            $close = Find-JsonStringEnd $Text $i
            $str = $Text.Substring($i + 1, $close - $i - 1)
            $i = $close + 1
            if ($depth -eq 1 -and $str -ceq $Key) {
                $j = Skip-JsonSpace $Text $i
                if ($j -lt $Text.Length -and $Text[$j] -eq ':') {
                    $k = Skip-JsonSpace $Text ($j + 1)
                    if ($k -ge $Text.Length -or $Text[$k] -ne '"') {
                        return [pscustomobject]@{ Kind = 'other'; Version = $null }
                    }
                    $end = Find-JsonStringEnd $Text $k
                    return [pscustomobject]@{
                        Kind = 'explicit'; Version = $Text.Substring($k + 1, $end - $k - 1)
                        Start = $k + 1; Length = $end - $k - 1
                    }
                }
            }
            continue
        }
        if ($c -eq '{' -or $c -eq '[') { $depth++ }
        elseif ($c -eq '}' -or $c -eq ']') { $depth-- }
        $i++
    }
    return [pscustomobject]@{ Kind = 'missing'; Version = $null }
}

# --- discovery ------------------------------------------------------------------

function Get-VeilRelativePath([string]$Root, [string]$Path) {
    $full = [System.IO.Path]::GetFullPath($Path)
    $base = [System.IO.Path]::GetFullPath($Root).TrimEnd('\', '/') + [System.IO.Path]::DirectorySeparatorChar
    if ($full.StartsWith($base, [System.StringComparison]::OrdinalIgnoreCase)) {
        $full = $full.Substring($base.Length)
    }
    return ($full -replace '\\', '/')
}

function Expand-VeilWorkspaceEntry([string]$Root, [string]$Entry, [string]$Marker) {
    if ($Entry -match '\*\*') { throw "workspace entry '$Entry' uses '**', which these scripts don't expand" }
    $path = Join-Path $Root $Entry
    if ($Entry -match '[\*\?\[]') {
        return @(Get-ChildItem -Path $path -Directory -ErrorAction SilentlyContinue |
            Where-Object { Test-Path -LiteralPath (Join-Path $_.FullName $Marker) } |
            Sort-Object FullName | ForEach-Object { $_.FullName })
    }
    if (-not (Test-Path -LiteralPath (Join-Path $path $Marker))) {
        throw "workspace entry '$Entry' has no $Marker"
    }
    return @((Resolve-Path -LiteralPath $path).ProviderPath)
}

function Get-CargoMemberDirs([string]$Root, [string]$CargoText) {
    $table = Get-TomlTableText $CargoText 'workspace'
    $table = ($table -split "`n" | ForEach-Object { $_ -replace '#.*$', '' }) -join "`n"
    $m = [regex]::Match($table, '(?s)\bmembers\s*=\s*\[(.*?)\]')
    if (-not $m.Success) { throw 'Cargo.toml has no [workspace] members list' }
    $dirs = @()
    foreach ($entry in [regex]::Matches($m.Groups[1].Value, '"([^"]+)"')) {
        $dirs += Expand-VeilWorkspaceEntry $Root $entry.Groups[1].Value 'Cargo.toml'
    }
    return $dirs
}

function Get-PnpmPackageDirs([string]$Root) {
    $path = Join-Path $Root 'pnpm-workspace.yaml'
    if (-not (Test-Path -LiteralPath $path)) { return @() }
    $dirs = @()
    $inPackages = $false
    foreach ($line in ((Read-VeilTextFile $path).Text -split "`r?`n")) {
        if ($line -match '^packages\s*:\s*(#.*)?$') { $inPackages = $true; continue }
        if (-not $inPackages) { continue }
        if ($line -match '^\s*(#.*)?$') { continue }
        if ($line -match '^\S') { $inPackages = $false; continue }
        if ($line -match '^\s+-\s*["'']?([^"''#]+?)["'']?\s*(#.*)?$') {
            $entry = $Matches[1].Trim()
            if ($entry.StartsWith('!')) { continue }
            $dirs += Expand-VeilWorkspaceEntry $Root $entry 'package.json'
        }
    }
    return $dirs
}

function New-VeilManifest($Root, $Path, $Format, $Where, $Found, $Rule) {
    return [pscustomobject]@{
        File    = Get-VeilRelativePath $Root $Path
        Path    = $Path
        Format  = $Format   # 'toml' or 'json'
        Where   = $Where    # TOML table or JSON key
        Kind    = $Found.Kind
        Version = $Found.Version
        Rule    = $Rule     # 'source', 'crate', 'tauri', 'package', 'root-package'
        Name    = $null
    }
}

# Every manifest that carries (or inherits) Veil's version.
function Get-VeilManifests([string]$Root) {
    $list = New-Object System.Collections.Generic.List[object]

    $cargoPath = Join-Path $Root 'Cargo.toml'
    $cargoText = (Read-VeilTextFile $cargoPath).Text
    $list.Add((New-VeilManifest $Root $cargoPath 'toml' 'workspace.package' (Find-TomlVersion $cargoText 'workspace.package') 'source'))

    foreach ($dir in (Get-CargoMemberDirs $Root $cargoText)) {
        $path = Join-Path $dir 'Cargo.toml'
        $text = (Read-VeilTextFile $path).Text
        $item = New-VeilManifest $Root $path 'toml' 'package' (Find-TomlVersion $text 'package') 'crate'
        $item.Name = Find-TomlString $text 'package' 'name'
        $list.Add($item)
        foreach ($conf in (Get-ChildItem -LiteralPath $dir -File -Filter 'tauri*.conf.json' | Sort-Object Name)) {
            $found = Find-JsonTopLevelString (Read-VeilTextFile $conf.FullName).Text 'version'
            $list.Add((New-VeilManifest $Root $conf.FullName 'json' 'version' $found 'tauri'))
        }
    }

    $rootPackage = Join-Path $Root 'package.json'
    if (Test-Path -LiteralPath $rootPackage) {
        $found = Find-JsonTopLevelString (Read-VeilTextFile $rootPackage).Text 'version'
        $list.Add((New-VeilManifest $Root $rootPackage 'json' 'version' $found 'root-package'))
    }
    foreach ($dir in (Get-PnpmPackageDirs $Root)) {
        $path = Join-Path $dir 'package.json'
        $found = Find-JsonTopLevelString (Read-VeilTextFile $path).Text 'version'
        $list.Add((New-VeilManifest $Root $path 'json' 'version' $found 'package'))
    }
    return $list
}

# How a manifest stands against the expected version: Ok, and a short Detail.
function Test-VeilManifest($Manifest, [string]$Expected) {
    $v = $Manifest.Version
    switch ($Manifest.Kind) {
        'explicit' {
            if ($v -ceq $Expected) { return @{ Ok = $true; Detail = $v } }
            return @{ Ok = $false; Detail = "has $v, expected $Expected" }
        }
        'workspace' { return @{ Ok = $true; Detail = 'version.workspace = true' } }
        'other' { return @{ Ok = $false; Detail = 'version is in a form these scripts do not read' } }
        'missing' {
            switch ($Manifest.Rule) {
                'tauri' { return @{ Ok = $true; Detail = 'no version: Tauri uses the Cargo version' } }
                'root-package' { return @{ Ok = $true; Detail = 'no version (private workspace root)' } }
                'crate' { return @{ Ok = $false; Detail = 'no version (Cargo would use 0.0.0); add version.workspace = true' } }
                default { return @{ Ok = $false; Detail = 'no version field' } }
            }
        }
    }
    return @{ Ok = $false; Detail = "unexpected state '$($Manifest.Kind)'" }
}

# name -> version of the workspace's own crates in Cargo.lock (no "source").
function Get-CargoLockLocalVersions([string]$Root) {
    $map = @{}
    $path = Join-Path $Root 'Cargo.lock'
    if (-not (Test-Path -LiteralPath $path)) { return $map }
    foreach ($block in [regex]::Split((Read-VeilTextFile $path).Text, '(?m)^\[\[package\]\]\s*$')) {
        $name = [regex]::Match($block, '(?m)^name\s*=\s*"([^"]+)"')
        $version = [regex]::Match($block, '(?m)^version\s*=\s*"([^"]+)"')
        $hasSource = [regex]::IsMatch($block, '(?m)^source\s*=')
        if ($name.Success -and $version.Success -and -not $hasSource) {
            $map[$name.Groups[1].Value] = $version.Groups[1].Value
        }
    }
    return $map
}

# Rewrites one manifest's version string in place; nothing else in the file changes.
function Set-VeilManifestVersion($Manifest, [string]$Version) {
    $file = Read-VeilTextFile $Manifest.Path
    if ($Manifest.Format -eq 'toml') {
        $found = Find-TomlVersion $file.Text $Manifest.Where
        if ($found.Kind -ne 'explicit') { throw "$($Manifest.File): no version string to replace" }
        $lines = Split-VeilLines $file.Text
        $line = $lines[$found.Line]
        $lines[$found.Line] = $line.Substring(0, $found.Start) + $Version + $line.Substring($found.Start + $found.Length)
        $text = $lines -join ''
        $check = Find-TomlVersion $text $Manifest.Where
    } else {
        $found = Find-JsonTopLevelString $file.Text $Manifest.Where
        if ($found.Kind -ne 'explicit') { throw "$($Manifest.File): no version string to replace" }
        $text = $file.Text.Substring(0, $found.Start) + $Version + $file.Text.Substring($found.Start + $found.Length)
        $check = Find-JsonTopLevelString $text $Manifest.Where
        $parsed = $text | ConvertFrom-Json
        if ($parsed.version -cne $Version) { throw "$($Manifest.File): the edit did not produce valid JSON with the new version" }
    }
    if ($check.Version -cne $Version) { throw "$($Manifest.File): the edit did not take" }
    Write-VeilTextFile $file $text
}

# --- the changelog --------------------------------------------------------------
# app/src/changelog.json: every version has an entry, newest first. The app shows
# it as What's new after an update, and the release workflow puts it at the top
# of the release notes. An entry named 'unreleased' (first, if any) collects the
# next version's notes as changes land; bump-version.ps1 gives it the version.

$script:VeilChangelogFile = 'app/src/changelog.json'
$script:VeilUnreleased = 'unreleased'

# The entries' versions in file order, or $null when the file is missing or isn't
# JSON with a "releases" list.
function Get-VeilChangelogVersions([string]$Root) {
    $path = Join-Path $Root $script:VeilChangelogFile
    if (-not (Test-Path -LiteralPath $path)) { return $null }
    try {
        $json = (Read-VeilTextFile $path).Text | ConvertFrom-Json
        $versions = @()
        foreach ($r in @($json.releases)) { $versions += [string]$r.version }
        return , $versions
    } catch {
        return $null
    }
}

# Gives the 'unreleased' entry a version, changing nothing else in the file.
# Returns $true when there was one.
function Rename-VeilUnreleased([string]$Root, [string]$Version) {
    $file = Read-VeilTextFile (Join-Path $Root $script:VeilChangelogFile)
    $pattern = [regex]('("version"\s*:\s*")' + $script:VeilUnreleased + '(")')
    if (-not $pattern.IsMatch($file.Text)) { return $false }
    $text = $pattern.Replace($file.Text, ('${1}' + $Version + '${2}'), 1)
    $parsed = $text | ConvertFrom-Json
    if (@($parsed.releases | Where-Object { $_.version -ceq $Version }).Count -ne 1) {
        throw "$($script:VeilChangelogFile): naming the unreleased notes did not take"
    }
    Write-VeilTextFile $file $text
    return $true
}
