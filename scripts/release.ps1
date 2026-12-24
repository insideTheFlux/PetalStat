# Builds the Windows release zip in dist\: the exe(s), a short README, the licence files and checksums. It is for the
# kind of processor the machine has: x64 (Intel, AMD) or arm64.
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\release.ps1 [-BasicOnly] [-SkipChecks] [-AllowDirty]
#
# In order, stopping at the first problem:
#  1. Refuses uncommitted changes (the zip should match a commit), unless -AllowDirty.
#  2. Runs the quality gates (fmt, clippy and tests, also for the `sensors` build; clippy for the unshipped `pawnio`
#     build, so it keeps compiling for others), unless -SkipChecks.
#  3. Regenerates THIRD-PARTY-NOTICES.txt and stops if it changed (look at it and commit it first).
#  4. Builds the basic exe and, unless -BasicOnly, the `sensors` exe (HWiNFO) with `cargo build --release --locked` in
#     target\dist, so target\release (where a copy may be running) is not touched. Checks that each is a windowed
#     program with its icon and answers --list-themes.
#  5. Stages <bin>-<version>\: the exe(s), README.txt (written here), LICENSE.txt, NOTICE.txt, THIRD-PARTY-NOTICES.txt,
#     the toolchain's COPYRIGHT-library.html as rust-std-COPYRIGHT.html, the Lotus and Plumeria frames
#     (data\lotus, data\plumeria, required; data\pawnio is never shipped), and SHA256SUMS.txt for all of them.
#  6. Zips the folder to dist\<bin>-<version>-windows-<x64 or arm64>.zip and writes the zip's checksum next to it.
# The `pawnio` build is never shipped (admin rights, narrow hardware, separate LGPL module files). Nothing is signed,
# uploaded or published by this script.
param([switch]$BasicOnly, [switch]$SkipChecks, [switch]$AllowDirty)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot

function Say([string]$text) { Write-Host "== $text" -ForegroundColor Cyan }

# Runs a native command, shows its output, stops on a non-zero exit code.
function Invoke-Step([string]$what, [scriptblock]$command) {
    Say $what
    $saved = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try { & $command 2>&1 | ForEach-Object { Write-Host "   $_" } } finally { $ErrorActionPreference = $saved }
    if ($LASTEXITCODE -ne 0) { throw "$what failed (exit code $LASTEXITCODE)" }
}

function Get-Match([string]$text, [string]$pattern, [string]$what) {
    $m = [regex]::Match($text, $pattern)
    if (-not $m.Success) { throw "could not find $what in the sources" }
    $m.Groups[1].Value
}

# A Windows exe's subsystem from its PE header: 2 = windowed program, 3 = console program.
function Get-Subsystem([string]$path) {
    $bytes = [IO.File]::ReadAllBytes($path)
    $pe = [BitConverter]::ToInt32($bytes, 60)
    [BitConverter]::ToUInt16($bytes, $pe + 92)
}

function Write-Utf8([string]$path, [string]$text) {
    [IO.File]::WriteAllText($path, $text, (New-Object System.Text.UTF8Encoding $false))
}

Push-Location $repo
try {
    # Names from the sources, so the script follows a rename.
    $cargoToml = Get-Content -Raw Cargo.toml
    $version = Get-Match $cargoToml '(?m)^version\s*=\s*"([^"]+)"' 'the package version'
    $bin = Get-Match $cargoToml '(?ms)^\[\[bin\]\]\s*\r?\nname\s*=\s*"([^"]+)"' 'the [[bin]] name'
    $display = Get-Match (Get-Content -Raw src\lib.rs) 'pub const APP_NAME: &str = "([^"]+)"' 'APP_NAME'
    $settingsFolder = Get-Match (Get-Content -Raw src\platform\windows\mod.rs) 'fn settings_dir[\s\S]*?\.join\("([^"]+)"\)' 'the settings folder'
    $runValue = Get-Match (Get-Content -Raw src\platform\windows\startup.rs) 'VALUE_NAME: &str = "([^"]+)"' 'the Run value name'
    $folderName = "$bin-$version"
    # Rust builds for the machine it runs on.
    $machine = [string]((rustc -vV) -match '^host: ') -replace '^host: ', ''
    switch -Wildcard ($machine) {
        'x86_64-*' { $processor = 'x64'; $windows = 'Windows (64-bit, Intel and AMD)' }
        'aarch64-*' { $processor = 'arm64'; $windows = 'Windows on ARM (64-bit)' }
        default { throw "no release for $machine" }
    }
    $zipName = "$folderName-windows-$processor.zip"
    Say "$display $version ($bin): $zipName"

    # 1. A clean working tree.
    $dirty = @(git status --porcelain)
    if ($dirty.Count -and -not $AllowDirty) {
        throw "uncommitted changes:`n$($dirty -join "`n")`nCommit them first, or pass -AllowDirty."
    }
    $commit = (git rev-parse --short HEAD).Trim()
    if ($dirty.Count) { $commit += ' with uncommitted changes' }

    # 2. Quality gates.
    if (-not $SkipChecks) {
        Invoke-Step 'cargo fmt --check' { cargo fmt --check }
        Invoke-Step 'cargo clippy' { cargo clippy -q --all-targets -- -D warnings }
        Invoke-Step 'cargo test' { cargo test -q }
        if (-not $BasicOnly) {
            Invoke-Step 'cargo clippy --features sensors' { cargo clippy -q --all-targets --features sensors -- -D warnings }
            Invoke-Step 'cargo test --features sensors' { cargo test -q --features sensors }
        }
        # Not shipped and not run here, but other builders use it: it must keep compiling.
        Invoke-Step 'cargo clippy --features pawnio' { cargo clippy -q --all-targets --features pawnio -- -D warnings }
    }

    # 3. Third-party notices up to date.
    Say 'THIRD-PARTY-NOTICES.txt'
    & (Join-Path $PSScriptRoot 'third-party-notices.ps1') | ForEach-Object { Write-Host "   $_" }
    if (@(git status --porcelain -- THIRD-PARTY-NOTICES.txt).Count -and -not $AllowDirty) {
        throw 'THIRD-PARTY-NOTICES.txt changed (the dependencies changed): look at it, commit it, run again.'
    }

    # 4. Build.
    $targetDir = Join-Path $repo 'target\dist'
    $stageRoot = Join-Path $targetDir 'stage'
    $stage = Join-Path $stageRoot $folderName
    if (Test-Path $stageRoot) { Remove-Item -Recurse -Force $stageRoot }
    New-Item -ItemType Directory -Force $stage | Out-Null
    $builds = @(@{ Exe = "$bin.exe"; Features = @(); Label = 'basic' })
    if (-not $BasicOnly) { $builds += @{ Exe = "$bin-sensors.exe"; Features = @('--features', 'sensors'); Label = 'sensors' } }
    foreach ($b in $builds) {
        Invoke-Step "cargo build --release ($($b.Label))" { cargo build -q --release --locked --target-dir $targetDir $b.Features }
        $built = Join-Path $targetDir "release\$bin.exe"
        if ((Get-Subsystem $built) -ne 2) { throw "$($b.Exe) is not a windowed program (a console window would open)" }
        # build.rs goes on without the icon and the name when there is no resource compiler. They come together.
        $named = (Get-Item $built).VersionInfo.FileDescription
        if ($named -ne $display) { throw "$($b.Exe) lacks its icon and name: '$named' (is the Windows SDK installed?)" }
        # Piped on purpose: Windows PowerShell only waits for a windowed program and collects its output in a pipeline.
        $themes = (& $built --list-themes | Out-String).Trim() -replace '\s+', ' '
        if ($LASTEXITCODE -ne 0 -or $themes -notmatch '\bbloom\b') { throw "$($b.Exe) --list-themes did not answer: '$themes'" }
        Copy-Item $built (Join-Path $stage $b.Exe)
        Write-Host "   $($b.Exe): $([math]::Round((Get-Item $built).Length / 1MB, 1)) MB, windowed, themes: $themes"
    }

    # 5. Stage the rest.
    Say 'staging'
    Copy-Item LICENSE (Join-Path $stage 'LICENSE.txt')
    Copy-Item NOTICE (Join-Path $stage 'NOTICE.txt')
    Copy-Item THIRD-PARTY-NOTICES.txt $stage
    $rustDoc = Join-Path (rustc --print sysroot).Trim() 'share\doc\rust\COPYRIGHT-library.html'
    if (-not (Test-Path $rustDoc)) { throw "the Rust standard library's notices are missing: $rustDoc" }
    Copy-Item $rustDoc (Join-Path $stage 'rust-std-COPYRIGHT.html')
    # Lotus and Plumeria ship with every release: their frames are required.
    New-Item -ItemType Directory -Force (Join-Path $stage 'data') | Out-Null
    foreach ($theme in 'lotus', 'plumeria') {
        $src = Join-Path $repo "data\$theme"
        if (-not (Get-ChildItem -Recurse -File $src -Filter '*.jpg' -ErrorAction SilentlyContinue)) { throw "no $theme frames in $src" }
        Copy-Item -Recurse $src (Join-Path $stage "data\$theme")
    }
    $signed = @($builds | Where-Object { (Get-AuthenticodeSignature (Join-Path $stage $_.Exe)).Status -eq 'Valid' }).Count -eq $builds.Count
    $rustc = (rustc --version).Trim()
    $built = (Get-Date).ToUniversalTime().ToString('yyyy-MM-dd')

    $r = New-Object System.Collections.Generic.List[string]
    $r.Add("$display $version for $windows")
    $r.Add('')
    $r.Add("$display draws your computer as a living flower: one petal per CPU thread, with the load, RAM and GPU drawn")
    $r.Add('live, in four themes (Bloom, Ridge, Lotus, Plumeria). It is a Rust port of CPU Bloom by David Carr')
    $r.Add('(https://github.com/dgcarr/cpu-bloom, MIT licence).')
    $r.Add('')
    $r.Add('WHICH EXE TO RUN')
    $r.Add('')
    if ($BasicOnly) {
        $r.Add("  $bin.exe   The info panel shows the CPU, threads and cores, RAM, and the GPU's load and temperature.")
        $r.Add('  Nothing to install, no administrator rights.')
    } else {
        # Two columns: the exe names, then their descriptions, aligned whatever the names' length.
        $column = "$bin-sensors.exe".Length + 3
        $pad = ' ' * (2 + $column)
        $r.Add('  ' + "$bin.exe".PadRight($column) + 'The standard version. The info panel shows the CPU, threads and cores,')
        $r.Add($pad + 'RAM, and the GPU''s load and temperature. Nothing to install, no administrator rights.')
        $r.Add('  ' + "$bin-sensors.exe".PadRight($column) + 'Adds the CPU temperature and the CPU fans, read from HWiNFO')
        $r.Add($pad + '(https://www.hwinfo.com) while it runs with "Shared Memory Support" switched on in its')
        $r.Add($pad + 'settings. Without HWiNFO those readings are left out. No administrator rights.')
        $r.Add('')
        $r.Add('  Both use the same settings, and one runs at a time.')
    }
    $r.Add('')
    if (-not $signed) {
        $r.Add('  The exe is not signed, so on its first start Windows may show "Windows protected your PC": choose')
        $r.Add('  "More info", then "Run anyway".')
        $r.Add('')
    }
    $r.Add('USING IT')
    $r.Add('')
    $r.Add('  Keys: H info panel, P or Space pause, N next theme, A always on top, S screenshot (saved in Pictures),')
    $r.Add('  T trails (Bloom), Esc closes. The Menu button (top right) has the themes and Preferences (Start with')
    $r.Add('  Windows, Always on top). Minimising sends it to the tray icon; click the icon to bring it back.')
    $r.Add('  A small always-on-top flower: choose Show Overlay in the tray icon''s menu (the window waits in the tray;')
    $r.Add('  click the icon to swap back), or make a shortcut to the exe with --overlay after the path. Drag it to')
    $r.Add('  move it, scroll to resize it; N changes the theme, Esc closes it.')
    $r.Add('')
    $r.Add('  Lotus and Plumeria play the frames in the data folder (rendered for this project). Keep the data folder next to the exe;')
    $r.Add('  without it those themes say so, and Bloom and Ridge work as usual.')
    $r.Add('')
    $r.Add('WHAT IT WRITES, AND REMOVING IT')
    $r.Add('')
    $r.Add("  Settings: %APPDATA%\$settingsFolder\ (theme, window size, overlay position). Start with Windows adds a")
    $r.Add("  value named `"$runValue`" under HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Run, only while")
    $r.Add('  it is switched on. To remove the program: switch Start with Windows off, close it, delete this folder')
    $r.Add("  and %APPDATA%\$settingsFolder\. Nothing else is installed.")
    $r.Add('')
    $r.Add('LICENCES')
    $r.Add('')
    $r.Add('  LICENSE.txt and NOTICE.txt  this program (MIT), with the original''s copyright notice')
    $r.Add('  THIRD-PARTY-NOTICES.txt     the libraries it is built with and the Ubuntu Sans font')
    $r.Add('  rust-std-COPYRIGHT.html     the Rust standard library')
    $r.Add('')
    $r.Add('BUILD')
    $r.Add('')
    $r.Add("  Version $version, commit $commit, built $built (UTC) with $rustc.")
    foreach ($b in $builds) {
        $features = if ($b.Features.Count) { "cargo build --release --features $($b.Features[1])" } else { 'cargo build --release' }
        $r.Add("  $($b.Exe): $features")
    }
    $r.Add('  SHA256SUMS.txt lists the files'' SHA-256 checksums; in PowerShell, Get-FileHash <file> shows one.')
    Write-Utf8 (Join-Path $stage 'README.txt') (($r -join "`r`n") + "`r`n")

    $sums = Get-ChildItem -Recurse -File $stage | Sort-Object FullName | ForEach-Object {
        $rel = $_.FullName.Substring($stage.Length + 1) -replace '\\', '/'
        '{0}  {1}' -f (Get-FileHash -Algorithm SHA256 $_.FullName).Hash.ToLowerInvariant(), $rel
    }
    Write-Utf8 (Join-Path $stage 'SHA256SUMS.txt') (($sums -join "`n") + "`n")

    # 6. Zip, with the folder at its root and forward slashes in the entry names (any unzip tool reads them).
    Say 'zip'
    $dist = Join-Path $repo 'dist'
    New-Item -ItemType Directory -Force $dist | Out-Null
    $zip = Join-Path $dist $zipName
    if (Test-Path $zip) { Remove-Item -Force $zip }
    Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
    # File by file: Windows PowerShell's ZipFile.CreateFromDirectory writes backslashes into the entry names.
    $archive = [IO.Compression.ZipFile]::Open($zip, [IO.Compression.ZipArchiveMode]::Create)
    try {
        Get-ChildItem -Recurse -File $stage | Sort-Object FullName | ForEach-Object {
            $entry = "$folderName/" + ($_.FullName.Substring($stage.Length + 1) -replace '\\', '/')
            [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $_.FullName, $entry,
                [IO.Compression.CompressionLevel]::Optimal)
        }
    } finally { $archive.Dispose() }
    $archive = [IO.Compression.ZipFile]::OpenRead($zip)
    try {
        $entries = @($archive.Entries)
        $backslashed = @($entries | Where-Object { $_.FullName.Contains('\') })
    } finally { $archive.Dispose() }
    if ($backslashed.Count) { throw "the zip has entry names with backslashes, e.g. $($backslashed[0].FullName)" }
    $zipHash = (Get-FileHash -Algorithm SHA256 $zip).Hash.ToLowerInvariant()
    Write-Utf8 "$zip.sha256" "$zipHash  $zipName`n"

    Say 'done'
    Write-Host "   $zip"
    Write-Host ("   {0:N1} MB, {1} files, SHA-256 {2}" -f ((Get-Item $zip).Length / 1MB), $entries.Count, $zipHash)
    Get-ChildItem $stage | ForEach-Object { Write-Host ("     {0,-28} {1,10:N0} bytes" -f $_.Name, $(if ($_.PSIsContainer) { (Get-ChildItem -Recurse -File $_.FullName | Measure-Object Length -Sum).Sum } else { $_.Length })) }
    if (-not $signed) { Write-Host '   Not signed.' }
} finally { Pop-Location }
