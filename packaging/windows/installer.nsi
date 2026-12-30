; The Windows installer: per user, no administrator rights, no file types
; registered. Defines: VERSION, EXE, SRC (the repository), NOTICES, OUTFILE.
Unicode true
SetCompressor /SOLID lzma
RequestExecutionLevel user
ManifestDPIAware true

!include MUI2.nsh
!include FileFunc.nsh
!include WinVer.nsh
!include x64.nsh

!define NAME "easy-bizz"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\io.github.niach.easybizz"

Name "${NAME}"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Programs\${NAME}"
InstallDirRegKey HKCU "${UNINSTALL_KEY}" "InstallLocation"
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${NAME}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "${NAME} setup"
VIAddVersionKey "LegalCopyright" "Apache-2.0 OR MIT"

!define MUI_ICON "${SRC}\packaging\icons\easy-bizz.ico"
!define MUI_UNICON "${SRC}\packaging\icons\easy-bizz.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\easy-bizz.exe"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "German"
!insertmacro MUI_LANGUAGE "English"

LangString TooOld ${LANG_GERMAN} "${NAME} braucht Windows 10 oder neuer (64 Bit)."
LangString TooOld ${LANG_ENGLISH} "${NAME} needs 64-bit Windows 10 or newer."
LangString Running ${LANG_GERMAN} "${NAME} läuft noch. Bitte beenden und erneut versuchen."
LangString Running ${LANG_ENGLISH} "${NAME} is still running. Please close it and try again."

LangString NotWritten ${LANG_GERMAN} "${NAME} konnte nicht geschrieben werden. Ist noch Speicherplatz frei?"
LangString NotWritten ${LANG_ENGLISH} "${NAME} could not be written. Is there free disk space?"

Function .onInit
  ${IfNot} ${RunningX64}
  ${OrIfNot} ${AtLeastWin10}
    MessageBox MB_ICONSTOP "$(TooOld)" /SD IDOK
    Abort
  ${EndIf}
FunctionEnd

; A running .exe cannot be replaced: ask until it can be opened for writing.
!macro WaitUntilClosed
  ${Do}
    ${IfNot} ${FileExists} "$INSTDIR\easy-bizz.exe"
      ${ExitDo}
    ${EndIf}
    ClearErrors
    FileOpen $0 "$INSTDIR\easy-bizz.exe" a
    ${IfNot} ${Errors}
      FileClose $0
      ${ExitDo}
    ${EndIf}
    ${If} ${Cmd} `MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(Running)" /SD IDCANCEL IDCANCEL`
      SetErrorLevel 1
      Quit
    ${EndIf}
  ${Loop}
!macroend

Section
  !insertmacro WaitUntilClosed
  SetOutPath "$INSTDIR"
  ; In one step: whatever stops this, a whole program lies there.
  ClearErrors
  File "/oname=easy-bizz.new.exe" "${EXE}"
  ${IfNot} ${Errors}
    ; MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH
    System::Call 'kernel32::MoveFileExW(w "$INSTDIR\easy-bizz.new.exe", w "$INSTDIR\easy-bizz.exe", i 9) i .r0'
    ${If} $0 = 0
      SetErrors
    ${EndIf}
  ${EndIf}
  ${If} ${Errors}
    Delete "$INSTDIR\easy-bizz.new.exe"
    MessageBox MB_ICONSTOP "$(NotWritten)" /SD IDOK
    SetErrorLevel 2
    Quit
  ${EndIf}
  File "/oname=LICENSE-APACHE.txt" "${SRC}\LICENSE-APACHE"
  File "/oname=LICENSE-MIT.txt" "${SRC}\LICENSE-MIT"
  File "/oname=THIRD-PARTY-NOTICES.txt" "${NOTICES}"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\${NAME}.lnk" "$INSTDIR\easy-bizz.exe"

  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${NAME}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\easy-bizz.exe"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "The ${NAME} contributors"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "URLInfoAbout" "https://github.com/Niach/easy-bizz"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "EstimatedSize" "$0"
SectionEnd

; Removes the program only. Invoices and settings stay: they must be kept for
; years, and only the user may delete them.
Section "Uninstall"
  !insertmacro WaitUntilClosed
  Delete "$INSTDIR\easy-bizz.exe"
  Delete "$INSTDIR\LICENSE-APACHE.txt"
  Delete "$INSTDIR\LICENSE-MIT.txt"
  Delete "$INSTDIR\THIRD-PARTY-NOTICES.txt"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  ; Downloaded versions (crates/updater), never any data.
  RMDir /r "$LOCALAPPDATA\${NAME}\updates"
  RMDir "$LOCALAPPDATA\${NAME}"
  Delete "$SMPROGRAMS\${NAME}.lnk"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
SectionEnd
