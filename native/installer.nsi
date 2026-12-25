Unicode true
RequestExecutionLevel user
SetCompressor /SOLID lzma
Name "Smoke Todo"
OutFile "${SETUP}"
InstallDir "$LOCALAPPDATA\Smoke Todo"
!define MUI_ICON "icons\icon.ico"
!define MUI_UNICON "icons\icon.ico"
!include "MUI2.nsh"
!include "StrFunc.nsh"
${StrRep}
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Smoke Todo"
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_LANGUAGE "Korean"

Function .onInit
  SetRegView 64
  ReadRegStr $1 HKCU "${UNINSTALL_KEY}" "InstallLocation"
  StrCmp $1 "" checkWindow
  ${StrRep} $1 $1 '"' ''
  IfFileExists "$1\smoke-todo.exe" 0 checkWindow
  StrCpy $INSTDIR "$1"
  checkWindow:
  FindWindow $0 "" "Smoke Todo"
  StrCmp $0 0 ready
  IfSilent locked
  MessageBox MB_OK "트레이 메뉴에서 Smoke Todo를 종료한 뒤 다시 시도하세요."
  locked:
  SetErrorLevel 2
  Abort
  ready:
FunctionEnd

Section "Smoke Todo"
  SetOutPath "$INSTDIR"
  ClearErrors
  File /oname=smoke-todo.new.exe "${BIN}\smoke-todo-gpui.exe"
  File "..\LICENSE"
  File "..\THIRD_PARTY_NOTICES.txt"
  File "..\LICENSE-RUST-SUPPLEMENT.txt"
  File "..\LICENSE-GPUI-ASSETS.txt"
  File "${NOTICES}\THIRD-PARTY-RUST.txt"
  File "${RUSTDOC}\COPYRIGHT-library.html"
!ifdef MINGW_NOTICE
  File /oname=COPYING.MinGW-w64-runtime.txt "${MINGW_NOTICE}"
!endif
  SetOutPath "$INSTDIR\vendor\smoke-ui"
  File "vendor\smoke-ui\LICENSE"
  File "vendor\smoke-ui\NOTICE"
  File "vendor\smoke-ui\LICENSE-APACHE-DEPENDENCIES"
  File "vendor\smoke-ui\LICENSE-LUCIDE"
  File "vendor\smoke-ui\THIRD-PARTY.md"
  SetOutPath "$INSTDIR\tools"
  File "${BIN}\smoke-todo-verifier.exe"
  SetOutPath "$INSTDIR\verifier-protocol"
  File "..\core\protocol\report.schema.json"
  File "..\core\protocol\request.schema.json"
  File "..\core\protocol\specification.schema.json"
  File "..\core\protocol\verifier.schema.json"
  SetOutPath "$INSTDIR"
  IfErrors failed
  ; Keep the previous executable until all resource files have been extracted.
  Delete "$INSTDIR\smoke-todo.previous.exe"
  ClearErrors
  IfFileExists "$INSTDIR\smoke-todo.exe" 0 activate
  Rename "$INSTDIR\smoke-todo.exe" "$INSTDIR\smoke-todo.previous.exe"
  IfErrors failed
  activate:
  Rename "$INSTDIR\smoke-todo.new.exe" "$INSTDIR\smoke-todo.exe"
  IfErrors 0 activated
  Rename "$INSTDIR\smoke-todo.previous.exe" "$INSTDIR\smoke-todo.exe"
  Goto failed
  activated:
  Delete "$INSTDIR\smoke-todo.previous.exe"
  ClearErrors
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\Smoke Todo.lnk" "$INSTDIR\smoke-todo.exe" "" "$INSTDIR\smoke-todo.exe" 0
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Smoke Todo" "DisplayName" "Smoke Todo"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Smoke Todo" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" '"$INSTDIR\smoke-todo.exe",0'
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Smoke Todo" "UninstallString" '"$INSTDIR\uninstall.exe"'
  IfErrors 0 done
  failed:
  Delete "$INSTDIR\smoke-todo.new.exe"
  SetErrorLevel 1
  Abort
  done:
  ; Retire the legacy updater only after a successful installation.
  Delete "$SMPROGRAMS\Smoke Todo 업데이트.lnk"
  Delete "$INSTDIR\Update-SmokeTodo.cmd"
SectionEnd

Section "Uninstall"
  SetRegView 64
  Delete "$INSTDIR\smoke-todo.exe"
  Delete "$INSTDIR\Update-SmokeTodo.cmd"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\THIRD_PARTY_NOTICES.txt"
  Delete "$INSTDIR\LICENSE-RUST-SUPPLEMENT.txt"
  Delete "$INSTDIR\LICENSE-GPUI-ASSETS.txt"
  Delete "$INSTDIR\THIRD-PARTY-RUST.txt"
  Delete "$INSTDIR\COPYRIGHT-library.html"
  Delete "$INSTDIR\COPYING.MinGW-w64-runtime.txt"
  Delete "$INSTDIR\vendor\smoke-ui\LICENSE"
  Delete "$INSTDIR\vendor\smoke-ui\NOTICE"
  Delete "$INSTDIR\vendor\smoke-ui\LICENSE-APACHE-DEPENDENCIES"
  Delete "$INSTDIR\vendor\smoke-ui\LICENSE-LUCIDE"
  Delete "$INSTDIR\vendor\smoke-ui\THIRD-PARTY.md"
  RMDir "$INSTDIR\vendor\smoke-ui"
  RMDir "$INSTDIR\vendor"
  Delete "$INSTDIR\tools\smoke-todo-verifier.exe"
  Delete "$INSTDIR\verifier-protocol\report.schema.json"
  Delete "$INSTDIR\verifier-protocol\request.schema.json"
  Delete "$INSTDIR\verifier-protocol\specification.schema.json"
  Delete "$INSTDIR\verifier-protocol\verifier.schema.json"
  RMDir "$INSTDIR\tools"
  RMDir "$INSTDIR\verifier-protocol"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\Smoke Todo.lnk"
  Delete "$SMPROGRAMS\Smoke Todo 업데이트.lnk"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Smoke Todo"
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Smoke Todo"
SectionEnd
