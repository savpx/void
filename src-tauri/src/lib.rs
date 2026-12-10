pub mod autostart;
pub mod cleaner;
pub mod commands;
pub mod scanner;
pub mod settings;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(commands::ScanState::default())
        .invoke_handler(tauri::generate_handler![
            commands::scan,
            commands::cancel_scan,
            commands::scan_bin_timeout,
            commands::categories,
            commands::clean,
            commands::get_settings,
            commands::save_settings,
            commands::acknowledge_permanent_delete,
            commands::autostart_status,
            commands::set_autostart
        ])
        .run(tauri::generate_context!())
        .expect("error while running Void");
}

/// The uninstall hook is a script, so this pins its content and order. The
/// real check is the NSIS build in the Installer workflow.
#[cfg(test)]
mod installer_tests {
    const HOOKS: &str = include_str!("../nsis/hooks.nsh");

    #[test]
    fn delete_app_data_removes_leftovers_before_the_folder() {
        let hook = HOOKS
            .split("!macro NSIS_HOOK_POSTUNINSTALL")
            .nth(1)
            .expect("the post-uninstall hook exists");

        // Every deletion has to sit inside the checkbox guard.
        let guard_start = hook
            .find("${If} $DeleteAppDataCheckboxState = 1")
            .expect("the data is only removed after the checkbox");
        let guard_end = hook.rfind("${EndIf}").expect("the guard closes");
        assert!(guard_start < guard_end);

        let guard = &hook[guard_start..guard_end];
        let reparse = guard
            .find(r#"${GetFileAttributes} "$LOCALAPPDATA\Void\logs" "REPARSE_POINT" $0"#)
            .expect("the logs folder attributes are read first");
        let logs_if = guard
            .find("${If} $0 != 1")
            .expect("the logs deletion is guarded against a reparse point");
        let logs_end = guard[logs_if..]
            .find("${EndIf}")
            .map(|offset| logs_if + offset)
            .expect("the reparse guard closes");
        let logs = guard
            .find(r#"Delete "$LOCALAPPDATA\Void\logs\*.log""#)
            .expect("log files are removed");
        let logs_dir = guard
            .find(r#"RMDir "$LOCALAPPDATA\Void\logs""#)
            .expect("the logs directory is removed");
        let settings = guard
            .find(r#"Delete "$LOCALAPPDATA\Void\settings.json""#)
            .expect("settings.json is removed");
        let temporary = guard
            .find(r#"Delete "$LOCALAPPDATA\Void\settings.json.tmp-*""#)
            .expect("a crashed save's temporary settings file is removed");
        let folder = guard
            .find(r#"RMDir "$LOCALAPPDATA\Void""#)
            .expect("the folder is removed last");

        assert!(
            reparse < logs_if,
            "the attributes are read before the guard"
        );
        assert!(
            logs_if < logs && logs < logs_end,
            "the log deletion only runs when logs is not a reparse point"
        );
        assert!(
            logs_if < logs_dir && logs_dir < logs_end,
            "the logs RMDir only runs when logs is not a reparse point"
        );
        assert!(logs < logs_dir, "the logs are deleted before their folder");
        assert!(logs_dir < folder);
        assert!(settings < folder);
        assert!(
            temporary < folder,
            "a leftover settings.json.tmp-<pid>-<n> must be deleted before the folder"
        );
        assert!(
            !HOOKS.contains(r#"RMDir /r"#),
            "no deletion may be recursive: a junction in logs or in the folder must not be followed"
        );
    }
}
