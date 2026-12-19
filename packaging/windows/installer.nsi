; Voztra 2.0 Windows Installer (NSIS Modern UI 2)
; Usage:
;   makensis /DVERSION=2.0.0 packaging\windows\installer.nsi
; Optional overrides:
;   /DBIN_PATH=path\to\voztra.exe
;   /DASSETS_DIR=path\to\assets
;   /DICON_PATH=path\to\icon.ico
;   /DOUTPUT_FILE=path\to\Voztra-2.0.0-setup.exe
;   /DROOT_DIR=path\to\repo

Unicode True

!ifndef VERSION
  !error "VERSION must be defined via /DVERSION=x.y.z"
!endif

!ifndef ROOT_DIR
  !define ROOT_DIR "..\.."
!endif

!ifndef BIN_PATH
  !define BIN_PATH "${ROOT_DIR}\target\release\voztra.exe"
!endif

!ifndef ASSETS_DIR
  !define ASSETS_DIR "${ROOT_DIR}\assets"
!endif

!ifndef ICON_PATH
  !define ICON_PATH "${ROOT_DIR}\build\icon.ico"
!endif

!ifndef OUTPUT_FILE
  !define OUTPUT_FILE "${ROOT_DIR}\dist\releases\Voztra-${VERSION}-setup.exe"
!endif

!define APP_NAME "Voztra"
!define APP_EXE "voztra.exe"
!define APP_PUBLISHER "Voztra"
!define APP_URL "https://github.com/gabriexlss/voztra"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_NAME}"

Name "${APP_NAME} ${VERSION}"
OutFile "${OUTPUT_FILE}"
InstallDir "$LOCALAPPDATA\Programs\${APP_NAME}"
InstallDirRegKey HKCU "${UNINSTALL_KEY}" "InstallLocation"
RequestExecutionLevel user
SetCompressor /SOLID lzma
ShowInstDetails show
ShowUnInstDetails show

BrandingText "${APP_NAME} ${VERSION}"

VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${APP_NAME}"
VIAddVersionKey "CompanyName" "${APP_PUBLISHER}"
VIAddVersionKey "FileDescription" "${APP_NAME} Installer"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "MIT License"

!include "MUI2.nsh"
!include "FileFunc.nsh"
!include "LogicLib.nsh"

!define MUI_ABORTWARNING
!define MUI_ICON "${ICON_PATH}"
!define MUI_UNICON "${ICON_PATH}"

!define MUI_FINISHPAGE_RUN "$INSTDIR\${APP_EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "Iniciar ${APP_NAME}"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${ROOT_DIR}\LICENSE"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "PortugueseBR"
!insertmacro MUI_LANGUAGE "English"

Section "${APP_NAME}" SecMain
  SectionIn RO

  SetOutPath "$INSTDIR"

  ; Upgrade bridge (Voztra 1.5.0 Electron -> 2.0.0 Tauri v2):
  ; On silent upgrades (/S launched by electron-updater), give the exiting Electron
  ; process a brief moment to release file handles before removing stale files.
  ; User data, models, history, and settings live in %APPDATA% and are NEVER touched.
  ${If} ${Silent}
    ${If} ${FileExists} "$INSTDIR\resources\*.*"
      Sleep 1000
    ${EndIf}
  ${EndIf}

  ; Retry briefly if a previous Voztra.exe process is still releasing its lock.
  ; Note: NTFS is case-insensitive, so this runs strictly BEFORE writing voztra.exe.
  StrCpy $R0 0
  _voztra_rm_exe_loop:
    ClearErrors
    Delete "$INSTDIR\Voztra.exe"
    ${If} ${Errors}
      IntOp $R0 $R0 + 1
      ${If} $R0 < 10
        Sleep 500
        Goto _voztra_rm_exe_loop
      ${EndIf}
    ${EndIf}

  ; Remove stale Electron v1.5.x runtime files and assets from $INSTDIR.
  ClearErrors
  Delete "$INSTDIR\LICENSE.electron.txt"
  Delete "$INSTDIR\LICENSES.chromium.html"
  Delete "$INSTDIR\Uninstall Voztra.exe"
  Delete "$INSTDIR\*.dll"
  Delete "$INSTDIR\*.pak"
  Delete "$INSTDIR\*.dat"
  Delete "$INSTDIR\*.bin"
  RMDir /r "$INSTDIR\resources"
  RMDir /r "$INSTDIR\locales"
  RMDir /r "$INSTDIR\swiftshader"
  RMDir /r "$INSTDIR\assets"

  ; Ensure installed mode (remove portable marker if previously present).
  Delete "$INSTDIR\.portable"

  File "/oname=${APP_EXE}" "${BIN_PATH}"
  File "${ROOT_DIR}\LICENSE"
  File "${ROOT_DIR}\THIRD_PARTY_NOTICES.md"

  SetOutPath "$INSTDIR\assets"
  File /r "${ASSETS_DIR}\*.*"

  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  ; Start Menu shortcuts
  CreateDirectory "$SMPROGRAMS\${APP_NAME}"
  CreateShortcut "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0
  CreateShortcut "$SMPROGRAMS\${APP_NAME}\Desinstalar ${APP_NAME}.lnk" "$INSTDIR\uninstall.exe" "" "$INSTDIR\uninstall.exe" 0

  ; Desktop shortcut
  CreateShortcut "$DESKTOP\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0

  ; Add/Remove Programs registration (per-user HKCU)
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "${APP_PUBLISHER}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "URLInfoAbout" "${APP_URL}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\${APP_EXE}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1

  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "EstimatedSize" "$0"
SectionEnd

Section "Uninstall"
  ; Remove application files (preserve user data in %APPDATA%).
  Delete "$INSTDIR\${APP_EXE}"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\THIRD_PARTY_NOTICES.md"
  Delete "$INSTDIR\uninstall.exe"
  RMDir /r "$INSTDIR\assets"
  RMDir "$INSTDIR"

  ; Remove shortcuts
  Delete "$DESKTOP\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\Desinstalar ${APP_NAME}.lnk"
  RMDir "$SMPROGRAMS\${APP_NAME}"

  ; Remove Add/Remove Programs entry
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
SectionEnd
