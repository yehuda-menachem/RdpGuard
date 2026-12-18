# Builds the release exe and the Inno Setup installer into dist\.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
Remove-Item Env:RDPGUARD_NO_ELEVATE -ErrorAction SilentlyContinue  # release must embed requireAdministrator
cargo build --release -p rdpguard --manifest-path "$root\Cargo.toml"
if ($LASTEXITCODE) { throw "cargo build failed" }
$iscc = @("${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe", "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe") |
  Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw "Inno Setup 6 not found: winget install JRSoftware.InnoSetup" }
& $iscc "$root\installer\RdpGuard.iss"
if ($LASTEXITCODE) { throw "ISCC failed" }
