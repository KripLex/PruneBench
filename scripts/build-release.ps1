#requires -Version 7.3
[CmdletBinding()]
param([switch]$Offline)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$target = Join-Path $root 'target/portable'
$triple = 'x86_64-pc-windows-msvc'
if (!$IsWindows) { throw 'Windows x64 toolchain required.' }
if ($env:CARGO_ENCODED_RUSTFLAGS -or $env:RUSTFLAGS) {
    throw 'Clear custom Rust flags before packaging.'
}
$originalStrip = $env:CARGO_PROFILE_RELEASE_STRIP
Push-Location $root
try {
    $cargoHome = $env:CARGO_HOME ?? "$HOME\.cargo"
    $rustupHome = $env:RUSTUP_HOME ?? "$HOME\.rustup"
    $paths = [ordered]@{
        home = $HOME
        toolchain = $rustupHome
        cargo = $cargoHome
        dependencies = "$cargoHome\registry\src"
        workspace = $root
        output = $target
    }
    $flags = foreach ($key in $paths.Keys) {
        $path = [IO.Path]::GetFullPath($paths[$key])
        "--remap-path-prefix=$path=/src/$key"
        "--remap-path-prefix=$($path.Replace('\','/'))=/src/$key"
    }
    $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]31
    $env:CARGO_PROFILE_RELEASE_STRIP = 'symbols'
    $options = @('--release','--locked','--target',$triple,'--target-dir',$target)
    if ($Offline) { $options += '--offline' }
    cargo rustc @options --bin PruneBench -- -C link-arg=/DEBUG:NONE
    if ($LASTEXITCODE) { throw 'Release build failed.' }
    $exe = Join-Path $target "$triple/release/PruneBench.exe"
    $version = (Get-Content Cargo.toml | Select-String '^version = "([0-9.]+)"').Matches[0].Groups[1].Value
    $files = @('PruneBench.exe','README.md','docs/guide.md','docs/build.md',
        "docs/releases/v$version.md",'Mate70ProPlus-HDC-预装应用分析.md',
        'MatePad-MRX-W09-系统应用分析.md','assets/prunebench.png',
        'assets/prunebench.ico','assets/prunebench-smart-debloat.png')
    $out = Join-Path $root 'dist/hardened'
    $name = 'PruneBench-Windows-x64.zip'
    $stage = Join-Path $target "$([guid]::NewGuid()).zip"
    $zip = [IO.Compression.ZipFile]::Open($stage, 'Create')
    try {
        foreach ($file in $files) {
            $source = if ($file -eq 'PruneBench.exe') { $exe } else { Join-Path $root $file }
            [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $source, $file)
        }
    } finally { $zip.Dispose() }

    # Inspect the distributed bytes, including unaligned UTF-16LE strings in PE sections.
    $blocked = @($paths.Values) + @($env:USERPROFILE, $env:TEMP, $env:TMP)
    $patterns = foreach ($dir in $blocked) {
        if ($dir) { [regex]::Escape([IO.Path]::GetFullPath($dir).Replace('\','/').TrimEnd('/') + '/') }
    }
    $patterns += '[a-z]:/(?:users|documents and settings)/|[.]cargo/registry/src/|[.]pdb\b'
    $leak = [regex]::new(($patterns -join '|'), 'IgnoreCase,CultureInvariant')
    $zip = [IO.Compression.ZipFile]::OpenRead($stage)
    try {
        if ($zip.Entries.Count -ne $files.Count) { throw 'Unexpected archive contents.' }
        foreach ($file in $files) {
            $entry = $zip.GetEntry($file)
            if (!$entry -or !$entry.Length) { throw "Missing or empty entry $file" }
            $stream = $entry.Open()
            try {
                $bytes = [byte[]]::new($entry.Length)
                $stream.ReadExactly($bytes, 0, $bytes.Length)
            } finally { $stream.Dispose() }
            foreach ($offset in -1,0,1) {
                $s = if ($offset -lt 0) { [Text.Encoding]::UTF8.GetString($bytes) }
                     else { [Text.Encoding]::Unicode.GetString($bytes,$offset,$bytes.Length-$offset) }
                if ($leak.IsMatch($s.Replace('\','/'))) { throw "Local build path or PDB reference in $file" }
            }
            if ($file -eq 'PruneBench.exe') {
                $hash = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($bytes))
                if ($hash -ne (Get-FileHash -LiteralPath $exe).Hash) { throw 'EXE checksum mismatch.' }
            }
        }
    } finally { $zip.Dispose() }
    [void][IO.Directory]::CreateDirectory($out)
    $digest = (Get-FileHash -LiteralPath $stage).Hash.ToLowerInvariant()
    Copy-Item -LiteralPath $exe -Destination $out -Force
    Move-Item -LiteralPath $stage -Destination (Join-Path $out $name) -Force
    Set-Content -LiteralPath (Join-Path $out "$name.sha256") -Value "$digest  $name" -Encoding ascii
    Write-Host "Verified $($files.Count) entries in $out\$name (SHA-256 $digest)"
}
finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $null
    $env:CARGO_PROFILE_RELEASE_STRIP = $originalStrip
    Pop-Location
}
