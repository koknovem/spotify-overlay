!define APPNAME "Spotify Overlay"
!define EXENAME "spotify-overlay.exe"
!define UNINSTKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\SpotifyOverlayNative"

Name "${APPNAME}"
OutFile "dist\Spotify Overlay Setup 1.0.0.exe"
InstallDir "$LOCALAPPDATA\Programs\spotify-overlay-native"
RequestExecutionLevel user
SetCompressor /SOLID lzma

Page instfiles
UninstPage uninstConfirm
UninstPage instfiles

Function .onInit
  IfFileExists "$INSTDIR\${EXENAME}" 0 done
  MessageBox MB_YESNOCANCEL|MB_ICONQUESTION "Spotify Overlay is already installed.$\n$\nYes = Update$\nNo = Remove$\nCancel = Exit" IDYES done IDNO remove
  Abort
  remove:
    IfFileExists "$INSTDIR\Uninstall.exe" 0 missing
    ExecWait '"$INSTDIR\Uninstall.exe" _?=$INSTDIR'
    Abort
  missing:
    MessageBox MB_OK|MB_ICONSTOP "The uninstall file is missing. Delete $INSTDIR manually."
    Abort
  done:
FunctionEnd

Section "Install"
  SetOutPath "$INSTDIR"
  File "target\release\${EXENAME}"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateDirectory "$SMPROGRAMS\${APPNAME}"
  CreateShortCut "$SMPROGRAMS\${APPNAME}\${APPNAME}.lnk" "$INSTDIR\${EXENAME}"
  CreateShortCut "$SMPROGRAMS\${APPNAME}\Uninstall ${APPNAME}.lnk" "$INSTDIR\Uninstall.exe"
  CreateShortCut "$DESKTOP\${APPNAME}.lnk" "$INSTDIR\${EXENAME}"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayName" "${APPNAME}"
  WriteRegStr HKCU "${UNINSTKEY}" "UninstallString" "$INSTDIR\Uninstall.exe"
  WriteRegStr HKCU "${UNINSTKEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayVersion" "1.0.0"
  WriteRegStr HKCU "${UNINSTKEY}" "Publisher" "Spotify Overlay"
SectionEnd

Section "Uninstall"
  Delete "$INSTDIR\${EXENAME}"
  Delete "$INSTDIR\Uninstall.exe"
  Delete "$SMPROGRAMS\${APPNAME}\${APPNAME}.lnk"
  Delete "$SMPROGRAMS\${APPNAME}\Uninstall ${APPNAME}.lnk"
  RMDir "$SMPROGRAMS\${APPNAME}"
  Delete "$DESKTOP\${APPNAME}.lnk"
  DeleteRegKey HKCU "${UNINSTKEY}"
  RMDir "$INSTDIR"
SectionEnd
