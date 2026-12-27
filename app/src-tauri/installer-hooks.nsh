;; Never force-close either installed executable during an in-place upgrade.
;; Tauri subsequently migrates the registered old main binary and shortcuts.
!macro IPIXLY_REQUIRE_CLOSED EXE
  ${If} ${FileExists} "$INSTDIR\${EXE}"
    !insertmacro RestartManager_StartSession $RestartManagerSession
    ${If} $RestartManagerSession == ""
      !insertmacro IPIXLY_REFUSE "Не удалось проверить, что iPixly закрыт. Закройте все версии и повторите."
    ${EndIf}
    !insertmacro RestartManager_RegisterFile $RestartManagerSession "$INSTDIR\${EXE}"
    ${If} $0 = 0
      System::Call 'RSTRTMGR::RmGetList(p $RestartManagerSession, *i .r1, *i .r2, p 0, *i .r3) i .r0'
    ${EndIf}
    Push $0
    !insertmacro RestartManager_EndSession $RestartManagerSession
    Pop $0
    ${If} $0 <> 0
      !insertmacro IPIXLY_REFUSE "Закройте все открытые версии iPixly перед установкой, затем повторите."
    ${EndIf}
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  ;; Reject unexpected registered filenames before Tauri's old-binary cleanup.
  ReadRegStr $0 SHCTX "${UNINSTKEY}" "MainBinaryName"
  ${If} $0 != ""
  ${AndIf} $0 != "ifoto-app.exe"
  ${AndIf} $0 != "iphoto.exe"
  ${AndIf} $0 != "ipixly.exe"
    !insertmacro IPIXLY_REFUSE "Неизвестное имя прежнего приложения. Файлы не изменены."
  ${EndIf}
  !insertmacro IPIXLY_REQUIRE_CLOSED "ifoto-app.exe"
  !insertmacro IPIXLY_REQUIRE_CLOSED "iphoto.exe"
  !insertmacro IPIXLY_REQUIRE_CLOSED "ipixly.exe"
!macroend
