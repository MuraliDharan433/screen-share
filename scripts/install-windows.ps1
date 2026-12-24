# Installs Easy Remote Connect for the current user (no admin needed):
#  - copies the agent and the Chrome extension to %LOCALAPPDATA%\EasyRemoteConnect
#  - registers the native messaging host for the extension
#  - starts the agent now and at every login, with no console window (control it from its dashboard)
# Run from the folder that contains erc-agent.exe and extension\ (Install.bat does this).
param([switch]$Uninstall)
$ErrorActionPreference = "Stop"
$ExtensionId = "flmmphgadbnojbbkaekmdhijmkjafplo"   # fixed by the "key" in the extension manifest
$src = Split-Path -Parent $MyInvocation.MyCommand.Path
$dest = Join-Path $env:LOCALAPPDATA "EasyRemoteConnect"
$runKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
$nmKey = "HKCU:\Software\Google\Chrome\NativeMessagingHosts\com.easyremoteconnect.agent"

Get-Process erc-agent -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 500

if ($Uninstall) {
  Remove-ItemProperty $runKey -Name "EasyRemoteConnect" -ErrorAction SilentlyContinue
  Remove-Item $nmKey -ErrorAction SilentlyContinue
  Remove-Item $dest -Recurse -Force -ErrorAction SilentlyContinue
  Remove-Item (Join-Path ([Environment]::GetFolderPath("Desktop")) "Easy Remote Connect.url") -ErrorAction SilentlyContinue
  Remove-Item (Join-Path ([Environment]::GetFolderPath("Programs")) "Easy Remote Connect") -Recurse -Force -ErrorAction SilentlyContinue
  Write-Host "Uninstalled. (Remove the extension in chrome://extensions. Your device config in %APPDATA%\EasyRemoteConnect was kept."
  Write-Host "If this install trusted a server certificate, it's still trusted for this account -- remove it yourself"
  Write-Host "via certmgr.msc -> Trusted Root Certification Authorities if you want it gone.)"
  return
}

New-Item -ItemType Directory -Force $dest | Out-Null
Copy-Item (Join-Path $src "erc-agent.exe") $dest -Force
$extDest = Join-Path $dest "extension"
if (Test-Path $extDest) { Remove-Item $extDest -Recurse -Force }
Copy-Item (Join-Path $src "extension") $extDest -Recurse
$exe = Join-Path $dest "erc-agent.exe"

# Trust the server's certificate, if this package was built for a LAN server (rootCA.pem sits next
# to this script when scripts\build-installer.ps1 bundled one). `-user` needs no admin rights: it
# trusts the CA for this Windows account only, which is enough for the agent and any browser on it.
$rootCa = Join-Path $src "rootCA.pem"
if (Test-Path $rootCa) {
  & certutil -user -addstore -f "ROOT" $rootCa | Out-Null
  Write-Host "Trusted this server's certificate for this account."
}

# Native messaging host (lets the extension popup read the agent's status).
$cfgDir = Join-Path $env:APPDATA "EasyRemoteConnect"
New-Item -ItemType Directory -Force $cfgDir | Out-Null
$manifestPath = Join-Path $cfgDir "com.easyremoteconnect.agent.json"
$manifest = [ordered]@{
  name = "com.easyremoteconnect.agent"; description = "Easy Remote Connect native agent"
  path = $exe; type = "stdio"; allowed_origins = @("chrome-extension://$ExtensionId/")
}
[IO.File]::WriteAllText($manifestPath, ($manifest | ConvertTo-Json), (New-Object Text.UTF8Encoding($false)))
New-Item -Path $nmKey -Force | Out-Null
Set-ItemProperty -Path $nmKey -Name "(default)" -Value $manifestPath

# Start at login, hidden (same value the dashboard's "start at login" switch uses).
Set-ItemProperty -Path $runKey -Name "EasyRemoteConnect" -Value "`"$exe`" run --background"
Start-Process $exe -ArgumentList "run", "--background" -WorkingDirectory $dest

# Desktop + Start Menu icons for the dashboard, so there's something to click/pin/move around like
# an ordinary installed app instead of a hidden background process. A plain .url file (not a COM
# ShellLink) keeps this simple: double-click opens the dashboard in the default browser, and it
# carries the agent's own icon.
function New-DashboardShortcut($folder) {
  New-Item -ItemType Directory -Force $folder | Out-Null
  $url = Join-Path $folder "Easy Remote Connect.url"
  Set-Content -Path $url -Encoding ascii -Value @(
    "[InternetShortcut]"
    "URL=http://127.0.0.1:47820/"
    "IconFile=$exe"
    "IconIndex=0"
  )
}
$desktop = [Environment]::GetFolderPath("Desktop")
$startMenu = Join-Path ([Environment]::GetFolderPath("Programs")) "Easy Remote Connect"
New-DashboardShortcut $desktop
New-DashboardShortcut $startMenu

Write-Host ""
Write-Host "Installed. The agent now runs in the background and starts at every login."
Write-Host "Dashboard: http://127.0.0.1:47820/ -- also on the Desktop and in the Start Menu as"
Write-Host "'Easy Remote Connect'; pin or move that icon anywhere you like."
Write-Host ""
Write-Host "Last step (Chrome does not allow doing this silently):"
Write-Host "  chrome://extensions -> Developer mode -> Load unpacked -> $extDest"
Start-Process "http://127.0.0.1:47820/"
