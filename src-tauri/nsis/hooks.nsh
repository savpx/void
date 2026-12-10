; Void installer hooks, wired through bundle > windows > nsis > installerHooks.
;
; %LOCALAPPDATA%\Void is both the install directory and the data directory:
; logs\ holds the clean logs and settings.json holds user settings and the
; permanent-delete acknowledgement. The
; stock Tauri uninstaller deletes only the program files and then does a
; non-recursive RMDir of the install directory, so that data survives a normal
; uninstall and every in-place upgrade.
;
; Remove the data only when the user ticks "Delete app data" in the uninstaller
; and this is a real uninstall, not the silent uninstall an update runs first.
; Nothing else lives in %LOCALAPPDATA%\Void, so only Void's own data is removed.
; No deletion is recursive. A junction or symlink at logs\ must never be
; followed, so the logs are only touched when the reparse bit (0x400, checked by
; FileFunc's REPARSE_POINT attribute) is clear.
; A save that crashed can leave settings.json.tmp-<pid>-<n> behind, so those
; are deleted with the settings file.

!include "FileFunc.nsh"

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    ${GetFileAttributes} "$LOCALAPPDATA\Void\logs" "REPARSE_POINT" $0
    ${If} $0 != 1
      Delete "$LOCALAPPDATA\Void\logs\*.log"
      RMDir "$LOCALAPPDATA\Void\logs"
    ${EndIf}
    Delete "$LOCALAPPDATA\Void\settings.json"
    Delete "$LOCALAPPDATA\Void\settings.json.tmp-*"
    RMDir "$LOCALAPPDATA\Void"
  ${EndIf}
!macroend
