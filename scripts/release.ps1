param([switch]$StageOnly, [switch]$CarrySettings)
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path -Parent $PSScriptRoot)
. "$PSScriptRoot\env.ps1"
. "$PSScriptRoot\install-portable.ps1"
$target = 'x86_64-pc-windows-msvc'
# Remap absolute compiler paths in panic locations, including Cargo's registry.
$paths = @($PWD.Path, $env:CARGO_HOME, $env:RUSTUP_HOME, $env:USERPROFILE) | Where-Object { $_ }
$flags = @('-C','target-feature=+crt-static') + @($paths | ForEach-Object { "--remap-path-prefix=$_=." })
$oldFlags = $env:CARGO_ENCODED_RUSTFLAGS
$env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]31
try {
    cargo build --locked --release --target $target --workspace
    if ($LASTEXITCODE) {throw 'Build failed'}
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $oldFlags
}
$out = Join-Path $PWD 'work\package-1.0.0'
$portable = Join-Path $PWD 'dist\Lutetium-1.0.0'
New-Item dist -ItemType Directory -Force | Out-Null
New-Item $out -ItemType Directory -Force | Out-Null
if (Get-Process -Name 'lutetium','lutetium-engine' -ErrorAction SilentlyContinue) {
    throw 'Exit Lutetium from its tray before updating the portable folder.'
}
python -X utf8 scripts/notices.py "$out\THIRD-PARTY.txt"
if ($LASTEXITCODE) {throw 'Notice audit failed'}
Copy-Item "target\$target\release\lutetium.exe" "$out\Lutetium.exe" -Force
Copy-Item "target\$target\release\lutetium-engine.exe" "$out\lutetium-engine.exe" -Force
Copy-Item LICENSE "$out\LICENSE.txt" -Force
Copy-Item docs\START.txt "$out\START.txt" -Force
# Only ship explicit files, never data, logs, the tools directory or test artifacts.
$files = 'Lutetium.exe','lutetium-engine.exe','THIRD-PARTY.txt','LICENSE.txt','START.txt' |
    ForEach-Object {Join-Path $out $_}
$name = 'Lutetium-1.0.0-win-x64'
$archive = Join-Path $out "$name.zip"
Compress-Archive -LiteralPath $files -DestinationPath $archive -Force
$zip = [System.IO.Compression.ZipFile]::OpenRead($archive)
try {
    if ($zip.Entries.Count -ne $files.Count) {throw 'Unexpected ZIP contents'}
    foreach ($path in $files) {
        $leaf = Split-Path -Leaf $path
        $entry = $zip.GetEntry($leaf)
        if (-not $entry) {throw "Missing $leaf in ZIP"}
        $stream = $entry.Open()
        try {
            $hash = (Get-FileHash -InputStream $stream).Hash
            if ($hash -ne (Get-FileHash -LiteralPath $path).Hash) {throw "ZIP mismatch for $leaf"}
        } finally { $stream.Dispose() }
    }
} finally { $zip.Dispose() }
if (Get-Process -Name 'lutetium','lutetium-engine' -ErrorAction SilentlyContinue) {
    throw 'Exit Lutetium before installing the verified package.'
}
$hashes = Get-FileHash -LiteralPath ($files + $archive)
$hashes | ForEach-Object { "$($_.Hash)  $(Split-Path -Leaf $_.Path)" } |
    Set-Content -Encoding ascii "$out\$name.sha256"
if (!$StageOnly) {
    $settings = if ($CarrySettings) { Join-Path $PWD 'dist\Lutetium-0.2.1\data\settings.toml' }
    Install-LutetiumPackage -Files $files -Destination $portable -Settings $settings
    foreach ($suffix in '.zip','.sha256') {
        $item = $name + $suffix
        $tmp = Join-Path $PWD "dist\$item.tmp"
        Copy-Item -LiteralPath "$out\$item" -Destination $tmp -Force
        if ((Get-FileHash -LiteralPath $tmp).Hash -ne (Get-FileHash -LiteralPath "$out\$item").Hash) {
            throw 'Staged distribution file mismatch'
        }
        [IO.File]::Move($tmp, (Join-Path $PWD "dist\$item"), $true)
    }
}
Get-Content "$out\$name.sha256"
