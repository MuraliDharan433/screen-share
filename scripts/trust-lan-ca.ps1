# Run on each OTHER device (as Administrator): makes Windows, Chrome and the agent trust the server's certificate.
$ErrorActionPreference = "Stop"
if (-not ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole("Administrators")) {
  throw "Right-click Trust-Server.bat -> Run as administrator."
}
$ca = Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) "rootCA.pem"
Import-Certificate -FilePath $ca -CertStoreLocation Cert:\LocalMachine\Root | Out-Null
Write-Host "Certificate trusted. Restart Chrome. Server URL: $(Get-Content (Join-Path (Split-Path $ca) 'SERVER-URL.txt'))"
