# Registers per-user scheduled tasks that start at logon (no admin needed).
#   -Server                 start the server (scripts\start-server.ps1), hidden
#   -Agent [-AgentExe PATH] start the agent in a visible console (it shows the Allow/Reject prompt)
#   -Remove                 delete the tasks
param(
  [switch]$Server,
  [switch]$Agent,
  [string]$AgentExe = "",
  [switch]$Remove
)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$user = "$env:USERDOMAIN\$env:USERNAME"

if ($Remove) {
  foreach ($n in "EasyRemoteConnect-Server", "EasyRemoteConnect-Agent") {
    if (Get-ScheduledTask -TaskName $n -ErrorAction SilentlyContinue) { Unregister-ScheduledTask -TaskName $n -Confirm:$false; Write-Host "Removed $n" }
  }
  return
}
if (-not ($Server -or $Agent)) { throw "Specify -Server and/or -Agent (or -Remove)" }

$trigger   = New-ScheduledTaskTrigger -AtLogOn -User $user
$principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Limited
$settings  = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -StartWhenAvailable `
             -ExecutionTimeLimit ([TimeSpan]::Zero) -RestartCount 3 -RestartInterval (New-TimeSpan -Minutes 1)

if ($Server) {
  $script = Join-Path $root "scripts\start-server.ps1"
  $action = New-ScheduledTaskAction -Execute "powershell.exe" `
            -Argument "-NoProfile -WindowStyle Hidden -ExecutionPolicy Bypass -File `"$script`""
  Register-ScheduledTask -TaskName "EasyRemoteConnect-Server" -Action $action -Trigger $trigger -Principal $principal -Settings $settings -Force | Out-Null
  Write-Host "Server will start automatically when $user logs on. Log: $root\server\server.log"
}
if ($Agent) {
  if (-not $AgentExe) { $AgentExe = Join-Path $root "agent\target\release\erc-agent.exe" }
  $AgentExe = (Resolve-Path $AgentExe).Path
  $action = New-ScheduledTaskAction -Execute $AgentExe -Argument "run" -WorkingDirectory (Split-Path -Parent $AgentExe)
  Register-ScheduledTask -TaskName "EasyRemoteConnect-Agent" -Action $action -Trigger $trigger -Principal $principal -Settings $settings -Force | Out-Null
  Write-Host "Agent will start automatically (visible window) when $user logs on."
}
