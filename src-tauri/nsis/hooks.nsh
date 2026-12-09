; Void installer hooks, wired through bundle > windows > nsis > installerHooks.
;
; %LOCALAPPDATA%\Void is both the install directory and the data directory:
; logs\ holds the clean logs and settings.json will hold user settings. The
; stock Tauri uninstaller deletes only the program files and then does a
; non-recursive RMDir of the install directory, so that data survives a normal
; uninstall and every in-place upgrade.
;
; Remove the data only when the user ticks "Delete app data" in the uninstaller
; and this is a real uninstall, not the silent uninstall an update runs first.
; Nothing else lives in %LOCALAPPDATA%\Void, so only Void's own data is removed.

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    RMDir /r "$LOCALAPPDATA\Void\logs"
    Delete "$LOCALAPPDATA\Void\settings.json"
    RMDir "$LOCALAPPDATA\Void"
  ${EndIf}
!macroend
