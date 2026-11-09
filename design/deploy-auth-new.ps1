# Deploys the Ely.by auth broker (auth-service/) to the new VPS behind Caddy.
# -Deploy installs or updates it. Set CHILL_ELYBY_CLIENT_ID and CHILL_ELYBY_CLIENT_SECRET
# for the first install or to rotate credentials; otherwise the server's
# /etc/chilllauncher-auth.env is kept. -VerifyLive checks public HTTPS after the DNS change.
param([switch]$Deploy, [switch]$VerifyLive)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if ($Deploy -and $VerifyLive) { throw 'Choose one mode: -Deploy or -VerifyLive' }

$projectRoot = Split-Path -Parent $PSScriptRoot
$serviceRoot = Join-Path $projectRoot 'auth-service'
$server = '194.48.143.155'
$domain = 'auth.chillpaiper.ru'
$expectedFingerprint = 'SHA256:ME2VH4n1qH/CUkB5toyDtVPN+TyHhsKd9m1MAIx9pTE'
. (Join-Path $PSScriptRoot 'toolchain.ps1')
$curl = 'C:\Windows\System32\curl.exe'
$revision = ([regex]::Match((Get-Content -LiteralPath (Join-Path $serviceRoot 'server.mjs') -Raw),
    "SERVICE_REVISION = '([^']+)'")).Groups[1].Value
if (-not $revision) { throw 'server.mjs has no SERVICE_REVISION' }

if ($VerifyLive) {
    $direct = & $curl --noproxy '*' --fail --silent --show-error --max-time 20 --resolve "${domain}:443:$server" "https://$domain/health"
    if ($LASTEXITCODE -ne 0) { throw 'The VPS does not serve auth over HTTPS yet; check DNS and Caddy certificate issuance' }
    $public = & $curl --fail --silent --show-error --max-time 20 "https://$domain/health"
    if ($LASTEXITCODE -ne 0) { throw 'Public auth endpoint is unavailable' }
    foreach ($body in @($direct, $public)) {
        if ($body -notmatch '"ok"\s*:\s*true' -or $body -notmatch [regex]::Escape("`"revision`":`"$revision`"")) {
            throw "Auth endpoint did not report revision $revision"
        }
    }
    Write-Host "Public HTTPS serves auth revision $revision from the new VPS."
    return
}

$files = @('package.json', 'server.mjs', 'server.test.mjs', 'brand-mark.png',
    'deploy/Caddyfile', 'deploy/chilllauncher-auth.service')
foreach ($relative in $files) {
    if (-not (Test-Path -LiteralPath (Join-Path $serviceRoot $relative) -PathType Leaf)) {
        throw "Missing auth service file: $relative"
    }
}
$withCredentials = [bool]($env:CHILL_ELYBY_CLIENT_ID -or $env:CHILL_ELYBY_CLIENT_SECRET)
if ($withCredentials -and -not ($env:CHILL_ELYBY_CLIENT_ID -and $env:CHILL_ELYBY_CLIENT_SECRET)) {
    throw 'Set both CHILL_ELYBY_CLIENT_ID and CHILL_ELYBY_CLIENT_SECRET, or neither'
}
if (-not $Deploy) {
    Write-Host "Auth deployment inputs passed (revision $revision)."
    return
}

$id = [DateTime]::UtcNow.ToString('yyyyMMddTHHmmssZ') + '-' +
    ([guid]::NewGuid().ToString('N').Substring(0, 8))
$stageRoot = Join-Path $env:TEMP "chill-auth-$id"
$stage = Join-Path $stageRoot 'service'
$archive = Join-Path $stageRoot 'service.tar'
$knownHosts = Join-Path $stageRoot 'known_hosts'
$applySource = Join-Path $PSScriptRoot 'apply-auth-new.sh'
$remoteArchive = "/tmp/chilllauncher-auth-$id.tar"
$remoteApply = "/tmp/chilllauncher-auth-$id.sh"
New-Item -ItemType Directory -Force -Path $stage | Out-Null
try {
    foreach ($relative in $files) {
        $destination = Join-Path $stage $relative
        New-Item -ItemType Directory -Force -Path (Split-Path -Parent $destination) | Out-Null
        Copy-Item -LiteralPath (Join-Path $serviceRoot $relative) -Destination $destination
    }
    $manifest = foreach ($relative in $files) {
        $hash = (Get-FileHash -LiteralPath (Join-Path $stage $relative) -Algorithm SHA256).Hash.ToLowerInvariant()
        "$hash  $relative"
    }
    [IO.File]::WriteAllText((Join-Path $stage 'SHA256SUMS'), (($manifest -join "`n") + "`n"),
        [Text.UTF8Encoding]::new($false))
    & tar.exe -cf $archive -C $stage .
    if ($LASTEXITCODE -ne 0) { throw 'Auth service packaging failed' }
    $applyStaged = Join-Path $stageRoot 'apply.sh'
    [IO.File]::WriteAllText($applyStaged, (Get-Content -LiteralPath $applySource -Raw).Replace("`r", ''),
        [Text.UTF8Encoding]::new($false))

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
    if ($LASTEXITCODE -ne 0) { throw 'Could not upload auth service archive' }
    & $Tools.scp @options $applyStaged "${remote}:$remoteApply"
    if ($LASTEXITCODE -ne 0) { throw 'Could not upload auth apply script' }
    $applyHash = (Get-FileHash -LiteralPath $applyStaged -Algorithm SHA256).Hash.ToLowerInvariant()
    $command = "printf '%s  %s\n' '$applyHash' '$remoteApply' | sha256sum --status -c - && bash $remoteApply $id"
    if ($withCredentials) {
        # Credentials travel over SSH stdin, never as command-line arguments or local files.
        $envText = "ELYBY_CLIENT_ID=$env:CHILL_ELYBY_CLIENT_ID`nELYBY_CLIENT_SECRET=$env:CHILL_ELYBY_CLIENT_SECRET`nPUBLIC_BASE_URL=https://$domain`nPORT=8787"
        # Windows PowerShell would otherwise prefix the piped text with a byte-order mark.
        $OutputEncoding = [Text.UTF8Encoding]::new($false)
        $envText | & $Tools.ssh @options $remote "$command --env-from-stdin; status=`$?; rm -f $remoteApply; exit `$status"
    } else {
        & $Tools.ssh @options $remote "$command < /dev/null; status=`$?; rm -f $remoteApply; exit `$status"
    }
    if ($LASTEXITCODE -ne 0) { throw 'Auth deployment failed; the previous state was restored' }
    Write-Host "After auth.chillpaiper.ru points to $server, run: .\design\deploy-auth-new.ps1 -VerifyLive"
} finally {
    $tempPrefix = [IO.Path]::GetFullPath($env:TEMP).TrimEnd('\') + '\'
    $resolved = [IO.Path]::GetFullPath($stageRoot)
    if ($resolved.StartsWith($tempPrefix, [StringComparison]::OrdinalIgnoreCase) -and
        $resolved -match '\\chill-auth-[0-9]{8}T[0-9]{6}Z-[a-f0-9]{8}$') {
        Remove-Item -LiteralPath $resolved -Recurse -Force -ErrorAction SilentlyContinue
    }
}
