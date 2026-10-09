# Publish the 1.8.4 download site on the existing download VPS.
# -Deploy stages the site; -VerifyLive confirms public traffic after DNS changes.
param([switch]$Deploy, [switch]$PackageOnly, [switch]$VerifyLive,
    [string]$DeploymentId)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$projectRoot = Split-Path -Parent $PSScriptRoot
$siteRoot = Join-Path $projectRoot 'download-site-beta'
$releaseRoot = Join-Path $projectRoot 'release-1.8.4'
$siteRelease = Join-Path $siteRoot 'release-1.8.4'
$server = '185.236.24.82'
$domain = 'download.chillpaiper.ru'
$remote = "root@$server"
$expectedHostFingerprint = 'SHA256:YOqzOIM1MktAhnvAlhZLMNJoFkVjLLsRcpvfjhazSAY'
$ssh = 'C:\Program Files\OpenSSH\ssh.exe'
$scp = 'C:\Program Files\OpenSSH\scp.exe'
$scan = 'C:\Program Files\OpenSSH\ssh-keyscan.exe'
$keygen = 'C:\Program Files\OpenSSH\ssh-keygen.exe'
$key = Join-Path $env:USERPROFILE '.ssh\chilllauncher_vps_ed25519'
$applySource = Join-Path $PSScriptRoot 'apply-download-site-new-184.sh'
$curl = 'C:\Windows\System32\curl.exe'
$selectedModes = @($Deploy, $PackageOnly, $VerifyLive) | Where-Object { $_ }
if (@($selectedModes).Count -gt 1) {
    throw 'Choose one mode: -Deploy, -PackageOnly or -VerifyLive'
}

function Assert-LastExit([string]$message) {
    if ($LASTEXITCODE -ne 0) { throw $message }
}

if ($VerifyLive) {
    if ($DeploymentId -notmatch '^[0-9]{8}T[0-9]{6}Z-[a-f0-9]{8}$') {
        throw '-VerifyLive requires the deployment id printed by -Deploy'
    }
    if (-not (Test-Path -LiteralPath $curl -PathType Leaf)) { throw "curl missing: $curl" }
    $url = "https://$domain/deployment-id.txt?verify=$DeploymentId"
    $direct = & $curl --noproxy '*' --fail --silent --show-error --max-time 20 --resolve "${domain}:443:$server" $url
    Assert-LastExit 'New VPS HTTPS is not ready; check DNS and Caddy certificate issuance'
    if ($direct.Trim() -cne $DeploymentId) { throw 'New VPS serves a different deployment' }
    $public = & $curl --fail --silent --show-error --max-time 20 $url
    Assert-LastExit 'Public download site is unavailable'
    if ($public.Trim() -cne $DeploymentId) { throw 'Public DNS or proxy still serves the old VPS' }
    $paths = @('/', '/release-1.8.4/ChillLauncher.exe',
        '/release-1.8.4/ChillLauncher-Setup-1.8.4.exe', '/release-1.8.4/SHA256SUMS.txt', '/release-1.8.4/Wintun-LICENSE.txt')
    $paths += '/downloads.js', '/downloads.css'
    $paths += '/release-1.8.4/ChillLauncher-1.8.4-linux-amd64.deb'
    $paths += '/release-1.8.4/ChillLauncher-1.8.4-linux-x86_64.AppImage'
    $paths += '/release-1.8.4/ChillLauncher-1.8.4-linux-x86_64.pkg.tar.zst'
    $paths += '/release-1.8.4/INSTALL-LINUX.md'
    $paths += '/google3d6c0f92114ea1a6.html'
    $paths += '/themes/v2/end.json', '/themes/v2/end.png'
    foreach ($theme in @('autumn', 'halloween', 'winter', 'new-year', 'spring', 'summer')) {
        $paths += "/themes/v1/$theme.json"
        $paths += "/themes/v2/$theme.json"
        $paths += "/themes/v2/$theme.png"
    }
    foreach ($theme in @('autumn', 'halloween', 'winter', 'new-year')) {
        $paths += "/themes/v1/$theme.png"
    }
    foreach ($path in $paths) {
        & $curl --fail --silent --show-error --max-time 20 --head "https://$domain$path" -o NUL
        Assert-LastExit "Public site path failed: $path"
    }
    $roomsHealth = & $curl --fail --silent --show-error --max-time 20 'https://rooms.chillpaiper.ru/rooms/health'
    Assert-LastExit 'Rooms endpoint is unavailable after the site cutover'
    if ($roomsHealth -notmatch '"ok"\s*:\s*true') { throw 'Rooms endpoint did not report healthy' }
    Write-Host "Public HTTPS serves deployment $DeploymentId from the new VPS."
    return
}

$siteFiles = @(
    'google3d6c0f92114ea1a6.html', 'index.html', 'downloads.css', 'downloads.js', 'v140.css', 'assets/icon.png', 'launcher/latest.json',
    'assets/hero-island-v130.png', 'assets/Monocraft-Bold.ttf',
    'assets/Monocraft-Regular.ttf',
    'themes/v2/end.json', 'themes/v2/end.png',
    'themes/v2/autumn.json',
    'themes/v2/autumn.png',
    'themes/v2/halloween.json',
    'themes/v2/halloween.png',
    'themes/v2/winter.json',
    'themes/v2/winter.png',
    'themes/v2/new-year.json',
    'themes/v2/new-year.png',
    'themes/v2/spring.json',
    'themes/v2/spring.png',
    'themes/v2/summer.json',
    'themes/v2/summer.png',
    'themes/v1/autumn.json', 'themes/v1/halloween.json',
    'themes/v1/winter.json', 'themes/v1/new-year.json',
    'themes/v1/spring.json', 'themes/v1/summer.json',
    'themes/v1/autumn.png', 'themes/v1/halloween.png',
    'themes/v1/winter.png', 'themes/v1/new-year.png',
    'release-1.8.4/ChillLauncher.exe',
    'release-1.8.4/ChillLauncher-Setup-1.8.4.exe',
    'release-1.8.4/SHA256SUMS.txt',
    'release-1.8.4/Wintun-LICENSE.txt',
    'release-1.8.4/ChillLauncher-1.8.4-linux-amd64.deb',
    'release-1.8.4/ChillLauncher-1.8.4-linux-x86_64.AppImage',
    'release-1.8.4/ChillLauncher-1.8.4-linux-x86_64.pkg.tar.zst',
    'release-1.8.4/INSTALL-LINUX.md',
    'release-1.8.3/ChillLauncher.exe',
    'release-1.8.3/ChillLauncher-Setup-1.8.3.exe',
    'release-1.8.3/SHA256SUMS.txt',
    'release-1.8.3/Wintun-LICENSE.txt',
    'release-1.8.2/ChillLauncher.exe',
    'release-1.8.2/ChillLauncher-Setup-1.8.2.exe',
    'release-1.8.2/SHA256SUMS.txt',
    'release-1.8.2/Wintun-LICENSE.txt',
    'release-1.8.1/ChillLauncher.exe',
    'release-1.8.1/ChillLauncher-Setup-1.8.1.exe',
    'release-1.8.1/SHA256SUMS.txt',
    'release-1.8.1/Wintun-LICENSE.txt',
    'release-1.7.8/ChillLauncher.exe',
    'release-1.8.0/ChillLauncher.exe',
    'release-1.8.0/ChillLauncher-Setup-1.8.0.exe',
    'release-1.8.0/SHA256SUMS.txt',
    'release-1.8.0/Wintun-LICENSE.txt',
    'release-1.7.8/ChillLauncher-Setup-1.7.8.exe',
    'release-1.7.8/SHA256SUMS.txt',
    'release-1.7.8/Wintun-LICENSE.txt',
    'release-1.7.6/ChillLauncher.exe',
    'release-1.7.6/ChillLauncher-Setup-1.7.6.exe',
    'release-1.7.6/SHA256SUMS.txt',
    'release-1.7.6/Wintun-LICENSE.txt',
    'release-1.7.3/ChillLauncher.exe',
    'release-1.7.3/ChillLauncher-Setup-1.7.3.exe',
    'release-1.7.3/SHA256SUMS.txt',
    'release-1.7.3/Wintun-LICENSE.txt',
    'release-1.7.2/ChillLauncher.exe',
    'release-1.7.2/ChillLauncher-Setup-1.7.2.exe',
    'release-1.7.2/SHA256SUMS.txt',
    'release-1.7.2/Wintun-LICENSE.txt',
    'release-1.6.10/ChillLauncher.exe',
    'release-1.6.10/ChillLauncher-Setup-1.6.10.exe',
    'release-1.6.9/ChillLauncher.exe',
    'release-1.6.9/ChillLauncher-Setup-1.6.9.exe',
    'release-1.6.8/ChillLauncher.exe',
    'release-1.6.8/ChillLauncher-Setup-1.6.8.exe',
    'release-1.6.7/ChillLauncher.exe',
    'release-1.6.7/ChillLauncher-Setup-1.6.7.exe',
    'release-1.6.6/ChillLauncher.exe',
    'release-1.6.6/ChillLauncher-Setup-1.6.6.exe',
    'release-1.6.5/ChillLauncher.exe',
    'release-1.6.5/ChillLauncher-Setup-1.6.5.exe',
    'release-1.6.4/ChillLauncher.exe',
    'release-1.6.4/ChillLauncher-Setup-1.6.4.exe',
    'release-1.6.3/ChillLauncher.exe',
    'release-1.6.3/ChillLauncher-Setup-1.6.3.exe',
    'release-1.6.2/ChillLauncher.exe',
    'release-1.6.2/ChillLauncher-Setup-1.6.2.exe',
    'release-1.6.1/ChillLauncher.exe',
    'release-1.6.1/ChillLauncher-Setup-1.6.1.exe',
    'release-1.6.0/ChillLauncher.exe',
    'release-1.6.0/ChillLauncher-Setup-1.6.0.exe'
)
foreach ($relative in $siteFiles) {
    if (-not (Test-Path -LiteralPath (Join-Path $siteRoot $relative) -PathType Leaf)) {
        throw "Site file missing: $relative"
    }
}

foreach ($theme in @('autumn', 'halloween', 'winter', 'new-year', 'spring', 'summer')) {
    $themePath = Join-Path $siteRoot "themes/v1/$theme.json"
    try {
        $parsed = Get-Content -LiteralPath $themePath -Raw -Encoding UTF8 | ConvertFrom-Json -ErrorAction Stop
    } catch {
        throw "Theme JSON is invalid: $themePath ($_)"
    }
    if ($null -eq $parsed -or $parsed.id -cne $theme -or $parsed.version -ne 1 -or
        $null -eq $parsed.palette) {
        throw "Theme JSON does not match its v1 filename: $themePath"
    }
    if ((Get-Item -LiteralPath $themePath).Length -gt 16KB) {
        throw "Theme JSON exceeds the launcher size limit: $themePath"
    }
}

foreach ($theme in @('autumn', 'halloween', 'winter', 'new-year')) {
    $artPath = Join-Path $siteRoot "themes/v1/$theme.png"
    $art = Get-Item -LiteralPath $artPath
    if ($art.Length -lt 1024 -or $art.Length -gt 8MB) {
        throw "Theme artwork is outside the launcher size limit: $artPath"
    }
    $signature = [BitConverter]::ToString([IO.File]::ReadAllBytes($artPath), 0, 8)
    if ($signature -ne '89-50-4E-47-0D-0A-1A-0A') {
        throw "Theme artwork is not PNG: $artPath"
    }
}

$html = Get-Content -LiteralPath (Join-Path $siteRoot 'index.html') -Raw -Encoding UTF8
$updateMetadata = Get-Content -LiteralPath (Join-Path $siteRoot 'launcher/latest.json') -Raw -Encoding UTF8 | ConvertFrom-Json
$updateBinary = Join-Path $siteRelease 'ChillLauncher-Setup-1.8.4.exe'
if ($updateMetadata.version -cne '1.8.4' -or
    $updateMetadata.url -cne 'https://download.chillpaiper.ru/release-1.8.4/ChillLauncher-Setup-1.8.4.exe?build=20261009-release184' -or
    $updateMetadata.size -ne (Get-Item -LiteralPath $updateBinary).Length -or
    $updateMetadata.sha256 -cne (Get-FileHash -LiteralPath $updateBinary -Algorithm SHA256).Hash.ToLowerInvariant()) {
    throw 'Launcher update metadata differs from the verified installer'
}
foreach ($reference in @('v140.css', 'release-1.8.4/ChillLauncher.exe', 'release-1.8.4/ChillLauncher-Setup-1.8.4.exe')) {
    if (-not $html.Contains($reference)) { throw "The page does not link to $reference" }
}
if (-not $html.Contains('1.8.4')) { throw 'The page does not identify release 1.8.4' }

foreach ($fileName in @('ChillLauncher.exe', 'ChillLauncher-Setup-1.8.4.exe')) {
    $source = Join-Path $releaseRoot $fileName
    $siteCopy = Join-Path $siteRelease $fileName
    if (-not (Test-Path -LiteralPath $source -PathType Leaf)) { throw "Release file missing: $source" }
    if ((Get-Item -LiteralPath $source).Length -lt 1MB) { throw "Release file is unexpectedly small: $source" }
    $sourceHash = (Get-FileHash -LiteralPath $source -Algorithm SHA256).Hash
    $siteHash = (Get-FileHash -LiteralPath $siteCopy -Algorithm SHA256).Hash
    if ($sourceHash -ne $siteHash) { throw "Site download differs from release: $fileName" }
    Write-Host "$fileName SHA256 $sourceHash"
}

if (-not $Deploy -and -not $PackageOnly) {
    Write-Host 'Local checks passed. Run with -PackageOnly or -Deploy to stage on the new VPS.'
    return
}

if ($Deploy) {
    foreach ($tool in @($ssh, $scp, $scan, $keygen, $applySource)) {
        if (-not (Test-Path -LiteralPath $tool -PathType Leaf)) { throw "OpenSSH tool missing: $tool" }
    }
    if (-not (Test-Path -LiteralPath $key -PathType Leaf)) { throw 'ChillLauncher VPS SSH key is missing' }
}

$deploymentId = [DateTime]::UtcNow.ToString('yyyyMMddTHHmmssZ') + '-' +
    ([guid]::NewGuid().ToString('N').Substring(0, 8))
$stageRoot = Join-Path $env:TEMP "chilllauncher-download-new-$deploymentId"
$stageSite = Join-Path $stageRoot 'site'
$archive = Join-Path $stageRoot 'site.tar'
$knownHosts = Join-Path $stageRoot 'known_hosts'
$remoteArchive = "/tmp/chilllauncher-download-new-$deploymentId.tar"
$remoteApply = "/tmp/chilllauncher-download-new-$deploymentId.sh"

# This path is created here and is the only local directory recursively removed below.
New-Item -ItemType Directory -Path $stageSite -Force | Out-Null
try {
    foreach ($relative in $siteFiles) {
        $destination = Join-Path $stageSite $relative
        New-Item -ItemType Directory -Path (Split-Path -Parent $destination) -Force | Out-Null
        Copy-Item -LiteralPath (Join-Path $siteRoot $relative) -Destination $destination
    }
    [IO.File]::WriteAllText((Join-Path $stageSite 'deployment-id.txt'),
        "$deploymentId`n", [Text.UTF8Encoding]::new($false))

    $stagePrefix = [IO.Path]::GetFullPath($stageSite).TrimEnd('\') + '\'
    $manifest = foreach ($file in Get-ChildItem -LiteralPath $stageSite -File -Recurse) {
        $fullName = [IO.Path]::GetFullPath($file.FullName)
        if (-not $fullName.StartsWith($stagePrefix, [StringComparison]::OrdinalIgnoreCase)) {
            throw "File escaped the staging directory: $fullName"
        }
        $relative = $fullName.Substring($stagePrefix.Length).Replace('\', '/')
        $hash = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
        "$hash  $relative"
    }
    [IO.File]::WriteAllLines((Join-Path $stageSite 'SHA256SUMS'), [string[]]$manifest,
        [Text.UTF8Encoding]::new($false))

    & tar.exe -cf $archive -C $stageSite .
    Assert-LastExit 'Could not package site files'
    if ($PackageOnly) {
        Write-Host "Packaged $($manifest.Count) site files ($((Get-Item -LiteralPath $archive).Length) bytes)."
        return
    }

    $hostKey = & $scan -T 10 -t ed25519 $server 2>$null
    Assert-LastExit 'Could not read VPS host key'
    if (-not $hostKey) { throw 'Could not read VPS host key' }
    [IO.File]::WriteAllLines($knownHosts, [string[]]$hostKey, [Text.Encoding]::ASCII)
    $fingerprint = & $keygen -lf $knownHosts
    Assert-LastExit 'Could not fingerprint the VPS host key'
    if ($fingerprint -notmatch [regex]::Escape($expectedHostFingerprint)) {
        throw 'VPS SSH fingerprint differs from the owner-approved fingerprint'
    }
    $options = @('-i', $key, '-o', 'BatchMode=yes', '-o', 'StrictHostKeyChecking=yes',
        '-o', "UserKnownHostsFile=$knownHosts", '-o', 'ConnectTimeout=10')

    & $ssh @options $remote 'test -f /etc/caddy/Caddyfile && systemctl is-active --quiet caddy && systemctl is-active --quiet chilllauncher-rooms && grep -Fq rooms.chillpaiper.ru /etc/caddy/Caddyfile'
    Assert-LastExit 'New VPS preflight failed: Caddy or rooms service is unavailable'
    $diskLines = @(& $ssh @options $remote 'df -PB1 /')
    Assert-LastExit 'Could not read new VPS free disk space'
    $diskRows = @($diskLines | Where-Object { $_ -match '^\S+\s+\d+\s+\d+\s+\d+\s+' })
    if ($diskRows.Count -ne 1) { throw 'Unexpected new VPS disk space output' }
    $freeBytes = [long](($diskRows[0].Trim() -split '\s+')[3])
    $oldManifest = @(& $ssh @options $remote 'if test -f /var/www/chilllauncher-download/current/SHA256SUMS; then cat /var/www/chilllauncher-download/current/SHA256SUMS; fi')
    Assert-LastExit 'Could not read the previous site manifest'
    $oldHashes = @{}
    foreach ($line in $oldManifest) {
        if ($line -match '^([a-f0-9]{64})  (.+)$') { $oldHashes[$Matches[2]] = $Matches[1] }
    }
    $changedBytes = [long](Get-Item -LiteralPath (Join-Path $stageSite 'SHA256SUMS')).Length
    $archiveFiles = [Collections.Generic.List[string]]::new()
    $archiveFiles.Add('SHA256SUMS')
    foreach ($line in $manifest) {
        if ($line -notmatch '^([a-f0-9]{64})  (.+)$') { throw 'Unexpected local site checksum line' }
        $hash = $Matches[1]; $relative = $Matches[2]
        if (-not $oldHashes.ContainsKey($relative) -or $oldHashes[$relative] -cne $hash) {
            $changedBytes += [long](Get-Item -LiteralPath (Join-Path $stageSite $relative)).Length
            $archiveFiles.Add($relative)
        }
    }
    $archiveFileList = Join-Path $stageRoot 'archive-files.txt'
    [IO.File]::WriteAllLines($archiveFileList, $archiveFiles, [Text.UTF8Encoding]::new($false))
    & tar.exe -cf $archive -C $stageSite -T $archiveFileList
    Assert-LastExit 'Could not create the incremental site archive'
    Write-Host "Incremental upload: $((Get-Item -LiteralPath $archive).Length) bytes; $changedBytes new site bytes."
    # Account for both the uploaded archive and newly extracted files. Keep
    # 128 MiB free after staging; immutable older files are reused as hard links.
    $minimumBytes = [long](Get-Item -LiteralPath $archive).Length + $changedBytes + 128MB
    if ($freeBytes -lt $minimumBytes) {
        throw "New VPS has insufficient disk space: $freeBytes bytes free, $minimumBytes required"
    }

    & $scp @options $archive "${remote}:$remoteArchive"
    Assert-LastExit 'Could not upload site archive'
    $applyStaged = Join-Path $stageRoot 'apply.sh'
    $applyText = (Get-Content -LiteralPath $applySource -Raw -Encoding UTF8).Replace("`r", '')
    [IO.File]::WriteAllText($applyStaged, $applyText, [Text.UTF8Encoding]::new($false))
    & $scp @options $applyStaged "${remote}:$remoteApply"
    Assert-LastExit 'Could not upload remote apply script'
    $applyHash = (Get-FileHash -LiteralPath $applyStaged -Algorithm SHA256).Hash.ToLowerInvariant()
    & $ssh @options $remote "printf '%s  %s\n' '$applyHash' '$remoteApply' | sha256sum --status -c - && bash $remoteApply $deploymentId"
    Assert-LastExit 'Remote deployment failed; check the rollback message and Caddy logs'
    Write-Host "After the DNS cutover, run: .\design\deploy-download-site-new-184.ps1 -VerifyLive -DeploymentId $deploymentId"
} finally {
    $resolvedTemp = [IO.Path]::GetFullPath($env:TEMP).TrimEnd('\') + '\'
    $resolvedStage = [IO.Path]::GetFullPath($stageRoot)
    if ($resolvedStage.StartsWith($resolvedTemp, [StringComparison]::OrdinalIgnoreCase) -and
        $resolvedStage -match '\\chilllauncher-download-new-[0-9]{8}T[0-9]{6}Z-[a-f0-9]{8}$') {
        Remove-Item -LiteralPath $resolvedStage -Recurse -Force -ErrorAction SilentlyContinue
    }
}
