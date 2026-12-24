# One-click launcher: builds anything missing, then starts the server and the agent fully in the
# background - no console windows. Everything keeps running after you close this one. Use Stop.bat to end it.
$root = Split-Path -Parent $PSScriptRoot
$ErrorActionPreference = "Stop"
$runDir = Join-Path $root ".run"
New-Item -ItemType Directory -Force $runDir | Out-Null

if (-not (Test-Path (Join-Path $root "server\node_modules"))) {
  Write-Host "Installing server dependencies..."
  Push-Location (Join-Path $root "server"); npm install; Pop-Location
}
if (-not (Test-Path (Join-Path $root "server\public\index.html"))) {
  Write-Host "Building the controller web page..."
  Push-Location (Join-Path $root "webapp"); npm install; npm run build; Pop-Location
}
$agentExe = Join-Path $root "agent\target\release\erc-agent.exe"
if (-not (Test-Path $agentExe)) {
  Write-Host "Building the agent (first time takes a few minutes)..."
  Push-Location (Join-Path $root "agent"); cargo build --release; Pop-Location
}

# First run only: print the owner password BEFORE going hidden, so you have a chance to copy it.
Push-Location (Join-Path $root "server")
if (-not (Test-Path "data\secrets.json")) {
  Write-Host "First run - starting the server briefly to generate the owner password..."
  $probe = Start-Process npm -ArgumentList "start" -PassThru -RedirectStandardOutput (Join-Path $runDir "first-run.log") -WindowStyle Hidden
  for ($i = 0; $i -lt 30 -and -not (Test-Path "data\secrets.json"); $i++) { Start-Sleep -Milliseconds 500 }
  Start-Sleep -Seconds 1
  taskkill /PID $probe.Id /T /F 2>$null | Out-Null
  Start-Sleep -Seconds 1
  $line = Select-String -Path (Join-Path $runDir "first-run.log") -Pattern "^  \S+$" | Select-Object -Last 1
  if ($line) {
    Write-Host ""
    Write-Host "================================================================"
    Write-Host " OWNER PASSWORD (shown ONCE - copy it now):  $($line.Line.Trim())"
    Write-Host "================================================================"
    Write-Host ""
  }
}
Pop-Location

# Server, fully hidden. Output still goes to server\server.log.
$serverProc = Start-Process powershell -ArgumentList "-NoProfile", "-WindowStyle", "Hidden", "-ExecutionPolicy", "Bypass", "-File", (Join-Path $PSScriptRoot "start-server.ps1") `
  -WindowStyle Hidden -PassThru
$serverProc.Id | Out-File (Join-Path $runDir "server.pid") -Encoding ascii
Start-Sleep -Seconds 3

# Agent, fully hidden (it re-launches itself with no window, same as the installer does).
Start-Process $agentExe -ArgumentList "run", "--background" -WorkingDirectory (Join-Path $root "agent") -WindowStyle Hidden

# Desktop + Start Menu icons (plain .url files, carrying the agent's icon) so there's something to
# click/pin/move anywhere, instead of only a browser bookmark. Only created once; delete them
# yourself if you don't want them (Stop.bat/Uninstall don't remove these, since Start.bat may be run
# again later and they're harmless static files).
function New-AppShortcut($folder, $name, $url) {
  # Always (re)written, not just created once: the URL can change (e.g. switching to a LAN address),
  # and overwriting a plain .url file is harmless and cheap.
  New-Item -ItemType Directory -Force $folder | Out-Null
  $path = Join-Path $folder "$name.url"
  Set-Content -Path $path -Encoding ascii -Value @("[InternetShortcut]", "URL=$url", "IconFile=$agentExe", "IconIndex=0")
}
# server.config.ps1 (if present) may switch the controller to a LAN address over https - read it
# (without actually using it to configure this process) just to report the right URL below.
$controllerUrl = "http://127.0.0.1:8443/"
$cfgFile = Join-Path $root "server\server.config.ps1"
if (Test-Path $cfgFile) {
  $cfgText = Get-Content $cfgFile -Raw
  $hostMatch = [regex]::Match($cfgText, 'PRC_HOST\s*=\s*"([^"]+)"')
  $portMatch = [regex]::Match($cfgText, 'PRC_PORT\s*=\s*"([^"]+)"')
  $tlsMatch = [regex]::Match($cfgText, 'PRC_TLS_CERT\s*=\s*"([^"]+)"')
  if ($hostMatch.Success -and $hostMatch.Groups[1].Value -ne "127.0.0.1" -and $tlsMatch.Success) {
    $lanIp = (Get-NetIPAddress -AddressFamily IPv4 | Where-Object { $_.IPAddress -notmatch '^(127|169\.254)' -and $_.PrefixOrigin -ne 'WellKnown' } | Select-Object -First 1).IPAddress
    $port = if ($portMatch.Success) { $portMatch.Groups[1].Value } else { "8443" }
    $controllerUrl = "https://${lanIp}:$port/"
  }
}

$desktop = [Environment]::GetFolderPath("Desktop")
$startMenu = Join-Path ([Environment]::GetFolderPath("Programs")) "Easy Remote Connect"
New-AppShortcut $desktop "Easy Remote Connect" $controllerUrl
New-AppShortcut $startMenu "Easy Remote Connect" $controllerUrl
New-AppShortcut $desktop "Easy Remote Connect - Agent Dashboard" "http://127.0.0.1:47820/"
New-AppShortcut $startMenu "Agent Dashboard" "http://127.0.0.1:47820/"

Write-Host "Running in the background (no windows open). Agent dashboard: http://127.0.0.1:47820/"
Write-Host "Controller (no install needed): $controllerUrl -> log in with the owner password -> device appears automatically."
Write-Host "Icons for both are now on your Desktop and in the Start Menu under 'Easy Remote Connect' - pin or move them anywhere."
Write-Host "To stop everything, run Stop.bat - closing this window does NOT stop it."
