# Shared by Start.bat and setup-lan-server.ps1: this PC's network address, its fixed network name, and the
# server certificate that has to match both. Creating a certificate needs no Administrator rights once
# setup-lan-server.ps1 has been run the first time.

function Get-LanIp {
  # The address on the network that has a router (skips VPN, virtual and unplugged adapters).
  $cfg = Get-NetIPConfiguration | Where-Object { $_.NetAdapter.Status -eq "Up" -and $_.IPv4DefaultGateway } | Select-Object -First 1
  if ($cfg) { return @($cfg.IPv4Address)[0].IPAddress }
  return (Get-NetIPAddress -AddressFamily IPv4 | Where-Object { $_.IPAddress -notmatch '^(127|169\.254)' -and $_.PrefixOrigin -ne 'WellKnown' } | Select-Object -First 1).IPAddress
}

# Other Windows PCs on the same network can find this PC by this name, whatever its address is.
function Get-LanName { return "$([System.Net.Dns]::GetHostName().ToLower()).local" }

function Get-Mkcert {
  $exe = Join-Path $env:LOCALAPPDATA "EasyRemoteConnect\tools\mkcert.exe"
  if (Test-Path $exe) { return $exe }
  return (Get-Command mkcert -ErrorAction SilentlyContinue).Source
}

function Test-LanCert([string]$CertFile, [string[]]$Names) {
  if (-not (Test-Path $CertFile)) { return $false }
  $cert = New-Object System.Security.Cryptography.X509Certificates.X509Certificate2 $CertFile
  if ($cert.NotAfter -lt (Get-Date).AddDays(7)) { return $false }
  $san = $cert.Extensions | Where-Object { $_.Oid.Value -eq "2.5.29.17" }
  if (-not $san) { return $false }
  $have = $san.Format($true) -split "\r?\n" | ForEach-Object { ($_ -split "[=:]", 2)[-1].Trim() }
  foreach ($n in $Names) { if ($have -notcontains $n) { return $false } }
  return $true
}

function New-LanCert([string]$Mkcert, [string]$CertFile, [string]$KeyFile, [string[]]$Names) {
  # mkcert reports progress on stderr; that must not count as a failure.
  $old = $ErrorActionPreference; $ErrorActionPreference = "Continue"
  & $Mkcert -cert-file $CertFile -key-file $KeyFile @Names
  $code = $LASTEXITCODE; $ErrorActionPreference = $old
  if ($code -ne 0) { throw "The server certificate could not be created." }
}
