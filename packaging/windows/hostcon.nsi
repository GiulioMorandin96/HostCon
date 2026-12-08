; HostCon-<version>-Setup.exe: the guided installer for Windows, with NSIS (zlib licence).
; Installs for the current user only (no administrator): the program in
; %LOCALAPPDATA%\Programs\HostCon, a Start menu entry, optionally one on the desktop, and the
; entry in Settings > Apps. Connections and settings stay in %APPDATA%\HostCon; uninstalling
; removes them, and the credential profiles, only if the user says so.
;   makensis /DVERSION=0.1.0 /DEXE=<hostcon.exe> /DOUT=<folder> hostcon.nsi
Unicode true
!ifndef VERSION
  !error "Missing /DVERSION=X.Y.Z"
!endif
!ifndef EXE
  !error "Missing /DEXE=<path of hostcon.exe>"
!endif
!ifndef OUT
  !define OUT "."
!endif

; Only zlib: the LZMA module of NSIS is CPL-1.0, which is not among the admitted licences.
SetCompressor /SOLID zlib
Name "HostCon"
OutFile "${OUT}\HostCon-${VERSION}-Setup.exe"
RequestExecutionLevel user
ManifestDPIAware true
ManifestSupportedOS Win10
SetFont "Segoe UI" 9
BrandingText "HostCon ${VERSION}"
InstallDir "$LOCALAPPDATA\Programs\HostCon"
ShowInstDetails nevershow
ShowUninstDetails nevershow
VIProductVersion "${VERSION}.0"
VIAddVersionKey ProductName "HostCon"
VIAddVersionKey FileDescription "Installazione di HostCon"
VIAddVersionKey FileVersion "${VERSION}"
VIAddVersionKey ProductVersion "${VERSION}"
VIAddVersionKey LegalCopyright "HostCon"

!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\HostCon"

!include MUI2.nsh
!include LogicLib.nsh
!include x64.nsh
!include WinVer.nsh
!include FileFunc.nsh

; 1 when HostCon itself started this installer (/UPDATE, ADR-0011): HostCon is closing, so it
; is waited for, and opened again once updated.
Var Update

!define MUI_ICON "..\..\assets\hostcon.ico"
!define MUI_UNICON "..\..\assets\hostcon.ico"
!define MUI_ABORTWARNING
!define MUI_WELCOMEFINISHPAGE_BITMAP "pannello.bmp"
!define MUI_UNWELCOMEFINISHPAGE_BITMAP "pannello.bmp"
!define MUI_HEADERIMAGE
!define MUI_HEADERIMAGE_RIGHT
!define MUI_HEADERIMAGE_BITMAP "testata.bmp"
!define MUI_HEADERIMAGE_UNBITMAP "testata.bmp"

!define MUI_WELCOMEPAGE_TITLE "Benvenuto in HostCon"
!define MUI_WELCOMEPAGE_TEXT "Versione ${VERSION}$\r$\n$\r$\nLe connessioni ai tuoi host (RDP, SSH, Telnet, VNC e pagine web) in un'unica finestra.$\r$\n$\r$\nSi installa solo per il tuo utente e non chiede i permessi di amministratore. Se HostCon c'è già viene aggiornato: connessioni, impostazioni e profili di credenziali restano."
!insertmacro MUI_PAGE_WELCOME
!define MUI_PAGE_HEADER_TEXT "Cartella di installazione"
!define MUI_PAGE_HEADER_SUBTEXT "Dove mettere HostCon."
!define MUI_DIRECTORYPAGE_TEXT_TOP "HostCon va in questa cartella. Per sceglierne un'altra premi «Sfoglia...».$\r$\n$\r$\nConnessioni e impostazioni restano comunque in $APPDATA\HostCon; le password nell'archivio credenziali di Windows."
!define MUI_DIRECTORYPAGE_TEXT_DESTINATION "Cartella del programma"
!define MUI_PAGE_CUSTOMFUNCTION_LEAVE CheckFolder
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_TITLE "HostCon è pronto"
!define MUI_FINISHPAGE_TEXT "HostCon ${VERSION} è installato. Lo trovi nel menu Start."
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_TEXT "Apri HostCon"
!define MUI_FINISHPAGE_RUN_FUNCTION OpenHostCon
!define MUI_FINISHPAGE_SHOWREADME
!define MUI_FINISHPAGE_SHOWREADME_TEXT "Metti l'icona di HostCon sul desktop"
!define MUI_FINISHPAGE_SHOWREADME_NOTCHECKED
!define MUI_FINISHPAGE_SHOWREADME_FUNCTION DesktopShortcut
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "Italian"

; Closes nothing by itself: an open HostCon may hold sessions the user is working in.
!macro WaitClosed UN
Function ${UN}WaitClosed
  StrCpy $R9 0
  ${Do}
    ; A running exe cannot be opened for writing.
    ${IfNot} ${FileExists} "$INSTDIR\hostcon.exe"
      ${Break}
    ${EndIf}
    ClearErrors
    FileOpen $0 "$INSTDIR\hostcon.exe" a
    ${IfNot} ${Errors}
      FileClose $0
      ${Break}
    ${EndIf}
    ; HostCon closes as soon as it has started the update: up to 30 seconds for it.
    ${If} $Update == 1
    ${AndIf} $R9 < 60
      IntOp $R9 $R9 + 1
      Sleep 500
      ${Continue}
    ${EndIf}
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "HostCon è aperto. Chiudilo (le sessioni aperte si chiudono con lui), poi premi «Riprova»." /SD IDCANCEL IDRETRY retry
    SetErrorLevel 2
    Quit
    retry:
  ${Loop}
FunctionEnd
!macroend
!insertmacro WaitClosed ""
!insertmacro WaitClosed "un."

Function .onInit
  ${IfNot} ${RunningX64}
  ${OrIfNot} ${AtLeastWin10}
    MessageBox MB_ICONSTOP "HostCon richiede Windows 10 o 11 a 64 bit." /SD IDOK
    SetErrorLevel 2
    Quit
  ${EndIf}
  System::Call 'kernel32::CreateMutex(p 0, i 0, t "HostConSetup") p .r0 ?e'
  Pop $0
  ${If} $0 = 183
    MessageBox MB_ICONEXCLAMATION "L'installazione di HostCon è già aperta." /SD IDOK
    SetErrorLevel 2
    Quit
  ${EndIf}
  ${GetParameters} $R0
  ClearErrors
  ${GetOptions} $R0 "/UPDATE" $R1
  ${IfNot} ${Errors}
    StrCpy $Update 1
  ${EndIf}
  ; An update goes where HostCon already is.
  ReadRegStr $0 HKCU "${UNINSTALL_KEY}" "InstallLocation"
  ${If} $0 != ""
  ${AndIf} ${FileExists} "$0\hostcon.exe"
    StrCpy $INSTDIR $0
  ${EndIf}
FunctionEnd

; Uninstalling removes the whole folder: never one that already holds other files.
Function CheckFolder
  StrLen $0 $INSTDIR
  ${If} $0 <= 3
    MessageBox MB_ICONEXCLAMATION "Scegli una cartella, non il disco intero."
    Abort
  ${EndIf}
  ${IfNot} ${FileExists} "$INSTDIR\hostcon.exe"
    FindFirst $0 $1 "$INSTDIR\*"
    ${DoWhile} $1 != ""
      ${If} $1 != "."
      ${AndIf} $1 != ".."
        ${Break}
      ${EndIf}
      FindNext $0 $1
    ${Loop}
    FindClose $0
    ${If} $1 != ""
      MessageBox MB_ICONEXCLAMATION "La cartella $INSTDIR contiene già altri file.$\r$\n$\r$\nScegline una vuota o nuova: quando si disinstalla HostCon, la sua cartella viene tolta tutta."
      Abort
    ${EndIf}
  ${EndIf}
FunctionEnd

Section
  Call WaitClosed
  SetOutPath "$INSTDIR"
  File "/oname=hostcon.exe" "${EXE}"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortCut "$SMPROGRAMS\HostCon.lnk" "$INSTDIR\hostcon.exe"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "HostCon"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "HostCon"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\hostcon.exe"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
  ; In KB, for Settings > Apps.
  FileOpen $0 "$INSTDIR\hostcon.exe" r
  FileSeek $0 0 END $1
  FileClose $0
  IntOp $1 $1 / 1024
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "EstimatedSize" $1
  ; HostCon closed itself for the update: it comes back by itself too.
  ${If} $Update == 1
    Call OpenHostCon
  ${EndIf}
SectionEnd

; Started as the user, like from the Start menu.
Function OpenHostCon
  Exec '"$WINDIR\explorer.exe" "$INSTDIR\hostcon.exe"'
FunctionEnd

Function DesktopShortcut
  CreateShortCut "$DESKTOP\HostCon.lnk" "$INSTDIR\hostcon.exe"
FunctionEnd

Section "Uninstall"
  Call un.WaitClosed
  ; Connections, settings and credential profiles are the user's work: they go only on a
  ; clear yes, and never in a silent uninstall.
  MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 "Togliere anche le connessioni, le impostazioni e i profili di credenziali di HostCon?$\r$\n$\r$\nCon «No» restano, e una nuova installazione li ritrova." /SD IDNO IDNO keep
    ExecWait '"$INSTDIR\hostcon.exe" --forget-profiles'
    RMDir /r "$APPDATA\HostCon"
  keep:
  Delete "$SMPROGRAMS\HostCon.lnk"
  Delete "$DESKTOP\HostCon.lnk"
  Delete "$INSTDIR\hostcon.exe"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
SectionEnd
