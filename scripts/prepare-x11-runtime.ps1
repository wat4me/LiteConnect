$ErrorActionPreference = "Stop"

$Root = Split-Path -Parent $PSScriptRoot
$Base = Join-Path $Root "third-party"
$Installer = Join-Path $Base "vcxsrv-64.1.20.14.0.installer.exe"
$Runtime = Join-Path $Base "vcxsrv-runtime"
$ExpectedHash = "7a5cd7d9d0ac982f09c8a93051fc48ab072fcc4b52237d1b91494363b9dad27e"

if (-not (Test-Path $Installer)) {
    throw "Missing VcXsrv installer at $Installer"
}

$ActualHash = (Get-FileHash -Path $Installer -Algorithm SHA256).Hash.ToLowerInvariant()
if ($ActualHash -ne $ExpectedHash) {
    throw "VcXsrv installer checksum mismatch: expected $ExpectedHash, got $ActualHash"
}

if (Test-Path (Join-Path $Runtime "vcxsrv.exe")) {
    Write-Host "Portable VcXsrv runtime already prepared at $Runtime"
    exit 0
}

$SevenZip = @(
    (Get-Command 7z.exe -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source -ErrorAction SilentlyContinue),
    (Join-Path $env:ProgramFiles "7-Zip\7z.exe"),
    (Join-Path ${env:ProgramFiles(x86)} "7-Zip\7z.exe")
) | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1

if (-not $SevenZip) {
    throw "7z.exe is required to extract the NSIS VcXsrv installer (install 7-Zip and re-run)."
}

New-Item -ItemType Directory -Force -Path $Runtime | Out-Null
& $SevenZip x $Installer "-o$Runtime" '-x!$PLUGINSDIR' '-x!uninstall.exe' -y | Out-Null
if ($LASTEXITCODE -ne 0) {
    throw "7-Zip extraction failed with exit code $LASTEXITCODE"
}

Write-Host "Prepared portable VcXsrv runtime at $Runtime (no system installation)."
