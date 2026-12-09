# Builds the pure-Rust desktop app and stages a portable release.
#
#   pwsh -File scripts/package.ps1            # stage + zip
#   pwsh -File scripts/package.ps1 -NoZip     # stage only
#
# Output:
#   release/Awitize/awitize.exe          the window
#   release/Awitize/music-api.exe        the sidecar it starts on demand
#   release/Awitize-<version>-win.zip    the asset the self-updater looks for
param(
  [switch]$NoZip,
  [string]$Configuration = "release"
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)

function Get-Version {
  $manifest = Get-Content (Join-Path $root "apps/desktop-rust/Cargo.toml") -Raw
  if ($manifest -match '(?m)^version\s*=\s*"([^"]+)"') { return $Matches[1] }
  throw "could not read the app version from Cargo.toml"
}

$version = Get-Version
Write-Host "[package] Awitize $version" -ForegroundColor Cyan

Write-Host "[package] building music-api sidecar" -ForegroundColor Cyan
cargo build --release --manifest-path (Join-Path $root "services/music-api/Cargo.toml")
if ($LASTEXITCODE -ne 0) { throw "sidecar build failed" }

Write-Host "[package] building desktop app" -ForegroundColor Cyan
cargo build --release --manifest-path (Join-Path $root "apps/desktop-rust/Cargo.toml")
if ($LASTEXITCODE -ne 0) { throw "desktop build failed" }

$stage = Join-Path $root "release/Awitize"
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
New-Item -ItemType Directory -Path $stage -Force | Out-Null

Copy-Item (Join-Path $root "apps/desktop-rust/target/release/awitize.exe") $stage -Force
Copy-Item (Join-Path $root "services/music-api/target/release/music-api.exe") $stage -Force

$uiMb = [math]::Round((Get-Item (Join-Path $stage "awitize.exe")).Length / 1MB, 1)
$apiMb = [math]::Round((Get-Item (Join-Path $stage "music-api.exe")).Length / 1MB, 1)
Write-Host "[package] staged release/Awitize ($uiMb MB window + $apiMb MB sidecar)" -ForegroundColor Green

if ($NoZip) { return }

$zip = Join-Path $root "release/Awitize-$version-win.zip"
if (Test-Path $zip) { Remove-Item $zip -Force }
Compress-Archive -Path (Join-Path $stage "*") -DestinationPath $zip -CompressionLevel Optimal
$zipMb = [math]::Round((Get-Item $zip).Length / 1MB, 1)
Write-Host "[package] wrote release/Awitize-$version-win.zip ($zipMb MB)" -ForegroundColor Green
Write-Host "[package] attach that zip to the GitHub release tagged v$version so the in-app updater can find it." -ForegroundColor Yellow
