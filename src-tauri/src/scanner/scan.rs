//! Read-only scanner.
//!
//! Scans the fixed category registry with metadata only, never opening file
//! contents, never following reparse points and never hydrating cloud
//! placeholders. Deletion is intentionally absent from this module.

use std::collections::{HashSet, VecDeque};
use std::io::ErrorKind;
use std::ops::ControlFlow;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::category::CATEGORIES;
use super::fsops::{DirEntryInfo, EntryKind, FileOps, RecycleBinProvider};
use super::paths::KnownFolders;

/// Errors recorded per category before the list is capped.
pub const MAX_ERRORS_PER_CATEGORY: usize = 5;

/// Bounded worker pool for categories.
const MAX_WORKERS: usize = 4;

/// Cancellation is checked at least this often while walking.
const CANCEL_CHECK_INTERVAL: u64 = 256;

/// Progress is reported at least this often while walking.
const WALK_PROGRESS_INTERVAL: u64 = 1000;

/// Matches the UI's pending-row timeout. A probe slower than this is discarded.
pub const RECYCLE_BIN_TIMEOUT_MS: u64 = 5_000;

/// Chromium-based cache directories inside each browser profile.
const CHROMIUM_CACHE_DIRS: &[&str] = &["Cache", "Code Cache", "GPUCache"];

/// Per-category scan result.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanItem {
    pub category_id: String,
    pub bytes: u64,
    pub files: u64,
    pub skipped: u64,
    pub errors: Vec<String>,
    /// The Recycle Bin is measured on its own worker after the scan returns.
    /// This flag is true only for that row until the update arrives.
    #[serde(default)]
    pub pending: bool,
    /// Wall time spent in this category. Benchmark instrumentation; it is not
    /// part of the serialized command result.
    #[serde(skip)]
    pub duration_ms: u64,
}

impl ScanItem {
    /// Empty result for a category that was not reached.
    pub fn empty(category_id: impl Into<String>) -> Self {
        Self {
            category_id: category_id.into(),
            ..Self::default()
        }
    }
}

/// Result of a full scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanResult {
    pub items: Vec<ScanItem>,
    pub total_bytes: u64,
    /// Files found in filesystem categories. Recycle Bin items are deliberately
    /// excluded; they are shown only on the Recycle Bin row.
    pub total_files: u64,
    pub duration_ms: u64,
    pub scanned_at_ms: u64,
    pub cancelled: bool,
}

/// Progress payload emitted while a scan runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Progress {
    pub category_id: String,
    pub bytes: u64,
    pub files: u64,
    pub completed: usize,
    pub total: usize,
    /// True only for the event emitted when a category finishes. The completed
    /// count changes only on these events.
    #[serde(default)]
    pub finished: bool,
}

/// Roots resolved for one category, plus non-fatal problems found while
/// resolving them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct RootPlan {
    pub roots: Vec<PathBuf>,
    pub errors: Vec<String>,
}

/// Paths that the scanner must never walk, regardless of category.
#[derive(Debug, Clone, Default)]
pub(crate) struct Denylist {
    denied: Vec<String>,
    exact: Vec<String>,
}

impl Denylist {
    /// Build the denylist from resolved known folders. Missing folders simply
    /// contribute no entry.
    pub(crate) fn new(known: &KnownFolders) -> Self {
        let mut denied = Vec::new();
        let mut exact = Vec::new();

        for path in [
            &known.windows,
            &known.program_files,
            &known.program_files_x86,
        ]
        .into_iter()
        .flatten()
        {
            push_key(&mut denied, path);
        }

        // The profile, Roaming AppData, Local AppData and ProgramData roots
        // themselves are off limits, but their subdirectories are where the
        // allowed caches live.
        for path in [
            &known.profile,
            &known.roaming_app_data,
            &known.local_app_data,
            &known.program_data,
        ]
        .into_iter()
        .flatten()
        {
            push_key(&mut exact, path);
        }

        let personal = [
            ("Desktop", &known.desktop),
            ("Documents", &known.documents),
            ("Downloads", &known.downloads),
            ("Pictures", &known.pictures),
            ("Videos", &known.videos),
            ("Music", &known.music),
        ];
        for (name, path) in personal {
            if let Some(path) = path {
                push_key(&mut denied, path);
            } else if let Some(profile) = &known.profile {
                push_key(&mut denied, &profile.join(name));
            }
        }

        if let Some(path) = &known.onedrive {
            push_key(&mut denied, path);
        } else if let Some(profile) = &known.profile {
            push_key(&mut denied, &profile.join("OneDrive"));
        }

        Self { denied, exact }
    }

    /// Whether `path` is a filesystem root, a denied root itself, or below
    /// one. `path` is normalised lexically: `.` and `..` components and
    /// drive-relative or UNC roots are resolved without touching the disk.
    pub(crate) fn is_denied(&self, path: &Path) -> bool {
        let normalized = normalize_path(path);
        if normalized.is_root {
            return true;
        }

        let key = normalized.key;
        if self.exact.contains(&key) {
            return true;
        }

        self.denied.iter().any(|denied| {
            if key == *denied {
                return true;
            }
            let boundary = if denied.ends_with('\\') {
                denied.clone()
            } else {
                format!("{denied}\\")
            };
            key.starts_with(&boundary)
        })
    }
}

/// Resolve the roots for a category through [`KnownFolders`]. Browser and app
/// caches are expanded by visiting profile parents through `fs`; missing
/// directories yield empty roots, not errors.
pub(crate) fn resolve_roots(id: &str, known: &KnownFolders, fs: &dyn FileOps) -> RootPlan {
    let mut plan = RootPlan::default();

    match id {
        "user_temp" => push_root(&mut plan, known.temp.clone()),
        "wer_reports" => push_root(&mut plan, local(known, r"Microsoft\Windows\WER")),
        "crash_dumps" => push_root(&mut plan, local(known, "CrashDumps")),
        "chrome_cache" => expand_profiles(
            fs,
            local(known, r"Google\Chrome\User Data"),
            CHROMIUM_CACHE_DIRS,
            &mut plan,
        ),
        "edge_cache" => expand_profiles(
            fs,
            local(known, r"Microsoft\Edge\User Data"),
            CHROMIUM_CACHE_DIRS,
            &mut plan,
        ),
        "firefox_cache" => expand_profiles(
            fs,
            local(known, r"Mozilla\Firefox\Profiles"),
            &["cache2"],
            &mut plan,
        ),
        "app_caches" => {
            for parent in [
                roaming(known, "discord"),
                roaming(known, "Slack"),
                roaming(known, r"Microsoft\Teams"),
            ]
            .into_iter()
            .flatten()
            {
                add_app_cache_roots(fs, &parent, &mut plan);
            }
            if let Some(parent) = local(
                known,
                r"Packages\MSTeams_8wekyb3d8bbwe\LocalCache\Microsoft\MSTeams",
            ) {
                add_app_cache_roots(fs, &parent, &mut plan);
                // New Teams runs on WebView2, which keeps its profile one
                // level deeper than the package cache root.
                add_app_cache_roots(fs, &parent.join("EBWebView"), &mut plan);
            }
        }
        "package_caches" => {
            for root in [
                local(known, "npm-cache"),
                local(known, r"pip\Cache"),
                local(known, r"NuGet\v3-cache"),
                known
                    .profile
                    .as_ref()
                    .map(|profile| profile.join(r".cargo\registry\cache")),
            ]
            .into_iter()
            .flatten()
            {
                push_root(&mut plan, Some(root));
            }
        }
        "thumbnails" => {
            expand_thumbnails(fs, local(known, r"Microsoft\Windows\Explorer"), &mut plan)
        }
        "recycle_bin" => {}
        _ => {}
    }

    let mut seen = HashSet::new();
    plan.roots.retain(|root| seen.insert(root.clone()));
    plan
}

/// Scan explicit roots for one category. Used by tests and by [`scan_all`]
/// after roots have been resolved and checked against the denylist. It is
/// crate-private so the future cleaner cannot call the unchecked walk.
pub(crate) fn scan_roots<F: FileOps + Sync>(
    category_id: &str,
    roots: &[PathBuf],
    fs: &F,
    cancel: &AtomicBool,
    on_progress: &(dyn Fn(Progress) + Sync),
) -> ScanItem {
    let mut item = ScanItem::empty(category_id);

    walk_roots(fs, roots, cancel, &mut item, &|current| {
        on_progress(Progress {
            category_id: current.category_id.clone(),
            bytes: current.bytes,
            files: current.files,
            completed: 0,
            total: 1,
            finished: false,
        });
    });

    on_progress(Progress {
        category_id: item.category_id.clone(),
        bytes: item.bytes,
        files: item.files,
        completed: 1,
        total: 1,
        finished: true,
    });

    item
}

/// Scan every category in the registry and return all items, including empty
/// ones. Categories run on a bounded pool; every walk checks the cancel flag.
pub fn scan_all<F: FileOps + Sync>(
    fs: &F,
    known: &KnownFolders,
    cancel: &AtomicBool,
    on_progress: &(dyn Fn(Progress) + Sync),
) -> ScanResult {
    let started_at_ms = unix_millis();
    let started = Instant::now();
    let deny = Denylist::new(known);
    let context = ScanContext {
        fs,
        known,
        deny: &deny,
        cancel,
        on_progress,
        completed: AtomicUsize::new(0),
        total: CATEGORIES.len(),
    };

    let queue = Mutex::new((0..CATEGORIES.len()).collect::<VecDeque<_>>());
    let (sender, receiver) = mpsc::channel::<(usize, ScanItem)>();
    let mut results: Vec<Option<ScanItem>> = (0..CATEGORIES.len()).map(|_| None).collect();

    std::thread::scope(|scope| {
        for _ in 0..MAX_WORKERS.min(CATEGORIES.len()) {
            let sender = sender.clone();
            let queue = &queue;
            let context = &context;
            scope.spawn(move || {
                loop {
                    if cancel.load(Ordering::SeqCst) {
                        break;
                    }
                    let Some(index) = queue.lock().expect("scan queue poisoned").pop_front() else {
                        break;
                    };
                    let item = context.scan(index);
                    if sender.send((index, item)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(sender);

        for (index, item) in receiver {
            if item.pending {
                // The Recycle Bin probe is still running. It is not a filesystem
                // location, so it does not advance the completed counter.
                results[index] = Some(item);
                continue;
            }
            let completed = context.completed.fetch_add(1, Ordering::SeqCst) + 1;
            on_progress(Progress {
                category_id: item.category_id.clone(),
                bytes: item.bytes,
                files: item.files,
                completed,
                total: CATEGORIES.len(),
                finished: true,
            });
            results[index] = Some(item);
        }
    });

    let items = results
        .into_iter()
        .enumerate()
        .map(|(index, item)| item.unwrap_or_else(|| ScanItem::empty(CATEGORIES[index].id)))
        .collect::<Vec<_>>();
    let total_bytes = items.iter().map(|item| item.bytes).sum();
    let total_files = items
        .iter()
        .filter(|item| item.category_id != "recycle_bin")
        .map(|item| item.files)
        .sum();

    ScanResult {
        items,
        total_bytes,
        total_files,
        duration_ms: elapsed_ms(started),
        scanned_at_ms: started_at_ms,
        cancelled: cancel.load(Ordering::SeqCst),
    }
}

struct ScanContext<'a, F: FileOps + Sync> {
    fs: &'a F,
    known: &'a KnownFolders,
    deny: &'a Denylist,
    cancel: &'a AtomicBool,
    on_progress: &'a (dyn Fn(Progress) + Sync),
    completed: AtomicUsize,
    total: usize,
}

impl<F: FileOps + Sync> ScanContext<'_, F> {
    fn scan(&self, index: usize) -> ScanItem {
        let started = Instant::now();
        let id = CATEGORIES[index].id;
        if id == "recycle_bin" {
            // The shell query can take many seconds on a large bin. Leave the
            // row pending; the command starts the probe after this scan.
            let mut item = ScanItem::empty("recycle_bin");
            item.pending = true;
            item.duration_ms = 0;
            return item;
        }

        let mut plan = resolve_roots(id, self.known, self.fs);
        let mut roots = Vec::with_capacity(plan.roots.len());
        let mut excluded_roots = 0u64;
        for root in plan.roots.drain(..) {
            if self.deny.is_denied(&root) {
                // Denylisted roots are a correct outcome, not a failure.
                excluded_roots += 1;
            } else {
                roots.push(root);
            }
        }

        let forward = |progress: Progress| {
            // Read the live counter: another category may have finished while
            // this one is still walking. `completed` changes only on a
            // finished event, but it must not be a stale snapshot.
            (self.on_progress)(Progress {
                completed: self.completed.load(Ordering::Relaxed),
                total: self.total,
                ..progress
            });
        };

        // Tell the UI which category is being scanned before the first file.
        forward(Progress {
            category_id: id.to_string(),
            bytes: 0,
            files: 0,
            completed: 0,
            total: 0,
            finished: false,
        });

        let mut item = scan_roots(id, &roots, self.fs, self.cancel, &forward);
        item.skipped += excluded_roots;

        if !plan.errors.is_empty() {
            item.errors.extend(plan.errors);
            item.errors.truncate(MAX_ERRORS_PER_CATEGORY);
        }

        item.duration_ms = elapsed_ms(started);
        item
    }
}

/// Result pushed once the asynchronous Recycle Bin probe finishes. The
/// `scanned_at_ms` value matches `ScanResult::scanned_at_ms` so the UI can
/// ignore a late update from an older scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecycleBinUpdate {
    pub scanned_at_ms: u64,
    pub item: ScanItem,
}

/// Single-flight state for the asynchronous Recycle Bin probe.
///
/// At most one shell query may run across the app. A scan registers itself as
/// waiting when it starts the probe; [`timeout`](Self::timeout) is the
/// authoritative 5 s cutoff, and a late result is discarded by
/// [`finish`](Self::finish) instead of being emitted.
#[derive(Debug, Default)]
pub struct RecycleBinProbe {
    running: AtomicBool,
    waiting: Mutex<Option<u64>>,
}

impl RecycleBinProbe {
    /// Claim the single probe slot and register `scanned_at_ms` as waiting.
    /// Returns false when another probe is already in flight.
    pub fn begin(&self, scanned_at_ms: u64) -> bool {
        if self
            .running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return false;
        }
        *self.waiting.lock().expect("bin probe state") = Some(scanned_at_ms);
        true
    }

    /// Stop waiting for a scan. Returns true when it was still waiting.
    pub fn timeout(&self, scanned_at_ms: u64) -> bool {
        let mut waiting = self.waiting.lock().expect("bin probe state");
        if *waiting == Some(scanned_at_ms) {
            *waiting = None;
            true
        } else {
            false
        }
    }

    /// Release the single-flight slot. Returns true only when the result still
    /// belongs to a scan that is waiting for it and the probe was fast enough.
    pub fn finish(&self, scanned_at_ms: u64, slow: bool) -> bool {
        let mut waiting = self.waiting.lock().expect("bin probe state");
        let applies = !slow && *waiting == Some(scanned_at_ms);
        if *waiting == Some(scanned_at_ms) {
            *waiting = None;
        }
        drop(waiting);
        self.running.store(false, Ordering::SeqCst);
        applies
    }
}

/// Query the Recycle Bin on the current thread and build its completed row.
pub fn probe_recycle_bin(provider: &dyn RecycleBinProvider) -> ScanItem {
    let started = Instant::now();
    let mut item = ScanItem::empty("recycle_bin");

    match provider.query() {
        Ok(info) => {
            item.bytes = info.bytes;
            item.files = info.items;
        }
        Err(error) => record_error(
            &mut item.errors,
            shortened(format!("Recycle Bin query failed: {error}")),
        ),
    }

    item.pending = false;
    item.duration_ms = elapsed_ms(started);
    item
}

/// Scan the filesystem categories and start the Recycle Bin probe on its own
/// worker. Returns as soon as the filesystem scan is done; `on_bin` runs later
/// with the completed Recycle Bin row.
///
/// The command forwards that value as the `scan://recycle-bin` event. A scan
/// that fails to spawn the worker leaves the row pending, and the UI shows
/// "not measured" after its timeout.
pub fn scan_all_with_bin<F, P, B>(
    fs: &F,
    known: &KnownFolders,
    cancel: &AtomicBool,
    probe: Arc<RecycleBinProbe>,
    bin: P,
    on_progress: &(dyn Fn(Progress) + Sync),
    on_bin: B,
) -> ScanResult
where
    F: FileOps + Sync,
    P: RecycleBinProvider + 'static,
    B: Fn(RecycleBinUpdate) + Send + Sync + 'static,
{
    let result = scan_all(fs, known, cancel, on_progress);
    let scanned_at_ms = result.scanned_at_ms;

    // Single-flight: a scan that finds the probe busy leaves its row pending
    // and never starts a second shell query.
    if !probe.begin(scanned_at_ms) {
        return result;
    }

    let thread_probe = Arc::clone(&probe);
    let spawned = std::thread::Builder::new()
        .name("void-recycle-bin".to_string())
        .spawn(move || {
            let item = probe_recycle_bin(&bin);
            let slow = item.duration_ms >= RECYCLE_BIN_TIMEOUT_MS;
            if thread_probe.finish(scanned_at_ms, slow) {
                on_bin(RecycleBinUpdate {
                    scanned_at_ms,
                    item,
                });
            }
        });

    if spawned.is_err() {
        // No thread means no result ever; release the slot so a later scan can
        // try again. The row stays pending and times out to "not measured".
        probe.finish(scanned_at_ms, true);
    }

    result
}

fn walk_roots<F: FileOps>(
    fs: &F,
    roots: &[PathBuf],
    cancel: &AtomicBool,
    item: &mut ScanItem,
    progress: &dyn Fn(&ScanItem),
) {
    let mut stack = Vec::new();

    for root in roots {
        if cancel.load(Ordering::SeqCst) {
            return;
        }
        match fs.metadata(root) {
            Ok(meta) if fs.is_reparse_point(&meta) => item.skipped += 1,
            Ok(meta) if meta.kind == EntryKind::File => {
                item.bytes = item.bytes.saturating_add(meta.len);
                item.files += 1;
            }
            Ok(meta) if meta.kind == EntryKind::Directory => stack.push(root.clone()),
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => record_error(&mut item.errors, short_error(root, &error)),
        }
    }

    let mut seen: u64 = 0;
    while let Some(directory) = stack.pop() {
        if cancel.load(Ordering::SeqCst) {
            return;
        }

        let result = {
            let mut visit = |entry: DirEntryInfo| -> ControlFlow<()> {
                seen += 1;
                if seen.is_multiple_of(CANCEL_CHECK_INTERVAL) && cancel.load(Ordering::SeqCst) {
                    return ControlFlow::Break(());
                }
                if seen.is_multiple_of(WALK_PROGRESS_INTERVAL) {
                    progress(item);
                }

                if fs.is_reparse_point(&entry.meta) {
                    item.skipped += 1;
                    return ControlFlow::Continue(());
                }

                match entry.meta.kind {
                    EntryKind::File => {
                        item.bytes = item.bytes.saturating_add(entry.meta.len);
                        item.files += 1;
                    }
                    EntryKind::Directory => stack.push(entry.path),
                    EntryKind::Other => {}
                }

                ControlFlow::Continue(())
            };

            fs.for_each_entry(&directory, &mut visit)
        };

        if let Err(error) = result {
            if error.kind() == ErrorKind::NotFound {
                // The directory vanished between enumeration and listing.
                // This is normal in %TEMP% and is not a failure.
            } else {
                item.skipped += 1;
                record_error(&mut item.errors, short_error(&directory, &error));
            }
        }

        if cancel.load(Ordering::SeqCst) {
            return;
        }
    }
}

fn local(known: &KnownFolders, relative: &str) -> Option<PathBuf> {
    known
        .local_app_data
        .as_ref()
        .map(|base| base.join(relative))
}

fn roaming(known: &KnownFolders, relative: &str) -> Option<PathBuf> {
    known
        .roaming_app_data
        .as_ref()
        .map(|base| base.join(relative))
}

fn push_root(plan: &mut RootPlan, root: Option<PathBuf>) {
    if let Some(root) = root {
        plan.roots.push(root);
    }
}

fn expand_profiles(
    fs: &dyn FileOps,
    parent: Option<PathBuf>,
    subdirectories: &[&str],
    plan: &mut RootPlan,
) {
    let Some(parent) = parent else {
        return;
    };

    match fs.metadata(&parent) {
        Ok(meta) if meta.kind == EntryKind::Directory && !fs.is_reparse_point(&meta) => {
            expand_children(fs, &parent, subdirectories, plan);
        }
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => plan.errors.push(short_error(&parent, &error)),
    }
}

fn expand_children(fs: &dyn FileOps, parent: &Path, subdirectories: &[&str], plan: &mut RootPlan) {
    let result = {
        let mut visit = |entry: DirEntryInfo| -> ControlFlow<()> {
            if entry.meta.kind == EntryKind::Directory && !fs.is_reparse_point(&entry.meta) {
                for subdirectory in subdirectories {
                    plan.roots.push(entry.path.join(subdirectory));
                }
            }
            ControlFlow::Continue(())
        };
        fs.for_each_entry(parent, &mut visit)
    };

    match result {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => plan.errors.push(short_error(parent, &error)),
    }
}

fn add_app_cache_roots(fs: &dyn FileOps, parent: &Path, plan: &mut RootPlan) {
    match fs.metadata(parent) {
        Ok(meta) if meta.kind == EntryKind::Directory && !fs.is_reparse_point(&meta) => {
            // Chat apps keep some cache directories directly under the app
            // folder and some inside per-version or per-profile children.
            for subdirectory in CHROMIUM_CACHE_DIRS {
                plan.roots.push(parent.join(subdirectory));
            }
            expand_children(fs, parent, CHROMIUM_CACHE_DIRS, plan);
        }
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => plan.errors.push(short_error(parent, &error)),
    }
}

fn expand_thumbnails(fs: &dyn FileOps, parent: Option<PathBuf>, plan: &mut RootPlan) {
    let Some(parent) = parent else {
        return;
    };

    match fs.metadata(&parent) {
        Ok(meta) if meta.kind == EntryKind::Directory && !fs.is_reparse_point(&meta) => {
            let result = {
                let mut visit = |entry: DirEntryInfo| -> ControlFlow<()> {
                    if entry.meta.kind != EntryKind::File || fs.is_reparse_point(&entry.meta) {
                        return ControlFlow::Continue(());
                    }
                    let Some(name) = entry.path.file_name().and_then(|name| name.to_str()) else {
                        return ControlFlow::Continue(());
                    };
                    let name = name.to_ascii_lowercase();
                    if name.starts_with("thumbcache_") && name.ends_with(".db") {
                        plan.roots.push(entry.path);
                    }
                    ControlFlow::Continue(())
                };
                fs.for_each_entry(&parent, &mut visit)
            };

            if let Err(error) = result
                && error.kind() != ErrorKind::NotFound
            {
                plan.errors.push(short_error(&parent, &error));
            }
        }
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => plan.errors.push(short_error(&parent, &error)),
    }
}

fn record_error(errors: &mut Vec<String>, message: String) {
    if errors.len() < MAX_ERRORS_PER_CATEGORY {
        errors.push(message);
    }
}

fn short_error(path: &Path, error: &std::io::Error) -> String {
    shortened(format!("{}: {error}", path.display()))
}

fn shortened(message: String) -> String {
    const LIMIT: usize = 240;
    if message.chars().count() <= LIMIT {
        return message;
    }
    let mut shortened: String = message.chars().take(LIMIT).collect();
    shortened.push_str("...");
    shortened
}

pub(crate) struct NormalizedPath {
    pub(crate) key: String,
    pub(crate) is_root: bool,
}

/// Lexically normalise a path without touching the filesystem.
///
/// Resolves `.` and `..`, treats drive-relative paths such as `C:foo` as
/// rooted at `C:\`, unwraps `\\?\` verbatim prefixes, and marks drive and UNC
/// share roots so the denylist can reject them.
pub(crate) fn normalize_path(path: &Path) -> NormalizedPath {
    let mut prefix: Option<String> = None;
    let mut parts: Vec<String> = Vec::new();
    let mut rooted = false;

    for component in path.components() {
        match component {
            Component::Prefix(value) => {
                rooted = true;
                prefix = Some(match value.kind() {
                    Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
                        format!("{}:\\", char::from(letter).to_ascii_lowercase())
                    }
                    Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => format!(
                        "\\\\{}\\{}",
                        server.to_string_lossy(),
                        share.to_string_lossy()
                    ),
                    Prefix::Verbatim(name) => name.to_string_lossy().into_owned(),
                    Prefix::DeviceNS(name) => format!("\\\\.\\{}", name.to_string_lossy()),
                });
            }
            Component::RootDir => rooted = true,
            Component::CurDir => {}
            Component::ParentDir => {
                parts.pop();
            }
            Component::Normal(name) => parts.push(name.to_string_lossy().into_owned()),
        }
    }

    let key = match prefix {
        Some(prefix) if parts.is_empty() => prefix,
        Some(prefix) if prefix.ends_with('\\') => format!("{prefix}{}", parts.join("\\")),
        Some(prefix) => format!("{prefix}\\{}", parts.join("\\")),
        None => parts.join("\\"),
    };

    NormalizedPath {
        key: key.to_ascii_lowercase(),
        is_root: rooted && parts.is_empty(),
    }
}

/// Case-insensitive lexically normalised key for path containment checks.
pub(crate) fn path_key(path: &Path) -> String {
    normalize_path(path).key
}

fn push_key(denied: &mut Vec<String>, path: &Path) {
    let key = normalize_path(path).key;
    if !denied.contains(&key) {
        denied.push(key);
    }
}

fn unix_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// Progress events are throttled by the caller; keep the interval here so the
/// command and future callers agree.
pub const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::sync::{Arc, Condvar, Mutex, mpsc};
    use std::time::Duration;

    use super::*;
    use crate::scanner::fsops::{
        DirEntryInfo, FILE_ATTRIBUTE_REPARSE_POINT, FileMeta, RecycleBinInfo, RecycleBinProvider,
    };

    type Gate = Option<(PathBuf, usize, Arc<(Mutex<bool>, Condvar)>)>;

    #[derive(Default)]
    struct FakeFs {
        children: HashMap<PathBuf, Vec<PathBuf>>,
        metadata: HashMap<PathBuf, FileMeta>,
        unreadable: HashSet<PathBuf>,
        not_found: HashSet<PathBuf>,
        recycle: RecycleBinInfo,
        panic_on_bin_query: bool,
        entry_error: Option<(PathBuf, usize)>,
        cancel_after: Option<(PathBuf, usize, Arc<AtomicBool>)>,
        visited: Option<Arc<AtomicUsize>>,
        /// Block after visiting `after` entries until the flag is set. Used to
        /// force one category to outlive the others in progress tests.
        gate: Gate,
    }

    impl FakeFs {
        fn new() -> Self {
            Self::default()
        }

        fn with_file(mut self, path: &str, len: u64) -> Self {
            let path = Path::new(path);
            if let Some(parent) = path.parent() {
                self.ensure_dir(parent);
                self.add_child(parent, path);
            }
            self.metadata.insert(
                path.to_path_buf(),
                FileMeta {
                    kind: EntryKind::File,
                    len,
                    attributes: 0,
                },
            );
            self
        }

        fn with_reparse_dir(mut self, path: &str) -> Self {
            let path = Path::new(path);
            if let Some(parent) = path.parent() {
                self.ensure_dir(parent);
                self.add_child(parent, path);
            }
            self.children.entry(path.to_path_buf()).or_default();
            self.metadata.insert(
                path.to_path_buf(),
                FileMeta {
                    kind: EntryKind::Directory,
                    len: 0,
                    attributes: FILE_ATTRIBUTE_REPARSE_POINT,
                },
            );
            self
        }

        fn with_unreadable_dir(mut self, path: &str) -> Self {
            let path = Path::new(path);
            self.ensure_dir(path);
            self.unreadable.insert(path.to_path_buf());
            self
        }

        fn with_vanished_dir(mut self, path: &str) -> Self {
            let path = Path::new(path);
            self.ensure_dir(path);
            self.not_found.insert(path.to_path_buf());
            self
        }

        fn with_panicking_bin(mut self) -> Self {
            self.panic_on_bin_query = true;
            self
        }

        fn with_many_files(mut self, parent: &str, count: usize) -> Self {
            let parent = Path::new(parent);
            self.ensure_dir(parent);

            let mut paths = Vec::with_capacity(count);
            for index in 0..count {
                let path = parent.join(format!("file_{index}.tmp"));
                self.metadata.insert(
                    path.clone(),
                    FileMeta {
                        kind: EntryKind::File,
                        len: 1,
                        attributes: 0,
                    },
                );
                paths.push(path);
            }
            self.children
                .entry(parent.to_path_buf())
                .or_default()
                .extend(paths);

            self
        }

        fn with_entry_error(mut self, path: &str, after: usize) -> Self {
            self.entry_error = Some((PathBuf::from(path), after));
            self
        }

        fn with_cancel_after(mut self, path: &str, after: usize, cancel: Arc<AtomicBool>) -> Self {
            self.cancel_after = Some((PathBuf::from(path), after, cancel));
            self
        }

        fn with_visited_counter(mut self, visited: Arc<AtomicUsize>) -> Self {
            self.visited = Some(visited);
            self
        }

        fn with_gate(
            mut self,
            path: &str,
            after: usize,
            released: Arc<(Mutex<bool>, Condvar)>,
        ) -> Self {
            self.gate = Some((PathBuf::from(path), after, released));
            self
        }

        fn ensure_dir(&mut self, path: &Path) {
            if path.as_os_str().is_empty() {
                return;
            }
            self.metadata.entry(path.to_path_buf()).or_insert(FileMeta {
                kind: EntryKind::Directory,
                len: 0,
                attributes: 0,
            });
            self.children.entry(path.to_path_buf()).or_default();

            if let Some(parent) = path.parent()
                && !parent.as_os_str().is_empty()
                && parent != path
            {
                self.ensure_dir(parent);
                self.add_child(parent, path);
            }
        }

        fn add_child(&mut self, parent: &Path, child: &Path) {
            let children = self.children.entry(parent.to_path_buf()).or_default();
            if !children.iter().any(|existing| existing == child) {
                children.push(child.to_path_buf());
            }
        }
    }

    impl FileOps for FakeFs {
        fn for_each_entry(
            &self,
            path: &Path,
            visit: &mut dyn FnMut(DirEntryInfo) -> ControlFlow<()>,
        ) -> std::io::Result<()> {
            if self.unreadable.contains(path) {
                return Err(std::io::Error::new(
                    ErrorKind::PermissionDenied,
                    "access denied",
                ));
            }
            if self.not_found.contains(path) {
                return Err(std::io::Error::new(ErrorKind::NotFound, "vanished"));
            }
            let Some(children) = self.children.get(path) else {
                return Err(std::io::Error::new(ErrorKind::NotFound, "not found"));
            };

            let mut seen = 0usize;
            for child in children {
                if let Some((error_path, after)) = &self.entry_error
                    && error_path == path
                    && seen == *after
                {
                    return Err(std::io::Error::other("entry metadata could not be read"));
                }

                let Some(meta) = self.metadata.get(child) else {
                    continue;
                };
                seen += 1;
                if let Some(visited) = &self.visited {
                    visited.fetch_add(1, Ordering::SeqCst);
                }

                if visit(DirEntryInfo {
                    path: child.clone(),
                    meta: *meta,
                })
                .is_break()
                {
                    return Ok(());
                }

                if let Some((gate_path, after, released)) = &self.gate
                    && gate_path == path
                    && seen == *after
                {
                    let (released, wake) = &**released;
                    let mut released = released.lock().expect("gate");
                    while !*released {
                        released = wake.wait(released).expect("gate wait");
                    }
                }

                if let Some((cancel_path, after, cancel)) = &self.cancel_after
                    && cancel_path == path
                    && seen == *after
                {
                    cancel.store(true, Ordering::SeqCst);
                }
            }

            Ok(())
        }

        fn metadata(&self, path: &Path) -> std::io::Result<FileMeta> {
            self.metadata
                .get(path)
                .copied()
                .ok_or_else(|| std::io::Error::new(ErrorKind::NotFound, "not found"))
        }

        fn query_recycle_bin(&self) -> std::io::Result<RecycleBinInfo> {
            if self.panic_on_bin_query {
                panic!("scan_all must not query the Recycle Bin");
            }
            Ok(self.recycle)
        }
    }

    struct StaticBin(RecycleBinInfo);

    impl RecycleBinProvider for StaticBin {
        fn query(&self) -> std::io::Result<RecycleBinInfo> {
            Ok(self.0)
        }
    }

    struct SlowBin {
        calls: Arc<AtomicUsize>,
        started: mpsc::Sender<()>,
        release: Arc<(Mutex<bool>, Condvar)>,
        info: RecycleBinInfo,
    }

    impl RecycleBinProvider for SlowBin {
        fn query(&self) -> std::io::Result<RecycleBinInfo> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let _ = self.started.send(());
            let (released, wake) = &*self.release;
            let mut released = released.lock().expect("release");
            while !*released {
                released = wake.wait(released).expect("release wait");
            }
            Ok(self.info)
        }
    }

    struct CountingBin {
        calls: Arc<AtomicUsize>,
        called: Option<mpsc::Sender<()>>,
        info: RecycleBinInfo,
    }

    impl RecycleBinProvider for CountingBin {
        fn query(&self) -> std::io::Result<RecycleBinInfo> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if let Some(called) = &self.called {
                let _ = called.send(());
            }
            Ok(self.info)
        }
    }

    fn test_known() -> KnownFolders {
        KnownFolders {
            local_app_data: Some(PathBuf::from(r"C:\Users\tester\AppData\Local")),
            roaming_app_data: Some(PathBuf::from(r"C:\Users\tester\AppData\Roaming")),
            profile: Some(PathBuf::from(r"C:\Users\tester")),
            temp: Some(PathBuf::from(r"C:\Users\tester\AppData\Local\Temp")),
            windows: Some(PathBuf::from(r"C:\Windows")),
            program_data: Some(PathBuf::from(r"C:\ProgramData")),
            program_files: Some(PathBuf::from(r"C:\Program Files")),
            program_files_x86: Some(PathBuf::from(r"C:\Program Files (x86)")),
            ..KnownFolders::default()
        }
    }

    #[test]
    fn nested_tree_counts_bytes_and_files() {
        let fs = FakeFs::new()
            .with_file(r"C:\Temp\root\a.txt", 5)
            .with_file(r"C:\Temp\root\sub\b.bin", 7)
            .with_file(r"C:\Temp\root\sub\deeper\c.log", 11);

        let item = scan_roots(
            "user_temp",
            &[PathBuf::from(r"C:\Temp\root")],
            &fs,
            &AtomicBool::new(false),
            &|_| {},
        );

        assert_eq!(item.bytes, 23);
        assert_eq!(item.files, 3);
        assert_eq!(item.skipped, 0);
        assert!(item.errors.is_empty());
    }

    #[test]
    fn reparse_point_is_skipped_and_target_not_counted() {
        let fs = FakeFs::new()
            .with_file(r"C:\Temp\root\real.txt", 10)
            .with_file(r"C:\Temp\root\link\inside.txt", 100)
            .with_reparse_dir(r"C:\Temp\root\link");

        let item = scan_roots(
            "user_temp",
            &[PathBuf::from(r"C:\Temp\root")],
            &fs,
            &AtomicBool::new(false),
            &|_| {},
        );

        assert_eq!(item.bytes, 10);
        assert_eq!(item.files, 1);
        assert_eq!(item.skipped, 1);
    }

    #[test]
    fn reparse_point_root_is_skipped() {
        let fs = FakeFs::new()
            .with_file(r"C:\Temp\root\inside.txt", 50)
            .with_reparse_dir(r"C:\Temp\root");

        let item = scan_roots(
            "user_temp",
            &[PathBuf::from(r"C:\Temp\root")],
            &fs,
            &AtomicBool::new(false),
            &|_| {},
        );

        assert_eq!(item.bytes, 0);
        assert_eq!(item.files, 0);
        assert_eq!(item.skipped, 1);
    }

    #[test]
    fn unreadable_directory_records_error_and_scan_continues() {
        let fs = FakeFs::new()
            .with_file(r"C:\Temp\root\keep.txt", 4)
            .with_unreadable_dir(r"C:\Temp\root\locked");

        let item = scan_roots(
            "user_temp",
            &[PathBuf::from(r"C:\Temp\root")],
            &fs,
            &AtomicBool::new(false),
            &|_| {},
        );

        assert_eq!(item.bytes, 4);
        assert_eq!(item.files, 1);
        assert_eq!(item.skipped, 1);
        assert_eq!(item.errors.len(), 1);
        assert!(item.errors[0].contains("locked"));
    }

    #[test]
    fn vanished_directory_is_skipped_without_error() {
        let fs = FakeFs::new()
            .with_file(r"C:\Temp\root\keep.txt", 7)
            .with_file(r"C:\Temp\root\later\still.txt", 3)
            .with_vanished_dir(r"C:\Temp\root\gone");

        let item = scan_roots(
            "user_temp",
            &[PathBuf::from(r"C:\Temp\root")],
            &fs,
            &AtomicBool::new(false),
            &|_| {},
        );

        assert_eq!(item.bytes, 10);
        assert_eq!(item.files, 2);
        assert_eq!(item.skipped, 0);
        assert!(item.errors.is_empty());
    }

    #[test]
    fn entry_error_is_recorded_after_already_visited_entries() {
        let fs = FakeFs::new()
            .with_file(r"C:\Temp\root\a.tmp", 1)
            .with_file(r"C:\Temp\root\b.tmp", 1)
            .with_file(r"C:\Temp\root\c.tmp", 1)
            .with_entry_error(r"C:\Temp\root", 2);

        let item = scan_roots(
            "user_temp",
            &[PathBuf::from(r"C:\Temp\root")],
            &fs,
            &AtomicBool::new(false),
            &|_| {},
        );

        assert_eq!(item.bytes, 2);
        assert_eq!(item.files, 2);
        assert_eq!(item.skipped, 1);
        assert_eq!(item.errors.len(), 1);
        assert!(item.errors[0].contains("entry metadata"));
    }

    #[test]
    fn missing_root_returns_zero_without_error() {
        let fs = FakeFs::new();

        let item = scan_roots(
            "user_temp",
            &[PathBuf::from(r"C:\Temp\missing")],
            &fs,
            &AtomicBool::new(false),
            &|_| {},
        );

        assert_eq!(item.bytes, 0);
        assert_eq!(item.files, 0);
        assert!(item.errors.is_empty());
    }

    #[test]
    fn errors_are_capped_at_five_per_category() {
        let mut fs = FakeFs::new().with_file(r"C:\Temp\root\keep.txt", 1);
        for index in 0..7 {
            fs = fs.with_unreadable_dir(&format!(r"C:\Temp\root\locked{index}"));
        }

        let item = scan_roots(
            "user_temp",
            &[PathBuf::from(r"C:\Temp\root")],
            &fs,
            &AtomicBool::new(false),
            &|_| {},
        );

        assert_eq!(item.bytes, 1);
        assert_eq!(item.skipped, 7);
        assert_eq!(item.errors.len(), MAX_ERRORS_PER_CATEGORY);
    }

    #[test]
    fn cancellation_returns_partial_result() {
        let fs = FakeFs::new().with_file(r"C:\Users\tester\AppData\Local\Temp\file.tmp", 100);
        let result = scan_all(&fs, &test_known(), &AtomicBool::new(true), &|_| {});

        assert!(result.cancelled);
        assert_eq!(result.items.len(), CATEGORIES.len());
        assert_eq!(result.total_bytes, 0);
        assert!(result.items.iter().all(|item| item.bytes == 0));
    }

    #[test]
    fn cancellation_stops_a_large_directory_quickly() {
        let cancel = Arc::new(AtomicBool::new(false));
        let visited = Arc::new(AtomicUsize::new(0));
        let fs = FakeFs::new()
            .with_many_files(r"C:\Temp\root", 50_000)
            .with_cancel_after(r"C:\Temp\root", 500, Arc::clone(&cancel))
            .with_visited_counter(Arc::clone(&visited));
        let mut known = test_known();
        known.temp = Some(PathBuf::from(r"C:\Temp\root"));

        let result = scan_all(&fs, &known, &cancel, &|_| {});

        assert!(result.cancelled);
        let visited = visited.load(Ordering::SeqCst);
        assert!(visited >= 500, "cancel was not reached: visited {visited}");
        assert!(
            visited <= 1024,
            "cancellation was late: visited {visited} entries"
        );

        let temp = result
            .items
            .iter()
            .find(|item| item.category_id == "user_temp")
            .expect("user_temp item");
        assert!(temp.bytes > 0, "partial data should be kept");
        assert!(temp.files < 50_000, "the whole directory was visited");
    }

    #[test]
    fn denylist_rejects_system_and_personal_roots() {
        let deny = Denylist::new(&test_known());
        let rejected = [
            r"C:\",
            r"C:\Windows",
            r"C:\Windows\System32",
            r"C:\Program Files",
            r"C:\Program Files\Some App",
            r"C:\Program Files (x86)\Some App",
            r"C:\Users\tester",
            r"C:\Users\tester\AppData\Roaming",
            r"C:\Users\tester\AppData\Local",
            r"C:\ProgramData",
            r"C:\Users\tester\Desktop",
            r"C:\Users\tester\Desktop\notes.txt",
            r"C:\Users\tester\Documents",
            r"C:\Users\tester\Downloads",
            r"C:\Users\tester\Pictures",
            r"C:\Users\tester\Videos",
            r"C:\Users\tester\Music",
            r"C:\Users\tester\OneDrive",
            r"C:\Users\tester\OneDrive\Documents",
        ];

        for path in rejected {
            assert!(deny.is_denied(Path::new(path)), "{path} should be denied");
        }
    }

    #[test]
    fn denylist_allows_appdata_subdirectories() {
        let deny = Denylist::new(&test_known());
        let allowed = [
            r"C:\Users\tester\AppData\Roaming\discord\Cache",
            r"C:\Users\tester\AppData\Roaming\discord\Cache\data_0",
            r"C:\Users\tester\AppData\Local\Temp",
            r"C:\Users\tester\AppData\Local\pip\Cache",
            r"C:\ProgramData\Void",
            r"C:\Users\tester\.cargo\registry\cache",
        ];

        for path in allowed {
            assert!(!deny.is_denied(Path::new(path)), "{path} should be allowed");
        }
    }

    #[test]
    fn denylist_normalises_verbatim_and_parent_components() {
        let deny = Denylist::new(&test_known());
        let cases = [
            (r"\\?\C:\Windows\System32", true),
            (r"\\?\UNC\server\share", true),
            (r"\\server\share", true),
            (r"c:\windows\system32\\", true),
            (r"C:\WINDOWS\System32", true),
            (r"C:\Windows\System32\", true),
            (r"C:\Users\x\..\..\Windows", true),
            (r"C:\Windows\.\System32", true),
            (r"C:\Users\tester\", true),
            (r"C:\Users\tester\AppData\Roaming\", true),
            (r"C:\Users\tester\AppData\Local", true),
            (r"C:\Users\tester\AppData\Local\Temp", false),
            (r"C:\ProgramData", true),
            (r"C:\ProgramData\Void", false),
            (r"C:\Windows.old", false),
            (r"C:\Windows10", false),
            (r"\\?\UNC\server\share\Windows", false),
            (r"C:\Users\tester\AppData\Roaming\discord\Cache", false),
        ];

        for (path, expected) in cases {
            assert_eq!(deny.is_denied(Path::new(path)), expected, "{path}");
        }
    }

    #[test]
    fn denylisted_root_is_counted_as_skipped_without_error() {
        let mut known = test_known();
        known.temp = Some(PathBuf::from(r"C:\Windows\Temp"));
        let fs = FakeFs::new();

        let result = scan_all(&fs, &known, &AtomicBool::new(false), &|_| {});
        let temp = result
            .items
            .iter()
            .find(|item| item.category_id == "user_temp")
            .expect("user_temp item");

        assert_eq!(temp.bytes, 0);
        assert_eq!(temp.skipped, 1);
        assert!(temp.errors.is_empty());
    }

    #[test]
    fn scan_all_never_queries_the_recycle_bin() {
        let fs = FakeFs::new()
            .with_file(r"C:\Users\tester\AppData\Local\Temp\a.tmp", 1)
            .with_panicking_bin();

        let result = scan_all(&fs, &test_known(), &AtomicBool::new(false), &|_| {});
        let bin = result
            .items
            .iter()
            .find(|item| item.category_id == "recycle_bin")
            .expect("recycle_bin item");

        assert!(bin.pending, "the scan must leave the bin for the worker");
        assert_eq!(bin.bytes, 0);
        assert_eq!(result.total_files, 1);
    }

    #[test]
    fn recycle_bin_is_pending_until_the_async_probe_finishes() {
        let fs = FakeFs::new().with_file(r"C:\Users\tester\AppData\Local\Temp\a.tmp", 1);
        let (started_tx, started_rx) = mpsc::channel();
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        let provider = SlowBin {
            calls: Arc::new(AtomicUsize::new(0)),
            started: started_tx,
            release: Arc::clone(&release),
            info: RecycleBinInfo {
                bytes: 4_594_000_000,
                items: 54_707,
            },
        };
        let (update_tx, update_rx) = mpsc::channel();

        let result = scan_all_with_bin(
            &fs,
            &test_known(),
            &AtomicBool::new(false),
            Arc::new(RecycleBinProbe::default()),
            provider,
            &|_| {},
            move |update| {
                let _ = update_tx.send(update);
            },
        );

        let bin = result
            .items
            .iter()
            .find(|item| item.category_id == "recycle_bin")
            .expect("recycle_bin item");
        assert!(bin.pending, "the scan must not wait for the bin");
        assert_eq!(bin.bytes, 0);
        assert_eq!(bin.files, 0);

        started_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("the bin probe must start");
        assert!(
            update_rx.try_recv().is_err(),
            "the scan must return before the bin probe does"
        );

        {
            let (released, wake) = &*release;
            *released.lock().expect("release") = true;
            wake.notify_all();
        }

        let update = update_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("the bin update must arrive");
        assert_eq!(update.scanned_at_ms, result.scanned_at_ms);
        assert!(!update.item.pending);
        assert_eq!(update.item.bytes, 4_594_000_000);
        assert_eq!(update.item.files, 54_707);
    }

    #[test]
    fn a_timed_out_scan_discards_a_late_probe_result() {
        let probe = RecycleBinProbe::default();
        assert!(probe.begin(7));
        assert!(probe.timeout(7), "the waiting scan must time out once");
        assert!(!probe.timeout(7), "a second timeout is a no-op");
        assert!(
            !probe.finish(7, false),
            "a result after the timeout must be discarded even if fast"
        );

        assert!(probe.begin(8));
        assert!(
            !probe.finish(8, true),
            "a slow result must be discarded even before an explicit timeout"
        );
    }

    #[test]
    fn a_second_scan_does_not_start_a_second_probe() {
        let fs = FakeFs::new().with_file(r"C:\Users\tester\AppData\Local\Temp\a.tmp", 1);
        let probe = Arc::new(RecycleBinProbe::default());
        let calls = Arc::new(AtomicUsize::new(0));
        let (started_tx, started_rx) = mpsc::channel();
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        let (update_tx, update_rx) = mpsc::channel();

        let first = SlowBin {
            calls: Arc::clone(&calls),
            started: started_tx,
            release: Arc::clone(&release),
            info: RecycleBinInfo {
                bytes: 4_000_000_000,
                items: 54_707,
            },
        };
        let _first = scan_all_with_bin(
            &fs,
            &test_known(),
            &AtomicBool::new(false),
            Arc::clone(&probe),
            first,
            &|_| {},
            move |update| {
                let _ = update_tx.send(update);
            },
        );
        started_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("the first probe must start");

        let (called_tx, called_rx) = mpsc::channel();
        let second = CountingBin {
            calls: Arc::clone(&calls),
            called: Some(called_tx),
            info: RecycleBinInfo { bytes: 1, items: 1 },
        };
        let second_result = scan_all_with_bin(
            &fs,
            &test_known(),
            &AtomicBool::new(false),
            Arc::clone(&probe),
            second,
            &|_| {},
            |_| panic!("a second probe must not emit"),
        );

        let bin = second_result
            .items
            .iter()
            .find(|item| item.category_id == "recycle_bin")
            .expect("recycle_bin item");
        assert!(bin.pending);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(
            called_rx.recv_timeout(Duration::from_millis(200)).is_err(),
            "the second provider must not run while the first is in flight"
        );

        {
            let (released, wake) = &*release;
            *released.lock().expect("release") = true;
            wake.notify_all();
        }
        let update = update_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("the first probe must finish");
        assert_eq!(update.item.bytes, 4_000_000_000);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn bin_items_are_excluded_from_total_files() {
        let fs = FakeFs::new()
            .with_file(r"C:\Users\tester\AppData\Local\Temp\a.tmp", 1)
            .with_file(r"C:\Users\tester\AppData\Local\Temp\b.tmp", 2);
        let (update_tx, update_rx) = mpsc::channel();

        let result = scan_all_with_bin(
            &fs,
            &test_known(),
            &AtomicBool::new(false),
            Arc::new(RecycleBinProbe::default()),
            StaticBin(RecycleBinInfo {
                bytes: 4_000_000_000,
                items: 54_707,
            }),
            &|_| {},
            move |update| {
                let _ = update_tx.send(update);
            },
        );

        assert_eq!(
            result.total_files, 2,
            "the bin item count must not be added to the filesystem total"
        );
        let update = update_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("the bin update must arrive");
        assert_eq!(update.item.files, 54_707);
        assert_eq!(result.total_files, 2);
    }

    #[test]
    fn progress_advances_while_a_long_category_is_still_running() {
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        let release_for_events = Arc::clone(&release);
        let released = AtomicBool::new(false);
        let events = Mutex::new(Vec::new());
        let temp = r"C:\Users\tester\AppData\Local\Temp";
        let fs = FakeFs::new()
            .with_many_files(temp, 2000)
            .with_gate(temp, 1200, release);

        let result = scan_all(&fs, &test_known(), &AtomicBool::new(false), &|progress| {
            events.lock().expect("events mutex").push(progress.clone());
            if progress.category_id != "user_temp"
                && progress.completed > 0
                && !released.swap(true, Ordering::SeqCst)
            {
                let (released, wake) = &*release_for_events;
                *released.lock().expect("release") = true;
                wake.notify_all();
            }
        });

        assert!(!result.cancelled);
        let events = events.lock().expect("events mutex");
        let user_temp: Vec<_> = events
            .iter()
            .filter(|event| event.category_id == "user_temp" && !event.finished)
            .collect();
        assert!(
            user_temp.iter().any(|event| event.files > 1000),
            "a long category must report file progress: {user_temp:?}"
        );
        assert!(
            user_temp
                .iter()
                .any(|event| event.files > 1000 && event.completed > 0),
            "progress after other categories finish must carry the live completed count: {user_temp:?}"
        );
        let max_completed = events
            .iter()
            .map(|event| event.completed)
            .max()
            .unwrap_or(0);
        assert_eq!(
            max_completed,
            CATEGORIES.len() - 1,
            "the pending bin must not count as a completed location"
        );
    }

    #[test]
    fn total_files_excludes_the_recycle_bin() {
        let fs = FakeFs::new()
            .with_file(r"C:\Users\tester\AppData\Local\Temp\a.tmp", 100)
            .with_file(r"C:\Users\tester\AppData\Local\CrashDumps\app.dmp", 50)
            .with_file(
                r"C:\Users\tester\AppData\Local\Microsoft\Windows\WER\ReportQueue\report.wer",
                25,
            );
        let events = Mutex::new(Vec::new());
        let result = scan_all(&fs, &test_known(), &AtomicBool::new(false), &|progress| {
            events.lock().expect("events mutex").push(progress);
        });

        let sum: u64 = result.items.iter().map(|item| item.bytes).sum();
        assert_eq!(result.total_bytes, sum);
        assert_eq!(result.total_bytes, 175);
        assert_eq!(result.total_files, 3);

        let events = events.lock().expect("events mutex");
        assert!(!events.is_empty());
        let max_completed = events
            .iter()
            .map(|event| event.completed)
            .max()
            .unwrap_or(0);
        assert_eq!(max_completed, CATEGORIES.len() - 1);
        assert!(events.iter().all(|event| event.total == CATEGORIES.len()));
    }

    #[test]
    fn chrome_cache_expands_profiles() {
        let base = r"C:\Users\tester\AppData\Local\Google\Chrome\User Data";
        let fs = FakeFs::new()
            .with_file(&format!(r"{base}\Default\Cache\data_0"), 10)
            .with_file(&format!(r"{base}\Default\Code Cache\js\index"), 7)
            .with_file(&format!(r"{base}\Profile 1\GPUCache\blob"), 5)
            .with_file(&format!(r"{base}\Default\History"), 100);

        let result = scan_all(&fs, &test_known(), &AtomicBool::new(false), &|_| {});
        let item = result
            .items
            .iter()
            .find(|item| item.category_id == "chrome_cache")
            .expect("chrome_cache item");

        assert_eq!(item.bytes, 22);
        assert_eq!(item.files, 3);
        assert!(item.errors.is_empty());
    }

    #[test]
    fn thumbnails_collects_thumbcache_files() {
        let base = r"C:\Users\tester\AppData\Local\Microsoft\Windows\Explorer";
        let fs = FakeFs::new()
            .with_file(&format!(r"{base}\thumbcache_96.db"), 100)
            .with_file(&format!(r"{base}\thumbcache_256.db"), 200)
            .with_file(&format!(r"{base}\thumbcache_x.dat"), 50)
            .with_file(&format!(r"{base}\not_a_thumb.db"), 999);

        let result = scan_all(&fs, &test_known(), &AtomicBool::new(false), &|_| {});
        let item = result
            .items
            .iter()
            .find(|item| item.category_id == "thumbnails")
            .expect("thumbnails item");

        assert_eq!(item.bytes, 300);
        assert_eq!(item.files, 2);
    }

    #[test]
    fn app_caches_count_discord_and_new_teams() {
        let discord = r"C:\Users\tester\AppData\Roaming\discord";
        let teams = r"C:\Users\tester\AppData\Roaming\Microsoft\Teams";
        let new_teams = r"C:\Users\tester\AppData\Local\Packages\MSTeams_8wekyb3d8bbwe\LocalCache\Microsoft\MSTeams";
        let fs = FakeFs::new()
            .with_file(&format!(r"{discord}\Cache\data_0"), 11)
            .with_file(&format!(r"{teams}\Cache\data_1"), 13)
            .with_file(&format!(r"{new_teams}\EBWebView\Default\Cache\data_2"), 17);

        let result = scan_all(&fs, &test_known(), &AtomicBool::new(false), &|_| {});
        let item = result
            .items
            .iter()
            .find(|item| item.category_id == "app_caches")
            .expect("app_caches item");

        assert_eq!(item.bytes, 41);
        assert_eq!(item.files, 3);
        assert!(item.errors.is_empty());
    }

    #[test]
    fn package_caches_count_known_roots() {
        let fs = FakeFs::new()
            .with_file(
                r"C:\Users\tester\AppData\Local\npm-cache\_cacache\index",
                10,
            )
            .with_file(r"C:\Users\tester\AppData\Local\pip\Cache\http\entry", 20)
            .with_file(r"C:\Users\tester\AppData\Local\NuGet\v3-cache\data", 30)
            .with_file(r"C:\Users\tester\.cargo\registry\cache\crate", 40);

        let result = scan_all(&fs, &test_known(), &AtomicBool::new(false), &|_| {});
        let item = result
            .items
            .iter()
            .find(|item| item.category_id == "package_caches")
            .expect("package_caches item");

        assert_eq!(item.bytes, 100);
        assert_eq!(item.files, 4);
        assert!(item.errors.is_empty());
    }
}
