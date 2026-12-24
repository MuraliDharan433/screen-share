# Starts the Easy Remote Connect server. Settings come from server\server.config.ps1 (optional).
# Output is appended to server\server.log so you can see what happened when it runs hidden at logon.
$root = Split-Path -Parent $PSScriptRoot
$cfg = Join-Path $root "server\server.config.ps1"
if (Test-Path $cfg) { . $cfg }
Set-Location (Join-Path $root "server")
npm start 2>&1 | Tee-Object -FilePath (Join-Path $root "server\server.log") -Append
