# Build and install / update Claude Notify MQTT (from source)
#   .\install.ps1            build, copy to %LOCALAPPDATA%\Programs\claude-notify-mqtt, start
#   .\install.ps1 -Hooks     also register the hooks in %USERPROFILE%\.claude\settings.json
#   .\install.ps1 -NoBuild   use the existing target\release\claude-notify-mqtt.exe
param([switch]$Hooks, [switch]$NoBuild)
$ErrorActionPreference = 'Stop'
$repo = $PSScriptRoot
$dest = Join-Path $env:LOCALAPPDATA 'Programs\claude-notify-mqtt'
$exe = Join-Path $dest 'claude-notify-mqtt.exe'

if (-not $NoBuild) {
    $env:Path += ";$env:USERPROFILE\.cargo\bin"
    Push-Location $repo
    try { cargo build --release; if ($LASTEXITCODE) { throw "cargo build failed" } } finally { Pop-Location }
}
$src = Join-Path $repo 'target\release\claude-notify-mqtt.exe'

# stop a running instance cleanly (reports "offline" to Home Assistant)
function Stop-Running([string]$path) {
    if (-not (Test-Path $path)) { return }
    Start-Process $path -ArgumentList 'quit' -Wait | Out-Null
    for ($i = 0; $i -lt 30; $i++) {
        $running = Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $path }
        if (-not $running) { break }
        Start-Sleep -Milliseconds 200
    }
}
Stop-Running $exe
# predecessor "Claude-Melder" 0.1.0
Stop-Running (Join-Path $env:LOCALAPPDATA 'Programs\claude-melder\claude-melder.exe')

New-Item -ItemType Directory -Force $dest | Out-Null
Copy-Item $src $exe -Force
Write-Host "Installed: $exe"

if ($Hooks) {
    $rep = Join-Path $env:TEMP 'claude-notify-mqtt-hooks.txt'
    $p = Start-Process $exe -ArgumentList 'install-hooks' -RedirectStandardOutput $rep -Wait -PassThru -NoNewWindow
    Get-Content $rep -Encoding UTF8
    Remove-Item $rep
    if ($p.ExitCode) { throw "hooks not registered" }
}

Start-Process $exe
Write-Host "Started (tray icon)."
