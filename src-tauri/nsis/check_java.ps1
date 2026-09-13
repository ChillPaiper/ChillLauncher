param(
    [switch]$Check,
    [switch]$Install
)

if ($Check) {
    $candidates = [System.Collections.Generic.List[string]]::new()
    
    # 1. From PATH (where.exe)
    try {
        $wherePaths = cmd.exe /c "where java 2>nul"
        if ($wherePaths) {
            foreach ($line in ($wherePaths -split "`r?`n")) {
                $trimmed = $line.Trim()
                if ($trimmed -and (Test-Path $trimmed)) {
                    $candidates.Add($trimmed)
                }
            }
        }
    } catch {}

    # 2. From JAVA_HOME
    if ($env:JAVA_HOME -and (Test-Path "$env:JAVA_HOME\bin\java.exe")) {
        $candidates.Add("$env:JAVA_HOME\bin\java.exe")
    }
    
    # 3. Standard Program Files locations
    $searchRoots = @(
        "C:\Program Files\Eclipse Adoptium",
        "C:\Program Files\Java",
        "C:\Program Files\Microsoft",
        "C:\Program Files\BellSoft",
        "C:\Program Files\Zulu",
        "C:\Program Files (x86)\Java"
    )
    foreach ($root in $searchRoots) {
        if (Test-Path $root) {
            try {
                $found = Get-ChildItem -Path $root -Filter "java.exe" -Recurse -Depth 3 -ErrorAction SilentlyContinue
                if ($found) {
                    foreach ($f in $found) {
                        $candidates.Add($f.FullName)
                    }
                }
            } catch {}
        }
    }

    # Test candidates
    foreach ($bin in $candidates) {
        try {
            $raw = cmd.exe /c " `"$bin`" -version 2>&1 "
            if ($raw) {
                $text = [string]$raw
                if ($text -match 'version\s+"(\d+)') {
                    $major = [int]$Matches[1]
                    if ($major -eq 1 -and $text -match 'version\s+"1\.(\d+)') {
                        $major = [int]$Matches[1]
                    }
                    if ($major -ge 17) {
                        Write-Host "FOUND_MODERN_JAVA: $major ($bin)"
                        exit 0
                    }
                }
            }
        } catch {}
    }

    Write-Host "NO_MODERN_JAVA_FOUND"
    exit 1
}

if ($Install) {
    $ProgressPreference = 'Continue'
    $url = "https://api.adoptium.net/v3/installer/latest/21/ga/windows/x64/jdk/hotspot/normal/eclipse?project=jdk"
    $outFile = "$env:TEMP\Adoptium_Java21_Setup.msi"
    
    Write-Host "Загрузка Eclipse Adoptium Temurin 21 LTS..." -ForegroundColor Magenta
    try {
        [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12 -bor [Net.SecurityProtocolType]::Tls13
        $client = New-Object System.Net.WebClient
        $client.DownloadFile($url, $outFile)
        
        Write-Host "Запуск установки Java 21 LTS..." -ForegroundColor Cyan
        $process = Start-Process -FilePath "msiexec.exe" -ArgumentList @('/i', "`"$outFile`"", '/passive', 'ADDLOCAL=FeatureMain,FeatureJavaHome,FeatureJarFileRunWith') -Wait -PassThru
        
        if ($process.ExitCode -eq 0 -or $process.ExitCode -eq 3010) {
            Write-Host "Java 21 LTS успешно установлена!" -ForegroundColor Green
            exit 0
        } else {
            exit $process.ExitCode
        }
    } catch {
        Write-Host "Ошибка: $_" -ForegroundColor Red
        Start-Process "https://adoptium.net/temurin/releases/?version=21"
        exit 2
    }
}
