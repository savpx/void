//! Clean planning and execution.
//!
//! Planning resolves and validates the selected category roots and pre-scans
//! them for totals. Execution walks the validated roots again and streams
//! files to the recycler in bounded batches, so no whole directory listing is
//! held in memory.

use std::collections::HashSet;
use std::io::ErrorKind;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use serde::{Deserialize, Serialize};

use crate::scanner::category::{CATEGORIES, CategoryDef};
use crate::scanner::fsops::{DirEntryInfo, EntryKind, FileOps};
use crate::scanner::paths::KnownFolders;
use crate::scanner::scan::{MAX_ERRORS_PER_CATEGORY, resolve_roots, scan_roots};

use super::log::{AttemptResult, LogSink};
use super::recycle::{BatchOutcome, RecycleOutcome, Recycler};
use super::validate::{PathGuard, RootGate, is_excluded, is_under};

/// Files handed to one `IFileOperation` batch.
pub(crate) const BATCH_SIZE: usize = 128;

/// Log message for a permanent deletion the setting asked for. It never
/// appears for the bin-could-not-hold fallback, which keeps its own wording.
const PERMANENT_NOTE: &str = "deleted permanently because the category is regenerable";

/// Caller request for a clean. `confirmed` is only required for a real run;
/// a dry run may omit it.
///
/// The JSON keys are exactly `category_ids`, `dry_run`, `confirmed` and
/// `permanent_delete_regenerable` (snake_case). The frontend must send these
/// names; there is no camelCase alias. The permanent flag is only the caller's
/// belief: the command ANDs it with `settings.json` before cleaning.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanRequest {
    pub category_ids: Vec<String>,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub confirmed: bool,
    /// The UI believes regenerable categories should be deleted permanently.
    #[serde(default)]
    pub permanent_delete_regenerable: bool,
}

/// Per-category clean summary. `bytes` and `files` are the pre-scan totals,
/// `permanent` is true only for the `recycle_bin` category.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanCategoryResult {
    pub category_id: String,
    pub bytes: u64,
    pub files: u64,
    pub moved: u64,
    pub failed: u64,
    pub permanent_deleted: u64,
    pub skipped: u64,
    pub bytes_moved: u64,
    /// Bytes of every permanent deletion, whether requested or a shell
    /// fallback. `bytes_moved` never includes them.
    pub bytes_permanent: u64,
    /// The category used the permanent path because the setting asked for it,
    /// not because the Recycle Bin could not hold a file.
    pub permanent_by_setting: bool,
    pub permanent: bool,
    pub errors: Vec<String>,
}

/// Result of one clean or dry run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanResult {
    pub dry_run: bool,
    /// Files moved to the Recycle Bin. Never counts a permanently deleted file.
    pub moved: u64,
    pub failed: u64,
    /// Files the shell permanently deleted instead of recycling, including the
    /// contents of an explicitly emptied `recycle_bin`.
    pub permanent_deleted: u64,
    pub skipped: u64,
    pub bytes_moved: u64,
    pub log_path: String,
    pub categories: Vec<CleanCategoryResult>,
    /// The shell reported `GetAnyOperationsAborted` and a tail of the batch
    /// stayed unattempted after one retry, with no real per-item error. The
    /// affected category stopped early; later categories still ran. A
    /// per-item failure never sets this flag.
    pub aborted: bool,
}

/// Payload emitted as `clean://progress`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanProgress {
    pub category_id: String,
    pub done_files: u64,
    pub done_bytes: u64,
    pub total_files: u64,
    pub total_bytes: u64,
}

/// Validated roots and pre-scan totals for one selected category.
struct CategoryPlan {
    category_id: &'static str,
    roots: Vec<PathBuf>,
    bytes: u64,
    files: u64,
    /// Roots rejected by validation during planning.
    rejected_roots: u64,
    /// Optional roots that do not exist. Noted in the log, never counted as
    /// skipped files.
    missing_roots: u64,
    /// Roots resolved for this category before the existence checks.
    total_roots: u64,
    /// Reparse points seen by the dry-run pre-scan.
    skipped_scan: u64,
    errors: Vec<String>,
    recycle_bin: bool,
    /// The pre-scan could not query the bin, so a real run must not empty it.
    recycle_bin_query_failed: bool,
    /// Delete this category permanently: the setting is on and the category is
    /// regenerable. Always false for `recycle_bin`.
    permanent: bool,
}

struct ProgressCounters {
    done_files: u64,
    done_bytes: u64,
    total_files: u64,
    total_bytes: u64,
}

/// Pre-scan every selected category and validate its roots before anything is
/// touched. `permanent_regenerable` is the settings policy: with it on, every
/// category marked `permanent_safe` runs the permanent path.
fn build_plan<F, G>(
    request: &CleanRequest,
    fs: &F,
    known: &KnownFolders,
    gate: &G,
    permanent_regenerable: bool,
) -> Result<Vec<CategoryPlan>, String>
where
    F: FileOps + Sync,
    G: RootGate,
{
    let selected = selected_categories(&request.category_ids)?;
    let mut plans = Vec::with_capacity(selected.len());

    for definition in selected {
        if definition.id == "recycle_bin" {
            let mut plan = CategoryPlan {
                category_id: definition.id,
                roots: Vec::new(),
                bytes: 0,
                files: 0,
                rejected_roots: 0,
                missing_roots: 0,
                total_roots: 0,
                skipped_scan: 0,
                errors: Vec::new(),
                recycle_bin: true,
                recycle_bin_query_failed: false,
                permanent: false,
            };
            match fs.query_recycle_bin() {
                Ok(info) => {
                    plan.bytes = info.bytes;
                    plan.files = info.items;
                }
                Err(error) => {
                    plan.recycle_bin_query_failed = true;
                    record_error(
                        &mut plan.errors,
                        format!("Recycle Bin query failed: {error}"),
                    );
                }
            }
            plans.push(plan);
            continue;
        }

        let resolved = resolve_roots(definition.id, known, fs);
        let mut plan = CategoryPlan {
            category_id: definition.id,
            roots: Vec::new(),
            bytes: 0,
            files: 0,
            rejected_roots: 0,
            missing_roots: 0,
            total_roots: 0,
            skipped_scan: 0,
            errors: resolved.errors,
            recycle_bin: false,
            recycle_bin_query_failed: false,
            permanent: permanent_regenerable && definition.permanent_safe,
        };

        for root in resolved.roots {
            plan.total_roots += 1;

            // Optional cache subdirectories are often absent; a missing root
            // is noted in the log, not counted as a skipped file or an error.
            match fs.metadata(&root) {
                Ok(_) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    plan.missing_roots += 1;
                    continue;
                }
                Err(_) => {}
            }

            match gate.validate(definition.id, &root) {
                Ok(root) => plan.roots.push(root),
                Err(reason) => {
                    plan.rejected_roots += 1;
                    record_error(&mut plan.errors, reason);
                }
            }
        }

        if !plan.roots.is_empty() {
            let scanned = scan_roots(
                definition.id,
                &plan.roots,
                fs,
                &AtomicBool::new(false),
                &|_| {},
            );
            plan.bytes = scanned.bytes;
            plan.files = scanned.files;
            plan.skipped_scan = scanned.skipped;
            for error in scanned.errors {
                record_error(&mut plan.errors, error);
            }
        }

        plans.push(plan);
    }

    for plan in &mut plans {
        plan.errors.truncate(MAX_ERRORS_PER_CATEGORY);
    }

    Ok(plans)
}

/// Check a request before any filesystem or log work happens.
pub(crate) fn validate_request(request: &CleanRequest) -> Result<(), String> {
    if !request.dry_run && !request.confirmed {
        return Err("a real clean requires confirmed: true".to_string());
    }
    selected_categories(&request.category_ids).map(|_| ())
}

/// Run a clean or a dry run. The caller supplies an already-open log only for
/// real runs; a dry run with a log is rejected rather than silently ignored.
///
/// `permanent_regenerable` mirrors `Settings::permanent_delete_regenerable`.
/// It only selects the path for categories marked `permanent_safe`; a dry run
/// never calls either deleter. `permanent_ack` is the stored acknowledgement:
/// a real run refuses to delete permanently without it, but only when a
/// planned category actually has files.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_clean<F, G, R, P>(
    request: &CleanRequest,
    fs: &F,
    known: &KnownFolders,
    gate: &G,
    path_guard: &P,
    recycler: &R,
    excluded: &[PathBuf],
    mut log: Option<&mut dyn LogSink>,
    log_path: Option<&Path>,
    permanent_regenerable: bool,
    permanent_ack: bool,
    on_progress: &(dyn Fn(CleanProgress) + Sync),
) -> Result<CleanResult, String>
where
    F: FileOps + Sync,
    G: RootGate,
    R: Recycler,
    P: PathGuard,
{
    validate_request(request)?;
    if request.dry_run && log.is_some() {
        return Err("a dry run must not open a clean log".to_string());
    }

    let plans = build_plan(request, fs, known, gate, permanent_regenerable)?;

    // The gate uses the plan, not the requested ids: a selected permanent-safe
    // category with no files never needs an acknowledgement, and one that does
    // have files always does.
    if !request.dry_run
        && !permanent_ack
        && let Some(plan) = plans.iter().find(|plan| plan.permanent && plan.files > 0)
    {
        return Err(format!(
            "permanent deletion was not acknowledged: {} has {} files that would be \
             deleted permanently; accept the warning first",
            plan.category_id, plan.files
        ));
    }
    let mut counters = ProgressCounters {
        done_files: 0,
        done_bytes: 0,
        total_files: plans.iter().map(|plan| plan.files).sum(),
        total_bytes: plans.iter().map(|plan| plan.bytes).sum(),
    };

    if request.dry_run {
        let categories: Vec<CleanCategoryResult> = plans
            .iter()
            .map(|plan| CleanCategoryResult {
                category_id: plan.category_id.to_string(),
                bytes: plan.bytes,
                files: plan.files,
                moved: 0,
                failed: 0,
                permanent_deleted: 0,
                skipped: plan.rejected_roots + plan.skipped_scan,
                bytes_moved: 0,
                bytes_permanent: 0,
                permanent_by_setting: plan.permanent,
                permanent: plan.recycle_bin,
                errors: plan.errors.clone(),
            })
            .collect();
        let skipped = categories.iter().map(|category| category.skipped).sum();

        emit_progress(on_progress, "", &counters);
        return Ok(CleanResult {
            dry_run: true,
            moved: 0,
            failed: 0,
            permanent_deleted: 0,
            skipped,
            bytes_moved: 0,
            log_path: String::new(),
            categories,
            aborted: false,
        });
    }

    // Record what was planned before any file is attempted, then note optional
    // roots that were absent. Both are notes, never skipped files.
    if let Some(sink) = log.as_deref_mut() {
        sink.note(
            "clean",
            &format!(
                "planned {} files, {} bytes",
                counters.total_files, counters.total_bytes
            ),
        );
        // Name every category that will lose its files for good, so the log
        // header says what a permanent deletion was requested for.
        let permanent: Vec<&str> = plans
            .iter()
            .filter(|plan| plan.permanent)
            .map(|plan| plan.category_id)
            .collect();
        if !permanent.is_empty() {
            sink.note(
                "clean",
                &format!("permanent delete: {}", permanent.join(", ")),
            );
        }
        for plan in &plans {
            if plan.missing_roots > 0 {
                sink.note(
                    plan.category_id,
                    &format!(
                        "{} of {} roots not found",
                        plan.missing_roots, plan.total_roots
                    ),
                );
            }
        }
        sink.flush();
    }

    let mut result = CleanResult {
        dry_run: false,
        moved: 0,
        failed: 0,
        permanent_deleted: 0,
        skipped: 0,
        bytes_moved: 0,
        log_path: log_path
            .map(|path| path.display().to_string())
            .unwrap_or_default(),
        categories: Vec::with_capacity(plans.len()),
        aborted: false,
    };

    for plan in &plans {
        let mut category = CleanCategoryResult {
            category_id: plan.category_id.to_string(),
            bytes: plan.bytes,
            files: plan.files,
            moved: 0,
            failed: 0,
            permanent_deleted: 0,
            skipped: plan.rejected_roots,
            bytes_moved: 0,
            bytes_permanent: 0,
            permanent_by_setting: plan.permanent,
            permanent: plan.recycle_bin,
            errors: plan.errors.clone(),
        };

        if plan.recycle_bin {
            if plan.recycle_bin_query_failed {
                // Fail closed: emptying without knowing the contents would
                // permanently delete them and then report zero items.
                category.failed = 1;
                record_error(
                    &mut category.errors,
                    "Recycle Bin was not emptied because its contents could not be queried"
                        .to_string(),
                );
                if let Some(sink) = log.as_deref_mut() {
                    sink.note(
                        "recycle_bin",
                        "Recycle Bin was not emptied because its contents could not be queried",
                    );
                    sink.flush();
                }
            } else {
                match recycler.empty_recycle_bin() {
                    Ok(()) => {
                        // Emptying the bin is permanent, never a recycle move.
                        category.permanent_deleted = plan.files;
                        counters.done_files += plan.files;
                        counters.done_bytes = counters.done_bytes.saturating_add(plan.bytes);
                        if let Some(sink) = log.as_deref_mut() {
                            sink.note(
                                "recycle_bin",
                                &format!(
                                    "permanently emptied the Recycle Bin: {} items, {} bytes",
                                    plan.files, plan.bytes
                                ),
                            );
                            sink.flush();
                        }
                    }
                    Err(error) => {
                        category.failed = 1;
                        record_error(
                            &mut category.errors,
                            format!("Recycle Bin could not be emptied: {error}"),
                        );
                        if let Some(sink) = log.as_deref_mut() {
                            sink.note(
                                "recycle_bin",
                                &format!("Recycle Bin could not be emptied: {error}"),
                            );
                            sink.flush();
                        }
                    }
                }
            }
        } else {
            // Re-validate immediately before deletion: the pre-scan can take
            // a while, and a root must not be trusted if it changed since.
            let mut roots = Vec::with_capacity(plan.roots.len());
            for root in &plan.roots {
                match gate.validate(plan.category_id, root) {
                    Ok(root) => roots.push(root),
                    Err(reason) => {
                        category.skipped += 1;
                        record_error(&mut category.errors, reason);
                    }
                }
            }

            if clean_roots(
                plan.category_id,
                &roots,
                fs,
                path_guard,
                recycler,
                plan.permanent,
                excluded,
                &mut log,
                &mut category,
                &mut counters,
                on_progress,
            ) {
                result.aborted = true;
            }
        }

        result.moved += category.moved;
        result.failed += category.failed;
        result.permanent_deleted += category.permanent_deleted;
        result.skipped += category.skipped;
        result.bytes_moved = result.bytes_moved.saturating_add(category.bytes_moved);
        result.categories.push(category);
        emit_progress(on_progress, plan.category_id, &counters);
    }

    Ok(result)
}

/// Walk each validated root and delete files in batches. One batch never spans
/// directories or roots. Returns true when a genuine shell abort stopped this
/// category early; a per-item failure returns false and the walk goes on.
#[allow(clippy::too_many_arguments)]
fn clean_roots<F, R, P>(
    category_id: &str,
    roots: &[PathBuf],
    fs: &F,
    path_guard: &P,
    recycler: &R,
    permanent: bool,
    excluded: &[PathBuf],
    log: &mut Option<&mut dyn LogSink>,
    category: &mut CleanCategoryResult,
    counters: &mut ProgressCounters,
    on_progress: &(dyn Fn(CleanProgress) + Sync),
) -> bool
where
    F: FileOps + Sync,
    R: Recycler,
    P: PathGuard,
{
    for root in roots {
        if clean_root(
            category_id,
            root,
            fs,
            path_guard,
            recycler,
            permanent,
            excluded,
            log,
            category,
            counters,
            on_progress,
        ) {
            return true;
        }
    }

    false
}

#[allow(clippy::too_many_arguments)]
fn clean_root<F, R, P>(
    category_id: &str,
    root: &Path,
    fs: &F,
    path_guard: &P,
    recycler: &R,
    permanent: bool,
    excluded: &[PathBuf],
    log: &mut Option<&mut dyn LogSink>,
    category: &mut CleanCategoryResult,
    counters: &mut ProgressCounters,
    on_progress: &(dyn Fn(CleanProgress) + Sync),
) -> bool
where
    F: FileOps + Sync,
    R: Recycler,
    P: PathGuard,
{
    let mut stack: Vec<PathBuf> = Vec::new();

    match fs.metadata(root) {
        Ok(meta) if fs.is_reparse_point(&meta) => {
            category.skipped += 1;
            return false;
        }
        Ok(meta) if meta.kind == EntryKind::File => {
            if is_excluded(root, excluded) {
                category.skipped += 1;
                return false;
            }
            let mut batch = vec![(root.to_path_buf(), meta.len)];
            return flush_batch(
                category_id,
                root,
                &mut batch,
                counters,
                fs,
                path_guard,
                recycler,
                permanent,
                excluded,
                log,
                category,
            );
        }
        Ok(meta) if meta.kind == EntryKind::Directory => {
            if is_excluded(root, excluded) {
                category.skipped += 1;
                return false;
            }
            stack.push(root.to_path_buf());
        }
        Ok(_) => return false,
        Err(error) if error.kind() == ErrorKind::NotFound => return false,
        Err(error) => {
            category.skipped += 1;
            record_error(&mut category.errors, format!("{}: {error}", root.display()));
            return false;
        }
    }

    while let Some(directory) = stack.pop() {
        let mut batch: Vec<(PathBuf, u64)> = Vec::with_capacity(BATCH_SIZE);
        let mut stop = false;

        {
            let mut visit = |entry: DirEntryInfo| -> ControlFlow<()> {
                if is_excluded(&entry.path, excluded) {
                    category.skipped += 1;
                    return ControlFlow::Continue(());
                }
                if fs.is_reparse_point(&entry.meta) {
                    category.skipped += 1;
                    return ControlFlow::Continue(());
                }

                match entry.meta.kind {
                    EntryKind::File => {
                        batch.push((entry.path, entry.meta.len));
                        if batch.len() >= BATCH_SIZE
                            && flush_batch(
                                category_id,
                                root,
                                &mut batch,
                                counters,
                                fs,
                                path_guard,
                                recycler,
                                permanent,
                                excluded,
                                log,
                                category,
                            )
                        {
                            emit_progress(on_progress, category_id, counters);
                            stop = true;
                            return ControlFlow::Break(());
                        }
                    }
                    EntryKind::Directory => stack.push(entry.path),
                    EntryKind::Other => {}
                }

                ControlFlow::Continue(())
            };

            let listed = fs.for_each_entry(&directory, &mut visit);
            match listed {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => {
                    category.skipped += 1;
                    record_error(
                        &mut category.errors,
                        format!("{}: {error}", directory.display()),
                    );
                }
            }
        }

        if stop {
            return true;
        }

        // Never carry a batch from one directory into the next.
        if flush_batch(
            category_id,
            root,
            &mut batch,
            counters,
            fs,
            path_guard,
            recycler,
            permanent,
            excluded,
            log,
            category,
        ) {
            emit_progress(on_progress, category_id, counters);
            return true;
        }
        emit_progress(on_progress, category_id, counters);
    }

    false
}

/// Re-check, delete and record one batch. The not-attempted tail is retried
/// once. Returns true only when the shell aborted that tail with no real
/// per-item error: a per-item failure is an ordinary outcome and must not stop
/// the walk. `permanent` chooses the delete path, never the re-check.
#[allow(clippy::too_many_arguments)]
fn flush_batch<F, R, P>(
    category_id: &str,
    owning_root: &Path,
    batch: &mut Vec<(PathBuf, u64)>,
    counters: &mut ProgressCounters,
    fs: &F,
    path_guard: &P,
    recycler: &R,
    permanent: bool,
    excluded: &[PathBuf],
    log: &mut Option<&mut dyn LogSink>,
    category: &mut CleanCategoryResult,
) -> bool
where
    F: FileOps + Sync,
    R: Recycler,
    P: PathGuard,
{
    if batch.is_empty() {
        return false;
    }

    // Last-moment junction-swap check. A path that became a reparse point,
    // vanished, is no longer a file, or canonicalizes outside the owning root
    // is dropped and counted as skipped. It never reaches the shell.
    let mut checked: Vec<(PathBuf, u64)> = Vec::with_capacity(batch.len());
    for (path, len) in batch.drain(..) {
        if recheck_path(&path, owning_root, fs, path_guard, excluded, category).is_some() {
            checked.push((path, len));
        }
    }

    if checked.is_empty() {
        if let Some(sink) = log.as_deref_mut() {
            sink.flush();
        }
        return false;
    }

    let mut remaining: Vec<(PathBuf, u64)> = checked;
    let mut real_errors = 0u64;
    let mut aborted = false;

    // Run the checked batch, then retry the not-attempted tail once in a fresh
    // shell operation. Only after that retry is a leftover tail treated as a
    // genuine abort; it is never presented as ordinary delete failures.
    for attempt in 0..2 {
        if attempt == 1 {
            // The tail waited through one shell operation. Re-run the same
            // guard and recompute the size so a path that changed shape or
            // left the root is never handed to the shell.
            let mut guarded = Vec::with_capacity(remaining.len());
            for (path, _) in remaining.drain(..) {
                if let Some(len) =
                    recheck_path(&path, owning_root, fs, path_guard, excluded, category)
                {
                    guarded.push((path, len));
                }
            }
            remaining = guarded;
            if remaining.is_empty() {
                break;
            }
        }

        let paths: Vec<PathBuf> = remaining.iter().map(|(path, _)| path.clone()).collect();
        let shell = if permanent {
            recycler.permanent_delete_batch(&paths, owning_root)
        } else {
            recycler.recycle_batch(&paths)
        };
        let outcome = match shell {
            Ok(outcome) if outcome.outcomes.len() == remaining.len() => outcome,
            Ok(_) => BatchOutcome {
                aborted: false,
                outcomes: vec![
                    RecycleOutcome::Failed(
                        "the recycler returned a mismatched batch".to_string()
                    );
                    remaining.len()
                ],
            },
            Err(error) => BatchOutcome {
                aborted: false,
                outcomes: vec![RecycleOutcome::Failed(error); remaining.len()],
            },
        };

        aborted = outcome.aborted;
        let mut not_attempted = Vec::new();
        for ((path, len), outcome) in remaining.drain(..).zip(outcome.outcomes) {
            match outcome {
                RecycleOutcome::Moved => {
                    category.moved += 1;
                    category.bytes_moved = category.bytes_moved.saturating_add(len);
                    counters.done_files += 1;
                    counters.done_bytes = counters.done_bytes.saturating_add(len);
                    if let Some(sink) = log.as_deref_mut() {
                        sink.record(category_id, &path, AttemptResult::Moved);
                    }
                }
                RecycleOutcome::Deleted => {
                    // The category asked for the permanent path; this is not a
                    // shell fallback and never a failure.
                    category.permanent_deleted += 1;
                    category.bytes_permanent = category.bytes_permanent.saturating_add(len);
                    counters.done_files += 1;
                    counters.done_bytes = counters.done_bytes.saturating_add(len);
                    if let Some(sink) = log.as_deref_mut() {
                        sink.record(category_id, &path, AttemptResult::Permanent(PERMANENT_NOTE));
                    }
                }
                RecycleOutcome::PermanentDeleted => {
                    // A recycle batch whose bin could not hold the file.
                    category.permanent_deleted += 1;
                    category.bytes_permanent = category.bytes_permanent.saturating_add(len);
                    counters.done_files += 1;
                    counters.done_bytes = counters.done_bytes.saturating_add(len);
                    record_error(
                        &mut category.errors,
                        format!(
                            "{}: the shell permanently deleted the file instead of recycling it",
                            path.display()
                        ),
                    );
                    if let Some(sink) = log.as_deref_mut() {
                        sink.record(
                            category_id,
                            &path,
                            AttemptResult::Permanent(
                                "the shell permanently deleted the file instead of recycling it",
                            ),
                        );
                    }
                }
                RecycleOutcome::Failed(error) => {
                    category.failed += 1;
                    real_errors += 1;
                    counters.done_files += 1;
                    counters.done_bytes = counters.done_bytes.saturating_add(len);
                    record_error(&mut category.errors, format!("{}: {error}", path.display()));
                    if let Some(sink) = log.as_deref_mut() {
                        sink.record(category_id, &path, AttemptResult::Failed(&error));
                    }
                }
                RecycleOutcome::NotAttempted => not_attempted.push((path, len)),
            }
        }

        remaining = not_attempted;
        if attempt == 1 || remaining.is_empty() {
            break;
        }
    }

    // A tail that is still unattempted after the retry was skipped, not failed.
    for _ in &remaining {
        category.skipped += 1;
    }

    // A shell-level abort with no real per-item error is not a user cancel,
    // but the shell did stop this operation. Stop this category, note it by
    // name, and let the remaining categories run as independent operations.
    let interrupted = aborted && real_errors == 0 && !remaining.is_empty();
    if interrupted && let Some(sink) = log.as_deref_mut() {
        sink.note(
            category_id,
            "the shell stopped this category; the rest of it was left untouched",
        );
    }

    if let Some(sink) = log.as_deref_mut() {
        sink.flush();
    }
    interrupted
}

/// Fresh symlink metadata plus canonicalization for one batch entry. Returns
/// the fresh file length when the path may be handed to the shell.
fn recheck_path<F, P>(
    path: &Path,
    owning_root: &Path,
    fs: &F,
    path_guard: &P,
    excluded: &[PathBuf],
    category: &mut CleanCategoryResult,
) -> Option<u64>
where
    F: FileOps,
    P: PathGuard,
{
    let len = match fs.metadata(path) {
        Ok(meta) if fs.is_reparse_point(&meta) => {
            category.skipped += 1;
            return None;
        }
        Ok(meta) if meta.kind != EntryKind::File => {
            category.skipped += 1;
            return None;
        }
        Ok(meta) => meta.len,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            category.skipped += 1;
            return None;
        }
        Err(error) => {
            category.skipped += 1;
            record_error(&mut category.errors, format!("{}: {error}", path.display()));
            return None;
        }
    };

    if is_excluded(path, excluded) {
        category.skipped += 1;
        return None;
    }

    match path_guard.canonicalize(path) {
        Ok(canonical) => {
            if !is_under(owning_root, &canonical) {
                category.skipped += 1;
                record_error(
                    &mut category.errors,
                    format!(
                        "{}: canonical path left the owning root {}",
                        path.display(),
                        owning_root.display()
                    ),
                );
                return None;
            }
        }
        Err(reason) => {
            category.skipped += 1;
            record_error(&mut category.errors, reason);
            return None;
        }
    }

    Some(len)
}

fn selected_categories(ids: &[String]) -> Result<Vec<&'static CategoryDef>, String> {
    if ids.is_empty() {
        return Err("no categories selected".to_string());
    }

    let mut seen = HashSet::new();
    let mut selected = Vec::new();
    let mut has_recycle_bin = false;

    for id in ids {
        let definition = CATEGORIES
            .iter()
            .find(|definition| definition.id == id)
            .ok_or_else(|| format!("unknown category: {id}"))?;
        // Duplicate ids are deduplicated by registry id.
        if !seen.insert(definition.id) {
            continue;
        }
        if definition.id == "recycle_bin" {
            has_recycle_bin = true;
        }
        selected.push(definition);
    }

    if has_recycle_bin && selected.len() > 1 {
        return Err(
            "recycle_bin cannot be combined with other categories: emptying the bin after a \
             recycle would permanently destroy the files just moved there"
                .to_string(),
        );
    }

    // Selection order never reaches the disk; always work in registry order.
    selected.sort_by_key(|definition| category_rank(definition.id));
    Ok(selected)
}

fn category_rank(id: &str) -> usize {
    CATEGORIES
        .iter()
        .position(|definition| definition.id == id)
        .unwrap_or(CATEGORIES.len())
}

fn emit_progress(
    on_progress: &(dyn Fn(CleanProgress) + Sync),
    category_id: &str,
    counters: &ProgressCounters,
) {
    on_progress(CleanProgress {
        category_id: category_id.to_string(),
        done_files: counters.done_files,
        done_bytes: counters.done_bytes,
        total_files: counters.total_files,
        total_bytes: counters.total_bytes,
    });
}

fn record_error(errors: &mut Vec<String>, message: String) {
    if errors.len() < MAX_ERRORS_PER_CATEGORY && !errors.contains(&message) {
        errors.push(message);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::cleaner::recycle::BatchOutcome;
    use crate::scanner::fsops::{FILE_ATTRIBUTE_REPARSE_POINT, FileMeta, RecycleBinInfo};

    #[derive(Default)]
    struct FakeFs {
        children: HashMap<PathBuf, Vec<PathBuf>>,
        metadata: HashMap<PathBuf, FileMeta>,
        reparse_on_metadata: HashSet<PathBuf>,
        /// Paths that report as directories once this shared set is filled.
        flipped_dirs: Option<Arc<Mutex<HashSet<PathBuf>>>>,
        recycle: RecycleBinInfo,
        recycle_query_fails: bool,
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

        fn with_dir(mut self, path: &str) -> Self {
            self.ensure_dir(Path::new(path));
            self
        }

        fn with_reparse_dir(mut self, path: &str) -> Self {
            let path = Path::new(path);
            if let Some(parent) = path.parent() {
                self.ensure_dir(parent);
                self.add_child(parent, path);
            }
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

        fn with_recycle_bin(mut self, bytes: u64, items: u64) -> Self {
            self.recycle = RecycleBinInfo { bytes, items };
            self
        }

        fn with_recycle_query_failure(mut self) -> Self {
            self.recycle_query_fails = true;
            self
        }

        /// Report this path as a reparse point from `metadata` only. The walk
        /// gets the original entry metadata, so this simulates a junction
        /// swap between listing and the shell batch.
        fn with_reparse_on_metadata(mut self, path: &str) -> Self {
            self.reparse_on_metadata.insert(PathBuf::from(path));
            self
        }

        /// Report the paths in `flipped_dirs` as directories once they appear
        /// there. The walk sees the original file entries.
        fn with_flipped_dirs(mut self, flipped_dirs: Arc<Mutex<HashSet<PathBuf>>>) -> Self {
            self.flipped_dirs = Some(flipped_dirs);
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
            let Some(children) = self.children.get(path) else {
                return Err(std::io::Error::new(ErrorKind::NotFound, "not found"));
            };

            for child in children {
                let Some(meta) = self.metadata.get(child) else {
                    continue;
                };
                if visit(DirEntryInfo {
                    path: child.clone(),
                    meta: *meta,
                })
                .is_break()
                {
                    return Ok(());
                }
            }

            Ok(())
        }

        fn metadata(&self, path: &Path) -> std::io::Result<FileMeta> {
            let meta = self
                .metadata
                .get(path)
                .copied()
                .ok_or_else(|| std::io::Error::new(ErrorKind::NotFound, "not found"))?;
            let flipped = self.flipped_dirs.as_ref().is_some_and(|flipped| {
                flipped
                    .lock()
                    .map(|flipped| flipped.contains(path))
                    .unwrap_or(false)
            });
            if flipped {
                return Ok(FileMeta {
                    kind: EntryKind::Directory,
                    len: 0,
                    attributes: meta.attributes,
                });
            }
            if self.reparse_on_metadata.contains(path) {
                Ok(FileMeta {
                    attributes: meta.attributes | FILE_ATTRIBUTE_REPARSE_POINT,
                    ..meta
                })
            } else {
                Ok(meta)
            }
        }

        fn query_recycle_bin(&self) -> std::io::Result<RecycleBinInfo> {
            if self.recycle_query_fails {
                return Err(std::io::Error::other("simulated query failure"));
            }
            Ok(self.recycle)
        }
    }

    #[derive(Default)]
    struct FakeGate {
        reject: HashSet<PathBuf>,
        reject_on_call: Option<usize>,
        calls: AtomicUsize,
    }

    impl RootGate for FakeGate {
        fn validate(&self, _category_id: &str, root: &Path) -> Result<PathBuf, String> {
            let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            if self.reject_on_call == Some(call) || self.reject.contains(root) {
                Err(format!("{}: rejected by the test gate", root.display()))
            } else {
                Ok(root.to_path_buf())
            }
        }
    }

    #[derive(Default)]
    struct FakePathGuard {
        outside: HashSet<PathBuf>,
    }

    impl PathGuard for FakePathGuard {
        fn canonicalize(&self, path: &Path) -> Result<PathBuf, String> {
            if self.outside.contains(path) {
                Ok(PathBuf::from(r"C:\Outside\swapped"))
            } else {
                Ok(path.to_path_buf())
            }
        }
    }

    type PendingDirFlip = Option<(Vec<PathBuf>, Arc<Mutex<HashSet<PathBuf>>>)>;

    #[derive(Default)]
    struct FakeRecycler {
        fail: HashSet<PathBuf>,
        permanent: HashSet<PathBuf>,
        /// A batch containing one of these paths reports a shell-level abort,
        /// mirroring `GetAnyOperationsAborted`.
        aborts: HashSet<PathBuf>,
        /// Paths reported as not attempted on the first batch that contains
        /// them; the retry then handles them normally.
        not_attempted_once: Mutex<HashSet<PathBuf>>,
        /// Paths reported as not attempted on every attempt.
        not_attempted_always: HashSet<PathBuf>,
        /// After the first recycle call, mark these paths as directories in
        /// the shared `FakeFs` set.
        flip_after_first_batch: Mutex<PendingDirFlip>,
        batches: Mutex<Vec<Vec<PathBuf>>>,
        permanent_batches: Mutex<Vec<Vec<PathBuf>>>,
        empty_calls: AtomicUsize,
    }

    impl FakeRecycler {
        fn attempted(&self) -> Vec<PathBuf> {
            self.batches
                .lock()
                .expect("batches")
                .iter()
                .flatten()
                .cloned()
                .collect()
        }

        fn permanent_attempted(&self) -> Vec<PathBuf> {
            self.permanent_batches
                .lock()
                .expect("permanent_batches")
                .iter()
                .flatten()
                .cloned()
                .collect()
        }

        fn batch_sizes(&self) -> Vec<usize> {
            self.batches
                .lock()
                .expect("batches")
                .iter()
                .map(Vec::len)
                .collect()
        }
    }

    impl Recycler for FakeRecycler {
        fn recycle_batch(&self, paths: &[PathBuf]) -> Result<BatchOutcome, String> {
            self.batches.lock().expect("batches").push(paths.to_vec());

            if let Some((flipped_paths, flipped_dirs)) = self
                .flip_after_first_batch
                .lock()
                .expect("flip_after_first_batch")
                .take()
            {
                flipped_dirs
                    .lock()
                    .expect("flipped_dirs")
                    .extend(flipped_paths);
            }

            let mut once = self.not_attempted_once.lock().expect("not_attempted_once");
            let mut aborted = paths.iter().any(|path| self.aborts.contains(path));
            let outcomes = paths
                .iter()
                .map(|path| {
                    if once.contains(path) || self.not_attempted_always.contains(path) {
                        aborted = true;
                        RecycleOutcome::NotAttempted
                    } else if self.fail.contains(path) {
                        RecycleOutcome::Failed("simulated failure".to_string())
                    } else if self.permanent.contains(path) {
                        RecycleOutcome::PermanentDeleted
                    } else {
                        RecycleOutcome::Moved
                    }
                })
                .collect();

            once.retain(|path| !paths.contains(path));
            Ok(BatchOutcome { aborted, outcomes })
        }

        fn permanent_delete_batch(
            &self,
            paths: &[PathBuf],
            _owning_root: &Path,
        ) -> Result<BatchOutcome, String> {
            self.permanent_batches
                .lock()
                .expect("permanent_batches")
                .push(paths.to_vec());

            // A permanent batch never recycles, so an ordinary path is
            // `Deleted`. Locked files and aborts are simulated through `fail`;
            // the shell-abort tail logic is exercised on the recycle path.
            let outcomes = paths
                .iter()
                .map(|path| {
                    if self.fail.contains(path) {
                        RecycleOutcome::Failed("simulated failure".to_string())
                    } else {
                        RecycleOutcome::Deleted
                    }
                })
                .collect();

            Ok(BatchOutcome {
                aborted: false,
                outcomes,
            })
        }

        fn empty_recycle_bin(&self) -> Result<(), String> {
            self.empty_calls.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    #[derive(Default)]
    struct FakeLog {
        lines: Vec<String>,
        notes: Vec<String>,
        flushes: usize,
    }

    impl LogSink for FakeLog {
        fn record(&mut self, category_id: &str, path: &Path, result: AttemptResult<'_>) {
            let line = match result {
                AttemptResult::Moved => format!("OK {category_id} {}", path.display()),
                AttemptResult::Permanent(message) => {
                    format!("PERM {category_id} {} {message}", path.display())
                }
                AttemptResult::Failed(error) => {
                    format!("FAIL {category_id} {} {error}", path.display())
                }
            };
            self.lines.push(line);
        }

        fn note(&mut self, category_id: &str, message: &str) {
            self.notes.push(format!("NOTE {category_id} {message}"));
        }

        fn flush(&mut self) {
            self.flushes += 1;
        }
    }

    fn test_known() -> KnownFolders {
        KnownFolders {
            local_app_data: Some(PathBuf::from(r"C:\Users\tester\AppData\Local")),
            roaming_app_data: Some(PathBuf::from(r"C:\Users\tester\AppData\Roaming")),
            profile: Some(PathBuf::from(r"C:\Users\tester")),
            temp: Some(PathBuf::from(r"C:\Temp")),
            windows: Some(PathBuf::from(r"C:\Windows")),
            program_data: Some(PathBuf::from(r"C:\ProgramData")),
            program_files: Some(PathBuf::from(r"C:\Program Files")),
            program_files_x86: Some(PathBuf::from(r"C:\Program Files (x86)")),
            ..KnownFolders::default()
        }
    }

    fn request(ids: &[&str], dry_run: bool) -> CleanRequest {
        CleanRequest {
            category_ids: ids.iter().map(|id| (*id).to_string()).collect(),
            dry_run,
            confirmed: true,
            permanent_delete_regenerable: true,
        }
    }

    fn run_with(
        request: &CleanRequest,
        fs: &FakeFs,
        gate: &FakeGate,
        path_guard: &FakePathGuard,
        recycler: &FakeRecycler,
        log: Option<&mut dyn LogSink>,
        excluded: &[PathBuf],
    ) -> Result<CleanResult, String> {
        run_in_mode(
            request, fs, gate, path_guard, recycler, false, log, excluded,
        )
    }

    /// Run with the permanent-delete policy on, so `permanent_safe`
    /// categories take the permanent path.
    fn run_permanent(
        request: &CleanRequest,
        fs: &FakeFs,
        gate: &FakeGate,
        path_guard: &FakePathGuard,
        recycler: &FakeRecycler,
        log: Option<&mut dyn LogSink>,
        excluded: &[PathBuf],
    ) -> Result<CleanResult, String> {
        run_in_mode(request, fs, gate, path_guard, recycler, true, log, excluded)
    }

    #[allow(clippy::too_many_arguments)]
    fn run_in_mode(
        request: &CleanRequest,
        fs: &FakeFs,
        gate: &FakeGate,
        path_guard: &FakePathGuard,
        recycler: &FakeRecycler,
        permanent_regenerable: bool,
        log: Option<&mut dyn LogSink>,
        excluded: &[PathBuf],
    ) -> Result<CleanResult, String> {
        run_with_ack(
            request,
            fs,
            gate,
            path_guard,
            recycler,
            permanent_regenerable,
            true,
            log,
            excluded,
        )
    }

    /// Run with an explicit acknowledgement state.
    #[allow(clippy::too_many_arguments)]
    fn run_with_ack(
        request: &CleanRequest,
        fs: &FakeFs,
        gate: &FakeGate,
        path_guard: &FakePathGuard,
        recycler: &FakeRecycler,
        permanent_regenerable: bool,
        permanent_ack: bool,
        log: Option<&mut dyn LogSink>,
        excluded: &[PathBuf],
    ) -> Result<CleanResult, String> {
        run_clean(
            request,
            fs,
            &test_known(),
            gate,
            path_guard,
            recycler,
            excluded,
            log,
            None,
            permanent_regenerable,
            permanent_ack,
            &|_| {},
        )
    }

    fn run(
        request: &CleanRequest,
        fs: &FakeFs,
        recycler: &FakeRecycler,
        log: Option<&mut dyn LogSink>,
        excluded: &[PathBuf],
    ) -> Result<CleanResult, String> {
        run_with(
            request,
            fs,
            &FakeGate::default(),
            &FakePathGuard::default(),
            recycler,
            log,
            excluded,
        )
    }

    #[test]
    fn request_json_uses_the_documented_snake_case_keys() {
        let request: CleanRequest = serde_json::from_str(
            r#"{"category_ids":["user_temp"],"dry_run":true,"confirmed":false,"permanent_delete_regenerable":true}"#,
        )
        .expect("the documented snake_case request must deserialize");

        assert_eq!(request.category_ids, vec!["user_temp"]);
        assert!(request.dry_run);
        assert!(!request.confirmed);
        assert!(request.permanent_delete_regenerable);

        // An older caller that omits the flag is never treated as permanent.
        let request: CleanRequest =
            serde_json::from_str(r#"{"category_ids":["user_temp"]}"#).expect("minimal request");
        assert!(!request.permanent_delete_regenerable);
    }

    #[test]
    fn only_selected_categories_are_attempted() {
        let fs = FakeFs::new()
            .with_file(r"C:\Temp\keep.tmp", 10)
            .with_file(r"C:\Users\tester\AppData\Local\CrashDumps\old.dmp", 20);
        let recycler = FakeRecycler::default();

        let result = run(&request(&["user_temp"], false), &fs, &recycler, None, &[])
            .expect("clean should run");

        assert_eq!(result.categories.len(), 1);
        assert_eq!(result.categories[0].category_id, "user_temp");
        assert_eq!(result.moved, 1);
        assert_eq!(result.bytes_moved, 10);
        assert_eq!(
            recycler.attempted(),
            vec![PathBuf::from(r"C:\Temp\keep.tmp")]
        );
    }

    #[test]
    fn reparse_points_and_app_directories_are_skipped() {
        let fs = FakeFs::new()
            .with_file(r"C:\Temp\keep.tmp", 5)
            .with_reparse_dir(r"C:\Temp\link")
            .with_file(r"C:\Temp\link\secret.tmp", 100)
            .with_file(r"C:\Temp\app\installed.dll", 200)
            .with_file(r"C:\Temp\app\logs\run.log", 300);
        let recycler = FakeRecycler::default();
        let excluded = vec![PathBuf::from(r"C:\Temp\app")];

        let result = run(
            &request(&["user_temp"], false),
            &fs,
            &recycler,
            None,
            &excluded,
        )
        .expect("clean should run");

        assert_eq!(
            recycler.attempted(),
            vec![PathBuf::from(r"C:\Temp\keep.tmp")]
        );
        assert_eq!(result.moved, 1);
        assert!(result.skipped >= 2, "skipped {}", result.skipped);
    }

    #[test]
    fn a_failed_path_is_counted_once_and_never_retried() {
        let fs = FakeFs::new()
            .with_file(r"C:\Temp\a.tmp", 1)
            .with_file(r"C:\Temp\b.tmp", 2)
            .with_file(r"C:\Temp\c.tmp", 3);
        let mut recycler = FakeRecycler::default();
        recycler.fail.insert(PathBuf::from(r"C:\Temp\b.tmp"));

        let result = run(&request(&["user_temp"], false), &fs, &recycler, None, &[])
            .expect("clean should run");

        assert_eq!(result.moved, 2);
        assert_eq!(result.failed, 1);
        assert_eq!(result.bytes_moved, 4);

        let attempted = recycler.attempted();
        assert_eq!(attempted.len(), 3);
        assert_eq!(
            attempted
                .iter()
                .filter(|path| *path == &PathBuf::from(r"C:\Temp\b.tmp"))
                .count(),
            1,
            "a failed path must not be retried"
        );
    }

    #[test]
    fn a_failed_item_does_not_stop_the_walk() {
        // The fake walk is LIFO: the first directory inserted at the root is
        // visited last. Insert `second` first so `first` is attempted first.
        let fs = FakeFs::new()
            .with_file(r"C:\Temp\second\b.tmp", 3)
            .with_file(r"C:\Temp\first\a.tmp", 1)
            .with_file(r"C:\Temp\first\locked.tmp", 2);
        let mut recycler = FakeRecycler::default();
        recycler
            .fail
            .insert(PathBuf::from(r"C:\Temp\first\locked.tmp"));
        recycler
            .aborts
            .insert(PathBuf::from(r"C:\Temp\first\locked.tmp"));
        let mut log = FakeLog::default();

        let result = run(
            &request(&["user_temp"], false),
            &fs,
            &recycler,
            Some(&mut log),
            &[],
        )
        .expect("clean should run");

        assert_eq!(
            recycler.attempted(),
            vec![
                PathBuf::from(r"C:\Temp\first\a.tmp"),
                PathBuf::from(r"C:\Temp\first\locked.tmp"),
                PathBuf::from(r"C:\Temp\second\b.tmp"),
            ],
            "the failed item must not stop the remaining directories"
        );
        assert_eq!(result.moved, 2);
        assert_eq!(result.failed, 1);
        assert!(
            !result.aborted,
            "a per-item failure must not be reported as a shell abort"
        );
        assert!(
            log.notes
                .iter()
                .all(|note| !note.contains("the shell stopped this category")),
            "a per-item failure must not be noted as an interruption: {:?}",
            log.notes
        );
    }

    #[test]
    fn an_unattempted_tail_is_retried_and_moved() {
        let fs = FakeFs::new()
            .with_file(r"C:\Temp\a.tmp", 1)
            .with_file(r"C:\Temp\b.tmp", 2)
            .with_file(r"C:\Temp\c.tmp", 3)
            .with_file(r"C:\Temp\d.tmp", 4);
        let mut recycler = FakeRecycler::default();
        recycler.fail.insert(PathBuf::from(r"C:\Temp\b.tmp"));
        recycler
            .not_attempted_once
            .lock()
            .expect("not_attempted_once")
            .extend([
                PathBuf::from(r"C:\Temp\c.tmp"),
                PathBuf::from(r"C:\Temp\d.tmp"),
            ]);
        let mut log = FakeLog::default();

        let result = run(
            &request(&["user_temp"], false),
            &fs,
            &recycler,
            Some(&mut log),
            &[],
        )
        .expect("clean should run");

        assert_eq!(
            recycler.batch_sizes(),
            vec![4, 2],
            "the unattempted tail is retried once in a fresh batch"
        );
        assert_eq!(result.moved, 3);
        assert_eq!(result.failed, 1);
        assert_eq!(result.skipped, 0);
        assert!(!result.aborted, "a successful retry is not a shell abort");

        let attempted = recycler.attempted();
        assert_eq!(
            attempted
                .iter()
                .filter(|path| *path == &PathBuf::from(r"C:\Temp\b.tmp"))
                .count(),
            1,
            "a real per-item error is never retried"
        );
        assert_eq!(
            attempted
                .iter()
                .filter(|path| *path == &PathBuf::from(r"C:\Temp\c.tmp"))
                .count(),
            2,
            "the retried tail must actually be attempted twice"
        );
    }

    #[test]
    fn the_retry_rechecks_the_tail_and_skips_a_new_directory() {
        let flipped = Arc::new(Mutex::new(HashSet::new()));
        let fs = FakeFs::new()
            .with_file(r"C:\Temp\a.tmp", 1)
            .with_file(r"C:\Temp\b.tmp", 2)
            .with_file(r"C:\Temp\c.tmp", 3)
            .with_file(r"C:\Temp\d.tmp", 4)
            .with_flipped_dirs(Arc::clone(&flipped));
        let mut recycler = FakeRecycler::default();
        recycler.fail.insert(PathBuf::from(r"C:\Temp\b.tmp"));
        recycler
            .not_attempted_once
            .lock()
            .expect("not_attempted_once")
            .extend([
                PathBuf::from(r"C:\Temp\c.tmp"),
                PathBuf::from(r"C:\Temp\d.tmp"),
            ]);
        *recycler
            .flip_after_first_batch
            .lock()
            .expect("flip_after_first_batch") =
            Some((vec![PathBuf::from(r"C:\Temp\c.tmp")], Arc::clone(&flipped)));
        let mut log = FakeLog::default();

        let result = run(
            &request(&["user_temp"], false),
            &fs,
            &recycler,
            Some(&mut log),
            &[],
        )
        .expect("clean should run");

        assert_eq!(
            recycler.batch_sizes(),
            vec![4, 1],
            "the new directory must not be requeued for the retry"
        );
        assert_eq!(result.moved, 2, "a and the retried d");
        assert_eq!(result.failed, 1, "only the real per-item error");
        assert_eq!(
            result.skipped, 1,
            "the rejected tail path is skipped exactly once"
        );
        assert!(!result.aborted);

        let attempted = recycler.attempted();
        assert_eq!(
            attempted
                .iter()
                .filter(|path| *path == &PathBuf::from(r"C:\Temp\c.tmp"))
                .count(),
            1,
            "the new directory only appears in the first batch"
        );
        assert_eq!(
            attempted
                .iter()
                .filter(|path| *path == &PathBuf::from(r"C:\Temp\d.tmp"))
                .count(),
            2,
            "the remaining file is retried"
        );
        assert!(
            result.categories[0]
                .errors
                .iter()
                .all(|error| !error.contains("c.tmp")),
            "a rejected tail path is not a delete failure: {:?}",
            result.categories[0].errors
        );
    }

    #[test]
    fn a_genuine_abort_with_unattempted_paths_stops_only_its_category() {
        // `later` is inserted first so the root batch (a, b) is flushed first.
        let fs = FakeFs::new()
            .with_file(r"C:\Temp\later\c.tmp", 4)
            .with_file(r"C:\Temp\a.tmp", 1)
            .with_file(r"C:\Temp\b.tmp", 2)
            .with_file(r"C:\Users\tester\AppData\Local\npm-cache\_cacache\index", 3);
        let mut recycler = FakeRecycler::default();
        for path in [r"C:\Temp\a.tmp", r"C:\Temp\b.tmp"] {
            recycler.not_attempted_always.insert(PathBuf::from(path));
        }
        let mut log = FakeLog::default();

        let result = run(
            &request(&["user_temp", "package_caches"], false),
            &fs,
            &recycler,
            Some(&mut log),
            &[],
        )
        .expect("clean should run");

        assert!(
            result.aborted,
            "an abort that survives the retry with no real error is genuine"
        );
        assert_eq!(result.categories.len(), 2);
        assert_eq!(result.moved, 1, "only the later category moves a file");
        assert_eq!(result.failed, 0);
        assert_eq!(
            result.skipped, 2,
            "the unattempted tail is counted honestly as skipped"
        );
        assert_eq!(result.categories[0].skipped, 2);

        let attempted = recycler.attempted();
        assert!(
            !attempted.contains(&PathBuf::from(r"C:\Temp\later\c.tmp")),
            "the rest of the aborted category must not be visited"
        );
        assert!(
            attempted.contains(&PathBuf::from(
                r"C:\Users\tester\AppData\Local\npm-cache\_cacache\index"
            )),
            "a later category must still run after a genuine abort"
        );
        assert!(
            log.notes
                .iter()
                .any(|note| note.contains("user_temp") && note.contains("stopped this category")),
            "the interrupted category must be named in a NOTE: {:?}",
            log.notes
        );
        assert!(
            result.categories[1]
                .errors
                .iter()
                .all(|error| !error.contains("cleaning stopped before this category")),
            "later categories must not receive the old stop error: {:?}",
            result.categories[1].errors
        );
    }

    #[test]
    fn missing_cache_roots_are_noted_but_not_counted_as_skipped() {
        let fs = FakeFs::new().with_file(
            r"C:\Users\tester\AppData\Local\Google\Chrome\User Data\Default\History",
            5,
        );
        let recycler = FakeRecycler::default();
        let mut log = FakeLog::default();

        let result = run(
            &request(&["chrome_cache"], false),
            &fs,
            &recycler,
            Some(&mut log),
            &[],
        )
        .expect("clean should run");

        assert_eq!(
            result.skipped, 0,
            "missing optional roots are not skipped files"
        );
        assert_eq!(result.categories[0].skipped, 0);
        assert!(
            log.notes
                .iter()
                .any(|note| note.contains("3 of 3 roots not found")),
            "missing roots must be noted in the log: {:?}",
            log.notes
        );
    }

    #[test]
    fn dry_run_never_calls_the_recycler_or_writes_a_log() {
        let fs = FakeFs::new().with_file(r"C:\Temp\a.tmp", 10);
        let recycler = FakeRecycler::default();

        let result = run_clean(
            &request(&["user_temp"], true),
            &fs,
            &test_known(),
            &FakeGate::default(),
            &FakePathGuard::default(),
            &recycler,
            &[],
            None,
            Some(Path::new(r"C:\fake\clean.log")),
            false,
            true,
            &|_| {},
        )
        .expect("dry run should succeed");

        assert!(result.dry_run);
        assert_eq!(result.moved, 0);
        assert_eq!(result.bytes_moved, 0);
        assert_eq!(result.log_path, "");
        assert!(recycler.attempted().is_empty());
        assert_eq!(recycler.empty_calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn dry_run_refuses_a_log_sink() {
        let fs = FakeFs::new().with_file(r"C:\Temp\a.tmp", 10);
        let recycler = FakeRecycler::default();
        let mut log = FakeLog::default();

        let error = run_clean(
            &request(&["user_temp"], true),
            &fs,
            &test_known(),
            &FakeGate::default(),
            &FakePathGuard::default(),
            &recycler,
            &[],
            Some(&mut log),
            None,
            false,
            true,
            &|_| {},
        )
        .expect_err("a dry run with a log must be rejected");

        assert!(error.contains("dry run"), "{error}");
    }

    #[test]
    fn clean_requires_confirmed() {
        let fs = FakeFs::new().with_file(r"C:\Temp\a.tmp", 10);
        let recycler = FakeRecycler::default();
        let mut log = FakeLog::default();
        let mut dirty = request(&["user_temp"], false);
        dirty.confirmed = false;

        let error = run_clean(
            &dirty,
            &fs,
            &test_known(),
            &FakeGate::default(),
            &FakePathGuard::default(),
            &recycler,
            &[],
            Some(&mut log),
            None,
            false,
            true,
            &|_| {},
        )
        .expect_err("confirmed: false must be rejected");

        assert!(error.contains("confirmed"), "{error}");
        assert!(recycler.attempted().is_empty());
        assert!(log.lines.is_empty());
    }

    #[test]
    fn dry_run_does_not_require_confirmation() {
        let fs = FakeFs::new().with_file(r"C:\Temp\a.tmp", 10);
        let recycler = FakeRecycler::default();
        let mut dry = request(&["user_temp"], true);
        dry.confirmed = false;

        let result = run(&dry, &fs, &recycler, None, &[]).expect("dry run should not need consent");

        assert!(result.dry_run);
        assert_eq!(result.moved, 0);
        assert!(recycler.attempted().is_empty());
    }

    #[test]
    fn recycle_bin_cannot_be_combined_with_other_categories() {
        let fs = FakeFs::new()
            .with_file(r"C:\Temp\a.tmp", 1)
            .with_recycle_bin(4_096, 2);
        let recycler = FakeRecycler::default();

        for ids in [
            ["recycle_bin", "user_temp"],
            ["user_temp", "recycle_bin"],
            ["recycle_bin", "crash_dumps"],
        ] {
            let error = run(&request(&ids, false), &fs, &recycler, None, &[])
                .expect_err("a mixed recycle_bin request must be rejected");
            assert!(error.contains("recycle_bin cannot be combined"), "{error}");
        }

        assert!(recycler.attempted().is_empty());
        assert_eq!(recycler.empty_calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn categories_run_in_registry_order() {
        let fs = FakeFs::new()
            .with_file(r"C:\Temp\a.tmp", 1)
            .with_file(r"C:\Users\tester\AppData\Local\npm-cache\_cacache\index", 2);
        let recycler = FakeRecycler::default();

        let result = run(
            &request(&["package_caches", "user_temp"], false),
            &fs,
            &recycler,
            None,
            &[],
        )
        .expect("clean should run");

        let ids: Vec<&str> = result
            .categories
            .iter()
            .map(|category| category.category_id.as_str())
            .collect();
        assert_eq!(ids, vec!["user_temp", "package_caches"]);
    }

    #[test]
    fn duplicate_categories_are_deduplicated() {
        let fs = FakeFs::new().with_file(r"C:\Temp\a.tmp", 1);
        let recycler = FakeRecycler::default();

        let result = run(
            &request(&["user_temp", "user_temp"], false),
            &fs,
            &recycler,
            None,
            &[],
        )
        .expect("duplicates should be deduplicated");

        assert_eq!(result.categories.len(), 1);
        assert_eq!(result.moved, 1);
        assert_eq!(recycler.batch_sizes(), vec![1]);

        let bin_fs = FakeFs::new().with_recycle_bin(10, 1);
        let bin_recycler = FakeRecycler::default();
        let bin_result = run(
            &request(&["recycle_bin", "recycle_bin"], false),
            &bin_fs,
            &bin_recycler,
            None,
            &[],
        )
        .expect("a duplicated recycle_bin is still one category");
        assert_eq!(bin_result.categories.len(), 1);
        assert_eq!(bin_recycler.empty_calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_permanent_deletion_is_never_counted_as_moved() {
        let fs = FakeFs::new().with_file(r"C:\Temp\nuked.tmp", 9);
        let mut recycler = FakeRecycler::default();
        recycler
            .permanent
            .insert(PathBuf::from(r"C:\Temp\nuked.tmp"));
        let mut log = FakeLog::default();

        let result = run(
            &request(&["user_temp"], false),
            &fs,
            &recycler,
            Some(&mut log),
            &[],
        )
        .expect("clean should run");

        assert_eq!(result.moved, 0);
        assert_eq!(result.bytes_moved, 0);
        assert_eq!(result.permanent_deleted, 1);
        assert_eq!(result.failed, 0);
        assert!(
            result.categories[0]
                .errors
                .iter()
                .any(|error| error.contains("permanently deleted")),
            "{:?}",
            result.categories[0].errors
        );
        assert!(
            log.lines
                .iter()
                .any(|line| line.starts_with("PERM user_temp"))
        );
    }

    #[test]
    fn regenerable_categories_are_deleted_permanently_when_the_setting_is_on() {
        let fs = FakeFs::new()
            .with_file(r"C:\Temp\keep.tmp", 10)
            .with_file(r"C:\Users\tester\AppData\Local\CrashDumps\old.dmp", 20);
        let recycler = FakeRecycler::default();
        let mut log = FakeLog::default();

        let result = run_permanent(
            &request(&["user_temp", "crash_dumps"], false),
            &fs,
            &FakeGate::default(),
            &FakePathGuard::default(),
            &recycler,
            Some(&mut log),
            &[],
        )
        .expect("clean should run");

        assert_eq!(
            recycler.permanent_attempted(),
            vec![PathBuf::from(
                r"C:\Users\tester\AppData\Local\CrashDumps\old.dmp"
            )],
            "a regenerable category must use the permanent path"
        );
        assert_eq!(
            recycler.attempted(),
            vec![PathBuf::from(r"C:\Temp\keep.tmp")],
            "user_temp may hold unsaved work and must stay in the bin"
        );
        assert_eq!(result.moved, 1);
        assert_eq!(result.permanent_deleted, 1);
        assert_eq!(
            result.bytes_moved, 10,
            "permanent bytes are not moved bytes"
        );
        assert_eq!(result.failed, 0);

        let crash = result
            .categories
            .iter()
            .find(|category| category.category_id == "crash_dumps")
            .expect("crash_dumps result");
        assert!(crash.permanent_by_setting);
        assert_eq!(crash.permanent_deleted, 1);
        assert_eq!(crash.bytes_permanent, 20);
        assert!(!crash.permanent, "the recycle_bin flag stays bin-only");
        let temp = result
            .categories
            .iter()
            .find(|category| category.category_id == "user_temp")
            .expect("user_temp result");
        assert!(!temp.permanent_by_setting);
        assert_eq!(temp.moved, 1);
        assert_eq!(temp.bytes_permanent, 0);

        assert!(
            log.lines
                .iter()
                .any(|line| line.starts_with("PERM crash_dumps")
                    && line.contains("deleted permanently because the category is regenerable")),
            "the permanent path must be logged as such: {:?}",
            log.lines
        );
        assert!(
            log.notes
                .iter()
                .any(|note| note == "NOTE clean permanent delete: crash_dumps"),
            "the header must name the permanent categories: {:?}",
            log.notes
        );
    }

    #[test]
    fn the_setting_never_changes_the_recycle_bin_category() {
        let fs = FakeFs::new().with_recycle_bin(4_096, 3);
        let recycler = FakeRecycler::default();
        let mut log = FakeLog::default();

        let result = run_permanent(
            &request(&["recycle_bin"], false),
            &fs,
            &FakeGate::default(),
            &FakePathGuard::default(),
            &recycler,
            Some(&mut log),
            &[],
        )
        .expect("clean should run");

        assert_eq!(recycler.empty_calls.load(Ordering::SeqCst), 1);
        assert!(recycler.permanent_attempted().is_empty());
        assert_eq!(result.permanent_deleted, 3);
        assert!(result.categories[0].permanent);
        assert!(
            !result.categories[0].permanent_by_setting,
            "emptying the bin is its own permanent action, not the setting"
        );
        assert!(
            log.notes
                .iter()
                .any(|note| note.contains("permanently emptied the Recycle Bin")),
            "{:?}",
            log.notes
        );
    }

    #[test]
    fn the_setting_off_keeps_every_category_in_the_recycle_bin() {
        let fs = FakeFs::new()
            .with_file(r"C:\Temp\keep.tmp", 10)
            .with_file(r"C:\Users\tester\AppData\Local\CrashDumps\old.dmp", 20);
        let recycler = FakeRecycler::default();

        let result = run_with(
            &request(&["user_temp", "crash_dumps"], false),
            &fs,
            &FakeGate::default(),
            &FakePathGuard::default(),
            &recycler,
            None,
            &[],
        )
        .expect("clean should run");

        assert!(
            recycler.permanent_attempted().is_empty(),
            "the setting off must never call the permanent deleter"
        );
        assert_eq!(recycler.attempted().len(), 2);
        assert_eq!(result.moved, 2);
        assert_eq!(result.permanent_deleted, 0);
        assert!(
            result
                .categories
                .iter()
                .all(|category| !category.permanent_by_setting)
        );
    }

    #[test]
    fn a_mixed_selection_uses_both_paths_in_one_run() {
        let fs = FakeFs::new()
            .with_file(r"C:\Temp\keep.tmp", 1)
            .with_file(r"C:\Users\tester\AppData\Local\CrashDumps\one.dmp", 2)
            .with_file(r"C:\Users\tester\AppData\Local\npm-cache\_cacache\index", 3);
        let recycler = FakeRecycler::default();

        let result = run_permanent(
            &request(&["user_temp", "crash_dumps", "package_caches"], false),
            &fs,
            &FakeGate::default(),
            &FakePathGuard::default(),
            &recycler,
            None,
            &[],
        )
        .expect("clean should run");

        assert_eq!(result.moved, 1, "user_temp is recycled");
        assert_eq!(result.permanent_deleted, 2, "both caches are deleted");
        assert_eq!(
            recycler.attempted(),
            vec![PathBuf::from(r"C:\Temp\keep.tmp")]
        );
        let mut permanent = recycler.permanent_attempted();
        permanent.sort();
        assert_eq!(
            permanent,
            vec![
                PathBuf::from(r"C:\Users\tester\AppData\Local\CrashDumps\one.dmp"),
                PathBuf::from(r"C:\Users\tester\AppData\Local\npm-cache\_cacache\index"),
            ]
        );
    }

    #[test]
    fn a_dry_run_never_calls_either_shell_path() {
        let fs = FakeFs::new().with_file(r"C:\Users\tester\AppData\Local\CrashDumps\one.dmp", 2);
        let recycler = FakeRecycler::default();

        let result = run_permanent(
            &request(&["crash_dumps"], true),
            &fs,
            &FakeGate::default(),
            &FakePathGuard::default(),
            &recycler,
            None,
            &[],
        )
        .expect("dry run should succeed");

        assert!(result.dry_run);
        assert_eq!(result.permanent_deleted, 0);
        assert_eq!(result.categories[0].bytes_permanent, 0);
        assert!(recycler.attempted().is_empty());
        assert!(recycler.permanent_attempted().is_empty());
        assert!(
            result.categories[0].permanent_by_setting,
            "the dry run reports the path a real run would take"
        );
    }

    #[test]
    fn a_locked_file_in_a_permanent_batch_does_not_stop_the_rest() {
        let fs = FakeFs::new()
            .with_file(r"C:\Users\tester\AppData\Local\CrashDumps\a.dmp", 1)
            .with_file(r"C:\Users\tester\AppData\Local\CrashDumps\locked.dmp", 2)
            .with_file(r"C:\Users\tester\AppData\Local\npm-cache\_cacache\index", 3);
        let mut recycler = FakeRecycler::default();
        recycler.fail.insert(PathBuf::from(
            r"C:\Users\tester\AppData\Local\CrashDumps\locked.dmp",
        ));

        let result = run_permanent(
            &request(&["crash_dumps", "package_caches"], false),
            &fs,
            &FakeGate::default(),
            &FakePathGuard::default(),
            &recycler,
            None,
            &[],
        )
        .expect("clean should run");

        assert_eq!(result.permanent_deleted, 2);
        assert_eq!(result.failed, 1);
        assert!(!result.aborted, "a locked file is not a shell abort");
        assert!(
            recycler.permanent_attempted().contains(&PathBuf::from(
                r"C:\Users\tester\AppData\Local\npm-cache\_cacache\index"
            )),
            "a later category must still run after a locked file"
        );
    }

    #[test]
    fn a_real_permanent_clean_needs_ack_only_when_a_planned_category_has_files() {
        let empty_permanent = r"C:\Users\tester\AppData\Local\CrashDumps";
        let fs = FakeFs::new()
            .with_dir(empty_permanent)
            .with_file(r"C:\Temp\keep.tmp", 5);
        let recycler = FakeRecycler::default();

        let result = run_with_ack(
            &request(&["user_temp", "crash_dumps"], false),
            &fs,
            &FakeGate::default(),
            &FakePathGuard::default(),
            &recycler,
            true,
            false,
            None,
            &[],
        )
        .expect("an empty permanent-safe category must not need an acknowledgement");

        assert_eq!(result.moved, 1);
        assert_eq!(result.permanent_deleted, 0);
        assert!(recycler.permanent_attempted().is_empty());

        // The same request with a real file in the permanent category must be
        // refused before anything is attempted.
        let fs = fs.with_file(r"C:\Users\tester\AppData\Local\CrashDumps\old.dmp", 3);
        let recycler = FakeRecycler::default();
        let error = run_with_ack(
            &request(&["user_temp", "crash_dumps"], false),
            &fs,
            &FakeGate::default(),
            &FakePathGuard::default(),
            &recycler,
            true,
            false,
            None,
            &[],
        )
        .expect_err("a non-empty permanent category needs the acknowledgement");

        assert!(error.contains("not acknowledged"), "{error}");
        assert!(error.contains("crash_dumps"), "{error}");
        assert!(recycler.attempted().is_empty());
        assert!(recycler.permanent_attempted().is_empty());
    }

    #[test]
    fn a_dry_run_of_a_permanent_category_needs_no_acknowledgement() {
        let fs = FakeFs::new().with_file(r"C:\Users\tester\AppData\Local\CrashDumps\old.dmp", 3);
        let recycler = FakeRecycler::default();

        let result = run_with_ack(
            &request(&["crash_dumps"], true),
            &fs,
            &FakeGate::default(),
            &FakePathGuard::default(),
            &recycler,
            true,
            false,
            None,
            &[],
        )
        .expect("a dry run never deletes and needs no acknowledgement");

        assert!(result.dry_run);
        assert_eq!(result.categories[0].files, 1);
        assert!(recycler.permanent_attempted().is_empty());
    }

    #[test]
    fn the_permanent_path_keeps_the_recheck_and_the_path_guard() {
        // `with_reparse_on_metadata` simulates a symlink or junction: Windows
        // marks both with FILE_ATTRIBUTE_REPARSE_POINT, which is exactly what
        // the guard checks before the permanent batch.
        let fs = FakeFs::new()
            .with_file(r"C:\Users\tester\AppData\Local\CrashDumps\keep.dmp", 1)
            .with_file(r"C:\Users\tester\AppData\Local\CrashDumps\swapped.dmp", 2)
            .with_reparse_on_metadata(r"C:\Users\tester\AppData\Local\CrashDumps\swapped.dmp");
        let mut path_guard = FakePathGuard::default();
        path_guard.outside.insert(PathBuf::from(
            r"C:\Users\tester\AppData\Local\CrashDumps\keep.dmp",
        ));
        let recycler = FakeRecycler::default();

        let result = run_permanent(
            &request(&["crash_dumps"], false),
            &fs,
            &FakeGate::default(),
            &path_guard,
            &recycler,
            None,
            &[],
        )
        .expect("clean should run");

        assert!(
            recycler.permanent_attempted().is_empty(),
            "a reparse point and an escaped path never reach the shell"
        );
        assert_eq!(result.permanent_deleted, 0);
        assert!(result.skipped >= 2, "skipped {}", result.skipped);
        assert!(
            result.categories[0]
                .errors
                .iter()
                .any(|error| error.contains("canonical path left the owning root")),
            "{:?}",
            result.categories[0].errors
        );
    }

    #[test]
    fn a_path_that_canonicalizes_outside_the_root_is_dropped() {
        let fs = FakeFs::new()
            .with_file(r"C:\Temp\keep.tmp", 1)
            .with_file(r"C:\Temp\swapped.tmp", 2);
        let mut path_guard = FakePathGuard::default();
        path_guard
            .outside
            .insert(PathBuf::from(r"C:\Temp\swapped.tmp"));
        let recycler = FakeRecycler::default();

        let result = run_with(
            &request(&["user_temp"], false),
            &fs,
            &FakeGate::default(),
            &path_guard,
            &recycler,
            None,
            &[],
        )
        .expect("clean should run");

        assert_eq!(
            recycler.attempted(),
            vec![PathBuf::from(r"C:\Temp\keep.tmp")]
        );
        assert_eq!(result.moved, 1);
        assert!(result.skipped >= 1);
    }

    #[test]
    fn a_path_that_becomes_a_reparse_point_is_dropped() {
        let fs = FakeFs::new()
            .with_file(r"C:\Temp\keep.tmp", 1)
            .with_file(r"C:\Temp\swapped.tmp", 2)
            .with_reparse_on_metadata(r"C:\Temp\swapped.tmp");
        let recycler = FakeRecycler::default();

        let result = run(&request(&["user_temp"], false), &fs, &recycler, None, &[])
            .expect("clean should run");

        assert_eq!(
            recycler.attempted(),
            vec![PathBuf::from(r"C:\Temp\keep.tmp")]
        );
        assert_eq!(result.moved, 1);
        assert!(result.skipped >= 1);
    }

    #[test]
    fn a_root_rejected_on_the_second_validation_is_not_cleaned() {
        let fs = FakeFs::new().with_file(r"C:\Temp\a.tmp", 1);
        let gate = FakeGate {
            reject_on_call: Some(2),
            ..FakeGate::default()
        };
        let recycler = FakeRecycler::default();

        let result = run_with(
            &request(&["user_temp"], false),
            &fs,
            &gate,
            &FakePathGuard::default(),
            &recycler,
            None,
            &[],
        )
        .expect("the request itself is valid");

        assert!(
            recycler.attempted().is_empty(),
            "the second root validation must stop the walk"
        );
        assert_eq!(result.moved, 0);
        assert!(result.skipped >= 1);
    }

    #[test]
    fn batches_do_not_span_directories() {
        let fs = FakeFs::new()
            .with_file(r"C:\Temp\a\one.tmp", 1)
            .with_file(r"C:\Temp\a\two.tmp", 1)
            .with_file(r"C:\Temp\b\three.tmp", 1);
        let recycler = FakeRecycler::default();

        let result = run(&request(&["user_temp"], false), &fs, &recycler, None, &[])
            .expect("clean should run");

        let mut sizes = recycler.batch_sizes();
        sizes.sort_unstable();
        assert_eq!(sizes, vec![1, 2]);
        assert_eq!(result.moved, 3);
    }

    #[test]
    fn the_log_receives_one_line_per_attempted_path() {
        let fs = FakeFs::new()
            .with_file(r"C:\Temp\ok.tmp", 1)
            .with_file(r"C:\Temp\bad.tmp", 2);
        let mut recycler = FakeRecycler::default();
        recycler.fail.insert(PathBuf::from(r"C:\Temp\bad.tmp"));
        let mut log = FakeLog::default();

        let result = run(
            &request(&["user_temp"], false),
            &fs,
            &recycler,
            Some(&mut log),
            &[],
        )
        .expect("clean should run");

        assert_eq!(log.lines.len(), 2);
        assert!(
            log.lines
                .iter()
                .any(|line| line.starts_with("OK user_temp"))
        );
        assert!(
            log.lines
                .iter()
                .any(|line| line.starts_with("FAIL user_temp"))
        );
        assert_eq!(
            log.lines.len() as u64,
            result.moved + result.failed + result.permanent_deleted,
            "exactly one line per attempted path"
        );
        assert!(
            log.notes
                .iter()
                .any(|note| note == "NOTE clean planned 2 files, 3 bytes"),
            "the log must start with the planned totals: {:?}",
            log.notes
        );
        assert!(log.flushes >= 1, "the batch must flush the log");
    }

    #[test]
    fn recycle_bin_dry_run_reports_without_emptying() {
        let fs = FakeFs::new().with_recycle_bin(4_096, 3);
        let recycler = FakeRecycler::default();

        let result = run(&request(&["recycle_bin"], true), &fs, &recycler, None, &[])
            .expect("dry run should succeed");

        assert_eq!(result.categories.len(), 1);
        assert_eq!(result.categories[0].bytes, 4_096);
        assert_eq!(result.categories[0].files, 3);
        assert_eq!(result.categories[0].permanent_deleted, 0);
        assert!(result.categories[0].permanent);
        assert_eq!(recycler.empty_calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn recycle_bin_is_emptied_once_and_marked_permanent() {
        let fs = FakeFs::new().with_recycle_bin(4_096, 3);
        let recycler = FakeRecycler::default();
        let mut log = FakeLog::default();

        let result = run(
            &request(&["recycle_bin"], false),
            &fs,
            &recycler,
            Some(&mut log),
            &[],
        )
        .expect("clean should run");

        assert_eq!(recycler.empty_calls.load(Ordering::SeqCst), 1);
        assert_eq!(result.moved, 0);
        assert_eq!(result.bytes_moved, 0);
        assert_eq!(result.permanent_deleted, 3);
        assert!(result.categories[0].permanent);
        assert_eq!(result.categories[0].permanent_deleted, 3);
        assert_eq!(result.failed, 0);
        assert!(
            log.notes
                .iter()
                .any(|note| note.contains("permanently emptied the Recycle Bin")),
            "the permanent action must be logged"
        );
    }

    #[test]
    fn a_failed_recycle_bin_query_does_not_empty_the_bin() {
        let fs = FakeFs::new().with_recycle_query_failure();
        let recycler = FakeRecycler::default();
        let mut log = FakeLog::default();

        let result = run(
            &request(&["recycle_bin"], false),
            &fs,
            &recycler,
            Some(&mut log),
            &[],
        )
        .expect("the request itself is valid");

        assert_eq!(recycler.empty_calls.load(Ordering::SeqCst), 0);
        assert_eq!(result.permanent_deleted, 0);
        assert_eq!(result.failed, 1);
        assert_eq!(result.categories[0].bytes, 0);
        assert_eq!(result.categories[0].files, 0);
        assert!(
            result.categories[0]
                .errors
                .iter()
                .any(|error| error.contains("query failed"))
        );
        assert!(
            result.categories[0]
                .errors
                .iter()
                .any(|error| error.contains("not emptied"))
        );
        assert!(
            log.notes.iter().any(|note| note.contains("not emptied")),
            "the skipped permanent action must be logged"
        );
    }

    #[test]
    fn unknown_and_empty_selections_are_rejected() {
        let fs = FakeFs::new();
        let recycler = FakeRecycler::default();

        assert!(
            run(
                &request(&["not_a_category"], false),
                &fs,
                &recycler,
                None,
                &[]
            )
            .is_err()
        );
        assert!(run(&request(&[], false), &fs, &recycler, None, &[]).is_err());
        assert!(recycler.attempted().is_empty());
    }

    #[test]
    fn files_are_streamed_in_bounded_batches() {
        let mut fs = FakeFs::new();
        for index in 0..300 {
            fs = fs.with_file(&format!(r"C:\Temp\file_{index}.tmp"), 1);
        }
        let recycler = FakeRecycler::default();

        let result = run(&request(&["user_temp"], false), &fs, &recycler, None, &[])
            .expect("clean should run");

        assert_eq!(result.moved, 300);
        assert_eq!(recycler.batch_sizes(), vec![128, 128, 44]);
    }

    /// Local-only end-to-end check on a tiny unique fixture. It never points a
    /// category at real user data. Run with
    /// `cargo test real_clean_moves_a_temp_fixture_and_logs_it -- --ignored --nocapture`.
    #[test]
    #[ignore = "moves real fixture files to the Recycle Bin; run locally on Windows"]
    fn real_clean_moves_a_temp_fixture_and_logs_it() {
        use std::time::SystemTime;

        use crate::cleaner::log::CleanLog;
        use crate::cleaner::recycle::WindowsRecycler;
        use crate::cleaner::test_support::TempFixture;
        use crate::cleaner::validate::{RealPathGuard, RealRootGate};
        use crate::scanner::fsops::{FileOps, RealFs};

        let fixture = TempFixture::new("real-clean");
        let first = fixture.join("first.tmp");
        let second = fixture.join("second.tmp");
        std::fs::write(&first, b"first fixture").expect("write first fixture");
        std::fs::write(&second, b"second fixture").expect("write second fixture");

        let log_fixture = TempFixture::new("real-clean-log");
        let mut log = CleanLog::create(log_fixture.path(), SystemTime::now()).expect("create log");
        let log_path = log.path().to_path_buf();

        let known = KnownFolders {
            temp: Some(fixture.path().to_path_buf()),
            ..KnownFolders::default()
        };
        let gate = RealRootGate::new(&known, &[]);
        let path_guard = RealPathGuard;
        let recycler = WindowsRecycler;
        let before = RealFs
            .query_recycle_bin()
            .expect("query Recycle Bin before");

        let result = run_clean(
            &request(&["user_temp"], false),
            &RealFs,
            &known,
            &gate,
            &path_guard,
            &recycler,
            &[],
            Some(&mut log),
            Some(&log_path),
            false,
            true,
            &|_| {},
        )
        .expect("real clean should run");
        log.flush().expect("flush log");

        let after = RealFs.query_recycle_bin().expect("query Recycle Bin after");
        println!(
            "fixture={} moved={} bytes_moved={} permanent_deleted={} before_items={} after_items={} log={}",
            fixture.path().display(),
            result.moved,
            result.bytes_moved,
            result.permanent_deleted,
            before.items,
            after.items,
            log_path.display()
        );

        assert_eq!(result.moved, 2);
        assert_eq!(result.permanent_deleted, 0);
        assert_eq!(result.failed, 0);
        assert!(
            !first.exists(),
            "the first fixture should have left its path"
        );
        assert!(
            !second.exists(),
            "the second fixture should have left its path"
        );
        assert!(
            after.items >= before.items + 2,
            "both fixtures should be in the Recycle Bin: {} -> {}",
            before.items,
            after.items
        );

        let content = std::fs::read_to_string(&log_path).expect("read log");
        assert_eq!(
            content
                .lines()
                .filter(|line| line.contains("] OK "))
                .count(),
            2
        );
    }
}
