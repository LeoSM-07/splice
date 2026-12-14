; Untested NSIS skeleton for a per-user Splice installer (docs/windows.md).
; Build with: makensis /DVERSION=0.5.2 /DSOURCE_DIR=target\bundle-windows\Splice scripts\windows-installer.nsi
; A real release should also Authenticode-sign splice.exe, libmpv-2.dll and the installer,
; create a Start-menu shortcut with an explicit AppUserModelID for SMTC, and register the
; uninstaller under HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Splice.

!ifndef VERSION
  !define VERSION "0.0.0"
!endif
!ifndef SOURCE_DIR
  !define SOURCE_DIR "target\bundle-windows\Splice"
!endif

Unicode true
Name "Splice ${VERSION}"
OutFile "dist\Splice-${VERSION}-windows-x64-setup.exe"
InstallDir "$LOCALAPPDATA\Programs\Splice"
RequestExecutionLevel user

Page directory
Page instfiles
UninstPage uninstConfirm
UninstPage instfiles

Section "Install"
  SetOutPath "$INSTDIR"
  File /r "${SOURCE_DIR}\*.*"
  CreateShortcut "$SMPROGRAMS\Splice.lnk" "$INSTDIR\splice.exe"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Splice" "DisplayName" "Splice"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Splice" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Splice" "UninstallString" "$INSTDIR\uninstall.exe"
SectionEnd

Section "Uninstall"
  Delete "$SMPROGRAMS\Splice.lnk"
  RMDir /r "$INSTDIR"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Splice"
  ; User data in %APPDATA%\Splice is left in place.
SectionEnd
