; Based on Tauri CLI 2.13.1 official template; modifications for iPixly in-place upgrade.
; SPDX-License-Identifier: MIT OR Apache-2.0 (see adjacent Tauri license files).
Target {{installer_target}}
Unicode {{unicode}}
ManifestDPIAware true
; Add in `dpiAwareness` `PerMonitorV2` to manifest for Windows 10 1607+ (note this should not affect lower versions since they should be able to ignore this and pick up `dpiAware` `true` set by `ManifestDPIAware true`)
; Currently undocumented on NSIS's website but is in the Docs folder of source tree, see
; https://github.com/kichik/nsis/blob/5fc0b87b819a9eec006df4967d08e522ddd651c9/Docs/src/attributes.but#L286-L300
; https://github.com/tauri-apps/tauri/pull/10106
ManifestDPIAwareness PerMonitorV2
; Compact progress page by default, full details remain available on demand.
ShowInstDetails hide

!if "{{compression}}" == "none"
  SetCompress off
!else
  ; Set the compression algorithm. We default to LZMA.
  SetCompressor /SOLID "{{compression}}"
!endif

; Keep above !include to stay ahead of any plugin command
; see https://github.com/tauri-apps/tauri/pull/15422#discussion_r3289239624
{{#if signed_plugins_path}}
!addplugindir "{{signed_plugins_path}}"
{{else}}
{{#each additional_plugins_paths}}
!addplugindir "{{this}}"
{{/each}}
{{/if}}

!include MUI2.nsh
!include FileFunc.nsh
!include x64.nsh
!include WordFunc.nsh
!include "FileAssociation.nsh"
!include "Win\COM.nsh"
!include "Win\Propkey.nsh"
!include "Win\RestartManager.nsh"
!include "StrFunc.nsh"
${StrCase}
${StrLoc}

; The tauri directory, i.e. the one holding `tauri.conf.json`. Defined here
; rather than with the other defines below because the installer hooks are
; included on the next line and a hook can only use what is already defined,
; and pointing at a file kept next to the config is what a hook needs it for:
;   !define MUI_UNICON "${TAURIDIR}\nsis\uninstall.ico"
{{#if tauri_dir}}
!define TAURIDIR "{{tauri_dir}}"
{{/if}}

{{#if installer_hooks}}
!include "{{installer_hooks}}"
{{/if}}

!define MANUFACTURER "{{manufacturer}}"
!define PRODUCTNAME "{{product_name}}"
!define VERSION "{{version}}"
!define VERSIONWITHBUILD "{{version_with_build}}"
!define HOMEPAGE "{{homepage}}"
!define INSTALLMODE "{{install_mode}}"
!if "${INSTALLMODE}" != "currentUser"
  !error "iPixly registry identity requires per-user installer"
!endif
!define LICENSE "{{license}}"
!define INSTALLERICON "{{installer_icon}}"
!define SIDEBARIMAGE "{{sidebar_image}}"
!define HEADERIMAGE "{{header_image}}"
!define UNINSTALLERICON "{{uninstaller_icon}}"
!define UNINSTALLERHEADERIMAGE "{{uninstaller_header_image}}"
!define MAINBINARYNAME "{{main_binary_name}}"
!define MAINBINARYSRCPATH "{{main_binary_path}}"
!define BUNDLEID "{{bundle_id}}"
!define COPYRIGHT "{{copyright}}"
!define OUTFILE "{{out_file}}"
!define ARCH "{{arch}}"
!define ALLOWDOWNGRADES "{{allow_downgrades}}"
!define DISPLAYLANGUAGESELECTOR "{{display_language_selector}}"
!define INSTALLWEBVIEW2MODE "{{install_webview2_mode}}"
!define WEBVIEW2INSTALLERARGS "{{webview2_installer_args}}"
!define WEBVIEW2BOOTSTRAPPERPATH "{{webview2_bootstrapper_path}}"
!define WEBVIEW2INSTALLERPATH "{{webview2_installer_path}}"
!define MINIMUMWEBVIEW2VERSION "{{minimum_webview2_version}}"
!define WINDOWSUNINSTKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall"
; Fresh registrations use the canonical name. Exact legacy installations retain
; their single original registration rather than copying/deleting it.
!define LEGACYPRODUCTNAME "iFoto"
!define UNINSTKEY "${WINDOWSUNINSTKEY}\iPixly"
!define LEGACYUNINSTKEY "${WINDOWSUNINSTKEY}\${LEGACYPRODUCTNAME}"
!define MANUKEY "Software\iPixly"
!define MANUPRODUCTKEY "${MANUKEY}\iPixly"
!define LEGACYMANUPRODUCTKEY "Software\ifoto\iFoto"
!define UNINSTALLERSIGNCOMMAND "{{uninstaller_sign_cmd}}"
!define ESTIMATEDSIZE "{{estimated_size}}"
!define STARTMENUFOLDER "{{start_menu_folder}}"

# additional plugins
;
; Keep above the includes below, they use plugin commands
!addplugindir "${ADDITIONALPLUGINSPATH}"

; Command line arguments without the executable path
Var InstallerArgs

; Command line flags, set to 1 when the flag was passed to the installer
Var PassiveMode    ; /P
Var UpdateMode     ; /UPDATE
Var ExistingOnly   ; /IPIXLYEXISTING (one-click updater, no fresh install)
Var NoShortcutMode ; /NS

; Start menu folder picked in the start menu page,
; also used by the uninstaller to find the shortcut to delete
Var AppStartMenuFolder

; Uninstall registry key of a previous WiX installation,
; empty when we are not migrating away from WiX
Var WixUninstallKey

; Install directory of a previous installation, read from the registry
Var PreviousInstallDir
; Registered install directory, validated before any write and never relocated.
Var LegacyInstallDir

; Main binary name of a previous installation, read from the registry.
; We used to use the product name as main binary name,
; so this is not necessarily `${MAINBINARYNAME}.exe`
Var OldMainBinaryName
Var SelectedUninstKey
Var SelectedManuKey
Var ExpectedRegistrationPresent
Var ExpectedInstallLocation
Var ExpectedUninstaller
Var ExpectedMain
Var ExpectedDisplay

; Install directory passed with `/D=`, empty if there is none.
; Kept because `MULTIUSER_INIT` overwrites $INSTDIR when install mode is `both`
Var CmdLineInstallDir

; Version of a previous installation, empty if there is none
Var ExistingVersion

; How ${VERSION} compares to the version of a previous installation,
; 0 if equal, 1 if we are upgrading and -1 if we are downgrading
Var VersionCompareResult

; Macros and variables only, with no instructions and no dependency on installer
; state, so that they stay safe to include from anywhere in a template
!include "console.nsh"
!include "context.nsh"
!include "dpi.nsh"
!include "process.nsh"
!include "shell.nsh"

; Functions built on top of the macros above
!include "shortcuts.nsh"

Name "${PRODUCTNAME}"
BrandingText "${COPYRIGHT}"
OutFile "${OUTFILE}"

; We don't actually use this value as default install path,
; it's just for nsis to append the product name folder in the directory selector
; https://nsis.sourceforge.io/Reference/InstallDir
!define PLACEHOLDER_INSTALL_DIR "placeholder\${PRODUCTNAME}"
InstallDir "${PLACEHOLDER_INSTALL_DIR}"

VIProductVersion "${VERSIONWITHBUILD}"
VIAddVersionKey "ProductName" "${PRODUCTNAME}"
VIAddVersionKey "FileDescription" "${PRODUCTNAME}"
VIAddVersionKey "LegalCopyright" "${COPYRIGHT}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"

; Uninstaller signing command
!if "${UNINSTALLERSIGNCOMMAND}" != ""
  !uninstfinalize '${UNINSTALLERSIGNCOMMAND}'
!endif

; Handle install mode, `perUser`, `perMachine` or `both`
!if "${INSTALLMODE}" == "perMachine"
  RequestExecutionLevel admin
!endif

!if "${INSTALLMODE}" == "currentUser"
  RequestExecutionLevel user
!endif

!if "${INSTALLMODE}" == "both"
  !define MULTIUSER_MUI
  !define MULTIUSER_INSTALLMODE_INSTDIR "${PRODUCTNAME}"
  !define MULTIUSER_INSTALLMODE_COMMANDLINE
  !if "${ARCH}" == "x64"
    !define MULTIUSER_USE_PROGRAMFILES64
  !else if "${ARCH}" == "arm64"
    !define MULTIUSER_USE_PROGRAMFILES64
  !endif
  !define MULTIUSER_INSTALLMODE_DEFAULT_REGISTRY_KEY "${UNINSTKEY}"
  !define MULTIUSER_INSTALLMODE_DEFAULT_REGISTRY_VALUENAME "CurrentUser"
  !define MULTIUSER_INSTALLMODEPAGE_SHOWUSERNAME
  !define MULTIUSER_INSTALLMODE_FUNCTION SetMultiUserInstallLocation
  !define MULTIUSER_EXECUTIONLEVEL Highest
  !include MultiUser.nsh
!endif

; Installer icon, unless an installer hook already defined one
!if "${INSTALLERICON}" != ""
  !ifndef MUI_ICON
    !define MUI_ICON "${INSTALLERICON}"
  !endif
!endif

; Installer sidebar image
!if "${SIDEBARIMAGE}" != ""
  !define MUI_WELCOMEFINISHPAGE_BITMAP "${SIDEBARIMAGE}"
!endif

; Enable header images for installer and uninstaller pages when either image is configured.
!if "${HEADERIMAGE}" != ""
  !define MUI_HEADERIMAGE
!else if "${UNINSTALLERHEADERIMAGE}" != ""
  !define MUI_HEADERIMAGE
!endif

; Installer header image
!if "${HEADERIMAGE}" != ""
  !define MUI_HEADERIMAGE_BITMAP "${HEADERIMAGE}"
!endif

; Uninstaller header image
!if "${UNINSTALLERHEADERIMAGE}" != ""
  !define MUI_HEADERIMAGE_UNBITMAP "${UNINSTALLERHEADERIMAGE}"
!endif

; Uninstaller icon, unless an installer hook already defined one
!if "${UNINSTALLERICON}" != ""
  !ifndef MUI_UNICON
    !define MUI_UNICON "${UNINSTALLERICON}"
  !endif
!endif

; Define registry key to store installer language

; Installer pages, must be ordered as they appear
; 1. Welcome Page
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfPassive
!insertmacro MUI_PAGE_WELCOME

; 2. License Page (if defined)
!if "${LICENSE}" != ""
  !define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfPassive
  !insertmacro MUI_PAGE_LICENSE "${LICENSE}"
!endif

; 3. Install mode (if it is set to `both`)
!if "${INSTALLMODE}" == "both"
  !define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfPassive
  !insertmacro MULTIUSER_PAGE_INSTALLMODE
!endif

; 4. Custom page to ask user if he wants to reinstall/uninstall
;    only if a previous installation was detected
!include "pages\reinstall.nsh"
Page custom PageInPlaceOnly

; 5. Choose install directory page
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfPassive
!define MUI_PAGE_CUSTOMFUNCTION_LEAVE ValidateRegisteredDestination
!insertmacro MUI_PAGE_DIRECTORY

; 6. Start menu shortcut page
!if "${STARTMENUFOLDER}" != ""
  !define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfPassive
  !define MUI_STARTMENUPAGE_DEFAULTFOLDER "${STARTMENUFOLDER}"
!else
  !define MUI_PAGE_CUSTOMFUNCTION_PRE Skip
!endif
!insertmacro MUI_PAGE_STARTMENU Application $AppStartMenuFolder

; 7. Installation page
!insertmacro MUI_PAGE_INSTFILES
!include "nsDialogs.nsh"
Page custom AppleComponentsPage

; 8. Finish page
;
; Don't auto jump to finish page after installation page,
; because the installation page has useful info that can be used debug any issues with the installer.
!define MUI_FINISHPAGE_NOAUTOCLOSE
; Use show readme button in the finish page as a button create a desktop shortcut
!define MUI_FINISHPAGE_SHOWREADME
!define MUI_FINISHPAGE_SHOWREADME_TEXT "$(createDesktop)"
!define MUI_FINISHPAGE_SHOWREADME_FUNCTION CreateOrUpdateDesktopShortcut
; Show run app after installation.
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_FUNCTION RunMainBinary
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfPassive
; Allow hooks to `!undef` or redefine the finish page defines above
!ifmacrodef NSIS_HOOK_PREFINISHPAGE
  !insertmacro NSIS_HOOK_PREFINISHPAGE
!endif
!insertmacro MUI_PAGE_FINISH

Var AppleComponentsStatus
Var AppleComponentsCode

Function AppleComponentsPage
  IfSilent appleSkip
  StrCmp $PassiveMode 1 appleSkip
  StrCpy $AppleComponentsCode 20
  ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --check-apple-components' $AppleComponentsCode
  StrCmp $AppleComponentsCode 0 appleSkip
  !insertmacro MUI_HEADER_TEXT "Подключение iPhone и iPad" "Проверка компонентов Apple для USB и Wi-Fi"
  nsDialogs::Create 1018
  Pop $0
  StrCmp $0 error appleSkip
  ${NSD_CreateLabel} 0 0 100% 38u "Служба подключения Apple пока не ответила. Если компонентов нет, установите Apple Devices через Microsoft Store. Можно закончить установку iPixly и вернуться к этому позже."
  Pop $0
  ${NSD_CreateButton} 0 44u 100% 15u "Установить Apple Devices"
  Pop $0
  ${NSD_OnClick} $0 AppleComponentsInstall
  ${NSD_CreateButton} 0 63u 100% 15u "Открыть Microsoft Store"
  Pop $0
  ${NSD_OnClick} $0 AppleComponentsStore
  ${NSD_CreateButton} 0 82u 100% 15u "Проверить снова"
  Pop $0
  ${NSD_OnClick} $0 AppleComponentsCheck
  ${NSD_CreateLabel} 0 102u 100% 26u ""
  Pop $AppleComponentsStatus
  nsDialogs::Show
  Return
appleSkip:
  Abort
FunctionEnd

Function AppleComponentsCheck
  Pop $0
  StrCpy $AppleComponentsCode 20
  ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --check-apple-components' $AppleComponentsCode
  StrCmp $AppleComponentsCode 0 appleReady
  ${NSD_SetText} $AppleComponentsStatus "Пока нет ответа. Если Apple Devices уже установлен, откройте его и проверьте снова."
  Return
appleReady:
  ${NSD_SetText} $AppleComponentsStatus "Служба Apple готова. Подключите устройство кабелем и подтвердите доверие."
FunctionEnd

Function AppleComponentsInstall
  Pop $0
  ${NSD_SetText} $AppleComponentsStatus "Проверяем компоненты. Microsoft Store может запросить подтверждение."
  StrCpy $AppleComponentsCode 20
  ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --setup-apple-components' $AppleComponentsCode
  StrCmp $AppleComponentsCode 0 appleReady
  StrCmp $AppleComponentsCode 21 appleWaiting
  ${NSD_SetText} $AppleComponentsStatus "Автоматическая установка недоступна. Откройте Microsoft Store или повторите."
  Return
appleWaiting:
  ${NSD_SetText} $AppleComponentsStatus "Откройте Apple Devices и нажмите «Проверить снова»."
  Return
appleReady:
  ${NSD_SetText} $AppleComponentsStatus "Служба Apple готова. Подключите устройство кабелем и подтвердите доверие."
FunctionEnd

Function AppleComponentsStore
  Pop $0
  ClearErrors
  ExecShell "open" "ms-windows-store://pdp/?ProductId=9NP83LWLPZ9K"
  IfErrors 0 +2
  ExecShell "open" "https://apps.microsoft.com/detail/9NP83LWLPZ9K"
FunctionEnd

Function RunMainBinary
  nsis_tauri_utils::RunAsUser "$INSTDIR\${MAINBINARYNAME}.exe" ""
FunctionEnd

; Uninstaller Pages
; 1. Confirm uninstall page
; Default unchecked. Cleanup is explicit and independently confirmed by the
; installed application before it deletes exact service files. No silent wipe.
Var PurgeDataRequested
Var PurgeDataCheckbox
Var PurgePageDialog
Var PurgePageDpi
Var PurgeBoxY
Var PurgeBoxWidth
Var PurgeBoxHeight
Function un.PurgeConfirmShow
  StrCpy $PurgeDataRequested 0
  FindWindow $PurgePageDialog "#32770" "" $HWNDPARENT
  System::Call "user32::GetDpiForWindow(p $PurgePageDialog) i .s"
  Pop $PurgePageDpi
  ${ScaleToDpi} 100 $PurgePageDpi $PurgeBoxY
  ${ScaleToDpi} 350 $PurgePageDpi $PurgeBoxWidth
  ${ScaleToDpi} 25 $PurgePageDpi $PurgeBoxHeight
  System::Call 'user32::CreateWindowExW(i ${__NSD_CheckBox_EXSTYLE}, w "${__NSD_CheckBox_CLASS}", w "Удалить настройки и каталог (не оригиналы фото и видео)", i ${__NSD_CheckBox_STYLE}, i 0, i $PurgeBoxY, i $PurgeBoxWidth, i $PurgeBoxHeight, p $PurgePageDialog, p0, p0, p0) p .s'
  Pop $PurgeDataCheckbox
  ${If} $PurgeDataCheckbox != 0
    SendMessage $HWNDPARENT ${WM_GETFONT} 0 0 $R0
    SendMessage $PurgeDataCheckbox ${WM_SETFONT} $R0 1
  ${EndIf}
FunctionEnd
Function un.PurgeConfirmLeave
  StrCpy $PurgeDataRequested 0
  ${If} $PurgeDataCheckbox != 0
    SendMessage $PurgeDataCheckbox ${BM_GETCHECK} 0 0 $PurgeDataRequested
  ${EndIf}
FunctionEnd
!define MUI_PAGE_CUSTOMFUNCTION_SHOW un.PurgeConfirmShow
!define MUI_PAGE_CUSTOMFUNCTION_LEAVE un.PurgeConfirmLeave
!define MUI_PAGE_CUSTOMFUNCTION_PRE un.SkipIfPassive
!insertmacro MUI_UNPAGE_CONFIRM

; 2. Uninstalling Page
!insertmacro MUI_UNPAGE_INSTFILES

;Languages
; PageReinstall reads the misspelled `choowHowToInstall` as a fallback, and makensis warns
; about a language string that is read but never set, so default it to an empty string for
; every language. This runs before the language files are included, so a custom language
; file that only defines the old spelling overrides the default and the fallback shows its
; text. `0` as the language id means the language inserted right above.
; TODO: remove the `choowHowToInstall` fallback in a future major version
{{#each languages}}
!insertmacro MUI_LANGUAGE "{{this}}"
LangString choowHowToInstall 0 ""
{{/each}}
!insertmacro MUI_RESERVEFILE_LANGDLL
{{#each language_files}}
  !include "{{this}}"
{{/each}}

; Rebranding must not invoke an old uninstaller or create a second registration.
; A legacy record is accepted only when its quoted uninstall/location and exact
; known binary agree. Unknown or malformed registrations fail without writes.
; Abort alone in .onInit or a page callback can be invisible to the user.
; Show an actionable refusal in interactive mode; silent runs use the default.
!macro IPIXLY_REFUSE MESSAGE
  MessageBox MB_OK|MB_ICONSTOP "${MESSAGE}" /SD IDOK
  Abort "${MESSAGE}"
!macroend

; Validate every existing ancestor, including the drive root. Missing components
; are allowed only for a fresh destination; errors other than not-found refuse.
; This is path validation, not a claim of protection against concurrent hostile
; namespace changes. No recursive removal is performed.
!macro IPIXLY_DEFINE_PATH_CHECKS PREFIX
Function ${PREFIX}CheckInstallAncestors
  ; NSIS GetFullPathName requires an existing path. Win32 normalization is
  ; lexical and also supports a fresh directory before it is created.
  StrCpy $R1 "$INSTDIR" 2 1
  ${If} $R1 != ":\"
    !insertmacro IPIXLY_REFUSE "Выберите обычную папку на локальном диске."
  ${EndIf}
  System::Call 'kernel32::GetFullPathNameW(w "$INSTDIR", i ${NSIS_MAX_STRLEN}, w .r0, p 0) i .r1'
  ${If} $1 = 0
  ${OrIf} $1 >= ${NSIS_MAX_STRLEN}
    !insertmacro IPIXLY_REFUSE "Не удалось определить полный путь установки."
  ${EndIf}
  StrCpy $R0 $0
  StrCpy $R1 $R0 2 1
  ${If} $R1 != ":\"
    !insertmacro IPIXLY_REFUSE "Выберите обычную папку на локальном диске."
  ${EndIf}
  StrCpy $R2 $R0 3
  System::Call 'kernel32::GetDriveTypeW(w "$R2") i .r7'
  ${If} $7 != 2
  ${AndIf} $7 != 3
    !insertmacro IPIXLY_REFUSE "Выберите локальный или съёмный диск."
  ${EndIf}
  StrLen $R1 $R0
  ${If} $R1 <= 3
    !insertmacro IPIXLY_REFUSE "Выберите отдельную папку приложения, а не корень диска."
  ${EndIf}
  StrCpy $INSTDIR $R0
  ${Do}
    System::Call 'kernel32::GetFileAttributesW(w "$R0") i .r8 ?e'
    Pop $R2
    ${If} $8 = -1
      ${If} $R2 != 2
      ${AndIf} $R2 != 3
        !insertmacro IPIXLY_REFUSE "Installation folder path could not be verified."
      ${EndIf}
      StrLen $R1 $R0
      ${If} $R1 <= 3
        !insertmacro IPIXLY_REFUSE "Installation drive is unavailable."
      ${EndIf}
    ${Else}
      IntOp $R2 $8 & 0x410
      ${If} $R2 <> 16
        !insertmacro IPIXLY_REFUSE "Папка установки или её родительская папка является ссылкой. Выберите обычную папку."
      ${EndIf}
      StrLen $R1 $R0
      ${If} $R1 = 3
        ${ExitDo}
      ${EndIf}
    ${EndIf}
    ${GetParent} "$R0" $R1
    StrLen $R2 $R1
    ${If} $R2 = 2
      StrCpy $R1 "$R1\"
    ${EndIf}
    ${If} $R1 == ""
    ${OrIf} $R1 == $R0
      !insertmacro IPIXLY_REFUSE "Installation folder ancestry could not be verified."
    ${EndIf}
    StrCpy $R0 $R1
  ${Loop}
FunctionEnd

; Stack: path to an optional ordinary file. Return 0 when missing, 1 when
; present. Any directory, reparse point or inaccessible target is refused.
Function ${PREFIX}CheckOptionalInstallFile
  Pop $R0
  System::Call 'kernel32::GetFileAttributesW(w "$R0") i .r8 ?e'
  Pop $R2
  ${If} $8 = -1
    ${If} $R2 != 2
    ${AndIf} $R2 != 3
      !insertmacro IPIXLY_REFUSE "Installation target could not be verified."
    ${EndIf}
    Push 0
    Return
  ${EndIf}
  IntOp $R2 $8 & 0x414
  ${If} $R2 != 0
    !insertmacro IPIXLY_REFUSE "Installation target is not an ordinary file."
  ${EndIf}
  Push 1
FunctionEnd

Function ${PREFIX}CheckPublicNoticeTargets
  System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR\public-notices") i .r8 ?e'
  Pop $R2
  ${If} $8 = -1
    ${If} $R2 != 2
    ${AndIf} $R2 != 3
      !insertmacro IPIXLY_REFUSE "Папка лицензий недоступна. Файлы не изменены."
    ${EndIf}
    Return
  ${EndIf}
  IntOp $R2 $8 & 0x410
  ${If} $R2 <> 16
    !insertmacro IPIXLY_REFUSE "Папка лицензий является ссылкой или не является обычной папкой."
  ${EndIf}
  Push "$INSTDIR\public-notices\THIRD_PARTY_LICENSES.txt"
  Call ${PREFIX}CheckHeifOptionalInstallFile
  Push "$INSTDIR\public-notices\HEIF_REDISTRIBUTION.txt"
  Call ${PREFIX}CheckHeifOptionalInstallFile
  Push "$INSTDIR\public-notices\HEIF_LEGACY_RECIPE.txt"
  Call ${PREFIX}CheckHeifOptionalInstallFile
FunctionEnd
Function ${PREFIX}CheckDecoderTargets
  System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR\native-decoder") i .r8 ?e'
  Pop $R2
  ${If} $8 = -1
    ${If} $R2 != 2
    ${AndIf} $R2 != 3
      !insertmacro IPIXLY_REFUSE "Native decoder directory could not be verified."
    ${EndIf}
    Return
  ${EndIf}
  IntOp $R2 $8 & 0x410
  ${If} $R2 <> 16
    !insertmacro IPIXLY_REFUSE "Native decoder directory is linked or not an ordinary directory."
  ${EndIf}
  ; Installation rejects unexpected decoder entries; uninstallation preserves them.
  !if "${PREFIX}" == ""
  ; Only these three known distribution targets may exist in this directory.
  ClearErrors
  FindFirst $R3 $R4 "$INSTDIR\native-decoder\*"
  ${If} ${Errors}
    !insertmacro IPIXLY_REFUSE "Native decoder directory contents could not be verified."
  ${EndIf}
  ${Do}
    ${If} $R4 != "."
    ${AndIf} $R4 != ".."
    ${AndIf} $R4 != "libmpv-2.dll"
    ${AndIf} $R4 != "LICENSE.LGPL"
    ${AndIf} $R4 != "NOTICE.txt"
      FindClose $R3
      !insertmacro IPIXLY_REFUSE "В папке декодера есть неизвестные файлы. Файлы не изменены."
    ${EndIf}
    ClearErrors
    FindNext $R3 $R4
    ${If} ${Errors}
      ${ExitDo}
    ${EndIf}
  ${Loop}
  FindClose $R3
  !endif
  Push "$INSTDIR\native-decoder\libmpv-2.dll"
  Call ${PREFIX}CheckOptionalInstallFile
  Pop $R1
  Push "$INSTDIR\native-decoder\LICENSE.LGPL"
  Call ${PREFIX}CheckOptionalInstallFile
  Pop $R1
  Push "$INSTDIR\native-decoder\NOTICE.txt"
  Call ${PREFIX}CheckOptionalInstallFile
  Pop $R1
FunctionEnd
; Local HEIF package targets must be ordinary, singly linked files. The
; public profile never calls these checks and leaves the optional package alone.
Function ${PREFIX}CheckHeifOptionalInstallFile
  Call ${PREFIX}CheckOptionalInstallFile
  Pop $R1
  ${If} $R1 = 0
    Return
  ${EndIf}
  System::Call 'kernel32::CreateFileW(w "$R0", i 0x80, i 7, p 0, i 3, i 0x00200000, p 0) p .r7'
  ${If} $7 = -1
    !insertmacro IPIXLY_REFUSE "HEIF target handle could not be verified."
  ${EndIf}
  System::Alloc 52
  Pop $R5
  ${If} $R5 = 0
    System::Call 'kernel32::CloseHandle(p r7)'
    !insertmacro IPIXLY_REFUSE "HEIF target verification allocation failed."
  ${EndIf}
  System::Call 'kernel32::GetFileInformationByHandle(p r7, p R5) i .r6'
  ${If} $6 = 0
    System::Free $R5
    System::Call 'kernel32::CloseHandle(p r7)'
    !insertmacro IPIXLY_REFUSE "HEIF target identity could not be verified."
  ${EndIf}
  ; BY_HANDLE_FILE_INFORMATION: attrs then 9 DWORDs then nNumberOfLinks.
  System::Call '*$R5(i .r8,i,i,i,i,i,i,i,i,i,i .r6,i,i)'
  System::Free $R5
  System::Call 'kernel32::CloseHandle(p r7)'
  IntOp $R2 $8 & 0x414
  ${If} $R2 != 0
  ${OrIf} $6 != 1
    !insertmacro IPIXLY_REFUSE "HEIF target is linked or not an ordinary file."
  ${EndIf}
FunctionEnd
; A bundled provider has many nested resource targets. Check every existing
; ancestor and ordinary single-link file before update or uninstall. Refuse
; linked or foreign targets; do not follow links or recursively delete.
Function ${PREFIX}CheckProviderResource
  Pop $R9
  System::Call 'kernel32::GetFullPathNameW(w "$R9", i ${NSIS_MAX_STRLEN}, w .r0, p 0) i .r1'
  ${If} $1 = 0
  ${OrIf} $1 >= ${NSIS_MAX_STRLEN}
    !insertmacro IPIXLY_REFUSE "Cloud package target could not be verified."
  ${EndIf}
  StrCpy $R9 $0
  StrLen $R2 "$INSTDIR\"
  StrCpy $R3 $R9 $R2
  ${If} $R3 != "$INSTDIR\"
    !insertmacro IPIXLY_REFUSE "Cloud package target is outside the installation."
  ${EndIf}
  ${GetParent} "$R9" $R3
  ${Do}
    ${If} $R3 == "$INSTDIR"
      ${ExitDo}
    ${EndIf}
    System::Call 'kernel32::GetFileAttributesW(w "$R3") i .r8 ?e'
    Pop $R2
    ${If} $8 = -1
      ${If} $R2 != 2
      ${AndIf} $R2 != 3
        !insertmacro IPIXLY_REFUSE "Cloud package directory could not be verified."
      ${EndIf}
    ${Else}
      IntOp $R2 $8 & 0x410
      ${If} $R2 <> 16
        !insertmacro IPIXLY_REFUSE "Cloud package directory is linked or not ordinary."
      ${EndIf}
    ${EndIf}
    ${GetParent} "$R3" $R4
    ${If} $R4 == ""
    ${OrIf} $R4 == $R3
      !insertmacro IPIXLY_REFUSE "Cloud package ancestry could not be verified."
    ${EndIf}
    StrCpy $R3 $R4
  ${Loop}
  Push "$R9"
  Call ${PREFIX}CheckHeifOptionalInstallFile
FunctionEnd
Function ${PREFIX}CheckHeifTargets
  System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR\native-heif") i .r8 ?e'
  Pop $R2
  ${If} $8 = -1
    ${If} $R2 != 2
    ${AndIf} $R2 != 3
      !insertmacro IPIXLY_REFUSE "HEIF package directory could not be verified."
    ${EndIf}
    Return
  ${EndIf}
  IntOp $R2 $8 & 0x410
  ${If} $R2 <> 16
    !insertmacro IPIXLY_REFUSE "HEIF package directory is linked or not an ordinary directory."
  ${EndIf}
  ClearErrors
  FindFirst $R3 $R4 "$INSTDIR\native-heif\*"
  ${If} ${Errors}
    !insertmacro IPIXLY_REFUSE "HEIF package directory contents could not be verified."
  ${EndIf}
  ${Do}
    ${If} $R4 != "."
    ${AndIf} $R4 != ".."
    ${AndIf} $R4 != "heif.dll"
    ${AndIf} $R4 != "libde265.dll"
    ${AndIf} $R4 != "libheif-1.23.7-COPYING.txt"
    ${AndIf} $R4 != "libde265-1.1.3-COPYING.txt"
    ${AndIf} $R4 != "libheif-1.23.7.tar.gz"
    ${AndIf} $R4 != "libde265-1.1.3.tar.gz"
    ${AndIf} $R4 != "build-heif-decoder.ps1"
    ${AndIf} $R4 != "manifest.json"
    ${AndIf} $R4 != "NATIVE_HEIF_DECODER.md"
      FindClose $R3
      !insertmacro IPIXLY_REFUSE "Unexpected HEIF package file."
    ${EndIf}
    ClearErrors
    FindNext $R3 $R4
    ${If} ${Errors}
      ${ExitDo}
    ${EndIf}
  ${Loop}
  FindClose $R3
  Push "$INSTDIR\native-heif\heif.dll"
  Call ${PREFIX}CheckHeifOptionalInstallFile
  Push "$INSTDIR\native-heif\libde265.dll"
  Call ${PREFIX}CheckHeifOptionalInstallFile
  Push "$INSTDIR\native-heif\libheif-1.23.7-COPYING.txt"
  Call ${PREFIX}CheckHeifOptionalInstallFile
  Push "$INSTDIR\native-heif\libde265-1.1.3-COPYING.txt"
  Call ${PREFIX}CheckHeifOptionalInstallFile
  Push "$INSTDIR\native-heif\libheif-1.23.7.tar.gz"
  Call ${PREFIX}CheckHeifOptionalInstallFile
  Push "$INSTDIR\native-heif\libde265-1.1.3.tar.gz"
  Call ${PREFIX}CheckHeifOptionalInstallFile
  Push "$INSTDIR\native-heif\build-heif-decoder.ps1"
  Call ${PREFIX}CheckHeifOptionalInstallFile
  Push "$INSTDIR\native-heif\manifest.json"
  Call ${PREFIX}CheckHeifOptionalInstallFile
  Push "$INSTDIR\native-heif\NATIVE_HEIF_DECODER.md"
  Call ${PREFIX}CheckHeifOptionalInstallFile
FunctionEnd
!macroend

!insertmacro IPIXLY_DEFINE_PATH_CHECKS ""
!insertmacro IPIXLY_DEFINE_PATH_CHECKS "un."
{{#each resources}}
  !if "{{this.[1]}}" == "native-heif\heif.dll"
    !define IPIXLY_HAS_HEIF_PAYLOAD
  !endif
  !if "{{this.[1]}}" == "native-heif/heif.dll"
    !define IPIXLY_HAS_HEIF_PAYLOAD
  !endif
{{/each}}
!ifdef IPIXLY_HAS_HEIF_PAYLOAD

Function IPixlyHeifPublicExactFile
  Pop $R1
  Pop $R0
  StrCpy $R2 0
  StrCpy $R5 0
  StrCpy $R6 0
  StrCpy $7 -1
  StrCpy $8 -1
  ; Read-only, share-read, OPEN_EXISTING, OPEN_REPARSE_POINT.
  System::Call 'kernel32::CreateFileW(w "$R0", i 0x80000000, i 1, p 0, i 3, i 0x00200000, p 0) p .r7'
  StrCmp $7 -1 heif_exact_done
  System::Call 'kernel32::CreateFileW(w "$R1", i 0x80000000, i 1, p 0, i 3, i 0x00200000, p 0) p .r8'
  StrCmp $8 -1 heif_exact_done
  ; Validate exact ordinary files and single link count using held handles.
  System::Alloc 52
  Pop $R4
  StrCmp $R4 0 heif_exact_done
  System::Call 'kernel32::GetFileInformationByHandle(p r7, p R4) i .r3'
  StrCmp $3 0 heif_exact_info_fail
  System::Call '*$R4(i .r3,i,i,i,i,i,i,i,i .r4,i .r5,i .r6,i,i)'
  IntOp $3 $3 & 0x410
  StrCmp $3 0 +2
    Goto heif_exact_info_fail
  StrCmp $6 1 +2
    Goto heif_exact_info_fail
  StrCmp $4 0 +2
    Goto heif_exact_info_fail
  ; Current exact files are <=16MiB. Zero/oversized reject.
  IntCmpU $5 16777216 heif_exact_size_ok heif_exact_size_ok heif_exact_info_fail
heif_exact_size_ok:
  StrCmp $5 0 heif_exact_info_fail
  StrCpy $R3 $5
  System::Call 'kernel32::GetFileInformationByHandle(p r8, p R4) i .r3'
  StrCmp $3 0 heif_exact_info_fail
  System::Call '*$R4(i .r3,i,i,i,i,i,i,i,i .r4,i .r5,i .r6,i,i)'
  IntOp $3 $3 & 0x410
  StrCmp $3 0 +2
    Goto heif_exact_info_fail
  StrCmp $6 1 +2
    Goto heif_exact_info_fail
  StrCmp $4 0 +2
    Goto heif_exact_info_fail
  StrCmp $5 $R3 +2
    Goto heif_exact_info_fail
  System::Free $R4
  System::Alloc 65536
  Pop $R5
  System::Alloc 65536
  Pop $R6
  StrCmp $R5 0 heif_exact_done
  StrCmp $R6 0 heif_exact_done
  StrCpy $R7 0
heif_exact_read:
  System::Call 'kernel32::ReadFile(p r7,p R5,i 65536,*i .r0,p 0)i .r3'
  StrCmp $3 0 heif_exact_done
  System::Call 'kernel32::ReadFile(p r8,p R6,i 65536,*i .r1,p 0)i .r3'
  StrCmp $3 0 heif_exact_done
  StrCmp $0 $1 +2
    Goto heif_exact_done
  StrCmp $0 0 heif_exact_eof
  IntOp $R7 $R7 + $0
  IntCmpU $R7 $R3 heif_exact_compare heif_exact_compare heif_exact_done
heif_exact_compare:
  System::Call 'ntdll::RtlCompareMemory(p R5,p R6,p r0)p .r3'
  StrCmp $3 $0 heif_exact_read heif_exact_done
heif_exact_eof:
  StrCmp $R7 $R3 +2
    Goto heif_exact_done
  StrCpy $R2 1
  Goto heif_exact_done
heif_exact_info_fail:
  System::Free $R4
heif_exact_done:
  StrCmp $R5 0 +2
    System::Free $R5
  StrCmp $R6 0 +2
    System::Free $R6
  StrCmp $7 -1 +2
    System::Call 'kernel32::CloseHandle(p r7)'
  StrCmp $8 -1 +2
    System::Call 'kernel32::CloseHandle(p r8)'
  Push $R2
FunctionEnd
Function CheckPublicHeifExact
  Call CheckHeifTargets
  System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR\native-heif") i .r8 ?e'
  Pop $R2
  ${If} $8 = -1
    Return
  ${EndIf}
  InitPluginsDir
  SetOutPath "$PLUGINSDIR\ipixly-heif-exact"
  SetOverwrite on
  ClearErrors
  {{#each resources}}
    !if "{{this.[1]}}" == "native-heif\heif.dll"
      File /a "/oname=heif.dll" "{{no-escape @key}}"
    !endif
    !if "{{this.[1]}}" == "native-heif/heif.dll"
      File /a "/oname=heif.dll" "{{no-escape @key}}"
    !endif
    !if "{{this.[1]}}" == "native-heif\libde265.dll"
      File /a "/oname=libde265.dll" "{{no-escape @key}}"
    !endif
    !if "{{this.[1]}}" == "native-heif/libde265.dll"
      File /a "/oname=libde265.dll" "{{no-escape @key}}"
    !endif
    !if "{{this.[1]}}" == "native-heif\libheif-1.23.7-COPYING.txt"
      File /a "/oname=libheif-1.23.7-COPYING.txt" "{{no-escape @key}}"
    !endif
    !if "{{this.[1]}}" == "native-heif/libheif-1.23.7-COPYING.txt"
      File /a "/oname=libheif-1.23.7-COPYING.txt" "{{no-escape @key}}"
    !endif
    !if "{{this.[1]}}" == "native-heif\libde265-1.1.3-COPYING.txt"
      File /a "/oname=libde265-1.1.3-COPYING.txt" "{{no-escape @key}}"
    !endif
    !if "{{this.[1]}}" == "native-heif/libde265-1.1.3-COPYING.txt"
      File /a "/oname=libde265-1.1.3-COPYING.txt" "{{no-escape @key}}"
    !endif
    !if "{{this.[1]}}" == "native-heif\libheif-1.23.7.tar.gz"
      File /a "/oname=libheif-1.23.7.tar.gz" "{{no-escape @key}}"
    !endif
    !if "{{this.[1]}}" == "native-heif/libheif-1.23.7.tar.gz"
      File /a "/oname=libheif-1.23.7.tar.gz" "{{no-escape @key}}"
    !endif
    !if "{{this.[1]}}" == "native-heif\libde265-1.1.3.tar.gz"
      File /a "/oname=libde265-1.1.3.tar.gz" "{{no-escape @key}}"
    !endif
    !if "{{this.[1]}}" == "native-heif/libde265-1.1.3.tar.gz"
      File /a "/oname=libde265-1.1.3.tar.gz" "{{no-escape @key}}"
    !endif
    !if "{{this.[1]}}" == "native-heif\build-heif-decoder.ps1"
      File /a "/oname=build-heif-decoder.ps1" "{{no-escape @key}}"
    !endif
    !if "{{this.[1]}}" == "native-heif/build-heif-decoder.ps1"
      File /a "/oname=build-heif-decoder.ps1" "{{no-escape @key}}"
    !endif
    !if "{{this.[1]}}" == "native-heif\manifest.json"
      File /a "/oname=manifest.json" "{{no-escape @key}}"
    !endif
    !if "{{this.[1]}}" == "native-heif/manifest.json"
      File /a "/oname=manifest.json" "{{no-escape @key}}"
    !endif
    !if "{{this.[1]}}" == "public-notices\HEIF_LEGACY_RECIPE.txt"
      File /a "/oname=legacy-recipe.bin" "{{no-escape @key}}"
    !endif
    !if "{{this.[1]}}" == "public-notices/HEIF_LEGACY_RECIPE.txt"
      File /a "/oname=legacy-recipe.bin" "{{no-escape @key}}"
    !endif
    !if "{{this.[1]}}" == "native-heif\NATIVE_HEIF_DECODER.md"
      File /a "/oname=NATIVE_HEIF_DECODER.md" "{{no-escape @key}}"
    !endif
    !if "{{this.[1]}}" == "native-heif/NATIVE_HEIF_DECODER.md"
      File /a "/oname=NATIVE_HEIF_DECODER.md" "{{no-escape @key}}"
    !endif
  {{/each}}
  ${If} ${Errors}
    !insertmacro IPIXLY_REFUSE "Could not stage reviewed HEIF files for update verification."
  ${EndIf}
  Push "$INSTDIR\native-heif\heif.dll"
  Push "$PLUGINSDIR\ipixly-heif-exact\heif.dll"
  Call IPixlyHeifPublicExactFile
  Pop $R0
  ${If} $R0 != 1
    !insertmacro IPIXLY_REFUSE "Existing HEIF resources differ from this release. Preserve your customized library; use a matching personal rebuild or a separate clean installation."
  ${EndIf}
  Push "$INSTDIR\native-heif\libde265.dll"
  Push "$PLUGINSDIR\ipixly-heif-exact\libde265.dll"
  Call IPixlyHeifPublicExactFile
  Pop $R0
  ${If} $R0 != 1
    !insertmacro IPIXLY_REFUSE "Existing HEIF resources differ from this release. Preserve your customized library; use a matching personal rebuild or a separate clean installation."
  ${EndIf}
  Push "$INSTDIR\native-heif\libheif-1.23.7-COPYING.txt"
  Push "$PLUGINSDIR\ipixly-heif-exact\libheif-1.23.7-COPYING.txt"
  Call IPixlyHeifPublicExactFile
  Pop $R0
  ${If} $R0 != 1
    !insertmacro IPIXLY_REFUSE "Existing HEIF resources differ from this release. Preserve your customized library; use a matching personal rebuild or a separate clean installation."
  ${EndIf}
  Push "$INSTDIR\native-heif\libde265-1.1.3-COPYING.txt"
  Push "$PLUGINSDIR\ipixly-heif-exact\libde265-1.1.3-COPYING.txt"
  Call IPixlyHeifPublicExactFile
  Pop $R0
  ${If} $R0 != 1
    !insertmacro IPIXLY_REFUSE "Existing HEIF resources differ from this release. Preserve your customized library; use a matching personal rebuild or a separate clean installation."
  ${EndIf}
  Push "$INSTDIR\native-heif\libheif-1.23.7.tar.gz"
  Push "$PLUGINSDIR\ipixly-heif-exact\libheif-1.23.7.tar.gz"
  Call IPixlyHeifPublicExactFile
  Pop $R0
  ${If} $R0 != 1
    !insertmacro IPIXLY_REFUSE "Existing HEIF resources differ from this release. Preserve your customized library; use a matching personal rebuild or a separate clean installation."
  ${EndIf}
  Push "$INSTDIR\native-heif\libde265-1.1.3.tar.gz"
  Push "$PLUGINSDIR\ipixly-heif-exact\libde265-1.1.3.tar.gz"
  Call IPixlyHeifPublicExactFile
  Pop $R0
  ${If} $R0 != 1
    !insertmacro IPIXLY_REFUSE "Existing HEIF resources differ from this release. Preserve your customized library; use a matching personal rebuild or a separate clean installation."
  ${EndIf}
  Push "$INSTDIR\native-heif\build-heif-decoder.ps1"
  Push "$PLUGINSDIR\ipixly-heif-exact\build-heif-decoder.ps1"
  Call IPixlyHeifPublicExactFile
  Pop $R0
  ${If} $R0 != 1
    ; Only the exact obsolete private-release recipe can be replaced.
    ; Existing user modifications still refuse the entire update.
    Push "$INSTDIR\native-heif\build-heif-decoder.ps1"
    Push "$PLUGINSDIR\ipixly-heif-exact\legacy-recipe.bin"
    Call IPixlyHeifPublicExactFile
    Pop $R0
    ${If} $R0 != 1
      !insertmacro IPIXLY_REFUSE "Existing HEIF recipe differs from the reviewed release. Preserve your customized files."
    ${EndIf}
  ${EndIf}
  Push "$INSTDIR\native-heif\manifest.json"
  Push "$PLUGINSDIR\ipixly-heif-exact\manifest.json"
  Call IPixlyHeifPublicExactFile
  Pop $R0
  ${If} $R0 != 1
    !insertmacro IPIXLY_REFUSE "Existing HEIF resources differ from this release. Preserve your customized library; use a matching personal rebuild or a separate clean installation."
  ${EndIf}
  Push "$INSTDIR\native-heif\NATIVE_HEIF_DECODER.md"
  Push "$PLUGINSDIR\ipixly-heif-exact\NATIVE_HEIF_DECODER.md"
  Call IPixlyHeifPublicExactFile
  Pop $R0
  ${If} $R0 != 1
    !insertmacro IPIXLY_REFUSE "Existing HEIF resources differ from this release. Preserve your customized library; use a matching personal rebuild or a separate clean installation."
  ${EndIf}
FunctionEnd
!endif


Function CheckFreshInstallFolder
  System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR") i .r8 ?e'
  Pop $R2
  ${If} $8 = -1
    ${If} $R2 != 2
    ${AndIf} $R2 != 3
      !insertmacro IPIXLY_REFUSE "New installation folder could not be verified."
    ${EndIf}
    Return
  ${EndIf}
  ClearErrors
  FindFirst $R3 $R4 "$INSTDIR\*"
  ${If} ${Errors}
    !insertmacro IPIXLY_REFUSE "Выберите новую или пустую папку установки."
  ${EndIf}
  ${Do}
    ${If} $R4 != "."
    ${AndIf} $R4 != ".."
      FindClose $R3
      !insertmacro IPIXLY_REFUSE "Выберите новую или пустую папку установки. Существующие файлы сохранены."
    ${EndIf}
    ClearErrors
    FindNext $R3 $R4
    ${If} ${Errors}
      ${ExitDo}
    ${EndIf}
  ${Loop}
  FindClose $R3
FunctionEnd
; Probe key existence, not just value strings. Partial/empty registrations
; and denied reads are never mistaken for a fresh installation.
!macro IPIXLY_KEY_EXISTS ROOT KEY VIEW OUT
  System::Call 'advapi32::RegOpenKeyExW(p ${ROOT}, w "${KEY}", i 0, i ${VIEW}, *p .r8) i .r7'
  ${If} $7 = 0
    System::Call 'advapi32::RegCloseKey(p r8)'
    StrCpy ${OUT} 1
  ${ElseIf} $7 = 2
    StrCpy ${OUT} 0
  ${Else}
    !insertmacro IPIXLY_REFUSE "Не удалось безопасно проверить регистрацию установки."
  ${EndIf}
!macroend

!macro IPIXLY_DEFINE_REGISTRY_SELECT PREFIX
Function ${PREFIX}SelectRegistryIdentity
  ; x64 currentUser installation has exact 64-bit registry view.
  SetRegView 64
  !insertmacro IPIXLY_KEY_EXISTS 0x80000002 "${LEGACYUNINSTKEY}" 0x20119 $6
  !insertmacro IPIXLY_KEY_EXISTS 0x80000002 "${UNINSTKEY}" 0x20119 $5
  ${If} $6 = 1
  ${OrIf} $5 = 1
    !insertmacro IPIXLY_REFUSE "Обнаружена общесистемная установка. Данные не изменены."
  ${EndIf}
  !insertmacro IPIXLY_KEY_EXISTS 0x80000002 "${LEGACYUNINSTKEY}" 0x20219 $6
  !insertmacro IPIXLY_KEY_EXISTS 0x80000002 "${UNINSTKEY}" 0x20219 $5
  ${If} $6 = 1
  ${OrIf} $5 = 1
    !insertmacro IPIXLY_REFUSE "Обнаружена общесистемная установка. Данные не изменены."
  ${EndIf}
  !insertmacro IPIXLY_KEY_EXISTS 0x80000001 "${LEGACYUNINSTKEY}" 0x20119 $6
  !insertmacro IPIXLY_KEY_EXISTS 0x80000001 "${UNINSTKEY}" 0x20119 $5
  ${If} $6 = 1
  ${AndIf} $5 = 1
    !insertmacro IPIXLY_REFUSE "Найдены две регистрации iPixly. Данные не изменены."
  ${EndIf}
  StrCpy $4 "${UNINSTKEY}"
  StrCpy $3 "${MANUPRODUCTKEY}"
  ${If} $6 = 1
    StrCpy $4 "${LEGACYUNINSTKEY}"
    StrCpy $3 "${LEGACYMANUPRODUCTKEY}"
  ${EndIf}
  ; Freeze selected path for the complete installer/uninstaller process.
  ${If} $SelectedUninstKey != ""
  ${AndIf} $SelectedUninstKey != $4
    !insertmacro IPIXLY_REFUSE "Регистрация изменилась. Данные не изменены."
  ${EndIf}
  StrCpy $SelectedUninstKey $4
  StrCpy $SelectedManuKey $3
FunctionEnd
!macroend
!insertmacro IPIXLY_DEFINE_REGISTRY_SELECT ""
!insertmacro IPIXLY_DEFINE_REGISTRY_SELECT "un."

Function ValidateRegisteredDestination
  Call CheckInstallAncestors
  Call SelectRegistryIdentity
  StrCpy $LegacyInstallDir ""
  ReadRegStr $0 SHCTX "$SelectedUninstKey" "UninstallString"
  ReadRegStr $1 SHCTX "$SelectedUninstKey" "InstallLocation"
  ReadRegStr $2 SHCTX "$SelectedUninstKey" "MainBinaryName"
  ReadRegStr $3 SHCTX "$SelectedUninstKey" "DisplayName"
  StrCpy $ExpectedUninstaller $0
  StrCpy $ExpectedInstallLocation $1
  StrCpy $ExpectedMain $2
  StrCpy $ExpectedDisplay $3
  !insertmacro IPIXLY_KEY_EXISTS 0x80000001 "$SelectedUninstKey" 0x20119 $ExpectedRegistrationPresent
  ${If} "$0$1$2$3" == ""
    !insertmacro IPIXLY_KEY_EXISTS 0x80000001 "$SelectedUninstKey" 0x20119 $6
    ${If} $6 = 1
      !insertmacro IPIXLY_REFUSE "Неполная регистрация установки. Данные не изменены."
    ${EndIf}
    ${If} $ExistingOnly = 1
      SetErrorLevel 81
      !insertmacro IPIXLY_REFUSE "The verified installation is no longer registered. No files were written."
    ${EndIf}
    Call CheckFreshInstallFolder
    ClearErrors
    Return
  ${EndIf}
  ${If} $3 != "iFoto"
  ${AndIf} $3 != "iPixly"
    !insertmacro IPIXLY_REFUSE "Unknown existing installation. No changes were made."
  ${EndIf}
  ${If} $2 != "iphoto.exe"
  ${AndIf} $2 != "ifoto-app.exe"
  ${AndIf} $2 != "ipixly.exe"
    !insertmacro IPIXLY_REFUSE "Unknown previous application file. No changes were made."
  ${EndIf}
  StrCpy $LegacyInstallDir $1 -1 1
  ${If} $LegacyInstallDir == ""
    !insertmacro IPIXLY_REFUSE "Previous installation path is missing. No changes were made."
  ${EndIf}
  ${If} $1 != '$\"$LegacyInstallDir$\"'
  ${OrIf} $0 != '$\"$LegacyInstallDir\uninstall.exe$\"'
    !insertmacro IPIXLY_REFUSE "Previous installation record is inconsistent. No changes were made."
  ${EndIf}
  GetFullPathName $4 "$LegacyInstallDir"
  GetFullPathName $5 "$INSTDIR"
  ${If} $4 == ""
  ${OrIf} $4 != $LegacyInstallDir
  ${OrIf} $4 != $5
    !insertmacro IPIXLY_REFUSE "Обновление возможно только в прежнюю папку установки. Файлы не изменены."
  ${EndIf}
  ${IfNot} ${FileExists} "$LegacyInstallDir\$2"
    !insertmacro IPIXLY_REFUSE "Previous registered executable is missing. No files were replaced."
  ${EndIf}
  ${IfNot} ${FileExists} "$LegacyInstallDir\uninstall.exe"
    !insertmacro IPIXLY_REFUSE "Previous registered uninstaller is missing. No files were replaced."
  ${EndIf}
  ; Refuse linked installation roots or registered executable/uninstaller files.
  System::Call 'kernel32::GetFileAttributesW(w "$LegacyInstallDir") i .r6'
  IntOp $7 $6 & 0x400
  ${If} $6 = -1
  ${OrIf} $7 != 0
    !insertmacro IPIXLY_REFUSE "Previous installation directory is not an ordinary directory."
  ${EndIf}
  System::Call 'kernel32::GetFileAttributesW(w "$LegacyInstallDir\$2") i .r6'
  IntOp $7 $6 & 0x414
  ${If} $6 = -1
  ${OrIf} $7 != 0
    !insertmacro IPIXLY_REFUSE "Previous registered executable is not an ordinary file."
  ${EndIf}
  System::Call 'kernel32::GetFileAttributesW(w "$LegacyInstallDir\uninstall.exe") i .r6'
  IntOp $7 $6 & 0x414
  ${If} $6 = -1
  ${OrIf} $7 != 0
    !insertmacro IPIXLY_REFUSE "Previous registered uninstaller is not an ordinary file."
  ${EndIf}
  StrCpy $INSTDIR $4
  StrCpy $LegacyInstallDir $4
  ${If} $2 != "ipixly.exe"
    Push "$INSTDIR\ipixly.exe"
    Call CheckOptionalInstallFile
    Pop $R1
    ${If} $R1 != 0
      !insertmacro IPIXLY_REFUSE "В папке уже есть ipixly.exe. Файлы не изменены."
    ${EndIf}
  ${EndIf}
  Call CheckPublicNoticeTargets
  ; The public installer ships only notices. A separately downloaded decoder
  ; and any neighbouring user files are not installation targets and must not
  ; block or be modified by a public update. Defensive validation remains for
  ; an explicit future decoder-bearing build profile.
  {{#each resources}}
    !if "{{this.[1]}}" == "native-decoder\libmpv-2.dll"
      Call CheckDecoderTargets
    !endif
    !if "{{this.[1]}}" == "native-heif\heif.dll"
      Call CheckHeifTargets
    !endif
    !if "{{this.[1]}}" == "native-heif/heif.dll"
      Call CheckHeifTargets
    !endif
    StrCpy $R0 "{{this.[1]}}" 32
    ${If} $R0 == "cloud-provider-v4-session-local\"
    ${OrIf} $R0 == "cloud-provider-v4-session-local/"
      Push "$INSTDIR\\{{this.[1]}}"
      Call CheckProviderResource
    ${EndIf}
  {{/each}}
  ; Prevent PageLeaveReinstall from executing the old uninstall command.
  StrCpy $UpdateMode 1
  ClearErrors
FunctionEnd

Function PageInPlaceOnly
  ; No destructive maintenance choices in an in-place rebrand.
  Abort
FunctionEnd

; Migrate only known shortcut filenames whose exact target is the old
; registered binary. Never overwrite an unrelated destination shortcut.
!macro MigrateLegacyShortcut OLD NEW
  ${If} $OldMainBinaryName == "iphoto.exe"
  ${OrIf} $OldMainBinaryName == "ifoto-app.exe"
    !insertmacro IsShortcutTarget "${OLD}" "$INSTDIR\$OldMainBinaryName"
    Pop $ShortcutTargetMatches
    ${If} $ShortcutTargetMatches = 1
      !insertmacro SetShortcutTarget "${OLD}" "$INSTDIR\${MAINBINARYNAME}.exe"
      !insertmacro SetLnkAppUserModelId "${OLD}"
      !insertmacro IsShortcutTarget "${OLD}" "$INSTDIR\${MAINBINARYNAME}.exe"
      Pop $ShortcutTargetMatches
      ${If} $ShortcutTargetMatches = 1
        ${IfNot} ${FileExists} "${NEW}"
          ClearErrors
          Rename "${OLD}" "${NEW}"
          ; On a locked or colliding shortcut, keep the working old link.
          ClearErrors
        ${EndIf}
      ${EndIf}
    ${EndIf}
  ${EndIf}
!macroend
Function .onInit
  ${GetParameters} $InstallerArgs
  ${GetOptions} $InstallerArgs "/IPIXLYEXISTING" $ExistingOnly
  ${IfNot} ${Errors}
    StrCpy $ExistingOnly 1
  ${EndIf}
  ClearErrors
  ${GetOptions} $InstallerArgs "/P" $PassiveMode
  ${IfNot} ${Errors}
    StrCpy $PassiveMode 1
  ${EndIf}

  ${GetOptions} $InstallerArgs "/NS" $NoShortcutMode
  ${IfNot} ${Errors}
    StrCpy $NoShortcutMode 1
  ${EndIf}

  ${GetOptions} $InstallerArgs "/UPDATE" $UpdateMode
  ${IfNot} ${Errors}
    StrCpy $UpdateMode 1
  ${EndIf}

  !insertmacro SetContext
  Call SelectRegistryIdentity

  !if "${DISPLAYLANGUAGESELECTOR}" == "true"
    !insertmacro MUI_LANGDLL_DISPLAY
  !endif

  ${If} $INSTDIR != "${PLACEHOLDER_INSTALL_DIR}"
    ; Remember the install dir passed with `/D=`,
    ; `MULTIUSER_INIT` overwrites $INSTDIR when install mode is `both`
    StrCpy $CmdLineInstallDir $INSTDIR
  ${Else}
    ; Set default install location
    !if "${INSTALLMODE}" == "perMachine"
      ${If} ${RunningX64}
        !if "${ARCH}" == "x64"
          StrCpy $INSTDIR "$PROGRAMFILES64\${PRODUCTNAME}"
        !else if "${ARCH}" == "arm64"
          StrCpy $INSTDIR "$PROGRAMFILES64\${PRODUCTNAME}"
        !else
          StrCpy $INSTDIR "$PROGRAMFILES32\${PRODUCTNAME}"
        !endif
      ${Else}
        StrCpy $INSTDIR "$PROGRAMFILES\${PRODUCTNAME}"
      ${EndIf}
    !else if "${INSTALLMODE}" == "currentUser"
      StrCpy $INSTDIR "$LOCALAPPDATA\${PRODUCTNAME}"
    !endif

    Call RestorePreviousInstallLocation
  ${EndIf}


  !if "${INSTALLMODE}" == "both"
    !insertmacro MULTIUSER_INIT
  !endif

  ; Display the installer before checking user-selected paths. An unregistered
  ; old folder or invalid default must let the interactive user choose another
  ; location. The directory page and install section both validate before writes.
  ReadRegStr $R0 SHCTX "$SelectedUninstKey" "UninstallString"
  ${If} $R0 != ""
    StrCpy $UpdateMode 1
  ${EndIf}
  ClearErrors
  ; Abort downgrades if they are disabled, in the modes that skip the reinstall page choice:
  ; silent, passive and update
  !if "${ALLOWDOWNGRADES}" == "false"
  ${If} ${Silent}
  ${OrIf} $PassiveMode = 1
  ${OrIf} $UpdateMode = 1
    ; Compare with the same installation the reinstall page would: a WiX one first
    Call FindWixInstall
    ${If} $WixSearchResult != ""
      ReadRegStr $ExistingVersion HKLM "$WixSearchResult" "DisplayVersion"
    ${Else}
      ReadRegStr $ExistingVersion SHCTX "$SelectedUninstKey" "DisplayVersion"
    ${EndIf}
    nsis_tauri_utils::SemverCompare "${VERSION}" $ExistingVersion
    Pop $VersionCompareResult
    ; If downgrading
    ${If} $VersionCompareResult = -1
      ${If} ${Silent}
        !insertmacro WriteErrorToConsole "$(silentDowngrades)"
      ${Else}
        MessageBox MB_ICONSTOP "$(silentDowngrades)"
      ${EndIf}
      Abort
    ${EndIf}
  ${EndIf}
  !endif
FunctionEnd

; Sections run in the order they are declared,
; so this has to stay above `Section Install`
!include "webview2.nsh"

; Size of the installation in KB and the amount of files and directories
; it contains, only the size is used but `${GetSize}` needs all three
Var InstalledSize
Var InstalledFileCount
Var InstalledDirCount

Section Install
  ; Recheck path and registry immediately before any filesystem write.
  Call ValidateRegisteredDestination
  !ifmacrodef NSIS_HOOK_PREINSTALL
    !insertmacro NSIS_HOOK_PREINSTALL
  !endif

  ; The preinstall hook refuses running executables without terminating them.
  Call ValidateRegisteredDestination
!ifdef IPIXLY_HAS_HEIF_PAYLOAD
  Call CheckPublicHeifExact
!endif
  SetOutPath $INSTDIR

  ; Copy main executable
  ClearErrors
  File "${MAINBINARYSRCPATH}"
  ${If} ${Errors}
    !insertmacro IPIXLY_REFUSE "New executable could not be written. Previous application and data retained."
  ${EndIf}

  ; Copy resources
  ClearErrors
  {{#each resources_dirs}}
    CreateDirectory "$INSTDIR\\{{this}}"
  {{/each}}
  {{#each resources}}
    ; Preserve independently rebuilt LGPL libraries and their source files.
    ; The application's exact decoder pin refuses incompatible existing bytes.
    StrCpy $R0 "{{this.[1]}}" 12
    ${If} $R0 == "native-heif\"
    ${OrIf} $R0 == "native-heif/"
      SetOverwrite off
    ${Else}
      SetOverwrite on
    ${EndIf}
    ; Replace only the reviewed recipe after the exact preflight accepted it.
    !if "{{this.[1]}}" == "native-heif\build-heif-decoder.ps1"
      SetOverwrite on
    !endif
    !if "{{this.[1]}}" == "native-heif/build-heif-decoder.ps1"
      SetOverwrite on
    !endif
    File /a "/oname={{this.[1]}}" "{{no-escape @key}}"
    SetOverwrite on
  {{/each}}

  ; Copy external binaries
  {{#each binaries}}
    File /a "/oname={{this}}" "{{no-escape @key}}"
  {{/each}}

  ${If} ${Errors}
    !insertmacro IPIXLY_REFUSE "Application resources could not be written. Previous application and data retained."
  ${EndIf}

  ; Create file associations
  {{#each file_associations as |association| ~}}
    {{#each association.ext as |ext| ~}}
      {{#with (association-description association.description ext) as |description| ~}}
         !insertmacro APP_ASSOCIATE "{{ext}}" "{{or association.name ext}}" "{{description}}" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\",0" "Open with ${PRODUCTNAME}" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\" $\"%1$\""
      {{/with}}
    {{/each}}
  {{/each}}

  ; Register deep links
  {{#each deep_link_protocols as |protocol| ~}}
    WriteRegStr SHCTX "Software\Classes\\{{protocol}}" "URL Protocol" ""
    WriteRegStr SHCTX "Software\Classes\\{{protocol}}" "" "URL:${BUNDLEID} protocol"
    WriteRegStr SHCTX "Software\Classes\\{{protocol}}\DefaultIcon" "" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\",0"
    WriteRegStr SHCTX "Software\Classes\\{{protocol}}\shell\open\command" "" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\" $\"%1$\""
  {{/each}}

  ; Recheck the exact selected record after writing application resources,
  ; before replacing the uninstaller or writing any registry value.
  Call SelectRegistryIdentity
  !insertmacro IPIXLY_KEY_EXISTS 0x80000001 "$SelectedUninstKey" 0x20119 $6
  ReadRegStr $0 SHCTX "$SelectedUninstKey" "UninstallString"
  ReadRegStr $1 SHCTX "$SelectedUninstKey" "InstallLocation"
  ReadRegStr $2 SHCTX "$SelectedUninstKey" "MainBinaryName"
  ReadRegStr $3 SHCTX "$SelectedUninstKey" "DisplayName"
  ${If} $6 != $ExpectedRegistrationPresent
  ${OrIf} $0 != $ExpectedUninstaller
  ${OrIf} $1 != $ExpectedInstallLocation
  ${OrIf} $2 != $ExpectedMain
  ${OrIf} $3 != $ExpectedDisplay
    !insertmacro IPIXLY_REFUSE "Регистрация изменилась во время установки. Запись не заменена."
  ${EndIf}

  ; Create uninstaller
  ClearErrors
  WriteUninstaller "$INSTDIR\uninstall.exe"
  ${If} ${Errors}
    !insertmacro IPIXLY_REFUSE "Uninstaller could not be written. Previous application and data retained."
  ${EndIf}

  ; Refuse a changed identity before registration. Never create an alias.
  Call SelectRegistryIdentity
  ; Never replace an unrelated manufacturer value; orphaned metadata is not
  ; evidence of authority over a different directory.
  ReadRegStr $R0 SHCTX "$SelectedManuKey" ""
  ${If} $R0 == ""
  ${OrIf} $R0 == $INSTDIR
    WriteRegStr SHCTX "$SelectedManuKey" "" $INSTDIR
  ${EndIf}

  !if "${INSTALLMODE}" == "both"
    ; Save install mode to be selected by default for the next installation such as updating
    ; or when uninstalling
    WriteRegStr SHCTX "$SelectedUninstKey" $MultiUser.InstallMode 1
  !endif

  ; Capture the previous known main name before updating the registry.
  ReadRegStr $OldMainBinaryName SHCTX "$SelectedUninstKey" "MainBinaryName"

  ; Save current MAINBINARYNAME for future updates
  WriteRegStr SHCTX "$SelectedUninstKey" "MainBinaryName" "${MAINBINARYNAME}.exe"

  ; Registry information for add/remove programs
  WriteRegStr SHCTX "$SelectedUninstKey" "DisplayName" "${PRODUCTNAME}"
  WriteRegStr SHCTX "$SelectedUninstKey" "DisplayIcon" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\""
  WriteRegStr SHCTX "$SelectedUninstKey" "DisplayVersion" "${VERSION}"
  WriteRegStr SHCTX "$SelectedUninstKey" "Publisher" "${MANUFACTURER}"
  WriteRegStr SHCTX "$SelectedUninstKey" "InstallLocation" "$\"$INSTDIR$\""
  WriteRegStr SHCTX "$SelectedUninstKey" "UninstallString" "$\"$INSTDIR\uninstall.exe$\""
  WriteRegDWORD SHCTX "$SelectedUninstKey" "NoModify" "1"
  WriteRegDWORD SHCTX "$SelectedUninstKey" "NoRepair" "1"

  ${GetSize} "$INSTDIR" "/M=uninstall.exe /S=0K /G=0" $InstalledSize $InstalledFileCount $InstalledDirCount
  IntOp $InstalledSize $InstalledSize + ${ESTIMATEDSIZE}
  IntFmt $InstalledSize "0x%08X" $InstalledSize
  WriteRegDWORD SHCTX "$SelectedUninstKey" "EstimatedSize" "$InstalledSize"

  !if "${HOMEPAGE}" != ""
    WriteRegStr SHCTX "$SelectedUninstKey" "URLInfoAbout" "${HOMEPAGE}"
    WriteRegStr SHCTX "$SelectedUninstKey" "URLUpdateInfo" "${HOMEPAGE}"
    WriteRegStr SHCTX "$SelectedUninstKey" "HelpLink" "${HOMEPAGE}"
  !endif

  ; Verify mandatory registry values before deleting the old main.
  ReadRegStr $R0 SHCTX "$SelectedUninstKey" "MainBinaryName"
  ReadRegStr $R1 SHCTX "$SelectedUninstKey" "InstallLocation"
  ReadRegStr $R2 SHCTX "$SelectedUninstKey" "UninstallString"
  ${If} $R0 != "${MAINBINARYNAME}.exe"
  ${OrIf} $R1 != '$\"$INSTDIR$\"'
  ${OrIf} $R2 != '$\"$INSTDIR\uninstall.exe$\"'
    !insertmacro IPIXLY_REFUSE "Registration could not be verified. Previous executable retained."
  ${EndIf}

  ; New binary, resource files and registration exist before deleting old main.
  ; Locked older executable stays intact; do not make a successful update
  ; destructive or unrecoverable merely because old-name cleanup failed.
  ${If} $OldMainBinaryName == "iphoto.exe"
  ${OrIf} $OldMainBinaryName == "ifoto-app.exe"
    ClearErrors
    Delete "$INSTDIR\$OldMainBinaryName"
    ${If} ${Errors}
      DetailPrint "Old executable retained; close it and remove only after verifying iPixly."
      ClearErrors
    ${EndIf}
  ${EndIf}

  ; Update exact legacy links before regular new-install shortcuts.
  !insertmacro MigrateLegacyShortcut "$SMPROGRAMS\iFoto.lnk" "$SMPROGRAMS\iPixly.lnk"
  !insertmacro MigrateLegacyShortcut "$DESKTOP\iFoto.lnk" "$DESKTOP\iPixly.lnk"
  ; Create start menu shortcut
  !insertmacro MUI_STARTMENU_WRITE_BEGIN Application
    Call CreateOrUpdateStartMenuShortcut
  !insertmacro MUI_STARTMENU_WRITE_END

  ; Create desktop shortcut for silent and passive installers
  ; because finish page will be skipped
  ${If} $PassiveMode = 1
  ${OrIf} ${Silent}
    Call CreateOrUpdateDesktopShortcut
  ${EndIf}

  !ifmacrodef NSIS_HOOK_POSTINSTALL
    !insertmacro NSIS_HOOK_POSTINSTALL
  !endif

  ; Auto close this page for passive mode
  ${If} $PassiveMode = 1
    SetAutoClose true
  ${EndIf}
SectionEnd

; Arguments passed with the `/ARGS` flag,
; forwarded to the app when it is started by the installer
Var LaunchArgs

Function .onInstSuccess
  ; Check for `/R` flag only in silent and passive installers because
  ; GUI installer has a toggle for the user to (re)start the app
  ${If} $PassiveMode = 1
  ${OrIf} ${Silent}
    ${GetParameters} $InstallerArgs
    ${GetOptions} $InstallerArgs "/R" $LaunchArgs
    ${IfNot} ${Errors}
      ${GetOptions} $InstallerArgs "/ARGS" $LaunchArgs
      nsis_tauri_utils::RunAsUser "$INSTDIR\${MAINBINARYNAME}.exe" "$LaunchArgs"
    ${EndIf}
  ${EndIf}
FunctionEnd

Function un.ValidateRegistration
  Call un.SelectRegistryIdentity
  ReadRegStr $0 SHCTX "$SelectedUninstKey" "InstallLocation"
  ReadRegStr $1 SHCTX "$SelectedUninstKey" "UninstallString"
  ReadRegStr $2 SHCTX "$SelectedUninstKey" "MainBinaryName"
  ReadRegStr $3 SHCTX "$SelectedUninstKey" "DisplayName"
  ${If} $0 != '$\"$INSTDIR$\"'
  ${OrIf} $1 != '$\"$INSTDIR\uninstall.exe$\"'
  ${OrIf} $2 != "ipixly.exe"
  ${OrIf} $3 != "iPixly"
    !insertmacro IPIXLY_REFUSE "Регистрация удаления не соответствует установленному iPixly."
  ${EndIf}
FunctionEnd

Function un.onInit
  !insertmacro SetContext
  Call un.ValidateRegistration
  !if "${INSTALLMODE}" == "both"
    !insertmacro MULTIUSER_UNINIT
  !endif

  !insertmacro MUI_UNGETLANGUAGE

  ${un.GetParameters} $InstallerArgs
  ${GetOptions} $InstallerArgs "/P" $PassiveMode
  ${IfNot} ${Errors}
    StrCpy $PassiveMode 1
  ${EndIf}

  ${GetOptions} $InstallerArgs "/UPDATE" $UpdateMode
  ${IfNot} ${Errors}
    StrCpy $UpdateMode 1
  ${EndIf}

  ; /DELETEAPPDATA is deliberately ignored; rollback metadata is retained.
FunctionEnd

{{#if deep_link_protocols}}
; Command a deep link protocol is registered to open,
; used to check whether the protocol belongs to this app
Var DeepLinkCommand
{{/if}}

Section Uninstall
  Call un.ValidateRegistration
  Call un.CheckInstallAncestors
  Call un.CheckPublicNoticeTargets
  Call un.CheckDecoderTargets
  {{#each resources}}
    StrCpy $R0 "{{this.[1]}}" 32
    ${If} $R0 == "cloud-provider-v4-session-local\"
    ${OrIf} $R0 == "cloud-provider-v4-session-local/"
      Push "$INSTDIR\\{{this.[1]}}"
      Call un.CheckProviderResource
    ${EndIf}
  {{/each}}
  Push "$INSTDIR\${MAINBINARYNAME}.exe"
  Call un.CheckOptionalInstallFile
  Pop $R1
  Push "$INSTDIR\uninstall.exe"
  Call un.CheckOptionalInstallFile
  Pop $R1

  !ifmacrodef NSIS_HOOK_PREUNINSTALL
    !insertmacro NSIS_HOOK_PREUNINSTALL
  !endif

  !insertmacro IPIXLY_REQUIRE_CLOSED "${MAINBINARYNAME}.exe"
  ${If} $PurgeDataRequested = 1
  ${AndIf} $PassiveMode <> 1
  ${AndIf} $UpdateMode <> 1
    ${IfNot} ${Silent}
      ClearErrors
      ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --purge-app-data' $R0
      ${If} ${Errors}
        MessageBox MB_OK|MB_ICONSTOP "Служебные данные сохранены: помощник удаления не запустился." /SD IDOK
      ${ElseIf} $R0 != 0
        MessageBox MB_OK|MB_ICONINFORMATION "Удаление служебных данных не завершено; оставшиеся файлы сохранены." /SD IDOK
      ${EndIf}
    ${EndIf}
  ${EndIf}

  ; A separately provisioned decoder belongs to the application only if its
  ; exact official hash matches. Never delete a modified/user-supplied DLL.
  ClearErrors
  ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --remove-pinned-decoder' $R0
  ${If} ${Errors}
  ${OrIf} $R0 != 0
    DetailPrint "Decoder was not verified; existing library retained."
  ${EndIf}

  ; Delete the app directory and its content from disk
  ; Copy main executable
  Delete "$INSTDIR\${MAINBINARYNAME}.exe"

  ; Delete packaged resources, except the decoder already checked above.
  {{#each resources}}
    !if "{{this.[1]}}" != "native-decoder\libmpv-2.dll"
      !if "{{this.[1]}}" != "native-decoder/libmpv-2.dll"
        ; Keep the local HEIF package, source and any user replacement.
        StrCpy $R0 "{{this.[1]}}" 12
        ${If} $R0 != "native-heif\"
        ${AndIf} $R0 != "native-heif/"
          Delete "$INSTDIR\\{{this.[1]}}"
        ${EndIf}
      !endif
    !endif
  {{/each}}

  ; Delete external binaries
  {{#each binaries}}
    Delete "$INSTDIR\\{{this}}"
  {{/each}}

  ; Delete app associations
  {{#each file_associations as |association| ~}}
    {{#each association.ext as |ext| ~}}
      !insertmacro APP_UNASSOCIATE "{{ext}}" "{{or association.name ext}}"
    {{/each}}
  {{/each}}

  ; Delete deep links
  {{#each deep_link_protocols as |protocol| ~}}
    ReadRegStr $DeepLinkCommand SHCTX "Software\Classes\\{{protocol}}\shell\open\command" ""
    ${If} $DeepLinkCommand == "$\"$INSTDIR\${MAINBINARYNAME}.exe$\" $\"%1$\""
      DeleteRegKey SHCTX "Software\Classes\\{{protocol}}"
    ${EndIf}
  {{/each}}


  ; Delete uninstaller
  Delete "$INSTDIR\uninstall.exe"

  {{#each resources_ancestors}}
  !if "{{this}}" != "native-heif"
    RMDir /REBOOTOK "$INSTDIR\\{{this}}"
  !endif
  {{/each}}
  RMDir "$INSTDIR"

  ; Remove shortcuts if not updating
  ${If} $UpdateMode <> 1
    !insertmacro DeleteAppUserModelId

    ; Remove start menu shortcut
    !insertmacro MUI_STARTMENU_GETFOLDER Application $AppStartMenuFolder
    !insertmacro IsShortcutTarget "$SMPROGRAMS\$AppStartMenuFolder\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
    Pop $ShortcutTargetMatches
    ${If} $ShortcutTargetMatches = 1
      !insertmacro UnpinShortcut "$SMPROGRAMS\$AppStartMenuFolder\${PRODUCTNAME}.lnk"
      Delete "$SMPROGRAMS\$AppStartMenuFolder\${PRODUCTNAME}.lnk"
      RMDir "$SMPROGRAMS\$AppStartMenuFolder"
    ${EndIf}
    !insertmacro IsShortcutTarget "$SMPROGRAMS\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
    Pop $ShortcutTargetMatches
    ${If} $ShortcutTargetMatches = 1
      !insertmacro UnpinShortcut "$SMPROGRAMS\${PRODUCTNAME}.lnk"
      Delete "$SMPROGRAMS\${PRODUCTNAME}.lnk"
    ${EndIf}

    ; Remove desktop shortcuts
    !insertmacro IsShortcutTarget "$DESKTOP\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
    Pop $ShortcutTargetMatches
    ${If} $ShortcutTargetMatches = 1
      !insertmacro UnpinShortcut "$DESKTOP\${PRODUCTNAME}.lnk"
      Delete "$DESKTOP\${PRODUCTNAME}.lnk"
    ${EndIf}
  ${EndIf}

  ; Remove only the exact still-owned registration. Preserve unknown
  ; manufacturer values and only clear our own exact path.
  Call un.ValidateRegistration
  ReadRegStr $R0 SHCTX "$SelectedManuKey" ""
  ${If} $R0 == $INSTDIR
    DeleteRegValue SHCTX "$SelectedManuKey" ""
    DeleteRegKey /ifempty SHCTX "$SelectedManuKey"
  ${EndIf}
  ; Remove registry information for add/remove programs
  !if "${INSTALLMODE}" == "both"
    DeleteRegKey SHCTX "$SelectedUninstKey"
  !else if "${INSTALLMODE}" == "perMachine"
    DeleteRegKey HKLM "$SelectedUninstKey"
  !else
    DeleteRegKey HKCU "$SelectedUninstKey"
  !endif

  ; Removes the Autostart entry for ${PRODUCTNAME} from the HKCU Run key if it exists.
  ; This ensures the program does not launch automatically after uninstallation if it exists.
  ; If it doesn't exist, it does nothing.
  ; We do this when not updating (to preserve the registry value on updates)
  ${If} $UpdateMode <> 1
    ReadRegStr $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${PRODUCTNAME}"
    ${If} $0 == '$\"$INSTDIR\${MAINBINARYNAME}.exe$\" --mini'
      DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${PRODUCTNAME}"
    ${EndIf}
  ${EndIf}

  ; No recursive data deletion. Only the explicit helper may unlink verified service files; legacy AppData, backups and unknown files remain.

  !ifmacrodef NSIS_HOOK_POSTUNINSTALL
    !insertmacro NSIS_HOOK_POSTUNINSTALL
  !endif

  ; Auto close if passive mode or updating
  ${If} $PassiveMode = 1
  ${OrIf} $UpdateMode = 1
    SetAutoClose true
  ${EndIf}
SectionEnd

!if "${INSTALLMODE}" == "both"
Function SetMultiUserInstallLocation
  ; MultiUser defaults to the installer's Program Files folder. Use the app's
  ; architecture when a native x64 installer contains a 32-bit application.
  !if "${ARCH}" == "x86"
    ${If} $MultiUser.InstallMode == "AllUsers"
      StrCpy $INSTDIR "$PROGRAMFILES32\${PRODUCTNAME}"
    ${EndIf}
  !endif

  Call RestorePreviousInstallLocation
FunctionEnd
!endif

Function RestorePreviousInstallLocation
  ; Install dir passed with `/D=` takes precedence
  ${If} $CmdLineInstallDir != ""
    StrCpy $INSTDIR $CmdLineInstallDir
    Return
  ${EndIf}

  Call GetPreviousInstallLocation
  StrCmp $PreviousInstallDir "" +2 0
    StrCpy $INSTDIR $PreviousInstallDir
FunctionEnd

Function GetPreviousInstallLocation
  ; The registered uninstaller path does not depend on the publisher, which may
  ; have changed since the previous installation. Strip its surrounding quotes.
  ReadRegStr $PreviousInstallDir SHCTX "$SelectedUninstKey" "UninstallString"
  StrCpy $PreviousInstallDir $PreviousInstallDir -1 1
  ${GetParent} $PreviousInstallDir $PreviousInstallDir
FunctionEnd

Function Skip
  Abort
FunctionEnd

Function SkipIfPassive
  ${IfThen} $PassiveMode = 1  ${|} Abort ${|}
FunctionEnd
Function un.SkipIfPassive
  ${IfThen} $PassiveMode = 1  ${|} Abort ${|}
FunctionEnd
