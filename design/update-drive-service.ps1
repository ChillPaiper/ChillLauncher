param([switch]$Deploy)
$ErrorActionPreference='Stop'
$root=Split-Path -Parent $PSScriptRoot
$work=Join-Path $PSScriptRoot '_work168/drive'
New-Item -ItemType Directory -Force -Path $work | Out-Null
. (Join-Path $PSScriptRoot 'toolchain.ps1')
$env:GOOS='linux'; $env:GOARCH='amd64'; $env:CGO_ENABLED='0'
Push-Location (Join-Path $root 'mirror-service')
try {
    & go build -trimpath -ldflags '-s -w' -o (Join-Path $work 'mirror') .
    if($LASTEXITCODE -ne 0){throw 'Drive gateway build failed'}
} finally {Pop-Location}
$utf8=New-Object Text.UTF8Encoding $false
[IO.File]::WriteAllText((Join-Path $work 'update.sh'),([IO.File]::ReadAllText((Join-Path $PSScriptRoot 'apply-drive-update.sh')) -replace "`r`n","`n"),$utf8)
$manifest=foreach($name in @('mirror','update.sh')) {'{0}  {1}' -f (Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $work $name)).Hash.ToLowerInvariant(),$name}
[IO.File]::WriteAllText((Join-Path $work 'update.sha256'),($manifest -join "`n")+"`n",$utf8)
if(!$Deploy){Write-Output 'Drive gateway update prepared.';return}
$options=@('-i',(Join-Path $env:USERPROFILE '.ssh/chilllauncher_vps_ed25519'),'-o','BatchMode=yes','-o','StrictHostKeyChecking=yes')
$ssh=$Tools.ssh;$scp=$Tools.scp;$remote='root@185.236.24.82'
$id=(Get-Date).ToUniversalTime().ToString('yyyyMMddTHHmmssZ')+'-'+[Guid]::NewGuid().ToString('N').Substring(0,8)
$stage="/tmp/chilllauncher-drive-update-$id"
& $ssh @options $remote "mkdir -m 700 $stage"
if($LASTEXITCODE -ne 0){throw 'Drive update staging failed'}
foreach($pair in @(@('mirror','mirror'),@('update.sh','update.sh'),@('update.sha256','manifest.sha256'))) {
    & $scp @options (Join-Path $work $pair[0]) "${remote}:$stage/$($pair[1])"
    if($LASTEXITCODE -ne 0){throw "Drive update upload failed: $($pair[0])"}
}
& $ssh @options $remote "bash $stage/update.sh $id"
if($LASTEXITCODE -ne 0){throw 'Drive update failed'}
Write-Output "Drive update: $id"
