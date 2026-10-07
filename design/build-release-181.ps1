$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path -Parent $PSScriptRoot
Set-Location -LiteralPath $projectRoot

$cargoDir = 'C:\Users\Chill\.cargo\bin'
$nodeDir = 'C:\Users\Chill\.cache\codex-runtimes\codex-primary-runtime\dependencies\node\bin'
$env:PATH = "$cargoDir;$nodeDir;$env:PATH"
$nodeBinary = Join-Path $nodeDir 'node.exe'
$cargoBinary = Join-Path $cargoDir 'cargo.exe'

$signature=Get-AuthenticodeSignature -LiteralPath (Join-Path $projectRoot 'vpn-service/adapter/wintun.dll')
if($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch 'WireGuard') { throw 'Bundled Wintun signature is invalid' }
$env:GOCACHE=Join-Path $projectRoot 'design/_work168/go-build'
$env:GOMODCACHE=Join-Path $projectRoot 'design/_work168/go-mod'
$env:GOOS='windows'
$env:GOARCH='amd64'
Push-Location -LiteralPath (Join-Path $projectRoot 'vpn-service')
try {
    & go build -trimpath -ldflags '-s -w -H=windowsgui' -o '../src-tauri/embedded/chill-vpn-helper.exe' ./cmd/chill-vpn-helper
    if($LASTEXITCODE -ne 0) { throw 'VPN helper build failed' }
} finally { Pop-Location }

& $nodeBinary 'node_modules/@tauri-apps/cli/tauri.js' build --no-bundle
if ($LASTEXITCODE -ne 0) { throw 'Launcher build failed' }

& $cargoBinary build --offline --release --manifest-path 'uninstaller/Cargo.toml'
if ($LASTEXITCODE -ne 0) { throw 'Uninstaller build failed' }

$env:CHILL_INSTALLER_LAUNCHER_PATH = Join-Path $projectRoot 'src-tauri/target/release/craft-launcher.exe'
$env:CHILL_INSTALLER_UNINSTALLER_PATH = Join-Path $projectRoot 'uninstaller/target/release/uninstaller.exe'
& $cargoBinary build --offline --release --manifest-path 'installer/src-tauri/Cargo.toml'
if ($LASTEXITCODE -ne 0) { throw 'Custom installer build failed' }

$releaseDir = Join-Path $projectRoot 'release-1.8.1'
New-Item -ItemType Directory -Force -Path $releaseDir | Out-Null
$portable = Join-Path $releaseDir 'ChillLauncher.exe'
$setup = Join-Path $releaseDir 'ChillLauncher-Setup-1.8.1.exe'
Copy-Item -LiteralPath $env:CHILL_INSTALLER_LAUNCHER_PATH -Destination $portable -Force
Copy-Item -LiteralPath (Join-Path $projectRoot 'installer/src-tauri/target/release/installer.exe') -Destination $setup -Force
Copy-Item -LiteralPath (Join-Path $projectRoot 'vpn-service/adapter/WINTUN-LICENSE.txt') -Destination (Join-Path $releaseDir 'Wintun-LICENSE.txt') -Force

$siteReleaseDir = Join-Path $projectRoot 'download-site-beta/release-1.8.1'
New-Item -ItemType Directory -Force -Path $siteReleaseDir | Out-Null
Copy-Item -LiteralPath $portable -Destination (Join-Path $siteReleaseDir 'ChillLauncher.exe') -Force
Copy-Item -LiteralPath $setup -Destination (Join-Path $siteReleaseDir 'ChillLauncher-Setup-1.8.1.exe') -Force

Get-Item -LiteralPath $portable,$setup | Select-Object FullName,Length
Get-FileHash -Algorithm SHA256 -LiteralPath $portable,$setup | Select-Object Path,Hash
