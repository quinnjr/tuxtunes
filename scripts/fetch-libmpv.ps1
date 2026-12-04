# Fetch a prebuilt libmpv for Windows builds into src-tauri/mpv.
#
# TuxTunes links libmpv; Linux gets it from the system package manager,
# Windows has no such thing. This pulls the `mpv-dev` archive from
# shinchiro/mpv-winbuild-cmake (the build mpv.io links for Windows) and
# unpacks libmpv-2.dll, libmpv.dll.a and the headers where build.rs
# looks for them (override with TUXTUNES_MPV_DIR).
#
# Usage: pwsh scripts/fetch-libmpv.ps1 [-Tag 20261204] [-Force]
# Requires 7-Zip (7z on PATH or in Program Files).

[CmdletBinding()]
param(
    # Release tag to fetch; defaults to the latest release.
    [string]$Tag = 'latest',
    # Re-download even when src-tauri/mpv already holds a libmpv.
    [switch]$Force
)

$ErrorActionPreference = 'Stop'

$root = Split-Path -Parent $PSScriptRoot
$dest = Join-Path $root 'src-tauri/mpv'

if (-not $Force -and (Test-Path (Join-Path $dest 'libmpv-2.dll'))) {
    Write-Host "libmpv already present in $dest (use -Force to refetch)"
    exit 0
}

$sevenZip = (Get-Command 7z -ErrorAction SilentlyContinue).Source
if (-not $sevenZip) {
    $candidate = Join-Path $env:ProgramFiles '7-Zip/7z.exe'
    if (Test-Path $candidate) { $sevenZip = $candidate }
}
if (-not $sevenZip) { throw '7-Zip is required to unpack the libmpv archive (winget install 7zip.7zip)' }

$api = 'https://api.github.com/repos/shinchiro/mpv-winbuild-cmake/releases'
$url = if ($Tag -eq 'latest') { "$api/latest" } else { "$api/tags/$Tag" }
$headers = @{ 'User-Agent' = 'tuxtunes-build' }
if ($env:GITHUB_TOKEN) { $headers['Authorization'] = "Bearer $env:GITHUB_TOKEN" }
$release = Invoke-RestMethod -Uri $url -Headers $headers

# The plain x86_64 build, not the x86_64-v3 (AVX2-only) variant.
$asset = $release.assets |
    Where-Object { $_.name -match '^mpv-dev-x86_64-\d{8}-git-[0-9a-f]+\.7z$' } |
    Select-Object -First 1
if (-not $asset) { throw "no mpv-dev-x86_64 asset in release $($release.tag_name)" }

$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("tuxtunes-libmpv-" + [guid]::NewGuid())
New-Item -ItemType Directory -Path $tmp | Out-Null
try {
    $archive = Join-Path $tmp $asset.name
    Write-Host "Downloading $($asset.name) ($($release.tag_name))"
    Invoke-WebRequest -Uri $asset.browser_download_url -OutFile $archive -Headers @{ 'User-Agent' = 'tuxtunes-build' }

    $unpacked = Join-Path $tmp 'x'
    & $sevenZip x -y "-o$unpacked" $archive | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "7-Zip failed with exit code $LASTEXITCODE" }
    if (-not (Test-Path (Join-Path $unpacked 'libmpv-2.dll'))) { throw 'archive has no libmpv-2.dll' }

    if (Test-Path $dest) { Remove-Item -Recurse -Force $dest }
    New-Item -ItemType Directory -Path $dest | Out-Null
    Copy-Item -Recurse -Path (Join-Path $unpacked '*') -Destination $dest
    Write-Host "libmpv installed to $dest"
}
finally {
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}
