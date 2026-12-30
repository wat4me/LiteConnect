# Builds the Windows release in phases so CI can sign between them.
#
#   pwsh scripts/package-windows.ps1 -Stage       # release build + staging folder
#   (optional: sign dist/stage/LiteConnect.exe)
#   pwsh scripts/package-windows.ps1 -Pack        # portable zip + SHA-256 checksum
#   pwsh scripts/package-windows.ps1 -Installer   # NSIS installer (needs makensis)
#   (optional: sign dist/LiteConnect-Setup-<version>.exe)
#   pwsh scripts/package-windows.ps1 -UpdateInfo  # latest.yml for electron-updater
#
# Without a switch every phase runs. Set WINDOWS_SIGNING_MODE=store together with
# WINDOWS_CERT_THUMBPRINT to sign locally with a certificate from the Windows store.
# -TestGuid builds a test installer (own GUID, no process handling, own shortcut name)
# for scripts/test-installer.ps1; it never touches a real install.
param(
    [switch]$Stage,
    [switch]$Pack,
    [switch]$Installer,
    [switch]$UpdateInfo,
    [string]$TestGuid = '',
    [string]$InstallerName = ''
)
$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent $PSScriptRoot
Set-Location $Root
if (-not ($Stage -or $Pack -or $Installer -or $UpdateInfo)) {
    $Stage = $true; $Pack = $true; $Installer = $true; $UpdateInfo = $true
}

# Local signing with a certificate from the Windows certificate store.
function Sign-WithStoreCert([string]$path) {
    if (-not $env:WINDOWS_CERT_THUMBPRINT) { throw 'WINDOWS_CERT_THUMBPRINT is required for store signing' }
    $signtool = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\signtool.exe" -ErrorAction SilentlyContinue |
        Sort-Object FullName -Descending | Select-Object -First 1
    if (-not $signtool) { throw 'signtool.exe not found (install the Windows SDK)' }
    & $signtool.FullName sign /sha1 $env:WINDOWS_CERT_THUMBPRINT /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 $path
    if ($LASTEXITCODE -ne 0) { throw "signtool failed for $path" }
}$meta = cargo metadata --format-version 1 --no-deps | ConvertFrom-Json
$version = ($meta.packages | Where-Object name -eq 'liteconnect-gpui').version
$dist = Join-Path $Root 'dist'
$stageDir = Join-Path $dist 'stage'
$name = "LiteConnect-$version-windows-x64"

if ($Stage) {
    if (-not (Test-Path (Join-Path $Root 'third-party\vcxsrv-runtime\vcxsrv.exe'))) {
        & (Join-Path $PSScriptRoot 'prepare-x11-runtime.ps1')
    }
    cargo build --release -p liteconnect-gpui --locked
    if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }

    if (Test-Path $stageDir) { Remove-Item -Recurse -Force $stageDir }
    New-Item -ItemType Directory -Force $stageDir | Out-Null
    Copy-Item (Join-Path $Root 'target\release\liteconnect-gpui.exe') (Join-Path $stageDir 'LiteConnect.exe')
    # lc-ssh looks for `vcxsrv-runtime` next to the executable.
    Copy-Item -Recurse (Join-Path $Root 'third-party\vcxsrv-runtime') (Join-Path $stageDir 'vcxsrv-runtime')
    Get-ChildItem (Join-Path $stageDir 'vcxsrv-runtime') -Filter '.ready' -Force -ErrorAction SilentlyContinue | Remove-Item -Force
    Copy-Item (Join-Path $Root 'LICENSE') $stageDir
    Copy-Item (Join-Path $Root 'third-party\VcXsrv-NOTICE.txt') $stageDir

    if ($env:WINDOWS_SIGNING_MODE -eq 'store') { Sign-WithStoreCert (Join-Path $stageDir 'LiteConnect.exe') }
    Write-Host "staged $name in $stageDir"
}

if ($Pack) {
    if (-not (Test-Path (Join-Path $stageDir 'LiteConnect.exe'))) { throw 'run -Stage first' }
    if ($env:WINDOWS_SIGNING_MODE -and $env:WINDOWS_SIGNING_MODE -ne 'off') {
        $sig = Get-AuthenticodeSignature -LiteralPath (Join-Path $stageDir 'LiteConnect.exe')
        if ($sig.Status -ne 'Valid') { throw "LiteConnect.exe signature is $($sig.Status)" }
        if (-not $sig.TimeStamperCertificate) { throw 'LiteConnect.exe signature has no timestamp' }
        if ($env:WINDOWS_PUBLISHER_NAME -and $sig.SignerCertificate.Subject -notmatch [regex]::Escape("CN=$($env:WINDOWS_PUBLISHER_NAME)")) {
            throw "unexpected signer: $($sig.SignerCertificate.Subject)"
        }
        Write-Host "signature ok: $($sig.SignerCertificate.Subject)"
    }
    $zip = Join-Path $dist "$name.zip"
    if (Test-Path $zip) { Remove-Item -Force $zip }
    $named = Join-Path $dist $name
    if (Test-Path $named) { Remove-Item -Recurse -Force $named }
    Copy-Item -Recurse $stageDir $named
    Compress-Archive -Path $named -DestinationPath $zip
    Remove-Item -Recurse -Force $named
    $hash = (Get-FileHash -Algorithm SHA256 $zip).Hash.ToLowerInvariant()
    Set-Content -Path "$zip.sha256" -Value "$hash  $name.zip" -NoNewline -Encoding ascii
    Write-Host "packed $zip ($hash)"
}

$setupName = if ($InstallerName) { $InstallerName } else { "LiteConnect-Setup-$version.exe" }
$setup = Join-Path $dist $setupName

function Find-MakeNsis {
    $candidates = @(
        $env:MAKENSIS,
        (Get-Command makensis -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source -First 1),
        "${env:ProgramFiles(x86)}\NSIS\makensis.exe",
        "$env:ProgramFiles\NSIS\makensis.exe",
        "$env:LOCALAPPDATA\electron-builder\Cache\nsis\nsis-3.0.4.1\Bin\makensis.exe"
    )
    foreach ($c in $candidates) { if ($c -and (Test-Path $c)) { return $c } }
    throw 'makensis not found: install NSIS 3 or set MAKENSIS'
}

if ($Installer) {
    if (-not (Test-Path (Join-Path $stageDir 'LiteConnect.exe'))) { throw 'run -Stage first' }
    $makensis = Find-MakeNsis
    $quad = (($version -split '[-+]')[0] + '.0')
    $nsi = Join-Path $Root 'packaging\windows\LiteConnect.nsi'
    $defines = @(
        "/DVERSION=$version",
        "/DVERSION_QUAD=$quad",
        "/DSTAGE_DIR=$stageDir",
        "/DOUTFILE=$setup",
        "/DICON=$(Join-Path $Root 'apps\gpui-app\assets\LiteConnect.ico')"
    )
    if ($TestGuid) { $defines += "/DAPP_GUID=$TestGuid"; $defines += '/DTEST_MODE' }
    if (Test-Path $setup) { Remove-Item -Force $setup }
    & $makensis /V2 /INPUTCHARSET UTF8 @defines $nsi
    if ($LASTEXITCODE -ne 0) { throw "makensis failed ($LASTEXITCODE)" }
    if ($env:WINDOWS_SIGNING_MODE -eq 'store' -and -not $TestGuid) { Sign-WithStoreCert $setup }
    Write-Host "built $setup"
}

if ($UpdateInfo) {
    if (-not (Test-Path $setup)) { throw 'run -Installer first' }
    if ($env:WINDOWS_SIGNING_MODE -and $env:WINDOWS_SIGNING_MODE -ne 'off') {
        $sig = Get-AuthenticodeSignature -LiteralPath $setup
        if ($sig.Status -ne 'Valid') { throw "$setupName signature is $($sig.Status)" }
    }
    # electron-updater (Electron 1.0.x) reads this to offer the installer as an update.
    $bytes = [IO.File]::ReadAllBytes($setup)
    $sha512 = [Convert]::ToBase64String([Security.Cryptography.SHA512]::HashData($bytes))
    $size = $bytes.Length
    $date = (Get-Date).ToUniversalTime().ToString("yyyy-MM-dd'T'HH:mm:ss.fff'Z'")
    $yml = @(
        "version: $version",
        'files:',
        "  - url: $setupName",
        "    sha512: $sha512",
        "    size: $size",
        "path: $setupName",
        "sha512: $sha512",
        "releaseDate: '$date'"
    ) -join "`n"
    Set-Content -Path (Join-Path $dist 'latest.yml') -Value ($yml + "`n") -NoNewline -Encoding utf8NoBOM
    $hash = (Get-FileHash -Algorithm SHA256 $setup).Hash.ToLowerInvariant()
    Set-Content -Path "$setup.sha256" -Value "$hash  $setupName" -NoNewline -Encoding ascii
    Write-Host "wrote latest.yml for $setupName ($size bytes)"
}