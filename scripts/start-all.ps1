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

# Network check: when this PC has moved to another network, its address changed and the server needs a new
# certificate. Done here so Start.bat is the only thing to click.
. (Join-Path $PSScriptRoot "lan-cert.ps1")
$cfgFile = Join-Path $root "server\server.config.ps1"
$cfgText = if (Test-Path $cfgFile) { Get-Content $cfgFile -Raw } else { "" }
function Get-Setting($name) { [regex]::Match($cfgText, "$name\s*=\s*`"([^`"]+)`"").Groups[1].Value }
$port = Get-Setting "PRC_PORT"; if (-not $port) { $port = "8443" }
$certFile = Get-Setting "PRC_TLS_CERT"
$lan = $certFile -and (Get-Setting "PRC_HOST") -ne "127.0.0.1"
$restart = $false
if ($lan) {
  $lanIp = Get-LanIp
  $lanName = Get-LanName
  if (-not $lanIp) { Write-Host "This PC is not connected to a network. Connect to Wi-Fi, then run Start.bat again."; exit 1 }
  if (-not (Get-NetFirewallRule -DisplayName "PRC Server" -ErrorAction SilentlyContinue)) {
    Write-Host "Windows will ask for permission once - click Yes."
    $setup = Join-Path $PSScriptRoot "setup-lan-server.ps1"
    Start-Process powershell -Verb RunAs -Wait -ArgumentList "-NoProfile -ExecutionPolicy Bypass -File `"$setup`" -Ip $lanIp -Port $port"
    $restart = $true
  }
  $names = @($lanName, $lanIp, "localhost", "127.0.0.1")
  if (-not (Test-LanCert $certFile $names)) {
    Write-Host "New network found ($lanIp). Updating the server..."
    $mkcert = Get-Mkcert
    if (-not $mkcert) { throw "The certificate tool is missing. Run scripts\setup-lan-server.ps1 as Administrator once." }
    New-LanCert $mkcert $certFile (Get-Setting "PRC_TLS_KEY") $names
    $restart = $true
  }
}

# A server that is already running keeps its old certificate until it restarts.
$running = Get-NetTCPConnection -LocalPort $port -State Listen -ErrorAction SilentlyContinue
if ($running -and $restart) {
  Get-CimInstance Win32_Process -Filter "Name='node.exe'" | Where-Object { $_.CommandLine -and $_.CommandLine -like "*$root*" } |
    ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
  Start-Sleep -Seconds 1
  $running = $null
}

# Server, fully hidden. Output still goes to server\server.log.
if (-not $running) {
$serverProc = Start-Process powershell -ArgumentList "-NoProfile", "-WindowStyle", "Hidden", "-ExecutionPolicy", "Bypass", "-File", (Join-Path $PSScriptRoot "start-server.ps1") `
  -WindowStyle Hidden -PassThru
$serverProc.Id | Out-File (Join-Path $runDir "server.pid") -Encoding ascii
}
for ($i = 0; $i -lt 40 -and -not (Get-NetTCPConnection -LocalPort $port -State Listen -ErrorAction SilentlyContinue); $i++) { Start-Sleep -Milliseconds 500 }
if (-not (Get-NetTCPConnection -LocalPort $port -State Listen -ErrorAction SilentlyContinue)) {
  throw "The server did not start. Details: $(Join-Path $root 'server\server.log')"
}

# Agent, fully hidden (it re-launches itself with no window, same as the installer does).
if (-not (Get-Process erc-agent -ErrorAction SilentlyContinue)) {
  $installed = Join-Path $env:LOCALAPPDATA "EasyRemoteConnect\erc-agent.exe"
  $runExe = if (Test-Path $installed) { $installed } else { $agentExe }
  Start-Process $runExe -ArgumentList "run", "--background" -WorkingDirectory (Split-Path -Parent $runExe) -WindowStyle Hidden
}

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
$controllerUrl = if ($lan) { "https://${lanName}:$port/" } else { "http://127.0.0.1:$port/" }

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
Start-Process $controllerUrl
