# Exercises the NSIS installer without touching a real LiteConnect install.
#
#   pwsh scripts/package-windows.ps1 -Stage            # once, if dist/stage is missing
#   pwsh scripts/test-installer.ps1
#
# It builds a TEST_MODE installer (throwaway GUID and shortcut name, never closes or
# starts processes) and checks three cases in a temp folder:
#   1. upgrade over a fake Electron 1.0.x install, run the way electron-updater runs it
#   2. fresh install into a chosen folder
#   3. uninstall
# Everything it creates (folders, HKCU keys, test shortcuts) is removed at the end.
$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent $PSScriptRoot
Set-Location $Root

$guid = 'liteconnect-installer-test-' + [guid]::NewGuid().ToString('N').Substring(0, 8)
$shortcut = 'LiteConnect-InstallerTest'
# Under target/ so a build-folder antivirus exclusion also covers the test installs.
$tmp = Join-Path $Root "target\installer-test\$guid"
$setupName = 'LiteConnect-Setup-test.exe'
$setup = Join-Path $Root "dist\$setupName"
$appKey = "HKCU:\Software\$guid"
$uninstKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\$guid"
$desktopLnk = Join-Path ([Environment]::GetFolderPath('Desktop')) "$shortcut.lnk"
$startLnk = Join-Path ([Environment]::GetFolderPath('Programs')) "$shortcut.lnk"
$failures = [System.Collections.Generic.List[string]]::new()
function Check([bool]$ok, [string]$what) {
    if ($ok) { Write-Host "  ok   $what" } else { Write-Host "  FAIL $what" -ForegroundColor Red; $failures.Add($what) }
}
function Find-MakeNsis {
    foreach ($c in @($env:MAKENSIS,
            (Get-Command makensis -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source -First 1),
            "${env:ProgramFiles(x86)}\NSIS\makensis.exe",
            "$env:LOCALAPPDATA\electron-builder\Cache\nsis\nsis-3.0.4.1\Bin\makensis.exe")) {
        if ($c -and (Test-Path $c)) { return $c }
    }
    throw 'makensis not found'
}
# Every step is timed; an installer or uninstaller that does not finish in time is
# killed and reported instead of hanging the run.
$StepTimeoutSec = 180
$clock = [Diagnostics.Stopwatch]::StartNew()
function Step([string]$what) {
    Write-Host ("[{0,5:n1}s] {1}" -f $clock.Elapsed.TotalSeconds, $what)
}
function Run-Exe([string]$exe, [string[]]$argv) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $p = Start-Process -FilePath $exe -ArgumentList $argv -PassThru
    if (-not $p.WaitForExit($StepTimeoutSec * 1000)) {
        $p.Kill($true)
        Write-Host ("        timed out after {0}s: {1}" -f $StepTimeoutSec, (Split-Path -Leaf $exe)) -ForegroundColor Red
        return -1
    }
    Write-Host ("        {0} finished in {1:n1}s" -f (Split-Path -Leaf $exe), $sw.Elapsed.TotalSeconds)
    return $p.ExitCode
}
function Run-Setup([string[]]$argv) { Run-Exe $setup $argv }
function Shortcut-Target([string]$lnk) {
    (New-Object -ComObject WScript.Shell).CreateShortcut($lnk).TargetPath
}

try {
    $meta = cargo metadata --format-version 1 --no-deps | ConvertFrom-Json
    $version = ($meta.packages | Where-Object name -eq 'liteconnect-gpui').version
    Step 'building test installer (no compression)'
    & (Join-Path $PSScriptRoot 'package-windows.ps1') -Installer -TestGuid $guid -InstallerName $setupName | Out-Host
    $newExeSize = (Get-Item (Join-Path $Root 'dist\stage\LiteConnect.exe')).Length
    New-Item -ItemType Directory -Force $tmp | Out-Null

    # A stand-in for electron-builder's uninstaller: records its arguments and deletes
    # the asar like the real one would.
    $log = Join-Path $tmp 'old-uninstaller-args.txt'
    $fakeNsi = Join-Path $tmp 'fake-uninstaller.nsi'
    @"
Unicode true
!include "FileFunc.nsh"
OutFile "$tmp\Uninstall LiteConnect.exe"
RequestExecutionLevel user
SilentInstall silent
Section
  `${GetParameters} `$0
  FileOpen `$1 "$log" w
  FileWrite `$1 `$0
  FileClose `$1
  Delete "`$EXEDIR\resources\app.asar"
SectionEnd
"@ | Set-Content -Path $fakeNsi -Encoding utf8
    Step 'building fake Electron uninstaller'
    & (Find-MakeNsis) /V1 $fakeNsi | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'fake uninstaller build failed' }

    Step '1. upgrade over an Electron install (silent, --updated)'
    $old = Join-Path $tmp 'Electron App'
    New-Item -ItemType Directory -Force (Join-Path $old 'resources'), (Join-Path $old 'locales') | Out-Null
    Set-Content (Join-Path $old 'resources\app.asar') 'asar'
    Set-Content (Join-Path $old 'locales\zh-CN.pak') 'pak'
    Set-Content (Join-Path $old 'ffmpeg.dll') 'dll'
    Set-Content (Join-Path $old 'icudtl.dat') 'dat'
    Set-Content (Join-Path $old 'LiteConnect.exe') 'old electron exe'
    Move-Item (Join-Path $tmp 'Uninstall LiteConnect.exe') (Join-Path $old 'Uninstall LiteConnect.exe')
    New-Item -Force $appKey | Out-Null
    Set-ItemProperty $appKey -Name InstallLocation -Value $old
    New-Item -Force $uninstKey | Out-Null
    Set-ItemProperty $uninstKey -Name DisplayVersion -Value '1.0.22'
    $ws = New-Object -ComObject WScript.Shell
    $l = $ws.CreateShortcut($desktopLnk); $l.TargetPath = (Join-Path $old 'LiteConnect.exe'); $l.Save()

    $code = Run-Setup @('/S', '--updated')
    Check ($code -eq 0) "installer exit code 0 (got $code)"
    Check ((Get-Item (Join-Path $old 'LiteConnect.exe')).Length -eq $newExeSize) 'LiteConnect.exe replaced in the old folder'
    Check (-not (Test-Path (Join-Path $old 'resources'))) 'Electron resources removed'
    Check (-not (Test-Path (Join-Path $old 'locales'))) 'Electron locales removed'
    Check (-not (Test-Path (Join-Path $old 'ffmpeg.dll'))) 'Electron DLLs removed'
    Check (Test-Path (Join-Path $old 'vcxsrv-runtime\vcxsrv.exe')) 'X11 runtime installed'
    Check (Test-Path (Join-Path $old 'Uninstall LiteConnect.exe')) 'new uninstaller written'
    $uargs = if (Test-Path $log) { Get-Content $log -Raw } else { '' }
    Check ($uargs -match '/KEEP_APP_DATA' -and $uargs -match '--updated') "old uninstaller ran keeping data ($uargs)"
    Check ((Get-ItemProperty $uninstKey).DisplayVersion -eq $version) "Apps & features shows $version"
    Check ((Get-ItemProperty $uninstKey).UninstallString -like "*Uninstall LiteConnect.exe*/currentuser") 'uninstall string kept'
    Check ((Get-ItemProperty $appKey).InstallLocation -eq $old) 'install location kept'
    Check ((Shortcut-Target $desktopLnk) -eq (Join-Path $old 'LiteConnect.exe')) 'kept desktop shortcut points to the new exe'
    Check (-not (Test-Path $startLnk)) 'no start menu shortcut added on upgrade'

    Step '2. fresh install into a chosen folder'
    Remove-Item -Force $desktopLnk
    Remove-Item -Recurse -Force $appKey, $uninstKey
    $fresh = Join-Path $tmp 'Fresh Install'
    $code = Run-Setup @('/S', "/D=$fresh")
    Check ($code -eq 0) "installer exit code 0 (got $code)"
    Check (Test-Path (Join-Path $fresh 'LiteConnect.exe')) 'installed into the chosen folder'
    Check ((Shortcut-Target $desktopLnk) -eq (Join-Path $fresh 'LiteConnect.exe')) 'desktop shortcut created'
    Check ((Shortcut-Target $startLnk) -eq (Join-Path $fresh 'LiteConnect.exe')) 'start menu shortcut created'
    Check ((Get-ItemProperty $appKey).InstallLocation -eq $fresh) 'install location recorded'

    Step '3. uninstall'
    $code = Run-Exe (Join-Path $fresh 'Uninstall LiteConnect.exe') @('/S', "_?=$fresh")
    Check ($code -eq 0) "uninstaller exit code 0 (got $code)"
    Check (-not (Test-Path (Join-Path $fresh 'LiteConnect.exe'))) 'program removed'
    Check (-not (Test-Path (Join-Path $fresh 'vcxsrv-runtime'))) 'X11 runtime removed'
    Check (-not (Test-Path $desktopLnk) -and -not (Test-Path $startLnk)) 'shortcuts removed'
    Check (-not (Test-Path $uninstKey) -and -not (Test-Path $appKey)) 'registry entries removed'
}
finally {
    foreach ($k in @($appKey, $uninstKey)) { if (Test-Path $k) { Remove-Item -Recurse -Force $k } }
    foreach ($f in @($desktopLnk, $startLnk)) { if (Test-Path $f) { Remove-Item -Force $f } }
    if (Test-Path $tmp) { Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue }
    if (Test-Path $setup) { Remove-Item -Force $setup }
}
Step 'done'
if ($failures.Count) { throw "$($failures.Count) installer check(s) failed" }
Write-Host 'installer checks passed'
