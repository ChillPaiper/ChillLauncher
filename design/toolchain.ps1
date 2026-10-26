# Locates the build and deployment tools. Dot-source it: . (Join-Path $PSScriptRoot 'toolchain.ps1')
# Tools are taken from PATH first, then from $env:CHILL_TOOLS (default D:\DlyaClode).
# Windows' built-in OpenSSH is too old for the VPS key exchange, so Git's OpenSSH is preferred.
$toolsRoot = if ($env:CHILL_TOOLS) { $env:CHILL_TOOLS } else { 'D:\DlyaClode' }
# rustup finds its toolchains only through these; shells opened before setup lack them.
if (-not $env:RUSTUP_HOME -and (Test-Path -LiteralPath (Join-Path $toolsRoot 'rustup'))) { $env:RUSTUP_HOME = Join-Path $toolsRoot 'rustup' }
if (-not $env:CARGO_HOME -and (Test-Path -LiteralPath (Join-Path $toolsRoot 'cargo'))) { $env:CARGO_HOME = Join-Path $toolsRoot 'cargo' }

function Resolve-ChillTool([string]$name, [string[]]$candidates) {
    foreach ($candidate in $candidates) {
        if ($candidate -and (Test-Path -LiteralPath $candidate -PathType Leaf)) { return (Resolve-Path -LiteralPath $candidate).Path }
    }
    $command = Get-Command $name -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($command) { return $command.Source }
    throw "$name not found. Install it or set CHILL_TOOLS (currently $toolsRoot)."
}

$gitSsh = Join-Path $toolsRoot 'Git\usr\bin'
$Tools = @{
    cargo   = Resolve-ChillTool 'cargo.exe'       @((Join-Path $toolsRoot 'cargo\bin\cargo.exe'))
    node    = Resolve-ChillTool 'node.exe'        @((Join-Path $toolsRoot 'nodejs\node.exe'))
    go      = Resolve-ChillTool 'go.exe'          @((Join-Path $toolsRoot 'Go\bin\go.exe'))
    python  = Resolve-ChillTool 'python.exe'      @((Join-Path $toolsRoot 'Python312\python.exe'))
    git     = Resolve-ChillTool 'git.exe'         @((Join-Path $toolsRoot 'Git\cmd\git.exe'))
    ssh     = Resolve-ChillTool 'ssh.exe'         @((Join-Path $gitSsh 'ssh.exe'))
    scp     = Resolve-ChillTool 'scp.exe'         @((Join-Path $gitSsh 'scp.exe'))
    keyscan = Resolve-ChillTool 'ssh-keyscan.exe' @((Join-Path $gitSsh 'ssh-keyscan.exe'))
    keygen  = Resolve-ChillTool 'ssh-keygen.exe'  @((Join-Path $gitSsh 'ssh-keygen.exe'))
}
$Tools.sshKey = Join-Path $env:USERPROFILE '.ssh\chilllauncher_vps_ed25519'

# Child processes (cargo -> tauri, go) must find the same tools.
$toolDirs = 'cargo', 'node', 'go', 'git' | ForEach-Object { Split-Path -Parent $Tools[$_] }
$env:PATH = (($toolDirs | Select-Object -Unique) -join ';') + ';' + $env:PATH
# Keep Go caches off the system drive unless the user configured them.
if (-not $env:GOCACHE) { $env:GOCACHE = Join-Path $toolsRoot 'cache\go-build' }
if (-not $env:GOMODCACHE) { $env:GOMODCACHE = Join-Path $toolsRoot 'gopath\pkg\mod' }
