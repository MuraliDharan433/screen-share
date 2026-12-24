# Run ONCE on the PC that will host the server (the "server PC"), in PowerShell as Administrator.
# Creates a trusted TLS certificate for this PC's LAN IP, writes server\server.config.ps1, opens the firewall port,
# and prepares release\lan-client\ (the certificate + a one-click trust script) for your other devices.
param([string]$Ip = "", [int]$Port = 8443)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
if (-not ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole("Administrators")) {
  throw "Run this in PowerShell as Administrator (right-click -> Run as administrator)."
}
if (-not $Ip) {
  $Ip = (Get-NetIPAddress -AddressFamily IPv4 | Where-Object { $_.IPAddress -notmatch '^(127|169\.254)' -and $_.PrefixOrigin -ne 'WellKnown' } | Select-Object -First 1).IPAddress
}
Write-Host "Server IP: $Ip  (give this PC a fixed IP / DHCP reservation in your router so it never changes)"

$mkcertCmd = Get-Command mkcert -ErrorAction SilentlyContinue
if (-not $mkcertCmd) {
  # winget refuses user-scope package installs from an elevated (Administrator) session, which this
  # script requires — so fetch the official binary from GitHub releases directly instead.
  $toolsDir = Join-Path $env:LOCALAPPDATA "EasyRemoteConnect\tools"
  New-Item -ItemType Directory -Force $toolsDir | Out-Null
  $mkcertExe = Join-Path $toolsDir "mkcert.exe"
  if (-not (Test-Path $mkcertExe)) {
    Write-Host "Downloading mkcert..."
    $release = Invoke-RestMethod "https://api.github.com/repos/FiloSottile/mkcert/releases/latest"
    $asset = $release.assets | Where-Object { $_.name -like "mkcert-*-windows-amd64.exe" } | Select-Object -First 1
    if (-not $asset) { throw "Could not find a Windows mkcert release asset. Install it yourself from https://github.com/FiloSottile/mkcert/releases and re-run this script." }
    Invoke-WebRequest -Uri $asset.browser_download_url -OutFile $mkcertExe -UseBasicParsing
  }
  $mkcertCmd = $mkcertExe
}
& $mkcertCmd -install
$certs = Join-Path $env:LOCALAPPDATA "EasyRemoteConnect\certs"
New-Item -ItemType Directory -Force $certs | Out-Null
& $mkcertCmd -cert-file (Join-Path $certs "server.pem") -key-file (Join-Path $certs "server-key.pem") $Ip localhost 127.0.0.1

@"
`$env:PRC_HOST     = "0.0.0.0"
`$env:PRC_PORT     = "$Port"
`$env:PRC_TLS_CERT = "$certs\server.pem"
`$env:PRC_TLS_KEY  = "$certs\server-key.pem"
"@ | Set-Content (Join-Path $root "server\server.config.ps1") -Encoding ascii

New-NetFirewallRule -DisplayName "PRC Server" -Direction Inbound -Protocol TCP -LocalPort $Port -Profile Any -Action Allow -ErrorAction SilentlyContinue | Out-Null

# Files for the other devices.
$client = Join-Path $root "release\lan-client"
New-Item -ItemType Directory -Force $client | Out-Null
Copy-Item (Join-Path (& $mkcertCmd -CAROOT) "rootCA.pem") (Join-Path $client "rootCA.pem") -Force
Copy-Item (Join-Path $PSScriptRoot "trust-lan-ca.ps1") $client -Force
Set-Content (Join-Path $client "Trust-Server.bat") "@echo off`r`npowershell -NoProfile -ExecutionPolicy Bypass -File `"%~dp0trust-lan-ca.ps1`"`r`npause" -Encoding ascii
Set-Content (Join-Path $client "SERVER-URL.txt") "https://${Ip}:$Port" -Encoding ascii

Write-Host ""
Write-Host "Done. Server URL for the controller:  https://${Ip}:$Port"
Write-Host "Copy the folder  $client  to every OTHER device and run Trust-Server.bat there (as Administrator)."
Write-Host "Then start the server with Start.bat."
