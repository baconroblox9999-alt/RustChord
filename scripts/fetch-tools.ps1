# Downloads the one bundled tool RustChord needs at runtime: yt-dlp.exe.
# (Googlevideo SABR range rules break naive HTTP downloads; yt-dlp handles them.)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$tools = Join-Path $root 'WinUI\tools'
New-Item -ItemType Directory -Force $tools | Out-Null
$dest = Join-Path $tools 'yt-dlp.exe'
if (Test-Path $dest) { Write-Host "already present: $dest"; exit 0 }
curl.exe -L -o $dest https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe
Write-Host "downloaded $dest"
& $dest --version
