# Writes THIRD-PARTY-NOTICES.txt: the copyright and licence texts of every library compiled into the programs for
# Windows, Linux and macOS, plus the embedded font and the Rust standard library. Run it from anywhere after the
# dependencies change; the result is the same on every system:
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\third-party-notices.ps1       (Windows)
#   pwsh -NoProfile -File scripts/third-party-notices.ps1                                     (PowerShell 7 elsewhere)
# It reads only Cargo's metadata, the downloaded crate sources and the Rust toolchain; it changes nothing else.
# Where a library offers a choice of licences, MIT is used when offered, else the most permissive one offered.
# A library that ships no licence file gets the standard text with its authors as the copyright holders; those are
# listed at the end of the run for a look.
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$out = Join-Path $repo 'THIRD-PARTY-NOTICES.txt'
$targets = 'x86_64-pc-windows-msvc', 'aarch64-pc-windows-msvc', 'x86_64-unknown-linux-gnu', 'aarch64-apple-darwin', 'x86_64-apple-darwin'

# Runs cargo and returns what it prints. It reports its downloads as if they were errors, and Windows PowerShell would
# stop there.
function Invoke-Cargo {
    $ErrorActionPreference = 'Continue'
    cargo @args 2>$null
    if ($LASTEXITCODE -ne 0) { throw "cargo $args failed" }
}

Push-Location $repo
try {
    # The libraries in the programs: normal dependencies for each target, every build feature (they add no
    # libraries, but this keeps the list complete if one ever does). Build-only dependencies are not in them.
    $found = @{}
    foreach ($target in $targets) {
        $tree = Invoke-Cargo tree -e normal --target $target --all-features --prefix none --format '{p}'
        $wanted = @{}
        foreach ($line in $tree) {
            # The program itself is listed too, with the path of its folder.
            if ($line -match '^(\S+) v(\S+)' -and $line -notmatch '\(([A-Za-z]:\\|/)') { $wanted["$($line -replace '^(\S+) v(\S+).*$', '$1 $2')"] = $true }
        }
        $json = Invoke-Cargo metadata --format-version 1 --filter-platform $target --all-features
        # Without the lists of features: a library has both `USB` and `usb`, which are the same to PowerShell.
        $meta = ($json -replace '"features":\{[^{}]*\}', '"features":{}') | ConvertFrom-Json
        $root = $meta.packages | Where-Object { $null -eq $_.source -and $_.manifest_path -like "$repo*" } | Select-Object -First 1
        foreach ($p in $meta.packages) {
            $id = "$($p.name) $($p.version)"
            if ($p.source -and $wanted.ContainsKey($id)) { $found[$id] = $p }
        }
    }
    # Sorted by character codes: Sort-Object goes by the system's language, and the order would change with the machine.
    $ids = [string[]]@($found.Keys)
    [Array]::Sort($ids, [StringComparer]::Ordinal)
    $packages = $ids | ForEach-Object { $found[$_] }
    $sysroot = (rustc --print sysroot).Trim()
} finally { Pop-Location }
$templates = Join-Path $sysroot 'share\doc\rust\licenses'

$zlib = @'
This software is provided 'as-is', without any express or implied warranty. In no event will the authors be held
liable for any damages arising from the use of this software.

Permission is granted to anyone to use this software for any purpose, including commercial applications, and to alter
it and redistribute it freely, subject to the following restrictions:

1. The origin of this software must not be misrepresented; you must not claim that you wrote the original software.
   If you use this software in a product, an acknowledgment in the product documentation would be appreciated but is
   not required.
2. Altered source versions must be plainly marked as such, and must not be misrepresented as being the original
   software.
3. This notice may not be removed or altered from any source distribution.
'@

function Read-Text([string]$path) { ([IO.File]::ReadAllText($path) -replace "`r`n", "`n").TrimEnd() }

# Which licence a file holds, from its name first, then its words.
function Get-Kind([IO.FileInfo]$file) {
    $n = $file.Name.ToUpperInvariant()
    if ($n -like 'NOTICE*') { return 'NOTICE' }
    if ($n -like '*MIT*') { return 'MIT' }
    if ($n -like '*APACHE*') { return 'Apache-2.0' }
    if ($n -like '*ZLIB*') { return 'Zlib' }
    if ($n -like '*UNICODE*') { return 'Unicode-3.0' }
    if ($n -like '*BSD*') { return 'BSD' }
    if ($n -like 'UNLICENSE*') { return 'Unlicense' }
    $t = Read-Text $file.FullName
    if ($t -match 'Permission is hereby granted, free of charge') { return 'MIT' }
    if ($t -match 'Apache License' -and $t -match 'Version 2\.0') { return 'Apache-2.0' }
    if ($t -match "provided 'as-is'" -and $t -match 'plainly marked') { return 'Zlib' }
    if ($t -match 'Permission to use, copy, modify, and/or distribute this software') { return 'ISC' }
    if ($t -match 'Redistribution and use in source and binary forms') { return 'BSD' }
    if ($t -match 'UNICODE LICENSE') { return 'Unicode-3.0' }
    if ($t -match 'free and unencumbered software released into the public domain') { return 'Unlicense' }
    return 'unknown'
}

# The licence(s) to use from an SPDX expression: one per AND part, the preferred alternative of each OR part that the
# crate ships a text for (else the preferred one).
$preference = 'MIT', 'BSD-3-Clause', 'BSD-2-Clause', 'ISC', 'Zlib', 'Apache-2.0', 'Unicode-3.0', 'Unlicense'
function Select-Licences([string]$expr, $files) {
    $expr = $expr -replace '/', ' OR '
    foreach ($part in ($expr -split '\s+AND\s+')) {
        $alts = ($part.Trim('() ') -split '\s+OR\s+') | ForEach-Object { $_.Trim('() ') }
        $ok = $preference | Where-Object { $alts -contains $_ }
        if (-not $ok) { throw "no permissive licence to choose in '$expr'" }
        $shipped = $ok | Where-Object { $files.ContainsKey(($_ -replace '^BSD-.*', 'BSD')) } | Select-Object -First 1
        if ($shipped) { $shipped } else { @($ok)[0] }
    }
}

$fallbacks = @()
$unknown = @()
$sb = New-Object System.Text.StringBuilder
function Add([string]$text) { [void]$sb.Append($text).Append("`n") }
$rule = '=' * 100

Add 'THIRD-PARTY NOTICES'
Add ''
Add "$($root.name) $($root.version) is released under the MIT License (see LICENSE and NOTICE). Its programs for Windows,"
Add 'Linux and macOS contain the third-party software listed below, each under the licence named; not every library is in'
Add 'each program. Where a library is offered under a choice of licences, the one it is used under here is named. No GPL,'
Add 'LGPL or AGPL code is included.'
Add ''
Add 'This file is generated by scripts/third-party-notices.ps1 for these targets:'
Add ($targets -join ', ')
Add ''

Add $rule
Add 'Ubuntu Sans (the user interface font, embedded unmodified), by Canonical Ltd.'
Add 'Licence: Ubuntu Font Licence 1.0'
Add $rule
Add (Read-Text (Join-Path $repo 'assets\fonts\UbuntuSans-LICENCE.txt'))
Add ''

Add $rule
Add 'The Rust standard library'
Add 'Licence: Apache-2.0 OR MIT, used under MIT. Copyright: The Rust Project Developers (https://thanks.rust-lang.org).'
Add 'Its full copyright notices, including the code from other projects it contains, are the Rust project''s'
Add 'COPYRIGHT-library.html, distributed with this program as rust-std-COPYRIGHT.html.'
Add $rule
Add ((Read-Text (Join-Path $templates 'MIT.txt')) -replace 'Copyright \(c\) <year> <copyright holders>', 'Copyright (c) The Rust Project Developers')
Add ''

foreach ($p in $packages) {
    $dir = Split-Path -Parent $p.manifest_path
    $files = @{}
    Get-ChildItem -LiteralPath $dir -File | Where-Object { $_.Name -match '^(LICEN[CS]E|COPYING|COPYRIGHT|NOTICE|UNLICENSE)' } |
        Sort-Object Name | ForEach-Object {
            $k = Get-Kind $_
            if ($k -eq 'unknown') { $script:unknown += "$($p.name) $($p.version): $($_.Name)" }
            if (-not $files.ContainsKey($k)) { $files[$k] = @() }
            $files[$k] += $_
        }
    $chosen = @(Select-Licences $p.license $files)
    $used = ($chosen | ForEach-Object { $_ }) -join ' AND '
    Add $rule
    $repoUrl = if ($p.repository) { "  $($p.repository)" } else { '' }
    Add "$($p.name) $($p.version)$repoUrl"
    $how = if ($used -eq $p.license) { $p.license } else { "$($p.license), used under $used" }
    Add "Licence: $how"
    Add $rule
    foreach ($lic in $chosen) {
        $key = $lic -replace '^BSD-.*', 'BSD'
        if ($files.ContainsKey($key)) {
            foreach ($f in $files[$key]) { Add (Read-Text $f.FullName); Add '' }
        } else {
            $named = $p.authors -and $p.authors.Count
            $holders = if ($named) { ($p.authors | ForEach-Object { $_ -replace '\s*<[^>]*>', '' }) -join ', ' } else { "the $($p.name) developers" }
            $text = switch ($lic) {
                'Zlib' { "Copyright (c) $holders`n`n$zlib" }
                'MIT' { (Read-Text (Join-Path $templates 'MIT.txt')) -replace 'Copyright \(c\) <year> <copyright holders>', "Copyright (c) $holders" }
                default { "Copyright (c) $holders`n`n" + (Read-Text (Join-Path $templates "$lic.txt")) }
            }
            if ($named) {
                Add "(This library ships no $lic licence file; the standard $lic text follows, with its authors as named in its"
                Add 'package information.)'
            } else {
                Add "(This library ships no $lic licence file and names no authors; the standard $lic text follows, with its"
                Add 'developers as the copyright holders.)'
            }
            Add ''
            Add $text.TrimEnd()
            Add ''
            $fallbacks += "$($p.name) $($p.version): $lic"
        }
    }
    if ($files.ContainsKey('NOTICE')) {
        foreach ($f in $files['NOTICE']) { Add "NOTICE ($($f.Name)):"; Add (Read-Text $f.FullName); Add '' }
    }
}

[IO.File]::WriteAllText($out, $sb.ToString().TrimEnd() + "`n", (New-Object System.Text.UTF8Encoding $false))
"wrote $out : $($packages.Count) libraries, $([math]::Round((Get-Item $out).Length / 1KB)) KB"
if ($fallbacks) { "standard text used (no licence file shipped):"; $fallbacks | ForEach-Object { "  $_" } }
if ($unknown) { "licence-like files not recognised (not included; look at them):"; $unknown | ForEach-Object { "  $_" } }
