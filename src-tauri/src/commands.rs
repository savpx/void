//! Tauri commands for the read-only scan and the confirmed cleaner.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime};

use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use crate::autostart::{self, AutostartStatus, RunKey, WindowsRunKey};
use crate::cleaner::log::{CleanLog, LogSink, note_scan, stale_logs};
use crate::cleaner::plan::{CleanProgress, CleanRequest, CleanResult, run_clean, validate_request};
use crate::cleaner::recycle::{Recycler, WindowsRecycler};
use crate::cleaner::validate::{RealPathGuard, RealRootGate};
use crate::scanner::{
    CATEGORIES, CategoryDef, KnownFolders, PROGRESS_INTERVAL, RealFs, RecycleBinProbe, Risk,
    ScanResult, scan_all_with_bin,
};
use crate::settings::{self, Settings};

/// Serialized category metadata exposed to the frontend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CategoryInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    pub risk: String,
    pub default_selected: bool,
    /// Files here may be deleted permanently instead of recycled.
    pub permanent_safe: bool,
}

impl From<&CategoryDef> for CategoryInfo {
    fn from(def: &CategoryDef) -> Self {
        Self {
            id: def.id.to_string(),
            name: def.name.to_string(),
            description: def.description.to_string(),
            risk: match def.risk {
                Risk::Safe => "safe".to_string(),
                Risk::Caution => "caution".to_string(),
            },
            default_selected: def.default_selected,
            permanent_safe: def.permanent_safe,
        }
    }
}

/// Return the fixed category registry in display order.
#[tauri::command]
pub fn categories() -> Vec<CategoryInfo> {
    CATEGORIES.iter().map(CategoryInfo::from).collect()
}

/// `%LOCALAPPDATA%\Void`, which holds the settings file and the logs. The
/// installer uses the same directory for the executable.
fn app_data_dir() -> Option<PathBuf> {
    KnownFolders::resolve()
        .local_app_data
        .map(|base| base.join("Void"))
}

/// Read the user settings. A missing or unreadable file falls back to defaults
/// inside `settings::load`, so this never fails.
#[tauri::command]
pub fn get_settings() -> Settings {
    match app_data_dir() {
        Some(directory) => settings::load(&directory),
        None => Settings::default(),
    }
}

/// Validate and atomically replace `%LOCALAPPDATA%\Void\settings.json`.
///
/// The acknowledgement is owned by `acknowledge_permanent_delete`: whatever a
/// snapshot sends for `permanent_delete_ack` is ignored and the stored flag is
/// kept. A stale save cannot clear it and a script cannot pre-ack it.
#[tauri::command]
pub fn save_settings(settings: Settings) -> Result<(), String> {
    let directory = app_data_dir()
        .ok_or_else(|| "cannot resolve %LOCALAPPDATA% for the settings file".to_string())?;
    save_settings_in(&directory, settings)
}

fn save_settings_in(directory: &Path, mut settings: Settings) -> Result<(), String> {
    // Reload the flag from the file, never from the snapshot.
    settings.permanent_delete_ack = settings::load(directory).permanent_delete_ack;
    settings::save(directory, &settings).map_err(|error| {
        format!(
            "could not save settings to {}: {error}",
            directory.join(settings::SETTINGS_FILE).display()
        )
    })
}

/// Record the one-time permanent-delete acknowledgement.
///
/// It never accepts a settings snapshot: it reloads the file, changes only
/// this flag, keeps every other field and saves. A file from a newer schema is
/// refused by `settings::save`, so this can never downgrade it.
#[tauri::command]
pub fn acknowledge_permanent_delete() -> Result<Settings, String> {
    let directory = app_data_dir()
        .ok_or_else(|| "cannot resolve %LOCALAPPDATA% for the settings file".to_string())?;
    acknowledge_permanent_delete_in(&directory)
}

fn acknowledge_permanent_delete_in(directory: &Path) -> Result<Settings, String> {
    let path = directory.join(settings::SETTINGS_FILE);
    let mut settings = settings::load_acknowledgeable(directory)
        .map_err(|error| format!("could not acknowledge permanent deletion in {error}"))?;
    settings.permanent_delete_ack = true;
    settings::save(directory, &settings).map_err(|error| {
        format!(
            "could not acknowledge permanent deletion in {}: {error}",
            path.display()
        )
    })?;
    Ok(settings)
}

/// The live per-user autostart state. The installed build is the only build
/// allowed to change it; a portable build reports it as unavailable.
#[tauri::command]
pub fn autostart_status() -> AutostartStatus {
    match std::env::current_exe() {
        Ok(executable) => autostart::status(&WindowsRunKey::run(), &executable),
        // Without a known executable path no build can own an entry.
        Err(_) => AutostartStatus::unavailable(),
    }
}

/// Apply the autostart toggle immediately and return the state that was
/// applied. The registry write is the only change; `settings.json` is never
/// touched.
#[tauri::command]
pub fn set_autostart(enabled: bool) -> Result<AutostartStatus, String> {
    let executable = std::env::current_exe()
        .map_err(|error| format!("cannot resolve the running executable: {error}"))?;
    apply_autostart(&WindowsRunKey::run(), &executable, enabled)
}

fn apply_autostart(
    key: &dyn RunKey,
    executable: &Path,
    enabled: bool,
) -> Result<AutostartStatus, String> {
    if !autostart::is_available(executable) {
        return Err("autostart is available in the installed build only".to_string());
    }

    autostart::set_enabled(key, enabled, executable)
        .map_err(|error| format!("could not update the Windows startup entry: {error}"))?;

    Ok(AutostartStatus {
        available: true,
        enabled: Some(enabled),
    })
}

const IDLE: u8 = 0;
const SCAN_RUNNING: u8 = 1;
const CLEAN_RUNNING: u8 = 2;

/// Shared state for the single long-running operation slot. Scans and cleans
/// are mutually exclusive; `cancel` only affects scans.
#[derive(Debug, Default)]
pub struct ScanState {
    pub cancel: Arc<AtomicBool>,
    pub running: Arc<AtomicBool>,
    mode: Arc<AtomicU8>,
    /// At most one Recycle Bin shell query may run across the app.
    bin_probe: Arc<RecycleBinProbe>,
}

/// Clears the busy flag on success, error or unwind.
struct RunningGuard {
    running: Arc<AtomicBool>,
    mode: Arc<AtomicU8>,
}

impl Drop for RunningGuard {
    fn drop(&mut self) {
        // Clear the mode first: a new claim only becomes possible once
        // `running` is false, so it cannot be overwritten here.
        self.mode.store(IDLE, Ordering::SeqCst);
        self.running.store(false, Ordering::SeqCst);
    }
}

/// Claim the single operation slot with a compare-and-swap.
fn try_start(running: &Arc<AtomicBool>, mode: &Arc<AtomicU8>, kind: u8) -> Option<RunningGuard> {
    if running
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return None;
    }

    mode.store(kind, Ordering::SeqCst);
    Some(RunningGuard {
        running: Arc::clone(running),
        mode: Arc::clone(mode),
    })
}

fn busy_error(mode: &AtomicU8) -> String {
    match mode.load(Ordering::SeqCst) {
        SCAN_RUNNING => "a scan is already running".to_string(),
        CLEAN_RUNNING => "a clean is already running".to_string(),
        _ => "another operation is already running".to_string(),
    }
}

/// Start a scan transaction: claim the slot first, then reset the cancel
/// flag. A rejected second scan must not disturb the active scan's flag.
fn begin_scan(state: &ScanState) -> Result<RunningGuard, String> {
    let Some(guard) = try_start(&state.running, &state.mode, SCAN_RUNNING) else {
        return Err(busy_error(&state.mode));
    };
    state.cancel.store(false, Ordering::SeqCst);
    Ok(guard)
}

/// Claim the slot for a clean. A scan or another clean rejects the request.
fn begin_clean(state: &ScanState) -> Result<RunningGuard, String> {
    try_start(&state.running, &state.mode, CLEAN_RUNNING).ok_or_else(|| busy_error(&state.mode))
}

/// Run a full scan on the blocking pool and stream throttled progress events.
#[tauri::command]
pub async fn scan(app: AppHandle, state: State<'_, ScanState>) -> Result<ScanResult, String> {
    let guard = begin_scan(&state)?;

    let cancel = Arc::clone(&state.cancel);
    let bin_probe = Arc::clone(&state.bin_probe);
    let last_emit = Mutex::new(None::<(Instant, String)>);

    let result = tauri::async_runtime::spawn_blocking(move || {
        // Hold the scan slot for the whole blocking walk. If the webview
        // reloads and drops the command future, this closure and its guard
        // keep running, so a second scan is still rejected.
        let _guard = guard;

        let fs = RealFs;
        let known = KnownFolders::resolve();
        // The Recycle Bin query can take many seconds. It runs on its own
        // worker and reports later as `scan://recycle-bin` with the completed
        // row; the scan result returns without waiting for it.
        let bin_app = app.clone();

        scan_all_with_bin(
            &fs,
            &known,
            &cancel,
            bin_probe,
            RealFs,
            &|progress| {
                let mut last_emit = last_emit.lock().expect("progress throttle poisoned");
                // A category change and every completion event are immediate;
                // only same-category file updates are throttled.
                let should_emit = last_emit.as_ref().is_none_or(|(previous, category)| {
                    category != &progress.category_id
                        || progress.finished
                        || previous.elapsed() >= PROGRESS_INTERVAL
                });
                if should_emit {
                    *last_emit = Some((Instant::now(), progress.category_id.clone()));
                    let _ = app.emit("scan://progress", &progress);
                }
            },
            move |update| {
                let _ = bin_app.emit("scan://recycle-bin", &update);
            },
        )
    })
    .await
    .map_err(|error| format!("scan task failed: {error}"))?;

    Ok(result)
}

/// Ask the running scan to stop; it returns partial results.
#[tauri::command]
pub fn cancel_scan(state: State<'_, ScanState>) {
    state.cancel.store(true, Ordering::SeqCst);
}

/// The UI's 5 s pending-row timeout is authoritative. Stop waiting for this
/// scan and append one NOTE to the scan diagnostic log. A later probe result
/// is discarded by `RecycleBinProbe::finish` and never reaches the frontend.
#[tauri::command]
pub fn scan_bin_timeout(state: State<'_, ScanState>, scanned_at_ms: u64) {
    if !state.bin_probe.timeout(scanned_at_ms) {
        return;
    }
    if let Some(base) = KnownFolders::resolve().local_app_data {
        let _ = note_scan(
            &base.join("Void").join("logs"),
            "Recycle Bin probe exceeded 5 s; showing not measured",
        );
    }
}

/// Clean the selected categories on the blocking pool. A real run refuses
/// unless the request carries `confirmed: true`; a dry run may omit it and
/// never modifies the disk or the Recycle Bin.
#[tauri::command]
pub async fn clean(
    app: AppHandle,
    request: CleanRequest,
    state: State<'_, ScanState>,
) -> Result<CleanResult, String> {
    // Reject an unconfirmed or unknown request before claiming the slot or
    // creating a log file.
    validate_request(&request)?;
    let guard = begin_clean(&state)?;

    tauri::async_runtime::spawn_blocking(move || {
        // Hold the operation slot until the blocking clean finishes, so a
        // webview reload cannot let a second operation start.
        let _guard = guard;
        run_clean_blocking(&app, &request)
    })
    .await
    .map_err(|error| format!("clean task failed: {error}"))?
}

fn run_clean_blocking(app: &AppHandle, request: &CleanRequest) -> Result<CleanResult, String> {
    let fs = RealFs;
    let known = KnownFolders::resolve();
    let excluded = excluded_paths(&known);
    let gate = RealRootGate::new(&known, &excluded);
    let path_guard = RealPathGuard;
    let recycler = WindowsRecycler;

    // Fail before any log is created: the caller's belief AND the settings file
    // must both allow permanent deletion. The acknowledgement itself is checked
    // against the plan, once the file counts are known.
    let (permanent_regenerable, permanent_ack) =
        resolve_permanent_delete(known.local_app_data.as_deref(), request)?;

    let log_directory = if request.dry_run {
        None
    } else {
        Some(
            known
                .local_app_data
                .as_ref()
                .ok_or_else(|| "cannot resolve %LOCALAPPDATA% for the clean log".to_string())?
                .join("Void")
                .join("logs"),
        )
    };

    let retention_days =
        retention_days_for(log_directory.as_deref(), known.local_app_data.as_deref());

    let mut log = match &log_directory {
        Some(directory) => {
            let log = CleanLog::create(directory, SystemTime::now()).map_err(|error| {
                format!(
                    "could not create a clean log in {}: {error}",
                    directory.display()
                )
            })?;

            // Retention is best effort and recycles old logs, so the cleaner
            // never permanently deletes even its own files.
            match stale_logs(directory, retention_days) {
                Ok(stale) if !stale.is_empty() => {
                    let _ = recycler.recycle_batch(&stale);
                }
                _ => {}
            }

            Some(log)
        }
        None => None,
    };
    let log_path = log.as_ref().map(|log| log.path().to_path_buf());

    let last_emit = Mutex::new(None::<Instant>);
    let outcome = run_clean(
        request,
        &fs,
        &known,
        &gate,
        &path_guard,
        &recycler,
        &excluded,
        log.as_mut().map(|log| log as &mut dyn LogSink),
        log_path.as_deref(),
        permanent_regenerable,
        permanent_ack,
        &|progress: CleanProgress| {
            let mut last_emit = last_emit.lock().expect("progress throttle poisoned");
            let should_emit =
                last_emit.is_none_or(|previous: Instant| previous.elapsed() >= PROGRESS_INTERVAL);
            if should_emit {
                *last_emit = Some(Instant::now());
                let _ = app.emit("clean://progress", &progress);
            }
        },
    );

    if let Some(log) = log.as_mut() {
        let _ = log.flush();
    }

    outcome
}

/// Resolve the permanent-delete policy and acknowledgement for one clean.
///
/// The caller's flag and the settings file must both say yes; neither alone can
/// enable permanent deletion. A real run loads the settings and may recover a
/// corrupt file; a dry run only peeks, so it never creates, recovers or rewrites
/// `settings.json`. An unresolvable data directory is an error, never a silent
/// fallback to defaults.
fn resolve_permanent_delete(
    local_app_data: Option<&Path>,
    request: &CleanRequest,
) -> Result<(bool, bool), String> {
    let Some(base) = local_app_data else {
        return Err(
            "cannot resolve %LOCALAPPDATA%, so the permanent-delete setting cannot be checked"
                .to_string(),
        );
    };
    let directory = base.join("Void");
    let settings = if request.dry_run {
        settings::peek(&directory)
    } else {
        settings::load(&directory)
    };

    let effective = request.permanent_delete_regenerable && settings.permanent_delete_regenerable;
    Ok((effective, settings.permanent_delete_ack))
}

/// Retention days for a clean. Retention only matters when a log is written,
/// so when there is no log directory (a dry run) this function does not read
/// `settings.json` and can never create or recover it.
fn retention_days_for(log_directory: Option<&Path>, local_app_data: Option<&Path>) -> u32 {
    if log_directory.is_none() {
        return Settings::default().log_retention_days;
    }

    local_app_data
        .map(|base| settings::load(&base.join("Void")).log_retention_days)
        .unwrap_or_else(|| Settings::default().log_retention_days)
}

/// The app's own executable directory and its whole `%LOCALAPPDATA%\Void`
/// directory (logs, settings and anything added later) are never cleaned.
fn excluded_paths(known: &KnownFolders) -> Vec<PathBuf> {
    let mut excluded = Vec::new();

    if let Ok(executable) = std::env::current_exe()
        && let Some(directory) = executable.parent()
    {
        excluded.push(directory.to_path_buf());
    }

    if let Some(base) = &known.local_app_data {
        excluded.push(base.join("Void"));
    }

    excluded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_guard_allows_one_scan_at_a_time() {
        let state = ScanState::default();

        let first = begin_scan(&state).expect("first scan should start");
        assert!(state.running.load(Ordering::SeqCst));

        state.cancel.store(true, Ordering::SeqCst);
        assert!(begin_scan(&state).is_err());
        assert!(
            state.cancel.load(Ordering::SeqCst),
            "a rejected scan must not reset the active cancel flag"
        );

        drop(first);
        assert!(!state.running.load(Ordering::SeqCst));

        let second = begin_scan(&state).expect("scan slot should be free again");
        assert!(
            !state.cancel.load(Ordering::SeqCst),
            "a new scan resets the cancel flag"
        );
        drop(second);
    }

    #[test]
    fn scan_guard_lives_until_the_blocking_work_finishes() {
        let state = ScanState::default();
        let guard = begin_scan(&state).expect("first scan should start");
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();

        let worker = std::thread::spawn(move || {
            let _guard = guard;
            started_tx.send(()).expect("worker started");
            release_rx.recv().expect("worker released");
        });

        started_rx.recv().expect("worker signalled");
        assert!(
            begin_scan(&state).is_err(),
            "the slot must stay held while the worker runs"
        );

        release_tx.send(()).expect("release worker");
        worker.join().expect("worker joined");
        assert!(!state.running.load(Ordering::SeqCst));
        assert!(begin_scan(&state).is_ok());
    }

    #[test]
    fn scan_and_clean_share_one_operation_slot() {
        let state = ScanState::default();

        let scan = begin_scan(&state).expect("first scan should start");
        state.cancel.store(true, Ordering::SeqCst);
        assert!(
            begin_clean(&state).is_err(),
            "a clean must be rejected while a scan runs"
        );
        assert!(
            state.cancel.load(Ordering::SeqCst),
            "a rejected clean must not reset the active cancel flag"
        );
        drop(scan);

        let clean = begin_clean(&state).expect("clean should start after the scan");
        assert!(
            begin_scan(&state).is_err(),
            "a scan must be rejected while a clean runs"
        );
        assert!(
            begin_clean(&state).is_err(),
            "a second clean must be rejected"
        );
        drop(clean);

        assert!(begin_scan(&state).is_ok(), "the slot should be free again");
    }

    #[test]
    fn the_whole_void_app_directory_is_excluded() {
        use crate::cleaner::validate::is_excluded;
        use std::path::Path;

        let known = KnownFolders {
            local_app_data: Some(PathBuf::from(r"C:\Users\tester\AppData\Local")),
            ..KnownFolders::default()
        };
        let excluded = excluded_paths(&known);

        assert!(
            excluded.contains(&PathBuf::from(r"C:\Users\tester\AppData\Local\Void")),
            "the whole Void directory must be excluded"
        );
        assert!(is_excluded(
            Path::new(r"C:\Users\tester\AppData\Local\Void\settings.json"),
            &excluded
        ));
        assert!(is_excluded(
            Path::new(r"C:\Users\tester\AppData\Local\Void\logs\clean.log"),
            &excluded
        ));
    }

    #[test]
    fn a_dry_run_never_creates_or_rewrites_the_settings_file() {
        use crate::cleaner::test_support::TempFixture;
        use std::fs;

        let fixture = TempFixture::new("commands-dry-run-settings");
        let base = fixture.path();
        let void = base.join("Void");
        fs::create_dir_all(&void).expect("create data directory");
        let settings_path = void.join(settings::SETTINGS_FILE);
        fs::write(&settings_path, b"{not json").expect("write corrupt settings");
        let before = fs::read(&settings_path).expect("read corrupt settings");

        // A dry run passes no log directory, so retention never reads the file.
        let days = retention_days_for(None, Some(base));
        assert_eq!(days, Settings::default().log_retention_days);
        assert_eq!(
            fs::read(&settings_path).expect("read settings after the dry run"),
            before,
            "a dry run must not create or rewrite settings.json"
        );

        // A real run does read it, recovering the corrupt file.
        let days = retention_days_for(Some(&void.join("logs")), Some(base));
        assert_eq!(days, Settings::default().log_retention_days);
        let recovered: Settings =
            serde_json::from_slice(&fs::read(&settings_path).expect("read recovered settings"))
                .expect("recovered settings are valid JSON");
        assert!(recovered.corrupt_recovered);
    }

    /// A request helper for the policy tests.
    fn policy_request(ids: &[&str], dry_run: bool, client: bool) -> CleanRequest {
        CleanRequest {
            category_ids: ids.iter().map(|id| (*id).to_string()).collect(),
            dry_run,
            confirmed: true,
            permanent_delete_regenerable: client,
        }
    }

    #[test]
    fn a_dry_run_peeks_the_permanent_setting_without_writing() {
        use crate::cleaner::test_support::TempFixture;
        use std::fs;

        let fixture = TempFixture::new("commands-dry-run-peek");
        let base = fixture.path();
        let void = base.join("Void");
        fs::create_dir_all(&void).expect("create data directory");
        let settings_path = void.join(settings::SETTINGS_FILE);
        fs::write(&settings_path, b"{not json").expect("write corrupt settings");
        let before = fs::read(&settings_path).expect("read corrupt settings");

        // A corrupt file is untrusted: permanent deletion stays off in both
        // reads, and the peek never rewrites it.
        let (effective, _ack) =
            resolve_permanent_delete(Some(base), &policy_request(&["crash_dumps"], true, true))
                .expect("dry run policy");
        assert!(!effective);
        assert_eq!(
            fs::read(&settings_path).expect("read settings after the peek"),
            before,
            "a dry run must not recover or rewrite the settings file"
        );
        let (effective, _ack) =
            resolve_permanent_delete(Some(base), &policy_request(&["crash_dumps"], false, true))
                .expect("real run policy");
        assert!(!effective);
    }

    #[test]
    fn permanent_deletion_needs_both_the_client_and_the_file() {
        use crate::cleaner::test_support::TempFixture;

        let fixture = TempFixture::new("commands-permanent-policy");
        let base = fixture.path();
        let void = base.join("Void");
        let on = Settings {
            permanent_delete_ack: true,
            ..Settings::default()
        };
        settings::save(&void, &on).expect("save settings");

        assert!(
            resolve_permanent_delete(Some(base), &policy_request(&["crash_dumps"], false, true))
                .expect("both say yes")
                .0
        );
        assert!(
            !resolve_permanent_delete(Some(base), &policy_request(&["crash_dumps"], false, false))
                .expect("the client said no")
                .0,
            "the client alone cannot enable it"
        );

        let off = Settings {
            permanent_delete_regenerable: false,
            permanent_delete_ack: true,
            ..Settings::default()
        };
        settings::save(&void, &off).expect("save settings");
        assert!(
            !resolve_permanent_delete(Some(base), &policy_request(&["crash_dumps"], false, true))
                .expect("the file said no")
                .0,
            "the file alone cannot enable it"
        );
    }

    #[test]
    fn an_unresolvable_data_directory_is_an_error_not_defaults() {
        let error = resolve_permanent_delete(None, &policy_request(&["crash_dumps"], false, true))
            .expect_err("no %LOCALAPPDATA% must not fall back to defaults");

        assert!(error.contains("%LOCALAPPDATA%"), "{error}");
        assert!(!error.contains("acknowledged"), "{error}");
    }

    #[test]
    fn the_acknowledgement_command_preserves_every_other_field() {
        use crate::cleaner::test_support::TempFixture;

        let fixture = TempFixture::new("commands-ack");
        let base = fixture.path();
        let directory = base.join("Void");
        let saved = Settings {
            dry_run_default: true,
            permanent_delete_regenerable: false,
            log_retention_days: 90,
            ..Settings::default()
        };
        settings::save(&directory, &saved).expect("save settings");

        let acknowledged = acknowledge_permanent_delete_in(&directory).expect("acknowledge");

        assert!(acknowledged.permanent_delete_ack);
        assert_eq!(
            acknowledged,
            Settings {
                permanent_delete_ack: true,
                ..saved
            }
        );
        assert_eq!(
            settings::load(&directory),
            acknowledged,
            "the saved file is the reloaded value"
        );
    }

    #[test]
    fn the_acknowledgement_never_downgrades_a_newer_file() {
        use crate::cleaner::test_support::TempFixture;
        use std::fs;

        let fixture = TempFixture::new("commands-ack-newer");
        let base = fixture.path();
        let directory = base.join("Void");
        fs::create_dir_all(&directory).expect("create data directory");
        let raw =
            r#"{"version":3,"dry_run_default":false,"log_retention_days":30,"language":"en"}"#;
        let path = directory.join(settings::SETTINGS_FILE);
        fs::write(&path, raw).expect("write newer settings");

        let error =
            acknowledge_permanent_delete_in(&directory).expect_err("a newer file must be refused");

        assert!(error.contains("newer"), "{error}");
        assert_eq!(
            fs::read_to_string(&path).expect("read newer settings"),
            raw,
            "the newer file must be untouched"
        );
    }

    #[test]
    fn save_settings_ignores_the_snapshot_acknowledgement() {
        use crate::cleaner::test_support::TempFixture;

        let fixture = TempFixture::new("commands-save-ack");
        let base = fixture.path();
        let directory = base.join("Void");

        settings::save(
            &directory,
            &Settings {
                permanent_delete_ack: true,
                ..Settings::default()
            },
        )
        .expect("save an acknowledged file");

        // A stale snapshot that says false must not clear the stored ack.
        save_settings_in(
            &directory,
            Settings {
                dry_run_default: true,
                ..Settings::default()
            },
        )
        .expect("save settings");
        let reloaded = settings::load(&directory);
        assert!(reloaded.permanent_delete_ack);
        assert!(reloaded.dry_run_default);

        // A snapshot that claims true must not pre-ack a file either.
        settings::save(&directory, &Settings::default()).expect("save an unacknowledged file");
        save_settings_in(
            &directory,
            Settings {
                permanent_delete_ack: true,
                ..Settings::default()
            },
        )
        .expect("save settings");
        assert!(
            !settings::load(&directory).permanent_delete_ack,
            "only the acknowledgement command may set the flag"
        );
    }

    #[test]
    fn the_acknowledgement_refuses_a_file_it_cannot_trust() {
        use crate::cleaner::test_support::TempFixture;
        use std::fs;

        let fixture = TempFixture::new("commands-ack-untrusted");
        let base = fixture.path();
        let directory = base.join("Void");
        fs::create_dir_all(&directory).expect("create data directory");
        let path = directory.join(settings::SETTINGS_FILE);

        // Corrupt: refused, and the bytes are left exactly as they were.
        fs::write(&path, b"{not json").expect("write corrupt settings");
        let error = acknowledge_permanent_delete_in(&directory)
            .expect_err("a corrupt file must not be acknowledged");
        assert!(error.contains("not valid JSON"), "{error}");
        assert_eq!(
            fs::read(&path).expect("read the corrupt file"),
            b"{not json"
        );

        // Unreadable: a directory in place of the file stays a directory.
        fs::remove_file(&path).expect("remove the corrupt file");
        fs::create_dir(&path).expect("create a directory where settings.json should be");
        let error = acknowledge_permanent_delete_in(&directory)
            .expect_err("an unreadable file must not be acknowledged");
        assert!(error.contains("could not be read"), "{error}");
        assert!(path.is_dir(), "the unreadable entry is untouched");
        fs::remove_dir(&path).expect("remove the directory entry");
    }

    #[test]
    fn the_acknowledgement_creates_the_first_settings_file() {
        use crate::cleaner::test_support::TempFixture;
        use std::fs;

        let fixture = TempFixture::new("commands-ack-missing");
        let base = fixture.path();
        let directory = base.join("Void");
        let path = directory.join(settings::SETTINGS_FILE);
        assert!(!path.exists());

        let acknowledged =
            acknowledge_permanent_delete_in(&directory).expect("a fresh install can acknowledge");

        assert!(path.exists(), "the first file is written");
        assert!(acknowledged.permanent_delete_ack);
        assert!(acknowledged.permanent_delete_regenerable);
        assert_eq!(acknowledged.version, 2);
        assert!(!acknowledged.corrupt_recovered);

        let raw = fs::read_to_string(&path).expect("read the new settings");
        let json: serde_json::Value = serde_json::from_str(&raw).expect("valid JSON");
        assert_eq!(json["version"], 2);
        assert_eq!(json["permanent_delete_ack"], true);
        assert_eq!(json["permanent_delete_regenerable"], true);
        assert_eq!(json["dry_run_default"], false);
        assert_eq!(json["log_retention_days"], 30);
        assert_eq!(json["language"], "en");
        assert_eq!(json["corrupt_recovered"], false);

        let reloaded = settings::load(&directory);
        assert_eq!(reloaded, acknowledged);
        assert!(
            !reloaded.corrupt_recovered,
            "a fresh file must not raise the corrupt notice"
        );
    }

    #[test]
    fn a_portable_build_rejects_the_toggle_without_writing() {
        use crate::autostart::test_support::FakeRunKey;
        use crate::cleaner::test_support::TempFixture;

        let fixture = TempFixture::new("autostart-portable-command");
        let executable = fixture.join("Void.exe");
        std::fs::write(&executable, b"").expect("write Void.exe");
        let key = FakeRunKey::default();

        let error = apply_autostart(&key, &executable, true)
            .expect_err("a portable build must refuse the toggle");

        assert!(error.contains("installed build"), "{error}");
        assert_eq!(
            key.stored(),
            None,
            "a refused toggle must not write the Run value"
        );
    }

    #[test]
    fn an_installed_build_applies_and_reports_the_toggle() {
        use crate::autostart::test_support::FakeRunKey;
        use crate::cleaner::test_support::TempFixture;

        let fixture = TempFixture::new("autostart-installed-command");
        let executable = fixture.join("Void.exe");
        std::fs::write(&executable, b"").expect("write Void.exe");
        std::fs::write(fixture.join("uninstall.exe"), b"").expect("write uninstall.exe");
        let key = FakeRunKey::default();

        let status = apply_autostart(&key, &executable, true).expect("enable autostart");

        assert_eq!(
            status,
            AutostartStatus {
                available: true,
                enabled: Some(true),
            }
        );
        assert_eq!(key.stored(), Some(format!("\"{}\"", executable.display())));

        let status = apply_autostart(&key, &executable, false).expect("disable autostart");

        assert_eq!(status.enabled, Some(false));
        assert_eq!(key.stored(), None);
    }

    #[test]
    fn a_registry_error_is_reported_as_a_command_error() {
        use crate::autostart::test_support::FakeRunKey;
        use crate::cleaner::test_support::TempFixture;

        let fixture = TempFixture::new("autostart-write-error");
        let executable = fixture.join("Void.exe");
        std::fs::write(&executable, b"").expect("write Void.exe");
        std::fs::write(fixture.join("uninstall.exe"), b"").expect("write uninstall.exe");
        let key = FakeRunKey {
            fail_write: true,
            ..FakeRunKey::default()
        };

        let error = apply_autostart(&key, &executable, true).expect_err("write is denied");

        assert!(error.contains("Windows startup entry"), "{error}");
        assert!(error.contains("write denied"), "{error}");
        assert_eq!(key.stored(), None);
    }

    #[test]
    fn categories_command_matches_the_registry() {
        let result = categories();

        assert_eq!(result.len(), 10);
        assert_eq!(result.len(), CATEGORIES.len());

        let ids: Vec<&str> = result.iter().map(|category| category.id.as_str()).collect();
        let registry_ids: Vec<&str> = CATEGORIES.iter().map(|category| category.id).collect();
        assert_eq!(ids, registry_ids);

        assert!(
            result
                .iter()
                .any(|category| category.risk == "caution" && !category.default_selected),
            "at least one category must be cautionary and unselected by default"
        );
        assert!(
            result.iter().all(|category| {
                let def = CATEGORIES
                    .iter()
                    .find(|def| def.id == category.id)
                    .expect("registry entry");
                category.permanent_safe == def.permanent_safe
            }),
            "the command must expose the registry flag unchanged"
        );
        assert!(
            !result
                .iter()
                .find(|category| category.id == "user_temp")
                .expect("user_temp")
                .permanent_safe,
            "temporary files can hold unsaved work and are never permanent-safe"
        );
    }
}
