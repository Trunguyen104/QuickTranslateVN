; QuickTranslateVN Windows Installer (NSIS MUI2)
; Produces: QuickTranslateVN_<VERSION>_x64-setup.exe

Unicode True
!include "MUI2.nsh"
!include "nsDialogs.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"

!ifndef APP_VERSION
  !define APP_VERSION "3.2.0"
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
Var VocabPath
Var EnableAutoStart

; Modern UI Configuration
!define MUI_ABORTWARNING
!define MUI_WELCOMEPAGE_TITLE "Chào mừng đến với ${APP_NAME} Setup"
!define MUI_WELCOMEPAGE_TEXT "Trình cài đặt sẽ hướng dẫn bạn thiết lập ${APP_NAME} (${APP_VERSION}) trên máy tính.$\r$\n$\r$\nCông cụ dịch nhanh toàn hệ thống, chụp màn hình OCR (Alt+S), ghi chú sổ tay từ vựng (.md) và hỗ trợ chế độ Offline EN-VI.$\r$\n$\r$\nNhấn Next để tiếp tục."
!define MUI_FINISHPAGE_RUN "$INSTDIR\${APP_EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "Khởi chạy ${APP_NAME} ngay bây giờ"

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
  StrCpy $EnableAutoStart "1"
FunctionEnd

Function VocabNotePageCreate
  !insertmacro MUI_HEADER_TEXT "Sổ tay từ vựng (.md) & Khởi động" "Chọn đường dẫn lưu file ghi chú từ vựng Markdown của bạn."

  nsDialogs::Create 1018
  Pop $VocabDialog
  ${If} $VocabDialog == error
    Abort
  ${EndIf}

  ${NSD_CreateLabel} 0 8u 100% 24u "Khi tra từ bằng QuickTranslateVN, bạn có thể bấm nút Lưu (Bookmark) để ghi chú ngắn gọn vào file Markdown dưới đây:"
  Pop $0

  ${NSD_CreateLabel} 0 38u 100% 12u "Đường dẫn file sổ tay từ vựng (.md):"
  Pop $0

  ${NSD_CreateText} 0 52u 236u 14u "$VocabPath"
  Pop $VocabPathInput

  ${NSD_CreateButton} 242u 51u 56u 16u "Chọn..."
  Pop $VocabBrowseBtn
  ${NSD_OnClick} $VocabBrowseBtn OnBrowseVocabFile

  ${NSD_CreateCheckbox} 0 80u 100% 14u "Tự động khởi động ${APP_NAME} cùng Windows"
  Pop $VocabAutoStartChk
  ${If} $EnableAutoStart == "1"
    ${NSD_Check} $VocabAutoStartChk
  ${EndIf}

  ${NSD_CreateLabel} 0 104u 100% 24u "Mẹo: Bạn có thể đổi lại đường dẫn file .md bất kỳ lúc nào bằng cách chuột phải vào biểu tượng khay hệ thống."
  Pop $0

  nsDialogs::Show
FunctionEnd

Function OnBrowseVocabFile
  ${NSD_GetText} $VocabPathInput $0
  ${GetParent} "$0" $1
  ${If} $1 == ""
    StrCpy $1 "$DOCUMENTS"
  ${EndIf}
  nsDialogs::SelectFolderDialog "Chọn thư mục lưu sổ tay từ vựng (.md)" "$1"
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

  ; Shortcuts
  CreateDirectory "$SMPROGRAMS\${APP_NAME}"
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}"
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\Uninstall ${APP_NAME}.lnk" "$INSTDIR\Uninstall.exe"
  CreateShortCut "$DESKTOP\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}"

  ; Auto-launch registry entry if selected
  ${If} $EnableAutoStart == "${BST_CHECKED}"
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${APP_NAME}" '"$INSTDIR\${APP_EXE}"'
  ${Else}
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${APP_NAME}"
  ${EndIf}

  ; Persist chosen .md vocab note path into settings.json (compatible with Windows PowerShell 5.1+)
  nsExec::ExecToStack 'powershell -NoProfile -ExecutionPolicy Bypass -Command "$$cfgDir = Join-Path $$env:APPDATA ''QuickTranslateVN''; New-Item -ItemType Directory -Force -Path $$cfgDir | Out-Null; $$cfgPath = Join-Path $$cfgDir ''settings.json''; $$obj = [PSCustomObject]@{ show_floating_badge = $$true; enable_double_copy = $$true; clean_pdf_line_breaks = $$true; offline_mode = $$false; vocab_note_path = ''$VocabPath''; setup_completed = $$true; shortcut = ''Alt+Q''; ocr_shortcut = ''Alt+S'' }; if (Test-Path $$cfgPath) { try { $$cur = Get-Content $$cfgPath -Raw | ConvertFrom-Json; if ($$null -ne $$cur.show_floating_badge) { $$obj.show_floating_badge = [bool]$$cur.show_floating_badge }; if ($$null -ne $$cur.enable_double_copy) { $$obj.enable_double_copy = [bool]$$cur.enable_double_copy }; if ($$null -ne $$cur.clean_pdf_line_breaks) { $$obj.clean_pdf_line_breaks = [bool]$$cur.clean_pdf_line_breaks }; if ($$null -ne $$cur.offline_mode) { $$obj.offline_mode = [bool]$$cur.offline_mode }; if ($$cur.shortcut) { $$obj.shortcut = [string]$$cur.shortcut }; if ($$cur.ocr_shortcut) { $$obj.ocr_shortcut = [string]$$cur.ocr_shortcut } } catch {} }; $$obj | ConvertTo-Json -Depth 4 | Set-Content -Path $$cfgPath -Encoding UTF8"'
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
