# Changes the owner password (the one for the controller page). Typed hidden; nothing is shown or logged.
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot

function Read-Hidden([string]$Prompt) {
  $s = Read-Host $Prompt -AsSecureString
  $ptr = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($s)
  try { [Runtime.InteropServices.Marshal]::PtrToStringBSTR($ptr) } finally { [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($ptr) }
}

Write-Host "Choose a new owner password (at least 10 characters)."
Write-Host "Nothing appears while you type - that is normal. This ends any open remote session."
Write-Host ""
while ($true) {
  $pw = Read-Hidden "New password"
  if ($pw.Length -lt 10) { Write-Host "Too short - use at least 10 characters."; continue }
  if ($pw -cne (Read-Hidden "Type it again")) { Write-Host "They do not match. Try again."; continue }
  break
}

$OutputEncoding = New-Object System.Text.UTF8Encoding $false
Push-Location (Join-Path $root "server")
try { $pw | & node "node_modules\tsx\dist\cli.mjs" "src\set-password.ts" } finally { Pop-Location; $pw = $null }
if ($LASTEXITCODE -ne 0) { Write-Host "The password was NOT changed."; exit 1 }

# The running server still has the old password in memory.
Get-CimInstance Win32_Process -Filter "Name='node.exe'" | Where-Object { $_.CommandLine -and $_.CommandLine -like "*$root*" } |
  ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
Start-Sleep -Seconds 1
& (Join-Path $PSScriptRoot "start-all.ps1")
Write-Host ""
Write-Host "Done. Sign in with your new password."
