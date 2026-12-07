pub mod cleaner;
pub mod commands;
pub mod scanner;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(commands::ScanState::default())
        .invoke_handler(tauri::generate_handler![
            commands::scan,
            commands::cancel_scan,
            commands::scan_bin_timeout,
            commands::categories,
            commands::clean
        ])
        .run(tauri::generate_context!())
        .expect("error while running Void");
}
