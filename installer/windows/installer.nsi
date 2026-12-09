; QuickTranslateVN Windows Installer (NSIS MUI2 - Clean English UI)
; Produces: QuickTranslateVN_<VERSION>_x64-setup.exe

Unicode True
!include "MUI2.nsh"
!include "nsDialogs.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"

!ifndef APP_VERSION
  !define APP_VERSION "3.2.1"
!endif

!define APP_NAME "QuickTranslateVN"
!define APP_PUBLISHER "Trunguyen104"
!define APP_URL "https://trunguyen104.github.io/QuickTranslateVN/"
!define APP_EXE "QuickTranslateVN.exe"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_NAME}"

Name "${APP_NAME} ${APP_VERSION}"
OutFile "QuickTranslateVN_${APP_VERSION}_x64-setup.exe"
InstallDir "$LOCALAPPDATA\Programs\${APP_NAME}"
InstallDirRegKey HKCU "Software\${APP_NAME}" "InstallDir"
RequestExecutionLevel user
SetCompressor /SOLID lzma

Var VocabDialog
Var VocabPathInput
Var VocabBrowseBtn
Var VocabAutoStartChk
Var DesktopShortcutChk
Var VocabPath
Var EnableAutoStart
Var CreateDesktopLnk

; Modern UI Configuration (100% Pure English ASCII - Zero Font/Encoding Issues)
!define MUI_ABORTWARNING
!if /FileExists "QuickTranslateVN.ico"
  !define MUI_ICON "QuickTranslateVN.ico"
  !define MUI_UNICON "QuickTranslateVN.ico"
!endif
!define MUI_WELCOMEPAGE_TITLE "Welcome to ${APP_NAME} Setup"
!define MUI_WELCOMEPAGE_TEXT "Setup will guide you through the installation of ${APP_NAME} (${APP_VERSION}).$\r$\n$\r$\nUltra-lightweight system-wide instant translator, screen OCR (Alt+S), Markdown vocabulary notebook (.md), and optional Offline EN-VI engine.$\r$\n$\r$\nClick Next to continue."
!define MUI_FINISHPAGE_RUN "$INSTDIR\${APP_EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "Launch ${APP_NAME} now"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
Page custom VocabNotePageCreate VocabNotePageLeave
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

Function .onInit
  StrCpy $VocabPath "$DOCUMENTS\QuickTranslateVN_Vocab.md"
  StrCpy $EnableAutoStart "${BST_CHECKED}"
  StrCpy $CreateDesktopLnk "${BST_CHECKED}"
FunctionEnd

Function VocabNotePageCreate
  !insertmacro MUI_HEADER_TEXT "Vocabulary Notebook & Options" "Choose where to save your Markdown (.md) vocabulary notes."

  nsDialogs::Create 1018
  Pop $VocabDialog
  ${If} $VocabDialog == error
    Abort
  ${EndIf}

  ${NSD_CreateLabel} 0 6u 100% 22u "Bookmarked words from the translation popup are saved concisely into this Markdown file (compatible with Obsidian, VS Code, and Notion):"
  Pop $0

  ${NSD_CreateLabel} 0 34u 100% 12u "Markdown vocabulary file path (.md):"
  Pop $0

  ${NSD_CreateText} 0 48u 234u 14u "$VocabPath"
  Pop $VocabPathInput

  ${NSD_CreateButton} 240u 47u 58u 16u "Browse..."
  Pop $VocabBrowseBtn
  ${NSD_OnClick} $VocabBrowseBtn OnBrowseVocabFolder

  ${NSD_CreateCheckbox} 0 74u 100% 14u "Launch ${APP_NAME} automatically when Windows starts"
  Pop $VocabAutoStartChk
  ${If} $EnableAutoStart == "${BST_CHECKED}"
    ${NSD_Check} $VocabAutoStartChk
  ${EndIf}

  ${NSD_CreateCheckbox} 0 92u 100% 14u "Create a Desktop shortcut"
  Pop $DesktopShortcutChk
  ${If} $CreateDesktopLnk == "${BST_CHECKED}"
    ${NSD_Check} $DesktopShortcutChk
  ${EndIf}

  ${NSD_CreateLabel} 0 114u 100% 20u "Tip: You can change this .md file path anytime from the System Tray menu."
  Pop $0

  nsDialogs::Show
FunctionEnd

Function OnBrowseVocabFolder
  ${NSD_GetText} $VocabPathInput $0
  ${GetParent} "$0" $1
  ${If} $1 == ""
    StrCpy $1 "$DOCUMENTS"
  ${EndIf}
  nsDialogs::SelectFolderDialog "Select folder to store QuickTranslateVN_Vocab.md" "$1"
  Pop $2
  ${If} $2 != "error"
  ${AndIf} $2 != ""
    ${NSD_SetText} $VocabPathInput "$2\QuickTranslateVN_Vocab.md"
  ${EndIf}
FunctionEnd

Function VocabNotePageLeave
  ${NSD_GetText} $VocabPathInput $VocabPath
  ${If} $VocabPath == ""
    StrCpy $VocabPath "$DOCUMENTS\QuickTranslateVN_Vocab.md"
  ${EndIf}
  ${NSD_GetState} $VocabAutoStartChk $EnableAutoStart
  ${NSD_GetState} $DesktopShortcutChk $CreateDesktopLnk
FunctionEnd

Section "Install"
  ; Gracefully stop any running instance before replacing binary
  nsExec::ExecToStack 'taskkill /F /IM ${APP_EXE}'
  Pop $0
  Pop $1
  Sleep 250

  SetOutPath "$INSTDIR"
  File "..\..\target\release\${APP_EXE}"
  File "..\..\README.md"
  File "..\..\LICENSE"

  WriteRegStr HKCU "Software\${APP_NAME}" "InstallDir" "$INSTDIR"
  WriteUninstaller "$INSTDIR\Uninstall.exe"

  ; Register in Windows Installed Apps (per-user HKCU)
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "${APP_PUBLISHER}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "URLInfoAbout" "${APP_URL}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\${APP_EXE}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1

  ; Start Menu & optional Desktop shortcuts
  CreateDirectory "$SMPROGRAMS\${APP_NAME}"
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}"
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\Uninstall ${APP_NAME}.lnk" "$INSTDIR\Uninstall.exe"
  ${If} $CreateDesktopLnk == "${BST_CHECKED}"
    CreateShortCut "$DESKTOP\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}"
  ${EndIf}

  ; Auto-launch registry entry if selected
  ${If} $EnableAutoStart == "${BST_CHECKED}"
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${APP_NAME}" '"$INSTDIR\${APP_EXE}"'
  ${Else}
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${APP_NAME}"
  ${EndIf}

  ; Persist chosen .md vocab note path into BOM-free UTF-8 settings.json (safe on PowerShell 5.1+ and paths with quotes)
  nsExec::ExecToStack 'powershell -NoProfile -ExecutionPolicy Bypass -Command "param([string]$$vp) $$cfgDir = Join-Path $$env:APPDATA ''QuickTranslateVN''; New-Item -ItemType Directory -Force -Path $$cfgDir | Out-Null; $$cfgPath = Join-Path $$cfgDir ''settings.json''; $$obj = [PSCustomObject]@{ show_floating_badge = $$true; enable_double_copy = $$true; clean_pdf_line_breaks = $$true; offline_mode = $$false; vocab_note_path = $$vp; setup_completed = $$true; shortcut = ''Alt+Q''; ocr_shortcut = ''Alt+S'' }; if (Test-Path $$cfgPath) { try { $$cur = Get-Content $$cfgPath -Raw | ConvertFrom-Json; if ($$null -ne $$cur.show_floating_badge) { $$obj.show_floating_badge = [bool]$$cur.show_floating_badge }; if ($$null -ne $$cur.enable_double_copy) { $$obj.enable_double_copy = [bool]$$cur.enable_double_copy }; if ($$null -ne $$cur.clean_pdf_line_breaks) { $$obj.clean_pdf_line_breaks = [bool]$$cur.clean_pdf_line_breaks }; if ($$null -ne $$cur.offline_mode) { $$obj.offline_mode = [bool]$$cur.offline_mode }; if ($$cur.shortcut) { $$obj.shortcut = [string]$$cur.shortcut }; if ($$cur.ocr_shortcut) { $$obj.ocr_shortcut = [string]$$cur.ocr_shortcut } } catch {} }; [IO.File]::WriteAllText($$cfgPath, ($$obj | ConvertTo-Json -Depth 4), (New-Object Text.UTF8Encoding($$false)))" "$VocabPath"'
  Pop $0
  Pop $1
SectionEnd

Section "Uninstall"
  nsExec::ExecToStack 'taskkill /F /IM ${APP_EXE}'
  Pop $0
  Pop $1
  Sleep 250

  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${APP_NAME}"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  DeleteRegKey HKCU "Software\${APP_NAME}"

  Delete "$DESKTOP\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\Uninstall ${APP_NAME}.lnk"
  RMDir "$SMPROGRAMS\${APP_NAME}"

  Delete "$INSTDIR\${APP_EXE}"
  Delete "$INSTDIR\README.md"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
SectionEnd
