# Deploys the GUST/WISP download relay (vpn-service/cmd/chill-wisp-server) to the VPS behind Caddy.
# Without switches it only builds and checks the package. -Deploy installs or updates it.
# -VerifyLive downloads the Minecraft version manifest through wss://wisp.chillpaiper.ru/ after the
# DNS record exists (grey cloud: WebSocket downloads must not go through the Cloudflare proxy).
param([switch]$Deploy, [switch]$VerifyLive)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if ($Deploy -and $VerifyLive) { throw 'Choose one mode: -Deploy or -VerifyLive' }

$projectRoot = Split-Path -Parent $PSScriptRoot
$serviceRoot = Join-Path $projectRoot 'vpn-service'
$server = '185.236.24.82'
$domain = 'wisp.chillpaiper.ru'
$expectedFingerprint = 'SHA256:YOqzOIM1MktAhnvAlhZLMNJoFkVjLLsRcpvfjhazSAY'
. (Join-Path $PSScriptRoot 'toolchain.ps1')

if ($VerifyLive) {
    Push-Location $serviceRoot
    try {
        & $Tools.go run ./cmd/chill-wisp-smoke -endpoint "wss://$domain/"
        if ($LASTEXITCODE -ne 0) { throw "The relay at wss://$domain/ did not deliver the version manifest" }
    } finally { Pop-Location }
    return
}

$id = [DateTime]::UtcNow.ToString('yyyyMMddTHHmmssZ') + '-' +
    ([guid]::NewGuid().ToString('N').Substring(0, 8))
$stageRoot = Join-Path $env:TEMP "chill-wisp-$id"
$stage = Join-Path $stageRoot 'service'
$archive = Join-Path $stageRoot 'service.tar'
$knownHosts = Join-Path $stageRoot 'known_hosts'
$remoteArchive = "/tmp/chilllauncher-wisp-$id.tar"
$remoteApply = "/tmp/chilllauncher-wisp-$id.sh"
New-Item -ItemType Directory -Force -Path $stage | Out-Null
try {
    Push-Location $serviceRoot
    try {
        & $Tools.go test -count=1 ./wisp/
        if ($LASTEXITCODE -ne 0) { throw 'WISP relay tests failed' }
        $env:GOOS = 'linux'; $env:GOARCH = 'amd64'; $env:CGO_ENABLED = '0'
        & $Tools.go build -trimpath -ldflags '-s -w' -o (Join-Path $stage 'wisp-server') ./cmd/chill-wisp-server
        if ($LASTEXITCODE -ne 0) { throw 'WISP relay build failed' }
    } finally {
        Remove-Item Env:GOOS, Env:GOARCH, Env:CGO_ENABLED -ErrorAction SilentlyContinue
        Pop-Location
    }
    $utf8 = [Text.UTF8Encoding]::new($false)
    foreach ($name in @('Caddyfile', 'chilllauncher-wisp.service')) {
        $text = (Get-Content -LiteralPath (Join-Path $serviceRoot "deploy/wisp/$name") -Raw).Replace("`r", '')
        [IO.File]::WriteAllText((Join-Path $stage $name), $text, $utf8)
    }
    $files = @('wisp-server', 'Caddyfile', 'chilllauncher-wisp.service')
    $manifest = foreach ($name in $files) {
        '{0}  {1}' -f (Get-FileHash -LiteralPath (Join-Path $stage $name) -Algorithm SHA256).Hash.ToLowerInvariant(), $name
    }
    [IO.File]::WriteAllText((Join-Path $stage 'SHA256SUMS'), (($manifest -join "`n") + "`n"), $utf8)
    & tar.exe -cf $archive -C $stage .
    if ($LASTEXITCODE -ne 0) { throw 'WISP relay packaging failed' }
    $applyStaged = Join-Path $stageRoot 'apply.sh'
    [IO.File]::WriteAllText($applyStaged, (Get-Content -LiteralPath (Join-Path $PSScriptRoot 'apply-wisp.sh') -Raw).Replace("`r", ''), $utf8)
    if (-not $Deploy) {
        Write-Host "WISP relay package built and checked (not deployed; pass -Deploy to install)."
        return
    }

    $hostKey = & $Tools.keyscan -T 10 -t ed25519 $server 2>$null
    if ($LASTEXITCODE -ne 0 -or -not $hostKey) { throw 'Could not scan the VPS host key' }
    [IO.File]::WriteAllLines($knownHosts, [string[]]$hostKey, [Text.Encoding]::ASCII)
    $fingerprint = & $Tools.keygen -lf $knownHosts
    if ($LASTEXITCODE -ne 0 -or $fingerprint -notmatch [regex]::Escape($expectedFingerprint)) {
        throw 'VPS SSH host key changed'
    }
    $options = @('-i', $Tools.sshKey, '-o', 'BatchMode=yes', '-o', 'StrictHostKeyChecking=yes',
        '-o', "UserKnownHostsFile=$knownHosts", '-o', 'ConnectTimeout=10')
    $remote = "root@$server"
    & $Tools.scp @options $archive "${remote}:$remoteArchive"
    if ($LASTEXITCODE -ne 0) { throw 'Could not upload the relay archive' }
    & $Tools.scp @options $applyStaged "${remote}:$remoteApply"
    if ($LASTEXITCODE -ne 0) { throw 'Could not upload the relay apply script' }
    $applyHash = (Get-FileHash -LiteralPath $applyStaged -Algorithm SHA256).Hash.ToLowerInvariant()
    $command = "printf '%s  %s\n' '$applyHash' '$remoteApply' | sha256sum --status -c - && bash $remoteApply $id"
    & $Tools.ssh @options $remote "$command < /dev/null; status=`$?; rm -f $remoteApply; exit `$status"
    if ($LASTEXITCODE -ne 0) { throw 'WISP relay deployment failed; the previous state was restored' }
    Write-Host "After $domain points to $server (DNS only), run: .\design\deploy-wisp.ps1 -VerifyLive"
} finally {
    $tempPrefix = [IO.Path]::GetFullPath($env:TEMP).TrimEnd('\') + '\'
    $resolved = [IO.Path]::GetFullPath($stageRoot)
    if ($resolved.StartsWith($tempPrefix, [StringComparison]::OrdinalIgnoreCase) -and
        $resolved -match '\\chill-wisp-[0-9]{8}T[0-9]{6}Z-[a-f0-9]{8}$') {
        Remove-Item -LiteralPath $resolved -Recurse -Force -ErrorAction SilentlyContinue
    }
}
