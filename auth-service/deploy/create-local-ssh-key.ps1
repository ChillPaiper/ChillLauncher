$ErrorActionPreference = 'Stop'
$keyDirectory = Join-Path $env:USERPROFILE '.ssh'
$keyPath = Join-Path $keyDirectory 'chilllauncher_vps_ed25519'
$publicPath = "$keyPath.pub"

if (-not (Test-Path -LiteralPath $keyDirectory)) {
    New-Item -ItemType Directory -Path $keyDirectory | Out-Null
}

$privateExists = Test-Path -LiteralPath $keyPath
$publicExists = Test-Path -LiteralPath $publicPath
if ($privateExists -xor $publicExists) {
    throw 'Incomplete ChillLauncher SSH keypair; no files were overwritten.'
}
if (-not $privateExists) {
    # Windows PowerShell 5.1 drops an empty argument to native executables;
    # literal double quotes make ssh-keygen receive an empty passphrase.
    & 'C:\Program Files\OpenSSH\ssh-keygen.exe' -q -t ed25519 -C 'codex-chilllauncher-vps' -f $keyPath -N '""'
    if ($LASTEXITCODE -ne 0) { throw "ssh-keygen failed with exit code $LASTEXITCODE" }
}

Write-Output "Private key: $keyPath"
Write-Output "Public key: $publicPath"
Get-Content -LiteralPath $publicPath
