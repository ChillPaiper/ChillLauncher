param([switch]$Deploy, [switch]$PackageOnly)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if ($Deploy -and $PackageOnly) { throw 'Choose one deployment mode' }

$projectRoot = Split-Path -Parent $PSScriptRoot
$serviceRoot = Join-Path $projectRoot 'rooms-service'
$server = '185.236.24.82'
$domain = 'rooms.chillpaiper.ru'
$expectedFingerprint = 'SHA256:YOqzOIM1MktAhnvAlhZLMNJoFkVjLLsRcpvfjhazSAY'
. (Join-Path $PSScriptRoot 'toolchain.ps1')
$ssh = $Tools.ssh
$scp = $Tools.scp
$scan = $Tools.keyscan
$keygen = $Tools.keygen
$key = Join-Path $env:USERPROFILE '.ssh\chilllauncher_vps_ed25519'
$files = @('package.json', 'package-lock.json', 'server.mjs', 'server.test.mjs',
  'deploy/Caddyfile.new-vps', 'deploy/chilllauncher-rooms-signal.service')
foreach ($relative in $files) {
  if (-not (Test-Path -LiteralPath (Join-Path $serviceRoot $relative) -PathType Leaf)) {
    throw "Missing room service file: $relative"
  }
}
if (-not $Deploy -and -not $PackageOnly) {
  Write-Host 'Room signaling deployment inputs passed.'
  return
}

$id = [DateTime]::UtcNow.ToString('yyyyMMddTHHmmssZ') + '-' +
  ([guid]::NewGuid().ToString('N').Substring(0, 8))
$stageRoot = Join-Path $env:TEMP "chill-rooms-signal-$id"
$stage = Join-Path $stageRoot 'service'
$archive = Join-Path $stageRoot 'service.tar'
$knownHosts = Join-Path $stageRoot 'known_hosts'
$applySource = Join-Path $PSScriptRoot 'apply-rooms-signal-new.sh'
$remoteArchive = "/tmp/chilllauncher-rooms-signal-$id.tar"
$remoteApply = "/tmp/chilllauncher-rooms-signal-$id.sh"
New-Item -ItemType Directory -Force -Path $stage | Out-Null
try {
  foreach ($relative in $files) {
    $destination = Join-Path $stage $relative
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $destination) | Out-Null
    Copy-Item -LiteralPath (Join-Path $serviceRoot $relative) -Destination $destination
  }
  $prefix = [IO.Path]::GetFullPath($stage).TrimEnd('\') + '\'
  $manifest = foreach ($file in Get-ChildItem -LiteralPath $stage -Recurse -File) {
    $full = [IO.Path]::GetFullPath($file.FullName)
    if (-not $full.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) {
      throw "File escaped staging directory: $full"
    }
    $relative = $full.Substring($prefix.Length).Replace('\', '/')
    $hash = (Get-FileHash -LiteralPath $full -Algorithm SHA256).Hash.ToLowerInvariant()
    "$hash  $relative"
  }
  [IO.File]::WriteAllLines((Join-Path $stage 'SHA256SUMS'), [string[]]$manifest,
    [Text.UTF8Encoding]::new($false))
  & tar.exe -cf $archive -C $stage .
  if ($LASTEXITCODE -ne 0) { throw 'Room service packaging failed' }
  if ($PackageOnly) {
    Write-Host "Packaged $($manifest.Count) room service files."
    return
  }

  foreach ($tool in @($ssh, $scp, $scan, $keygen, $key, $applySource)) {
    if (-not (Test-Path -LiteralPath $tool -PathType Leaf)) { throw "Missing deployment input: $tool" }
  }
  $addresses = @(Resolve-DnsName -Name $domain -Type A -ErrorAction Stop |
    Where-Object Type -eq 'A' | Select-Object -ExpandProperty IPAddress)
  if ($addresses -notcontains $server) { throw "$domain does not point to $server" }
  $hostKey = & $scan -T 10 -t ed25519 $server 2>$null
  if ($LASTEXITCODE -ne 0 -or -not $hostKey) { throw 'Could not scan the new VPS host key' }
  [IO.File]::WriteAllLines($knownHosts, [string[]]$hostKey, [Text.Encoding]::ASCII)
  $fingerprint = & $keygen -lf $knownHosts
  if ($LASTEXITCODE -ne 0 -or $fingerprint -notmatch [regex]::Escape($expectedFingerprint)) {
    throw 'New VPS SSH host key changed'
  }
  $options = @('-i', $key, '-o', 'BatchMode=yes', '-o', 'StrictHostKeyChecking=yes',
    '-o', "UserKnownHostsFile=$knownHosts", '-o', 'ConnectTimeout=10')
  $remote = "root@$server"
  & $scp @options $archive "${remote}:$remoteArchive"
  if ($LASTEXITCODE -ne 0) { throw 'Could not upload room service archive' }
  & $scp @options $applySource "${remote}:$remoteApply"
  if ($LASTEXITCODE -ne 0) { throw 'Could not upload room service apply script' }
  $applyHash = (Get-FileHash -LiteralPath $applySource -Algorithm SHA256).Hash.ToLowerInvariant()
  & $ssh @options $remote "printf '%s  %s\n' '$applyHash' '$remoteApply' | sha256sum --status -c - && bash $remoteApply $id"
  if ($LASTEXITCODE -ne 0) { throw 'New VPS room signaling deployment failed' }
} finally {
  $tempPrefix = [IO.Path]::GetFullPath($env:TEMP).TrimEnd('\') + '\'
  $resolved = [IO.Path]::GetFullPath($stageRoot)
  if ($resolved.StartsWith($tempPrefix, [StringComparison]::OrdinalIgnoreCase) -and
      $resolved -match '\\chill-rooms-signal-[0-9]{8}T[0-9]{6}Z-[a-f0-9]{8}$') {
    Remove-Item -LiteralPath $resolved -Recurse -Force -ErrorAction SilentlyContinue
  }
}
