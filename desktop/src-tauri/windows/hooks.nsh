; What the installer's own steps leave behind (docs/spec/runtime.md 1.5).
;
; The uninstaller removes the files it installed one by one and then the folders it knows,
; and a folder of the bundled dist was left on the machine (seen 2026-12-06: dist\web).
; The dist under the install folder is the app's alone (the user's data is the home, in the
; app's data folder, which this does not touch), so it is removed whole, and the install
; folder with it when nothing else is in it.
; Before the files are written: the dist of the version before goes first. The screen's
; files carry a hash in their names (web\assets), so a version's files are not replaced by
; the next one's; they stayed, and the uninstaller, which knows only the files of its own
; version, left them (seen 2026-12-06: 13 files under dist\web\assets). The Service runs from
; the copy in the home, not from here.
!macro NSIS_HOOK_PREINSTALL
  RMDir /r "$INSTDIR\dist"
!macroend

; "Delete the application data" removes the app's own data folder, and with it the home.
; An install made under an earlier name of the app keeps its home beside that folder
; (src/home.rs), where the template does not look: the data stayed with the box ticked
; (seen 2026-12-13 on Windows). With the box ticked, and not on an update, that home goes
; too, when it is this app's. What says so is the record the app wrote down in its own data
; (`home-in-place`, home.rs RECORD): the name of the folder it used its home in (the name only,
; in ASCII: the path may have the user's own name in it, which this file read as the system's
; code page could not be compared with). The record is taken as
; true only when it names, now, a folder of the shape of an earlier name that has a home in it
; (a folder only of that shape is never removed), the app has no home of its own, and the
; app of the name QRP is not installed beside it (it shares that home). Without all of
; that, nothing is removed, and the box ticked says where the data may be. Even then the folder
; is shown and asked about before it is removed (a window with the path, the answer No by
; default), and without a window (passive, silent) it is not removed: a folder of an earlier
; name that is only taken for the app's own, a fork's, would go too, and not come back. This is looked at
; before the uninstall, since the template removes the app's own folder before the hook after it.
; The installer's mark of the consent beside that home (installer.nsi, QdsConsentLeave;
; runtime.md 1.10) goes with it: it is this app's, and it speaks of a home that is gone.
; The folder of the earlier name goes only when nothing else is in it.
Var HomeInPlace
Var HomeInPlacePath
Var HomeInPlaceOurs
Var HomeInPlaceFile
Var HomeLookFind
Var HomeLookName
Var HomeLookMany

!macro NSIS_HOOK_PREUNINSTALL
  StrCpy $HomeInPlace ""
  StrCpy $HomeInPlacePath ""
  StrCpy $HomeInPlaceOurs 0
  ${If} ${FileExists} "$LOCALAPPDATA\${BUNDLEID}\home-in-place"
  ${AndIfNot} ${FileExists} "$LOCALAPPDATA\${BUNDLEID}\home\*.*"
    ClearErrors
    FileOpen $HomeInPlaceFile "$LOCALAPPDATA\${BUNDLEID}\home-in-place" r
    ${IfNot} ${Errors}
      FileRead $HomeInPlaceFile $HomeInPlace
      FileClose $HomeInPlaceFile
    ${EndIf}
    ClearErrors
  ${EndIf}
  ${If} $HomeInPlace != ""
    ; It must be a folder of the local app data itself (a name that is listed there), not any path.
    FindFirst $HomeLookFind $HomeLookName "$LOCALAPPDATA\io.github.*"
    ${DoWhile} $HomeLookName != ""
      ${If} "$HomeLookName" == $HomeInPlace
      ${AndIf} ${FileExists} "$LOCALAPPDATA\$HomeLookName\home\*.*"
        StrCpy $0 $HomeLookName "" -10
        StrCpy $1 $HomeLookName "" -4
        ${If} $0 == ".quantsdig"
        ${OrIf} $1 == ".qrp"
          StrCpy $HomeInPlaceOurs 1
          StrCpy $HomeInPlacePath "$LOCALAPPDATA\$HomeLookName"
        ${EndIf}
      ${EndIf}
      FindNext $HomeLookFind $HomeLookName
    ${Loop}
    FindClose $HomeLookFind
  ${EndIf}
  ClearErrors
  ReadRegStr $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\QRP" "UninstallString"
  ${IfNot} ${Errors}
    StrCpy $HomeInPlaceOurs 0
  ${EndIf}
  ClearErrors
  ReadRegStr $0 HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\QRP" "UninstallString"
  ${IfNot} ${Errors}
    StrCpy $HomeInPlaceOurs 0
  ${EndIf}
  ClearErrors
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  RMDir /r "$INSTDIR\dist"
  RMDir "$INSTDIR"
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    SetShellVarContext current
    ${If} $HomeInPlaceOurs = 1
    ${AndIf} $PassiveMode <> 1
    ${AndIfNot} ${Silent}
      MessageBox MB_YESNO|MB_ICONEXCLAMATION|MB_DEFBUTTON2 "次のフォルダの中のデータ(取得したデータ・キー・Strategy・設定)も削除します。削除すると戻せません。$\r$\n$\r$\n$HomeInPlacePath$\r$\n$\r$\nこのフォルダを削除しますか?(「いいえ」で残します)" IDNO homeinplace_done
      RMDir /r "$HomeInPlacePath\home"
      Delete "$HomeInPlacePath\consent-installer"
      RMDir "$HomeInPlacePath"
      homeinplace_done:
    ${ElseIf} $HomeInPlaceOurs = 1
      ; No window to ask in: not removed.
    ${ElseIf} $PassiveMode <> 1
    ${AndIfNot} ${Silent}
      ; Not this app's, as far as the record says: say where data of an earlier name may be, and leave it.
      StrCpy $HomeLookMany ""
      FindFirst $HomeLookFind $HomeLookName "$LOCALAPPDATA\io.github.*"
      ${DoWhile} $HomeLookName != ""
        StrCpy $0 $HomeLookName "" -10
        StrCpy $1 $HomeLookName "" -4
        ${If} $0 == ".quantsdig"
        ${OrIf} $1 == ".qrp"
          ${If} ${FileExists} "$LOCALAPPDATA\$HomeLookName\home\*.*"
            StrCpy $HomeLookMany "$HomeLookMany$LOCALAPPDATA\$HomeLookName$\r$\n"
          ${EndIf}
        ${EndIf}
        FindNext $HomeLookFind $HomeLookName
      ${Loop}
      FindClose $HomeLookFind
      ${If} $HomeLookMany != ""
        MessageBox MB_OK|MB_ICONINFORMATION "以前の名前のデータが、次のフォルダにあるかもしれません。このアプリのものと確かめられなかったため、消していません。不要なら、中を確かめてから自分で消してください。$\r$\n$\r$\n$HomeLookMany"
      ${EndIf}
    ${EndIf}
  ${EndIf}
!macroend
