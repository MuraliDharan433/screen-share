# Builds a distributable folder + zip: release\windows\EasyRemoteConnect-windows.zip
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$out = Join-Path $root "release\windows\EasyRemoteConnect"

Push-Location (Join-Path $root "agent");  cargo build --release; Pop-Location
Push-Location (Join-Path $root "webapp"); npm install; npm run build; Pop-Location   # -> server/public
Push-Location (Join-Path $root "server"); npm install; Pop-Location

if (Test-Path $out) { Remove-Item $out -Recurse -Force }
New-Item -ItemType Directory -Force $out | Out-Null
Copy-Item (Join-Path $root "agent\target\release\erc-agent.exe") $out
Copy-Item (Join-Path $root "extension\dist") (Join-Path $out "extension") -Recurse
Copy-Item (Join-Path $root "scripts\install-native-host.ps1") $out
Copy-Item (Join-Path $root "docs") (Join-Path $out "docs") -Recurse
Copy-Item (Join-Path $root "server") (Join-Path $out "server") -Recurse -Exclude "data"
Compress-Archive -Path $out -DestinationPath "$out-windows.zip" -Force
Write-Host "Packaged: $out-windows.zip"
Write-Host "On the target PC: load extension\ in Chrome, then run install-native-host.ps1 -ExtensionId <ID> -AgentExe <path>\erc-agent.exe"
