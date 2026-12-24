# Copy this file to server.config.ps1 and edit the paths/IP. (server.config.ps1 is read by scripts\start-server.ps1)
$env:PRC_HOST     = "0.0.0.0"                   # listen on the LAN; REQUIRES the TLS settings below
$env:PRC_PORT     = "8443"
$env:PRC_TLS_CERT = "C:\prc\certs\server.pem"
$env:PRC_TLS_KEY  = "C:\prc\certs\server-key.pem"
# Do NOT put the owner password here. Set PRC_OWNER_PASSWORD only for the very first run.
