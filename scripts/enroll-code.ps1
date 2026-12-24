# Prints a one-time device enrollment code (valid 10 minutes). Requires the server to be running.
param(
  [string]$Server = "http://127.0.0.1:8443",
  [Parameter(Mandatory=$true)][string]$Password
)
$ErrorActionPreference = "Stop"
$login = Invoke-RestMethod -Method Post "$Server/auth/login" -ContentType "application/json" -Body (@{ password = $Password } | ConvertTo-Json)
$resp = Invoke-RestMethod -Method Post "$Server/devices/enroll" -Headers @{ Authorization = "Bearer $($login.token)" }
Write-Host "Enrollment code (valid 10 minutes): $($resp.code)"
