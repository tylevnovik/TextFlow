; Built from scripts/native_release.py. HKCU only, with a private test mode.
Unicode true
RequestExecutionLevel user
SetCompressor /SOLID lzma
SetCompressorDictSize 32
ManifestDPIAware true
!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"
!include "x64.nsh"
!define OWNED ".textflow-install.ini"
!ifdef COMPAT
!define REGPATH "Software\Microsoft\Windows\CurrentVersion\Uninstall\TextFlowStudio.Native"
!define APP "TextFlow Studio (兼容版)"
!define LINK "TextFlow Studio (兼容版)"
!define PRODUCT_KEY "com.textflow.studio.native"
!define CONTENTS "包括 Rust 桌面应用、独立计算程序、旧版兼容引擎和三个教学项目。可运行旧流程的 Python 算法，无需额外安装解释器。"
InstallDir "$LOCALAPPDATA\Programs\TextFlow Studio Native"
!else
!define REGPATH "Software\Microsoft\Windows\CurrentVersion\Uninstall\TextFlowStudio.Rust"
!define APP "TextFlow Studio (Rust)"
!define LINK "TextFlow Studio (Rust)"
!define PRODUCT_KEY "com.textflow.studio.rust"
!define CONTENTS "包括 Rust 桌面应用、独立计算程序和三个教学项目，无需 Python 或 Node.js。使用旧版插件或需要原算法的项目请选择兼容版。"
InstallDir "$LOCALAPPDATA\Programs\TextFlow Studio Rust"
!endif
Name "${APP}"
OutFile "${OUTPUT}"
BrandingText "${APP}  ${VERSION}"
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${APP}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "${APP} Windows x64 Setup"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "TextFlow Studio Developers"
!define MUI_ICON "${ICONFILE}"
!define MUI_UNICON "${ICONFILE}"
!define MUI_ABORTWARNING
!define MUI_WELCOMEPAGE_TITLE "安装 ${APP}"
!define MUI_WELCOMEPAGE_TEXT "在本机整理语料、运行工作流、检查分析结果。$\r$\n$\r$\n${CONTENTS}$\r$\n$\r$\n两个版本共用本地工作区。升级前请先关闭已打开的 TextFlow 窗口。"
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${STAGE}\LICENSE"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\textflow-studio.exe"
!define MUI_FINISHPAGE_RUN_TEXT "启动 TextFlow Studio"
!insertmacro MUI_PAGE_FINISH
!define MUI_UNCONFIRMPAGE_TEXT_TOP "将移除应用程序和随附的分析引擎。工作区、项目、词典、运行记录与导出文件将保留在本机。"
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"
Var Regression

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP "此版本需要 64 位 Windows。" /SD IDOK
    Abort
  ${EndIf}
  StrCpy $Regression 0
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/TEST" $1
  ${IfNot} ${Errors}
    StrCpy $Regression 1
  ${EndIf}
  ClearErrors
FunctionEnd

Section "TextFlow Studio"
  SetShellVarContext current
  ; An existing empty directory is a safe target. Ignore dot entries but
  ; reject every non-empty directory without our matching install marker.
  IfFileExists "$INSTDIR\*.*" 0 empty
  ClearErrors
  FindFirst $2 $3 "$INSTDIR\*.*"
  ${DoUntil} ${Errors}
    ${If} $3 != "."
    ${AndIf} $3 != ".."
      FindClose $2
      Goto occupied
    ${EndIf}
    FindNext $2 $3
  ${Loop}
  FindClose $2
  ClearErrors
  Goto empty
  occupied:
  ReadINIStr $0 "$INSTDIR\${OWNED}" "Install" "Product"
  ReadINIStr $1 "$INSTDIR\${OWNED}" "Install" "Regression"
  ${If} $0 != "${PRODUCT_KEY}"
  ${OrIf} $1 != $Regression
    MessageBox MB_ICONSTOP "请选择空目录，或已有的 ${APP} 安装目录。" /SD IDOK
    Abort
  ${EndIf}
  empty:
  SetOutPath "$INSTDIR"
  WriteINIStr "$INSTDIR\${OWNED}" "Install" "Product" "${PRODUCT_KEY}"
  WriteINIStr "$INSTDIR\${OWNED}" "Install" "Regression" "$Regression"
  SetOverwrite on
  File /r "${STAGE}\*"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  ${If} $Regression == 0
    CreateShortcut "$SMPROGRAMS\${LINK}.lnk" "$INSTDIR\textflow-studio.exe"
    CreateShortcut "$DESKTOP\${LINK}.lnk" "$INSTDIR\textflow-studio.exe"
    WriteRegStr HKCU "${REGPATH}" "DisplayName" "${APP}"
    WriteRegStr HKCU "${REGPATH}" "InstallLocation" "$INSTDIR"
    WriteRegStr HKCU "${REGPATH}" "DisplayVersion" "${VERSION}"
    WriteRegStr HKCU "${REGPATH}" "Publisher" "TextFlow Studio Developers"
    WriteRegStr HKCU "${REGPATH}" "DisplayIcon" "$INSTDIR\textflow-studio.exe"
    WriteRegStr HKCU "${REGPATH}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
    WriteRegStr HKCU "${REGPATH}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
    WriteRegDWORD HKCU "${REGPATH}" "NoModify" 1
    WriteRegDWORD HKCU "${REGPATH}" "NoRepair" 1
    WriteRegDWORD HKCU "${REGPATH}" "EstimatedSize" ${SIZEKB}
  ${EndIf}
SectionEnd

Section "Uninstall"
  SetShellVarContext current
  ReadINIStr $0 "$INSTDIR\${OWNED}" "Install" "Product"
  ${If} $0 != "${PRODUCT_KEY}"
    MessageBox MB_ICONSTOP "此处没有找到有效的原生版安装记录。" /SD IDOK
    Abort
  ${EndIf}
  ReadINIStr $Regression "$INSTDIR\${OWNED}" "Install" "Regression"
  ReadRegStr $0 HKCU "${REGPATH}" "InstallLocation"
  ${If} $Regression == 0
  ${AndIf} $0 == $INSTDIR
    Delete "$SMPROGRAMS\${LINK}.lnk"
    Delete "$DESKTOP\${LINK}.lnk"
    DeleteRegKey HKCU "${REGPATH}"
  ${EndIf}
  ; Exact installed filenames only. Leave any other files or directories alone.
  !include "${UNINSTALL_LIST}"
  Delete "$INSTDIR\${OWNED}"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
SectionEnd
