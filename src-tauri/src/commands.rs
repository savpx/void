//! Tauri commands for the read-only scan.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use crate::scanner::{
    CATEGORIES, CategoryDef, KnownFolders, PROGRESS_INTERVAL, RealFs, Risk, ScanResult, scan_all,
};

/// Serialized category metadata exposed to the frontend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CategoryInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    pub risk: String,
    pub default_selected: bool,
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
        }
    }
}

/// Return the fixed category registry in display order.
#[tauri::command]
pub fn categories() -> Vec<CategoryInfo> {
    CATEGORIES.iter().map(CategoryInfo::from).collect()
}

/// Shared state for the currently running scan.
#[derive(Debug, Default)]
pub struct ScanState {
    pub cancel: Arc<AtomicBool>,
    pub running: Arc<AtomicBool>,
}

/// Clears the running flag on success, error or unwind.
struct RunningGuard {
    running: Arc<AtomicBool>,
}

impl Drop for RunningGuard {
    fn drop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
    }
}

/// Claim the single scan slot. Returns `None` while another scan is running.
fn try_start_scan(running: &Arc<AtomicBool>) -> Option<RunningGuard> {
    if running.swap(true, Ordering::SeqCst) {
        None
    } else {
        Some(RunningGuard {
            running: Arc::clone(running),
        })
    }
}

/// Start a scan transaction: claim the slot first, then reset the cancel
/// flag. A rejected second scan must not disturb the active scan's flag.
fn begin_scan(state: &ScanState) -> Result<RunningGuard, String> {
    let Some(guard) = try_start_scan(&state.running) else {
        return Err("a scan is already running".to_string());
    };
    state.cancel.store(false, Ordering::SeqCst);
    Ok(guard)
}

/// Run a full scan on the blocking pool and stream throttled progress events.
#[tauri::command]
pub async fn scan(app: AppHandle, state: State<'_, ScanState>) -> Result<ScanResult, String> {
    let guard = begin_scan(&state)?;

    let cancel = Arc::clone(&state.cancel);
    let last_emit = Mutex::new(None::<Instant>);

    let result = tauri::async_runtime::spawn_blocking(move || {
        // Hold the scan slot for the whole blocking walk. If the webview
        // reloads and drops the command future, this closure and its guard
        // keep running, so a second scan is still rejected.
        let _guard = guard;

        let fs = RealFs;
        let known = KnownFolders::resolve();

        scan_all(&fs, &known, &cancel, &|progress| {
            let mut last_emit = last_emit.lock().expect("progress throttle poisoned");
            let should_emit =
                last_emit.is_none_or(|previous: Instant| previous.elapsed() >= PROGRESS_INTERVAL);
            if should_emit {
                *last_emit = Some(Instant::now());
                let _ = app.emit("scan://progress", &progress);
            }
        })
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
    }
}
