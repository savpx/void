//! Read-only scanner.
//!
//! Scans the fixed category registry with metadata only, never opening file
//! contents, never following reparse points and never hydrating cloud
//! placeholders. Deletion is intentionally absent from this module.

use std::collections::{HashSet, VecDeque};
use std::io::ErrorKind;
use std::ops::ControlFlow;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::category::CATEGORIES;
use super::fsops::{DirEntryInfo, EntryKind, FileOps};
use super::paths::KnownFolders;

/// Errors recorded per category before the list is capped.
pub const MAX_ERRORS_PER_CATEGORY: usize = 5;

/// Bounded worker pool for categories.
const MAX_WORKERS: usize = 4;

/// Cancellation is checked at least this often while walking.
const CANCEL_CHECK_INTERVAL: u64 = 256;

/// Progress is reported at least this often while walking.
const WALK_PROGRESS_INTERVAL: u64 = 1000;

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
        });
    });

    on_progress(Progress {
        category_id: item.category_id.clone(),
        bytes: item.bytes,
        files: item.files,
        completed: 1,
        total: 1,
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
            let completed = context.completed.fetch_add(1, Ordering::SeqCst) + 1;
            on_progress(Progress {
                category_id: item.category_id.clone(),
                bytes: item.bytes,
                files: item.files,
                completed,
                total: CATEGORIES.len(),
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

    ScanResult {
        items,
        total_bytes,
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
            let mut item = scan_recycle_bin(self.fs);
            item.duration_ms = elapsed_ms(started);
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

        let completed = self.completed.load(Ordering::Relaxed);
        let total = self.total;
        let forward = |progress: Progress| {
            (self.on_progress)(Progress {
                completed,
                total,
                ..progress
            });
        };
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

fn scan_recycle_bin<F: FileOps>(fs: &F) -> ScanItem {
    let mut item = ScanItem::empty("recycle_bin");

    match fs.query_recycle_bin() {
        Ok(info) => {
            item.bytes = info.bytes;
            item.files = info.items;
        }
        Err(error) => record_error(
            &mut item.errors,
            shortened(format!("Recycle Bin query failed: {error}")),
        ),
    }

    item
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
    use std::sync::Arc;

    use super::*;
    use crate::scanner::fsops::{
        DirEntryInfo, FILE_ATTRIBUTE_REPARSE_POINT, FileMeta, RecycleBinInfo,
    };

    #[derive(Default)]
    struct FakeFs {
        children: HashMap<PathBuf, Vec<PathBuf>>,
        metadata: HashMap<PathBuf, FileMeta>,
        unreadable: HashSet<PathBuf>,
        not_found: HashSet<PathBuf>,
        recycle: RecycleBinInfo,
        entry_error: Option<(PathBuf, usize)>,
        cancel_after: Option<(PathBuf, usize, Arc<AtomicBool>)>,
        visited: Option<Arc<AtomicUsize>>,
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

        fn with_recycle_bin(mut self, bytes: u64, items: u64) -> Self {
            self.recycle = RecycleBinInfo { bytes, items };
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
            Ok(self.recycle)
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
    fn recycle_bin_reports_bytes_and_items() {
        let fs = FakeFs::new().with_recycle_bin(4096, 3);
        let result = scan_all(&fs, &test_known(), &AtomicBool::new(false), &|_| {});
        let item = result
            .items
            .iter()
            .find(|item| item.category_id == "recycle_bin")
            .expect("recycle_bin item");

        assert_eq!(item.bytes, 4096);
        assert_eq!(item.files, 3);
        assert!(item.errors.is_empty());
    }

    #[test]
    fn total_equals_sum_of_items() {
        let fs = FakeFs::new()
            .with_file(r"C:\Users\tester\AppData\Local\Temp\a.tmp", 100)
            .with_file(r"C:\Users\tester\AppData\Local\CrashDumps\app.dmp", 50)
            .with_file(
                r"C:\Users\tester\AppData\Local\Microsoft\Windows\WER\ReportQueue\report.wer",
                25,
            )
            .with_recycle_bin(4096, 2);
        let events = Mutex::new(Vec::new());
        let result = scan_all(&fs, &test_known(), &AtomicBool::new(false), &|progress| {
            events.lock().expect("events mutex").push(progress);
        });

        let sum: u64 = result.items.iter().map(|item| item.bytes).sum();
        assert_eq!(result.total_bytes, sum);
        assert_eq!(result.total_bytes, 4271);

        let events = events.lock().expect("events mutex");
        assert!(events.len() >= CATEGORIES.len());
        let last = events.last().expect("progress events");
        assert_eq!(last.completed, CATEGORIES.len());
        assert_eq!(last.total, CATEGORIES.len());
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
