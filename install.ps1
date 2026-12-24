# Installs the latest Kern for this user, without administrator rights:
#   irm https://raw.githubusercontent.com/Konazin/kern/main/install.ps1 | iex
& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'  # the progress bar of old versions makes the download much slower
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    $site = 'https://github.com/Konazin/kern/releases/latest/download'
    $file = 'kern-windows-x86_64.exe'
    $folder = Join-Path $env:LOCALAPPDATA 'Programs\kern'

    New-Item -ItemType Directory -Force $folder | Out-Null
    $new = Join-Path $folder 'kern.new'
    Write-Host "Downloading $file..."
    Invoke-WebRequest -UseBasicParsing "$site/$file" -OutFile $new
    $sums = (New-Object Net.WebClient).DownloadString("$site/SHA256SUMS")
    $line = $sums -split "`n" | Where-Object { $_.Trim().EndsWith($file) } | Select-Object -First 1
    if (-not $line -or $line.Split(' ')[0] -ne (Get-FileHash $new -Algorithm SHA256).Hash) {
        Remove-Item $new
        throw 'The file is not the expected one. Nothing was installed.'
    }
    Move-Item -Force $new (Join-Path $folder 'kern.exe')

    $path = [Environment]::GetEnvironmentVariable('Path', 'User')
    if (-not (($path -split ';') -contains $folder)) {
        [Environment]::SetEnvironmentVariable('Path', "$path;$folder".TrimStart(';'), 'User')
        Write-Host 'Open another terminal, so it finds the command.'
    }
    Write-Host "Kern is in $folder. Open a project folder and run: kern"
    if (-not (Get-Command llama-server -ErrorAction SilentlyContinue)) {
        Write-Host 'Kern also needs llama-server: https://github.com/ggml-org/llama.cpp/releases'
    }
}
