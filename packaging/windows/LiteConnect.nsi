; LiteConnect Windows installer (NSIS 3, per-user, no admin rights).
;
; Built by scripts/package-windows.ps1 -Installer. It installs over the Electron
; build of LiteConnect in place, so electron-updater in 1.0.x can deliver it as a
; normal update (see docs/windows-release.md):
;   - same uninstall key GUID as electron-builder derived from appId com.liteconnect.app
;   - same install folder (read from HKCU\Software\<GUID>\InstallLocation)
;   - same exe and uninstaller names, so existing shortcuts keep working
;   - understands the updater arguments /S, --updated and --force-run
; User data (%APPDATA%\lite-connect, %APPDATA%\com.liteconnect.app) is never touched.
;
; Required defines: VERSION (1.2.3), VERSION_QUAD (1.2.3.0), STAGE_DIR, OUTFILE, ICON.
; Optional: TEST_MODE (with a throwaway APP_GUID): never closes or starts processes and
; uses a separate shortcut name, so tests cannot disturb a real install.

Unicode true
ManifestDPIAware true
!ifdef TEST_MODE
  ; Tests check install logic, not size; skipping compression saves a minute per run.
  SetCompress off
!else
  SetCompressor /SOLID lzma
!endif

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"

!ifndef APP_GUID
  !define APP_GUID "a9973a48-9aad-569e-b9c4-7f086ea63fc1"
!endif
!define APP_NAME "LiteConnect"
!ifdef TEST_MODE
  !define SHORTCUT "LiteConnect-InstallerTest"
!else
  !define SHORTCUT "LiteConnect"
!endif
!define APP_EXE "LiteConnect.exe"
!define UNINSTALLER "Uninstall LiteConnect.exe"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_GUID}"
!define APP_KEY "Software\${APP_GUID}"

Name "${APP_NAME}"
OutFile "${OUTFILE}"
RequestExecutionLevel user
InstallDir "$LOCALAPPDATA\Programs\${APP_NAME}"
BrandingText "${APP_NAME} ${VERSION}"

VIProductVersion "${VERSION_QUAD}"
VIAddVersionKey "ProductName" "${APP_NAME}"
VIAddVersionKey "FileDescription" "${APP_NAME} Setup"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "CompanyName" "${APP_NAME}"
VIAddVersionKey "LegalCopyright" "${APP_NAME}"

Var Updated   ; "1": started by the updater of a previous version (--updated)
Var ForceRun  ; "1": start the app when done (--force-run)
Var Existing  ; "1": an earlier install (Electron or Rust) lives in $INSTDIR

!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\${APP_EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "启动 LiteConnect"

!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipDirectoryPage
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipFinishPage
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"

Function .onInit
  ${GetParameters} $R0
  ClearErrors
  ${GetOptions} $R0 "--updated" $R1
  ${IfNot} ${Errors}
    StrCpy $Updated "1"
  ${EndIf}
  ClearErrors
  ${GetOptions} $R0 "--force-run" $R1
  ${IfNot} ${Errors}
    StrCpy $ForceRun "1"
  ${EndIf}
  ; Install where the previous version is, even if the user picked a custom folder.
  ReadRegStr $R2 HKCU "${APP_KEY}" "InstallLocation"
  ${If} $R2 != ""
  ${AndIf} ${FileExists} "$R2\${APP_EXE}"
    StrCpy $INSTDIR $R2
    StrCpy $Existing "1"
  ${EndIf}
FunctionEnd

Function SkipDirectoryPage
  ${If} $Existing == "1"
  ${OrIf} $Updated == "1"
    Abort
  ${EndIf}
FunctionEnd

Function SkipFinishPage
  ; The updater expects the app back without another click.
  ${If} $Updated == "1"
    Abort
  ${EndIf}
FunctionEnd

!macro CLOSE_RUNNING_APP un
Function ${un}CloseRunningApp
  !ifdef TEST_MODE
    Return
  !endif
  nsExec::ExecToStack 'cmd /c tasklist /FI "IMAGENAME eq ${APP_EXE}" /NH | find /I "${APP_EXE}"'
  Pop $0
  Pop $1
  ${If} $0 == "0"
    ${IfNot} ${Silent}
    ${AndIf} $Updated != "1"
      MessageBox MB_OKCANCEL|MB_ICONINFORMATION "LiteConnect 正在运行。点击“确定”关闭它并继续。" IDOK +2
      Abort
    ${EndIf}
    nsExec::Exec 'taskkill /IM "${APP_EXE}" /T /F'
    Pop $0
    Sleep 1500
  ${EndIf}
FunctionEnd
!macroend
!insertmacro CLOSE_RUNNING_APP ""
!insertmacro CLOSE_RUNNING_APP "un."

; Removes the Electron build that lives in $INSTDIR, keeping user data and shortcuts.
Function RemoveElectronBuild
  ${IfNot} ${FileExists} "$INSTDIR\resources\app.asar"
    Return
  ${EndIf}
  DetailPrint "移除旧版（Electron）程序文件，保留用户数据…"
  ${If} ${FileExists} "$INSTDIR\${UNINSTALLER}"
    ; _?= runs it in place and waits; /KEEP_APP_DATA and --updated keep data and shortcuts.
    ExecWait '"$INSTDIR\${UNINSTALLER}" /S /KEEP_APP_DATA /currentuser --updated _?=$INSTDIR' $0
    Delete "$INSTDIR\${UNINSTALLER}"
  ${EndIf}
  ; Whatever the old uninstaller left behind. Only Electron runtime files are named.
  RMDir /r "$INSTDIR\resources"
  RMDir /r "$INSTDIR\locales"
  RMDir /r "$INSTDIR\swiftshader"
  Delete "$INSTDIR\*.pak"
  Delete "$INSTDIR\*.bin"
  Delete "$INSTDIR\icudtl.dat"
  Delete "$INSTDIR\LICENSE.electron.txt"
  Delete "$INSTDIR\LICENSES.chromium.html"
  Delete "$INSTDIR\vk_swiftshader_icd.json"
  Delete "$INSTDIR\d3dcompiler_47.dll"
  Delete "$INSTDIR\dxcompiler.dll"
  Delete "$INSTDIR\dxil.dll"
  Delete "$INSTDIR\electron_wer.dll"
  Delete "$INSTDIR\ffmpeg.dll"
  Delete "$INSTDIR\libEGL.dll"
  Delete "$INSTDIR\libGLESv2.dll"
  Delete "$INSTDIR\vk_swiftshader.dll"
  Delete "$INSTDIR\vulkan-1.dll"
  Delete "$INSTDIR\${APP_EXE}"
FunctionEnd

Section "Install"
  SetShellVarContext current
  Call CloseRunningApp
  Call RemoveElectronBuild

  SetOutPath "$INSTDIR"
  File "${STAGE_DIR}\${APP_EXE}"
  File "${STAGE_DIR}\LICENSE"
  File "${STAGE_DIR}\VcXsrv-NOTICE.txt"
  RMDir /r "$INSTDIR\vcxsrv-runtime"
  SetOutPath "$INSTDIR\vcxsrv-runtime"
  File /r "${STAGE_DIR}\vcxsrv-runtime\*.*"
  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\${UNINSTALLER}"

  ; Fresh install: create shortcuts. Upgrade: refresh only the ones the user kept.
  ${If} $Existing != "1"
  ${AndIf} $Updated != "1"
    CreateShortCut "$DESKTOP\${SHORTCUT}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0
    CreateShortCut "$SMPROGRAMS\${SHORTCUT}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0
  ${Else}
    ${If} ${FileExists} "$DESKTOP\${SHORTCUT}.lnk"
      CreateShortCut "$DESKTOP\${SHORTCUT}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0
    ${EndIf}
    ${If} ${FileExists} "$SMPROGRAMS\${SHORTCUT}.lnk"
      CreateShortCut "$SMPROGRAMS\${SHORTCUT}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0
    ${EndIf}
  ${EndIf}

  ; Same keys and values as electron-builder, so Apps & features shows one entry.
  WriteRegStr HKCU "${APP_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${APP_KEY}" "KeepShortcuts" "true"
  WriteRegStr HKCU "${APP_KEY}" "ShortcutName" "${SHORTCUT}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINST_KEY}" "Publisher" "${APP_NAME}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\${APP_EXE},0"
  WriteRegStr HKCU "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\${UNINSTALLER}" /currentuser'
  WriteRegStr HKCU "${UNINST_KEY}" "QuietUninstallString" '"$INSTDIR\${UNINSTALLER}" /currentuser /S'
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD HKCU "${UNINST_KEY}" "EstimatedSize" "$0"

  !ifndef TEST_MODE
  ${If} $Updated == "1"
  ${OrIf} $ForceRun == "1"
    Exec '"$INSTDIR\${APP_EXE}"'
  ${EndIf}
  !endif
SectionEnd

Function un.onInit
  ${GetParameters} $R0
  ClearErrors
  ${GetOptions} $R0 "--updated" $R1
  ${IfNot} ${Errors}
    StrCpy $Updated "1"
  ${EndIf}
FunctionEnd

Section "Uninstall"
  SetShellVarContext current
  Call un.CloseRunningApp
  Delete "$INSTDIR\${APP_EXE}"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\VcXsrv-NOTICE.txt"
  RMDir /r "$INSTDIR\vcxsrv-runtime"
  Delete "$INSTDIR\${UNINSTALLER}"
  RMDir "$INSTDIR"
  ${If} $Updated != "1"
    Delete "$DESKTOP\${SHORTCUT}.lnk"
    Delete "$SMPROGRAMS\${SHORTCUT}.lnk"
  ${EndIf}
  DeleteRegKey HKCU "${UNINST_KEY}"
  DeleteRegKey HKCU "${APP_KEY}"
  ; Connections, settings and history in %APPDATA% are kept on purpose.
SectionEnd
