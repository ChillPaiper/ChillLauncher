param([switch]$Deploy)
$ErrorActionPreference='Stop'
$root=Split-Path -Parent $PSScriptRoot
$work=Join-Path $PSScriptRoot '_work176/vpn-update'
New-Item -ItemType Directory -Force -Path $work | Out-Null
$env:GOCACHE=Join-Path $PSScriptRoot '_work168/go-build'
$env:GOMODCACHE=Join-Path $PSScriptRoot '_work168/go-mod'
$env:GOOS='linux'; $env:GOARCH='amd64'; $env:CGO_ENABLED='0'
Push-Location (Join-Path $root 'vpn-service')
try {
    & go build -trimpath -ldflags '-s -w' -o (Join-Path $work 'vpn-server') ./cmd/chill-vpn-server
    if($LASTEXITCODE -ne 0){throw 'VPN coordinator build failed'}
} finally {Pop-Location}
$utf8=New-Object Text.UTF8Encoding $false
[IO.File]::WriteAllText((Join-Path $work 'update.sh'),([IO.File]::ReadAllText((Join-Path $PSScriptRoot 'apply-vpn-update-176.sh')) -replace "`r`n","`n"),$utf8)
$manifest=foreach($name in @('vpn-server','update.sh')) {'{0}  {1}' -f (Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $work $name)).Hash.ToLowerInvariant(),$name}
[IO.File]::WriteAllText((Join-Path $work 'manifest.sha256'),($manifest -join "`n")+"`n",$utf8)
if(!$Deploy){Write-Output 'VPN update prepared.';return}
$options=@('-i',(Join-Path $env:USERPROFILE '.ssh/chilllauncher_vps_ed25519'),'-o','BatchMode=yes','-o','StrictHostKeyChecking=yes')
$ssh='C:\Program Files\OpenSSH\ssh.exe';$scp='C:\Program Files\OpenSSH\scp.exe';$remote='root@185.236.24.82'
$id=(Get-Date).ToUniversalTime().ToString('yyyyMMddTHHmmssZ')+'-'+[Guid]::NewGuid().ToString('N').Substring(0,8)
$stage="/tmp/chilllauncher-vpn-update-$id"
& $ssh @options $remote "mkdir -m 700 $stage"
if($LASTEXITCODE -ne 0){throw 'VPN staging failed'}
foreach($name in @('vpn-server','update.sh','manifest.sha256')) {
    & $scp @options (Join-Path $work $name) "${remote}:$stage/$name"
    if($LASTEXITCODE -ne 0){throw "VPN upload failed: $name"}
}
& $ssh @options $remote "bash $stage/update.sh $id"
if($LASTEXITCODE -ne 0){throw 'VPN update failed'}
Write-Output "VPN update: $id"
