param(
  [Parameter(Mandatory=$true)][string]$ExtensionId,
  [string]$AgentExe = ""
)
if (-not $AgentExe) {
  $root = Split-Path -Parent $MyInvocation.MyCommand.Path
  $AgentExe = Join-Path $root "..\agent\target\debug\erc-agent.exe"
}
# Registers the native messaging host for the current user (HKCU, no admin needed).
$ErrorActionPreference = "Stop"
if ($ExtensionId -notmatch '^[a-p]{32}$') { throw "ExtensionId must be 32 chars a-p (copy it from chrome://extensions)" }
$AgentExe = (Resolve-Path $AgentExe).Path   # fails if not built yet: run 'cargo build' first
$dir = Join-Path $env:APPDATA "EasyRemoteConnect"
New-Item -ItemType Directory -Force $dir | Out-Null
$manifestPath = Join-Path $dir "com.easyremoteconnect.agent.json"
$manifest = [ordered]@{
  name = "com.easyremoteconnect.agent"
  description = "Easy Remote Connect native agent"
  path = $AgentExe
  type = "stdio"
  allowed_origins = @("chrome-extension://$ExtensionId/")
}
[IO.File]::WriteAllText($manifestPath, ($manifest | ConvertTo-Json), (New-Object Text.UTF8Encoding($false)))
$key = "HKCU:\Software\Google\Chrome\NativeMessagingHosts\com.easyremoteconnect.agent"
New-Item -Path $key -Force | Out-Null
Set-ItemProperty -Path $key -Name "(default)" -Value $manifestPath
Write-Host "Installed. Manifest: $manifestPath"
