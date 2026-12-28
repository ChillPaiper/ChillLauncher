# Windows PowerShell 5.1. No secret is read by this file.
$ErrorActionPreference = 'Stop'
$server = '194.87.126.203'
$domain = 'download.chillpaiper.ru'

function New-InstallerCommand([string] $File) {
    $source = [IO.File]::ReadAllText($File).Replace("`r`n", "`n")
    $bytes = [Text.Encoding]::UTF8.GetBytes($source)
    $hash = [Security.Cryptography.SHA256]::Create()
    try {
        $sha = [BitConverter]::ToString($hash.ComputeHash($bytes)).Replace('-', '').ToLowerInvariant()
    } finally { $hash.Dispose() }

    $buffer = [IO.MemoryStream]::new()
    try {
        $gzip = [IO.Compression.GzipStream]::new($buffer, [IO.Compression.CompressionMode]::Compress, $true)
        try { $gzip.Write($bytes, 0, $bytes.Length) } finally { $gzip.Dispose() }
        $payload = [Convert]::ToBase64String($buffer.ToArray())
    } finally { $buffer.Dispose() }

    # Keep stdin attached to the terminal for SSH, sudo and hidden API input.
    $command = @'
set -eu; umask 077;
f=$(mktemp /tmp/cl-curseforge.XXXXXXXX);
trap 'rm -f -- $f' EXIT;
printf %s '__DATA__' | base64 -d | gzip -d >$f;
printf '%s  %s\n' '__SHA__' $f | sha256sum --check -;
if [ $(id -u) -eq 0 ]; then /bin/bash $f;
elif command -v sudo >/dev/null; then sudo /bin/bash $f;
else echo 'Use a root login or install sudo.' >&2; exit 1; fi
'@
    $command = ($command -replace '[\r\n]+', ' ').Replace('__DATA__', $payload).Replace('__SHA__', $sha)
    if ($command.Length -gt 30000) { throw 'Превышен размер команды SSH.' }
    return $command
}

function Test-Gateway([string] $Curl) {
    $url = "https://$domain/mirror/v1/curseforge"
    $options = @('-q', '--noproxy', '*', '--resolve', "$($domain):443:$server", '--connect-timeout', '12',
        '--max-time', '45', '--fail', '--silent', '--show-error')
    $reply = & $Curl @options "$url/status"
    if ($LASTEXITCODE -ne 0 -or ($reply | ConvertFrom-Json).available -ne $true) {
        throw 'Нет подтверждения от сервиса. Проверьте входящие TCP 80 и 443 на VPS и в панели провайдера.'
    }
    $result = & $Curl @options "$url/mods/search?classId=6&searchFilter=sodium&modLoaderType=4"
    if ($LASTEXITCODE -ne 0 -or ($result | ConvertFrom-Json).data -isnot [array]) {
        throw 'Сервис доступен, но проверка поиска модов с ПК не прошла.'
    }
}

try {
    $ssh = (Get-Command ssh.exe -CommandType Application | Select-Object -First 1).Source
    $curl = (Get-Command curl.exe -CommandType Application | Select-Object -First 1).Source
    $command = New-InstallerCommand (Join-Path $PSScriptRoot 'install.sh')
    Write-Host "ChillLauncher / CurseForge  -  $server" -ForegroundColor Cyan
    Write-Host "В Cloudflare укажите A download → $server (DNS only). Caddy использует TCP 80 и 443."
    Write-Host 'Укажите пользователя SSH с правами sudo или root. Пароль, если нужен, запросит SSH.'
    $login = (Read-Host 'Логин SSH').Trim()
    if ($login -cnotmatch '^[a-zA-Z_][a-zA-Z0-9._-]{0,63}$') { throw 'Проверьте логин SSH.' }
    & $ssh -tt -o 'StrictHostKeyChecking=yes' -o 'ForwardAgent=no' -o 'ClearAllForwardings=yes' `
        -o 'ConnectTimeout=15' -o 'ServerAliveInterval=30' -l $login $server $command
    if ($LASTEXITCODE -eq 10) {
        Write-Host "Службы запущены. HTTPS пока не подтверждён. Проверьте DNS download → $server и TCP 80/443." -ForegroundColor Yellow
        exit 10
    }
    if ($LASTEXITCODE -ne 0) { throw "SSH или установщик завершился с кодом $LASTEXITCODE. См. сообщение выше." }
    Write-Host 'Проверяю HTTPS и поиск модов с этого компьютера...' -ForegroundColor Cyan
    Test-Gateway $curl
    Write-Host 'Готово. Сертификат и поиск модов проверены с этого ПК.' -ForegroundColor Green
} catch {
    Write-Host $_.Exception.Message -ForegroundColor Red
    exit 1
}
