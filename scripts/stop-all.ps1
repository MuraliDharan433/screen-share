# Stops the background server and agent started by Start.bat.
# Finds them by what they actually are (not a saved PID, which is unreliable through the npm/cmd/node launch chain).
$root = Split-Path -Parent $PSScriptRoot

$serverProcs = Get-CimInstance Win32_Process -Filter "Name='node.exe'" |
  Where-Object { $_.CommandLine -and $_.CommandLine -like "*$root*" }
if ($serverProcs) {
  foreach ($p in $serverProcs) { Stop-Process -Id $p.ProcessId -Force -ErrorAction SilentlyContinue }
  Write-Host "Server stopped ($($serverProcs.Count) process(es))."
} else {
  Write-Host "Server was not running."
}

$agent = Get-Process erc-agent -ErrorAction SilentlyContinue
if ($agent) {
  $agent | Stop-Process -Force
  Write-Host "Agent stopped."
} else {
  Write-Host "Agent was not running."
}

Remove-Item (Join-Path $root ".run\server.pid") -Force -ErrorAction SilentlyContinue
