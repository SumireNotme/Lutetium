# Publish one complete directory in a single rename on the same volume.
# Rebuilding the same version must never overwrite an installed working copy.
function Install-LutetiumPackage {
    param([string[]]$Files, [string]$Destination, [string]$Settings)
    $ErrorActionPreference = 'Stop'
    $dest = [IO.Path]::GetFullPath($Destination)
    if (Test-Path -LiteralPath $dest) {
        foreach ($file in $Files) {
            $installed = Join-Path $dest (Split-Path -Leaf $file)
            if ((Get-FileHash -LiteralPath $installed).Hash -ne (Get-FileHash -LiteralPath $file).Hash) {
                throw 'An existing installation differs. Keep it intact and choose a new destination.'
            }
        }
        return
    }
    $stage = $dest + '.staging-' + [guid]::NewGuid().ToString('N')
    New-Item -ItemType Directory -Path $stage | Out-Null
    foreach ($file in $Files) {
        $path = Join-Path $stage (Split-Path -Leaf $file)
        Copy-Item -LiteralPath $file -Destination $path
        if ((Get-FileHash -LiteralPath $path).Hash -ne (Get-FileHash -LiteralPath $file).Hash) {
            throw 'Portable file mismatch. Check protection history and package integrity.'
        }
    }
    if ($Settings) {
        $data = Join-Path $stage 'data'
        New-Item $data -ItemType Directory | Out-Null
        Copy-Item -LiteralPath $Settings -Destination "$data\settings.toml"
        if ((Get-FileHash -LiteralPath "$data\settings.toml").Hash -ne (Get-FileHash -LiteralPath $Settings).Hash) {
            throw 'Settings mismatch'
        }
    }
    [IO.Directory]::Move($stage, $dest)
}
