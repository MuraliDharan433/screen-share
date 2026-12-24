# Builds release\EasyRemoteConnect-Setup.zip: one file to share, unzip it on any Windows PC and
# double-click Install.bat -- it installs, trusts the server's certificate (if this was built for a
# LAN server), and self-registers with no code. One script, one zip, nothing else to copy around.
# Pass -ServerUrl to bake in the server the agent self-registers with (zero-touch pairing, no code
# needed). Omit it to keep the loopback-only default for same-machine testing.
param([string]$ServerUrl)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$out = Join-Path $root "release\EasyRemoteConnect-Setup"

if ($ServerUrl) { $env:PRC_DEFAULT_SERVER = $ServerUrl }
Push-Location (Join-Path $root "agent");     cargo build --release; Pop-Location
Push-Location (Join-Path $root "extension"); npm install; npm run build; Pop-Location

if (Test-Path $out) { Remove-Item $out -Recurse -Force }
New-Item -ItemType Directory -Force $out | Out-Null
Copy-Item (Join-Path $root "agent\target\release\erc-agent.exe") $out
Copy-Item (Join-Path $root "extension\dist") (Join-Path $out "extension") -Recurse
Copy-Item (Join-Path $PSScriptRoot "install-windows.ps1") $out
Set-Content (Join-Path $out "Install.bat") "@echo off`r`npowershell -NoProfile -ExecutionPolicy Bypass -File `"%~dp0install-windows.ps1`"`r`npause" -Encoding ascii
Set-Content (Join-Path $out "Uninstall.bat") "@echo off`r`npowershell -NoProfile -ExecutionPolicy Bypass -File `"%~dp0install-windows.ps1`" -Uninstall`r`npause" -Encoding ascii

# If scripts\setup-lan-server.ps1 has been run on this machine and ServerUrl is a LAN address, bundle its CA certificate so Install.bat can trust it automatically -- no separate
# lan-client folder or Trust-Server.bat to copy around.
if ($ServerUrl -match "^https://(10\.|192\.168\.|172\.(1[6-9]|2\d|3[01])\.)") {
  $mkcertExe = Join-Path $env:LOCALAPPDATA "EasyRemoteConnect\tools\mkcert.exe"
  $mkcertCmd = if (Test-Path $mkcertExe) { $mkcertExe } else { (Get-Command mkcert -ErrorAction SilentlyContinue).Source }
  if ($mkcertCmd) {
    $rootCa = Join-Path (& $mkcertCmd -CAROOT) "rootCA.pem"
    if (Test-Path $rootCa) { Copy-Item $rootCa (Join-Path $out "rootCA.pem") }
  }
}

Compress-Archive -Path "$out\*" -DestinationPath "$out.zip" -Force
Write-Host "Built: $out.zip"
