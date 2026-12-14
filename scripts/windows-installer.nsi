; NSIS skeleton for a per-user Splice installer (docs/windows.md). Untested on Windows here.
; Build (from the repo root after scripts/bundle-windows.ps1):
;   makensis /DVERSION=0.5.1 /DSOURCE_DIR=target\bundle-windows\Splice scripts\windows-installer.nsi
;
; Builds are unsigned by design (no Authenticode certificate); SmartScreen will warn. The
; installer is per-user (no admin), installs under %LOCALAPPDATA%\Programs\Splice, creates a
; Start-menu shortcut, writes the AppUserModelId registration used by the app's explicit AUMID
; (taskbar grouping / SMTC identity), and registers an uninstaller under HKCU. User data in
; %APPDATA%\Splice is left in place on uninstall.

!ifndef VERSION
  !define VERSION "0.5.1"
!endif
!ifndef SOURCE_DIR
  !define SOURCE_DIR "target\bundle-windows\Splice"
!endif
!ifndef APP_AUMID
  !define APP_AUMID "app.splice.desktop"
!endif

Unicode true
Name "Splice ${VERSION}"
OutFile "dist\Splice-${VERSION}-windows-x64-setup.exe"
InstallDir "$LOCALAPPDATA\Programs\Splice"
InstallDirRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Splice" "InstallLocation"
RequestExecutionLevel user

Page directory
Page instfiles
UninstPage uninstConfirm
UninstPage instfiles

Section "Install"
  SetOutPath "$INSTDIR"
  File /r "${SOURCE_DIR}\*.*"
  CreateShortcut "$SMPROGRAMS\Splice.lnk" "$INSTDIR\splice.exe" "" "$INSTDIR\splice.exe" 0
  ; AppUserModelId registration: gives the explicit AUMID (set in-process by splice.exe) a
  ; display name and icon for the taskbar and the media/notification surfaces.
  WriteRegStr HKCU "Software\Classes\AppUserModelId\${APP_AUMID}" "DisplayName" "Splice"
  WriteRegStr HKCU "Software\Classes\AppUserModelId\${APP_AUMID}" "IconUri" "$INSTDIR\splice.exe"
  WriteRegStr HKCU "Software\Classes\AppUserModelId\${APP_AUMID}" "ShowInSettings" "1"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Splice" "DisplayName" "Splice"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Splice" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Splice" "Publisher" "Splice"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Splice" "DisplayIcon" "$INSTDIR\splice.exe"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Splice" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Splice" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Splice" "NoModify" "1"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Splice" "NoRepair" "1"
SectionEnd

Section "Uninstall"
  Delete "$SMPROGRAMS\Splice.lnk"
  ; Stop a running copy if present so the install folder can be removed.
  ExecWait 'taskkill /IM splice.exe /F' $0
  Sleep 500
  RMDir /r "$INSTDIR"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Splice"
  DeleteRegKey HKCU "Software\Classes\AppUserModelId\${APP_AUMID}"
  ; Update cache (staged downloads/helper scripts) is not user data; user profiles/downloads in
  ; %APPDATA%\Splice are left untouched.
  RMDir /r "$LOCALAPPDATA\Splice\Updates"
SectionEnd
