# Builds release\EasyRemoteConnect-Setup-<version>.exe: one file to share. Opening it on any Windows PC
# installs the agent, trusts the LAN server's certificate, and runs it in the background.
# Pass -ServerUrl to bake in the server the agent registers with; omit it for same-machine testing.
# -Internet: the one-click setup for a hosted server (works for any address: the file name carries it).
param([string]$ServerUrl, [switch]$Internet)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot

if ($Internet) { $ServerUrl = "" }
Remove-Item Env:PRC_DEFAULT_SERVER -ErrorAction SilentlyContinue
if ($ServerUrl) { $env:PRC_DEFAULT_SERVER = $ServerUrl }
Remove-Item Env:PRC_CA_BASE64 -ErrorAction SilentlyContinue
if ($ServerUrl -match "^https://(10\.|192\.168\.|172\.(1[6-9]|2\d|3[01])\.|[^/:]+\.local\b)") {
  $mkcertExe = Join-Path $env:LOCALAPPDATA "EasyRemoteConnect\tools\mkcert.exe"
  $mkcertCmd = if (Test-Path $mkcertExe) { $mkcertExe } else { (Get-Command mkcert -ErrorAction SilentlyContinue).Source }
  if ($mkcertCmd) {
    $rootCa = Join-Path (& $mkcertCmd -CAROOT) "rootCA.pem"
    if (Test-Path $rootCa) { $env:PRC_CA_BASE64 = (Get-Content $rootCa | Where-Object { $_ -notmatch "-----" }) -join "" }
  }
}

Push-Location (Join-Path $root "agent")
cargo build --release
$ok = $LASTEXITCODE -eq 0
Pop-Location
if (-not $ok) { throw "The agent did not build." }

$version = [regex]::Match((Get-Content (Join-Path $root "agent\Cargo.toml") -Raw), '(?m)^version = "([^"]+)"').Groups[1].Value
New-Item -ItemType Directory -Force (Join-Path $root "release") | Out-Null
$kind = if ($Internet) { "Internet-Setup" } else { "Setup" }
$out = Join-Path $root "release\EasyRemoteConnect-$kind-$version.exe"
Copy-Item (Join-Path $root "agent\target\release\erc-agent.exe") $out -Force
Write-Host "Built: $out"
if ($Internet) {
  # Goes to GitHub, so the hosted server offers it on its "Add device" page.
  $hosted = Join-Path $root "server\hosted-downloads"
  Get-ChildItem $hosted -Filter "EasyRemoteConnect-Internet-Setup-*.exe" | Remove-Item
  Copy-Item $out $hosted
  Write-Host "Ready to push in: $hosted"
}
