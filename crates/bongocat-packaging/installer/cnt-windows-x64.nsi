; Per-user (zero-UAC) NSIS installer for BongoCat-cnt (Windows x64)
; Matches official ayangweb/BongoCat v2.4.1 installer UX while preserving
; %APPDATA%\com.ayangweb.BongoCat user data on upgrade and uninstall.

Unicode True

!ifndef APP_NAME
  !define APP_NAME "BongoCat-cnt"
!endif
!ifndef APP_VERSION
  !define APP_VERSION "2.4.2.1"
!endif
!ifndef APP_PUBLISHER
  !define APP_PUBLISHER "BongoCat-cnt"
!endif
!ifndef DIST_DIR
  !define DIST_DIR "..\..\..\dist-windows-x64"
!endif
!ifndef ICON_FILE
  !define ICON_FILE "..\..\..\resources\icons\logo-windows.ico"
!endif
!ifndef OUT_FILE
  !define OUT_FILE "..\..\..\BongoCat-cnt_${APP_VERSION}_x64.exe"
!endif

!define REG_UNINST "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_NAME}"
!define REG_APP "Software\${APP_NAME}"

Name "${APP_NAME} ${APP_VERSION}"
OutFile "${OUT_FILE}"
InstallDir "$LOCALAPPDATA\${APP_NAME}"
InstallDirRegKey HKCU "${REG_APP}" "InstallDir"
RequestExecutionLevel user
SetCompressor /SOLID lzma
BrandingText "${APP_NAME} ${APP_VERSION}"

!include "MUI2.nsh"
!include "FileFunc.nsh"

!define MUI_ICON "${ICON_FILE}"
!define MUI_UNICON "${ICON_FILE}"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\bongocat-app.exe"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "SimpChinese"
!insertmacro MUI_LANGUAGE "English"

Section "Main" SecMain
  SectionIn RO

  ; Stop any running instance cleanly before replacing files (ignore if not running)
  nsExec::ExecToStack 'taskkill /F /IM bongocat-app.exe'
  Pop $0
  Pop $1
  Sleep 400

  SetOutPath "$INSTDIR"
  File "${DIST_DIR}\bongocat-app.exe"
  File /r "${DIST_DIR}\resources"

  WriteUninstaller "$INSTDIR\Uninstall.exe"

  CreateDirectory "$SMPROGRAMS\${APP_NAME}"
  CreateShortcut "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk" "$INSTDIR\bongocat-app.exe" "" "$INSTDIR\resources\icons\logo-windows.ico" 0
  CreateShortcut "$SMPROGRAMS\${APP_NAME}\Uninstall ${APP_NAME}.lnk" "$INSTDIR\Uninstall.exe" "" "$INSTDIR\resources\icons\logo-windows.ico" 0
  CreateShortcut "$DESKTOP\${APP_NAME}.lnk" "$INSTDIR\bongocat-app.exe" "" "$INSTDIR\resources\icons\logo-windows.ico" 0

  WriteRegStr HKCU "${REG_APP}" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "${REG_UNINST}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${REG_UNINST}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "${REG_UNINST}" "Publisher" "${APP_PUBLISHER}"
  WriteRegStr HKCU "${REG_UNINST}" "DisplayIcon" "$INSTDIR\resources\icons\logo-windows.ico"
  WriteRegStr HKCU "${REG_UNINST}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${REG_UNINST}" "InstallLocation" "$INSTDIR"
  WriteRegDWORD HKCU "${REG_UNINST}" "NoModify" 1
  WriteRegDWORD HKCU "${REG_UNINST}" "NoRepair" 1

  ${GetParameters} $R0
  ClearErrors
  ${GetOptions} $R0 "/R" $R1
  IfErrors +2 0
    Exec '"$INSTDIR\bongocat-app.exe"'
SectionEnd

Section "Uninstall"
  nsExec::ExecToStack 'taskkill /F /IM bongocat-app.exe'
  Pop $0
  Pop $1

  Delete "$DESKTOP\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\Uninstall ${APP_NAME}.lnk"
  RMDir "$SMPROGRAMS\${APP_NAME}"

  Delete "$INSTDIR\bongocat-app.exe"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir /r "$INSTDIR\resources"
  RMDir "$INSTDIR"

  DeleteRegKey HKCU "${REG_UNINST}"
  DeleteRegKey HKCU "${REG_APP}"
  ; Note: %APPDATA%\com.ayangweb.BongoCat is intentionally preserved.
SectionEnd
