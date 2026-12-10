//! Shell and direct deletion.
//!
//! [`Recycler::recycle_batch`] moves user files with `IFileOperation` using
//! `FOF_ALLOWUNDO`, `FOFX_RECYCLEONDELETE` and `FOF_WANTNUKEWARNING`. When a
//! volume or the bin cannot hold a file the shell may delete it permanently; a
//! progress sink observes `PostDeleteItem` and such paths are reported as
//! [`RecycleOutcome::PermanentDeleted`], never as moved.
//!
//! [`Recycler::permanent_delete_batch`] is the explicit permanent path for
//! regenerable categories. It does not use COM or `IFileOperation`: every path
//! is deleted directly with `DeleteFileW`, which is what makes it much cheaper
//! than a recycle. It reports [`RecycleOutcome::Deleted`]. A failure is
//! reported per path and never stops the batch. There is no delete fallback on
//! the recycle path and no retry here.

use std::collections::HashMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows::Win32::Storage::FileSystem::DeleteFileW;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, IBindCtx};
use windows::Win32::UI::Shell::{
    FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING,
    FOFX_RECYCLEONDELETE, FileOperation, IFileOperation, IFileOperationProgressSink,
    IFileOperationProgressSink_Impl, IShellItem, SHCreateItemFromParsingName, SHERB_NOCONFIRMATION,
    SHERB_NOPROGRESSUI, SHERB_NOSOUND, SHEmptyRecycleBinW, SIGDN_FILESYSPATH,
};
use windows::core::{IUnknownImpl, PCWSTR, Result as WinResult, implement};

use crate::cleaner::validate::is_under;
use crate::scanner::paths::ComGuard;
use crate::scanner::scan::path_key;

/// Result for one path handed to the cleaner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecycleOutcome {
    Moved,
    /// Deleted permanently by the direct path because the category is
    /// regenerable and the setting asked for it.
    Deleted,
    /// The shell deleted the file permanently because the Recycle Bin could
    /// not hold it. This is never reported as a move.
    PermanentDeleted,
    /// A real per-item error, with the OS or HRESULT text.
    Failed(String),
    /// The shell never reported anything for this path, usually because the
    /// batch was aborted before reaching it. It is safe to retry once.
    NotAttempted,
}

/// Result of one batched operation. `outcomes` has one entry per input path,
/// in the same order. On the recycle path `aborted` mirrors `IFileOperation`'s
/// `GetAnyOperationsAborted`; the shell sets it for per-item failures too, so
/// it is not a user-cancel flag by itself. The direct delete never aborts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchOutcome {
    pub aborted: bool,
    pub outcomes: Vec<RecycleOutcome>,
}

/// Time spent queueing work and performing it. The cleaner ignores it; the
/// benchmark test reports it. A direct delete has no queue phase, so its time
/// is all in `perform`.
#[derive(Debug, Clone, Copy, Default)]
struct OperationTiming {
    queue: Duration,
    perform: Duration,
}

impl OperationTiming {
    #[cfg(test)]
    fn total(&self) -> Duration {
        self.queue + self.perform
    }
}

/// Deletion operations used by the cleaner. Tests substitute a fake.
pub(crate) trait Recycler: Send + Sync {
    /// Move a batch of paths to the Recycle Bin. Implementations must report
    /// a per-path outcome, distinguish a permanent deletion, and never delete
    /// a path on our behalf outside the shell request.
    fn recycle_batch(&self, paths: &[PathBuf]) -> Result<BatchOutcome, String>;

    /// Delete a batch of paths permanently. Only regenerable categories call
    /// this, and only when the permanent-delete setting is on. Every delete
    /// re-checks that the path's parent still canonicalizes under
    /// `owning_root`.
    fn permanent_delete_batch(
        &self,
        paths: &[PathBuf],
        owning_root: &Path,
    ) -> Result<BatchOutcome, String>;

    /// Permanently empty the Recycle Bin. Only the `recycle_bin` category
    /// calls this.
    fn empty_recycle_bin(&self) -> Result<(), String>;
}

/// Production implementation: the Windows shell for recycling, a direct file
/// delete for the permanent path.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct WindowsRecycler;

impl WindowsRecycler {
    fn recycle_with_timing(
        &self,
        paths: &[PathBuf],
    ) -> Result<(BatchOutcome, OperationTiming), String> {
        if paths.is_empty() {
            return Ok((
                BatchOutcome {
                    aborted: false,
                    outcomes: Vec::new(),
                },
                OperationTiming::default(),
            ));
        }

        let paths = paths.to_vec();
        std::thread::Builder::new()
            .name("void-recycler".to_string())
            .spawn(move || run_on_sta_thread(&paths))
            .map_err(|error| format!("could not start the shell thread: {error}"))?
            .join()
            .map_err(|_| "the shell thread panicked".to_string())?
    }

    /// Delete every path directly with `DeleteFileW`, one OS call each. The
    /// owning root and each path's parent are both canonicalized again and must
    /// still match, with equality allowed: a file directly in the root is
    /// valid. A changed or foreign parent fails that file instead of deleting
    /// it. A failed path is recorded and the batch continues: a locked or
    /// read-only file never stops the rest. No attributes are cleared and there
    /// is no shell fallback.
    fn permanent_delete_with_timing(
        &self,
        paths: &[PathBuf],
        owning_root: &Path,
    ) -> (BatchOutcome, OperationTiming) {
        let mut timing = OperationTiming::default();
        if paths.is_empty() {
            return (
                BatchOutcome {
                    aborted: false,
                    outcomes: Vec::new(),
                },
                timing,
            );
        }

        // The root is canonicalized once, so a short (RUNNER~1) or differently
        // spelled root and a canonical parent are compared in the same form.
        let canonical_root = std::fs::canonicalize(owning_root);
        let perform_started = Instant::now();
        let outcomes = paths
            .iter()
            .map(|path| {
                let Ok(root) = &canonical_root else {
                    return RecycleOutcome::Failed(format!(
                        "the owning root {} could not be canonicalized; nothing was deleted",
                        owning_root.display()
                    ));
                };
                let parent = path.parent().unwrap_or_else(|| Path::new(""));
                match std::fs::canonicalize(parent) {
                    // `is_under` allows equality, so a file directly in the
                    // category root passes.
                    Ok(canonical) if is_under(root, &canonical) => {}
                    Ok(_) => {
                        return RecycleOutcome::Failed(format!(
                            "the parent directory {} is no longer under {}; nothing was deleted",
                            parent.display(),
                            owning_root.display()
                        ));
                    }
                    Err(error) => {
                        return RecycleOutcome::Failed(format!(
                            "the parent directory {} could not be re-checked: {error}",
                            parent.display()
                        ));
                    }
                }
                let wide = wide_for_delete(path);
                match unsafe { DeleteFileW(PCWSTR(wide.as_ptr())) } {
                    Ok(()) => RecycleOutcome::Deleted,
                    Err(error) => {
                        RecycleOutcome::Failed(format!("could not delete the file: {error}"))
                    }
                }
            })
            .collect();
        timing.perform = perform_started.elapsed();

        (
            BatchOutcome {
                aborted: false,
                outcomes,
            },
            timing,
        )
    }
}

impl Recycler for WindowsRecycler {
    fn recycle_batch(&self, paths: &[PathBuf]) -> Result<BatchOutcome, String> {
        self.recycle_with_timing(paths).map(|(outcome, _)| outcome)
    }

    fn permanent_delete_batch(
        &self,
        paths: &[PathBuf],
        owning_root: &Path,
    ) -> Result<BatchOutcome, String> {
        Ok(self.permanent_delete_with_timing(paths, owning_root).0)
    }

    fn empty_recycle_bin(&self) -> Result<(), String> {
        std::thread::Builder::new()
            .name("void-emptier".to_string())
            .spawn(|| {
                let _com = ComGuard::init();
                unsafe {
                    SHEmptyRecycleBinW(
                        None,
                        PCWSTR::null(),
                        SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND,
                    )
                    .map_err(|error| format!("SHEmptyRecycleBinW failed: {error}"))
                }
            })
            .map_err(|error| format!("could not start the Recycle Bin thread: {error}"))?
            .join()
            .map_err(|_| "the Recycle Bin thread panicked".to_string())?
    }
}

/// What `PostDeleteItem` told us about one path.
#[derive(Debug, Clone)]
enum SinkOutcome {
    Recycled,
    Permanent,
    Failed(String),
}

#[implement(IFileOperationProgressSink)]
struct RecycleSink {
    records: Arc<Mutex<HashMap<String, SinkOutcome>>>,
}

impl IFileOperationProgressSink_Impl for RecycleSink_Impl {
    fn StartOperations(&self) -> windows::core::Result<()> {
        Ok(())
    }

    fn FinishOperations(&self, _hrresult: windows::core::HRESULT) -> windows::core::Result<()> {
        Ok(())
    }

    fn PreRenameItem(
        &self,
        _dwflags: u32,
        _psiitem: windows::core::Ref<IShellItem>,
        _psznewname: &windows::core::PCWSTR,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn PostRenameItem(
        &self,
        _dwflags: u32,
        _psiitem: windows::core::Ref<IShellItem>,
        _psznewname: &windows::core::PCWSTR,
        _hrrename: windows::core::HRESULT,
        _psinewlycreated: windows::core::Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn PreMoveItem(
        &self,
        _dwflags: u32,
        _psiitem: windows::core::Ref<IShellItem>,
        _psidestinationfolder: windows::core::Ref<IShellItem>,
        _psznewname: &windows::core::PCWSTR,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn PostMoveItem(
        &self,
        _dwflags: u32,
        _psiitem: windows::core::Ref<IShellItem>,
        _psidestinationfolder: windows::core::Ref<IShellItem>,
        _psznewname: &windows::core::PCWSTR,
        _hrmove: windows::core::HRESULT,
        _psinewlycreated: windows::core::Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn PreCopyItem(
        &self,
        _dwflags: u32,
        _psiitem: windows::core::Ref<IShellItem>,
        _psidestinationfolder: windows::core::Ref<IShellItem>,
        _psznewname: &windows::core::PCWSTR,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn PostCopyItem(
        &self,
        _dwflags: u32,
        _psiitem: windows::core::Ref<IShellItem>,
        _psidestinationfolder: windows::core::Ref<IShellItem>,
        _psznewname: &windows::core::PCWSTR,
        _hrcopy: windows::core::HRESULT,
        _psinewlycreated: windows::core::Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn PreDeleteItem(
        &self,
        _dwflags: u32,
        _psiitem: windows::core::Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn PostDeleteItem(
        &self,
        _dwflags: u32,
        psiitem: windows::core::Ref<IShellItem>,
        hrdelete: windows::core::HRESULT,
        psinewlycreated: windows::core::Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        if psiitem.is_null() {
            return Ok(());
        }
        let Some(item) = psiitem.as_ref() else {
            return Ok(());
        };
        let Some(key) = shell_path_key(item) else {
            return Ok(());
        };

        let outcome = if hrdelete.is_err() {
            SinkOutcome::Failed(format!(
                "the shell could not delete the item: {}",
                describe_hresult(hrdelete)
            ))
        } else if psinewlycreated.is_null() {
            SinkOutcome::Permanent
        } else {
            SinkOutcome::Recycled
        };

        if let Ok(mut records) = self.get_impl().records.lock() {
            records.insert(key, outcome);
        }
        Ok(())
    }

    fn PreNewItem(
        &self,
        _dwflags: u32,
        _psidestinationfolder: windows::core::Ref<IShellItem>,
        _psznewname: &windows::core::PCWSTR,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn PostNewItem(
        &self,
        _dwflags: u32,
        _psidestinationfolder: windows::core::Ref<IShellItem>,
        _psznewname: &windows::core::PCWSTR,
        _psztemplatename: &windows::core::PCWSTR,
        _dwfileattributes: u32,
        _hrnew: windows::core::HRESULT,
        _psinewitem: windows::core::Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn UpdateProgress(&self, _iworktotal: u32, _iworksofar: u32) -> windows::core::Result<()> {
        Ok(())
    }

    fn ResetTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }

    fn PauseTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }

    fn ResumeTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
}

/// Format an HRESULT for a user-facing message.
///
/// `HRESULT::message` returns an empty string for codes that have no
/// `FormatMessageW` text (0x80270027 among them), so the numeric code is
/// always included and a readable fallback replaces an empty message.
fn describe_hresult(hrdelete: windows::core::HRESULT) -> String {
    let code = hrdelete.0 as u32;
    let message = hrdelete.message();
    let message = message.trim();
    if message.is_empty() {
        format!("0x{code:08X} (no system message is available)")
    } else {
        format!("0x{code:08X} ({message})")
    }
}

fn shell_path_key(item: &IShellItem) -> Option<String> {
    let name = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }.ok()?;
    let key = unsafe { name.to_string() }
        .ok()
        .map(|text| path_key(Path::new(&text)));
    unsafe { CoTaskMemFree(Some(name.0.cast())) };
    key
}

fn run_on_sta_thread(paths: &[PathBuf]) -> Result<(BatchOutcome, OperationTiming), String> {
    let _com = ComGuard::init();
    let records: Arc<Mutex<HashMap<String, SinkOutcome>>> = Arc::new(Mutex::new(HashMap::new()));
    let mut timing = OperationTiming::default();

    unsafe {
        let operation: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)
            .map_err(|error| format!("IFileOperation could not be created: {error}"))?;

        operation
            .SetOperationFlags(
                FOF_ALLOWUNDO
                    | FOFX_RECYCLEONDELETE
                    | FOF_WANTNUKEWARNING
                    | FOF_NOCONFIRMATION
                    | FOF_SILENT
                    | FOF_NOERRORUI,
            )
            .map_err(|error| format!("IFileOperation flags were rejected: {error}"))?;

        let sink: IFileOperationProgressSink = RecycleSink {
            records: Arc::clone(&records),
        }
        .into();
        let cookie = operation.Advise(&sink).map_err(|error| {
            format!("the IFileOperation progress sink could not be attached: {error}")
        })?;

        let queue_started = Instant::now();
        let mut queued: Vec<QueuedPath> = Vec::with_capacity(paths.len());
        for path in paths {
            let wide = wide_for_shell(path);
            let item: WinResult<IShellItem> =
                SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None::<&IBindCtx>);

            let queue_error = match item {
                Ok(item) => operation
                    .DeleteItem(&item, None::<&IFileOperationProgressSink>)
                    .err()
                    .map(|error| format!("DeleteItem failed: {error}")),
                Err(error) => Some(format!("could not open the shell item: {error}")),
            };

            queued.push(QueuedPath {
                path: path.clone(),
                queue_error,
            });
        }
        timing.queue = queue_started.elapsed();

        let perform_started = Instant::now();
        let perform_error = operation
            .PerformOperations()
            .err()
            .map(|error| format!("PerformOperations failed: {error}"));
        timing.perform = perform_started.elapsed();

        let aborted = operation
            .GetAnyOperationsAborted()
            .map(|value| value.as_bool())
            .unwrap_or(false);

        let _ = operation.Unadvise(cookie);

        let records = records
            .lock()
            .map(|records| records.clone())
            .unwrap_or_default();
        let outcomes = queued
            .into_iter()
            .map(|queued| verify_outcome(queued, perform_error.as_deref(), &records))
            .collect();

        Ok((BatchOutcome { aborted, outcomes }, timing))
    }
}

struct QueuedPath {
    path: PathBuf,
    queue_error: Option<String>,
}

/// The progress sink decides whether a path was deleted. A missing path
/// without a recycle record is never reported as moved. Without a sink record
/// and without a shell error the path is `NotAttempted`, which is distinct from
/// a real per-item failure. There is deliberately no delete fallback on the
/// recycle path.
fn verify_outcome(
    queued: QueuedPath,
    perform_error: Option<&str>,
    records: &HashMap<String, SinkOutcome>,
) -> RecycleOutcome {
    match records.get(&path_key(&queued.path)) {
        Some(SinkOutcome::Permanent) => match std::fs::symlink_metadata(&queued.path) {
            Err(error) if error.kind() == ErrorKind::NotFound => RecycleOutcome::PermanentDeleted,
            Ok(_) => RecycleOutcome::Failed(
                "the shell reported a permanent delete but the file still exists".to_string(),
            ),
            Err(error) => RecycleOutcome::Failed(format!(
                "the shell reported a permanent delete but the path state could not be \
                 verified: {error}"
            )),
        },
        Some(SinkOutcome::Recycled) => match std::fs::symlink_metadata(&queued.path) {
            Err(error) if error.kind() == ErrorKind::NotFound => RecycleOutcome::Moved,
            Ok(_) => RecycleOutcome::Failed(
                "the shell reported a recycle but the file still exists".to_string(),
            ),
            Err(error) => RecycleOutcome::Failed(format!(
                "the shell reported a recycle but the move could not be verified: {error}"
            )),
        },
        Some(SinkOutcome::Failed(message)) => RecycleOutcome::Failed(message.clone()),
        None => match queued
            .queue_error
            .or_else(|| perform_error.map(str::to_string))
        {
            Some(error) => RecycleOutcome::Failed(error),
            None => RecycleOutcome::NotAttempted,
        },
    }
}

/// UTF-16 path for `SHCreateItemFromParsingName`, with the trailing NUL.
///
/// The shell parser rejects a `\\?\` prefix for ordinary short paths, and
/// canonical roots always arrive verbatim, so the prefix is stripped unless
/// the path genuinely exceeds `MAX_PATH`. Long paths and long UNC paths get
/// the verbatim form back.
fn wide_for_shell(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;

    const BACKSLASH: u16 = b'\\' as u16;
    const QUESTION: u16 = b'?' as u16;
    const COLON: u16 = b':' as u16;
    const MAX_PATH_UNITS: usize = 260;

    let wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    let verbatim = wide.starts_with(&[BACKSLASH, BACKSLASH, QUESTION, BACKSLASH]);
    let verbatim_disk = verbatim
        && wide.get(4).is_some_and(|c| {
            (b'a' as u16..=b'z' as u16).contains(c) || (b'A' as u16..=b'Z' as u16).contains(c)
        })
        && wide.get(5) == Some(&COLON);
    let verbatim_unc = verbatim
        && wide.get(4) == Some(&(b'U' as u16))
        && wide.get(5) == Some(&(b'N' as u16))
        && wide.get(6) == Some(&(b'C' as u16))
        && wide.get(7) == Some(&BACKSLASH);

    let normal = if verbatim_disk {
        wide[4..].to_vec()
    } else if verbatim_unc {
        let mut normal = vec![BACKSLASH, BACKSLASH];
        normal.extend_from_slice(&wide[8..]);
        normal
    } else {
        wide
    };

    let mut output = Vec::with_capacity(normal.len() + 8);
    if normal.len() >= MAX_PATH_UNITS {
        if normal.starts_with(&[BACKSLASH, BACKSLASH]) {
            output.extend(r"\\?\UNC\".encode_utf16());
            output.extend_from_slice(&normal[2..]);
        } else {
            output.extend(r"\\?\".encode_utf16());
            output.extend_from_slice(&normal);
        }
    } else {
        output.extend_from_slice(&normal);
    }

    output.push(0);
    output
}

/// UTF-16 path for `DeleteFileW`, always in the verbatim `\\?\` form.
///
/// Verbatim form is what keeps a trailing space or dot in a name. The Win32
/// parser trims those from an ordinary path, so reusing `wide_for_shell` here
/// could delete a normalised neighbour instead of the intended entry. Nothing
/// is stripped, and a long path keeps working.
fn wide_for_delete(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;

    const BACKSLASH: u16 = b'\\' as u16;
    const QUESTION: u16 = b'?' as u16;

    let wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    let mut output = Vec::with_capacity(wide.len() + 8);
    if wide.starts_with(&[BACKSLASH, BACKSLASH, QUESTION, BACKSLASH]) {
        output.extend_from_slice(&wide);
    } else if wide.starts_with(&[BACKSLASH, BACKSLASH]) {
        output.extend(r"\\?\UNC\".encode_utf16());
        output.extend_from_slice(&wide[2..]);
    } else {
        output.extend(r"\\?\".encode_utf16());
        output.extend_from_slice(&wide);
    }
    output.push(0);
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleaner::test_support::TempFixture;

    #[test]
    fn short_verbatim_paths_are_stripped_for_the_shell() {
        let wide = wide_for_shell(Path::new(r"\\?\C:\Temp\a.txt"));
        let text = String::from_utf16_lossy(&wide[..wide.len() - 1]);
        assert_eq!(text, r"C:\Temp\a.txt");

        let wide = wide_for_shell(Path::new(r"C:\Temp\a.txt"));
        let text = String::from_utf16_lossy(&wide[..wide.len() - 1]);
        assert_eq!(text, r"C:\Temp\a.txt");
    }

    #[test]
    fn long_paths_use_the_verbatim_form() {
        let long = format!(r"C:\Temp\{}\a.txt", "x".repeat(300));
        let wide = wide_for_shell(Path::new(&long));
        let text = String::from_utf16_lossy(&wide[..wide.len() - 1]);
        assert_eq!(text, format!(r"\\?\{long}"));

        let unc = format!(r"\\server\share\{}\a.txt", "x".repeat(300));
        let wide = wide_for_shell(Path::new(&unc));
        let text = String::from_utf16_lossy(&wide[..wide.len() - 1]);
        assert_eq!(text, format!(r"\\?\UNC\server\share\{}", &unc[15..]));
    }

    fn verified(
        path: PathBuf,
        queue_error: Option<&str>,
        perform_error: Option<&str>,
        records: &HashMap<String, SinkOutcome>,
    ) -> RecycleOutcome {
        verify_outcome(
            QueuedPath {
                path,
                queue_error: queue_error.map(str::to_string),
            },
            perform_error,
            records,
        )
    }

    #[test]
    fn delete_paths_always_keep_the_verbatim_prefix() {
        let wide = wide_for_delete(Path::new(r"C:\Temp\a.txt"));
        let text = String::from_utf16_lossy(&wide[..wide.len() - 1]);
        assert_eq!(text, r"\\?\C:\Temp\a.txt");

        let wide = wide_for_delete(Path::new(r"\\?\C:\Temp\a.txt"));
        let text = String::from_utf16_lossy(&wide[..wide.len() - 1]);
        assert_eq!(text, r"\\?\C:\Temp\a.txt");

        let wide = wide_for_delete(Path::new(r"\\server\share\a.txt"));
        let text = String::from_utf16_lossy(&wide[..wide.len() - 1]);
        assert_eq!(text, r"\\?\UNC\server\share\a.txt");
    }

    /// A trailing space is valid only in the verbatim form. The plain path
    /// would be trimmed to `target` and delete the neighbour.
    #[test]
    fn a_trailing_space_deletes_the_intended_entry_not_its_neighbour() {
        use std::os::windows::ffi::OsStringExt;

        let fixture = TempFixture::new("direct-delete-trailing-space");
        let directory = fixture.path();
        let intended = directory.join("target. ");
        let neighbour = directory.join("target");
        // The trailing space can only be created through a verbatim path.
        let mut verbatim: Vec<u16> = wide_for_delete(&intended);
        assert_eq!(verbatim.pop(), Some(0));
        std::fs::write(std::ffi::OsString::from_wide(&verbatim), b"intended")
            .expect("write the trailing-space fixture");
        std::fs::write(&neighbour, b"neighbour").expect("write the neighbour");

        let (outcome, _timing) = WindowsRecycler
            .permanent_delete_with_timing(std::slice::from_ref(&intended), directory);

        assert_eq!(outcome.outcomes, vec![RecycleOutcome::Deleted]);
        assert!(
            neighbour.exists(),
            "the normalised neighbour must survive: {:?}",
            neighbour
        );
        let mut intended_verbatim = wide_for_delete(&intended);
        assert_eq!(intended_verbatim.pop(), Some(0));
        let intended_verbatim =
            std::path::PathBuf::from(std::ffi::OsString::from_wide(&intended_verbatim));
        assert!(
            std::fs::symlink_metadata(&intended_verbatim).is_err(),
            "the intended entry must be gone (checked in the verbatim form)"
        );

        std::fs::remove_file(&neighbour).expect("remove the neighbour fixture");
    }

    /// A junction is a directory entry, so `DeleteFileW` cannot remove it: the
    /// OS refuses and the target is untouched. This is why the cleaner rejects
    /// every reparse point before the batch; the test pins that the direct
    /// delete never follows a link and never harms its target.
    #[test]
    fn a_junction_is_refused_and_its_target_survives() {
        let fixture = TempFixture::new("direct-delete-junction");
        let target = fixture.join("target");
        std::fs::create_dir(&target).expect("create target directory");
        let inside = target.join("keep.txt");
        std::fs::write(&inside, b"keep").expect("write target file");
        let link = fixture.join("link");

        let created = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&target)
            .output();
        let Ok(created) = created else {
            eprintln!("mklink could not run; junction test skipped");
            return;
        };
        if !created.status.success() {
            eprintln!(
                "mklink failed ({}); junction test skipped",
                String::from_utf8_lossy(&created.stderr).trim()
            );
            return;
        }

        let (outcome, _timing) = WindowsRecycler
            .permanent_delete_with_timing(std::slice::from_ref(&link), fixture.path());

        assert!(
            matches!(outcome.outcomes[0], RecycleOutcome::Failed(_)),
            "DeleteFileW must not treat a junction as a file: {:?}",
            outcome.outcomes[0]
        );
        assert!(
            std::fs::symlink_metadata(&link).is_ok(),
            "the junction link is left alone"
        );
        assert!(inside.exists(), "the target file must survive");
        assert!(
            std::fs::read_to_string(&inside).expect("read target file") == "keep",
            "the target content must be untouched"
        );

        // Remove the link without following it, then let the fixture go.
        std::fs::remove_dir(&link).expect("remove the junction link");
    }

    /// A file symlink is a file entry, so `DeleteFileW` removes the link and
    /// leaves its target alone. Creating one needs SeCreateSymbolicLink
    /// privilege, so the test skips when the OS refuses the link.
    #[test]
    fn a_file_symlink_is_deleted_but_its_target_survives() {
        use std::os::windows::fs::symlink_file;

        let fixture = TempFixture::new("direct-delete-symlink");
        let target = fixture.join("target.txt");
        std::fs::write(&target, b"keep").expect("write the target");
        let link = fixture.join("link.txt");
        if symlink_file(&target, &link).is_err() {
            eprintln!("symbolic link creation is not permitted; test skipped");
            return;
        }

        let (outcome, _timing) = WindowsRecycler
            .permanent_delete_with_timing(std::slice::from_ref(&link), fixture.path());

        assert_eq!(outcome.outcomes, vec![RecycleOutcome::Deleted]);
        assert!(
            std::fs::symlink_metadata(&link).is_err(),
            "the link must be gone"
        );
        assert_eq!(
            std::fs::read_to_string(&target).expect("read the target"),
            "keep",
            "the target must be untouched"
        );
    }

    #[test]
    fn permanent_sink_outcomes_are_never_reported_as_moved() {
        let fixture = TempFixture::new("recycle-verify");
        let existing = fixture.join("still-there.tmp");
        std::fs::write(&existing, b"x").expect("write fixture file");
        let missing = fixture.join("already-gone.tmp");
        let mut records = HashMap::new();

        records.insert(path_key(&missing), SinkOutcome::Permanent);
        assert_eq!(
            verified(missing.clone(), None, None, &records),
            RecycleOutcome::PermanentDeleted,
            "a recycle batch the bin could not hold is a fallback deletion"
        );

        // A sink that claims a permanent delete while the file is still there
        // is a failure, not a permanent deletion.
        records.clear();
        records.insert(path_key(&existing), SinkOutcome::Permanent);
        assert_eq!(
            verified(existing.clone(), None, None, &records),
            RecycleOutcome::Failed(
                "the shell reported a permanent delete but the file still exists".to_string()
            )
        );

        records.clear();
        records.insert(path_key(&missing), SinkOutcome::Recycled);
        assert_eq!(
            verified(missing, None, None, &records),
            RecycleOutcome::Moved
        );

        records.clear();
        records.insert(path_key(&existing), SinkOutcome::Recycled);
        assert!(matches!(
            verified(existing.clone(), None, None, &records),
            RecycleOutcome::Failed(_)
        ));

        records.clear();
        records.insert(
            path_key(&existing),
            SinkOutcome::Failed("the shell refused".to_string()),
        );
        assert_eq!(
            verified(existing.clone(), None, None, &records),
            RecycleOutcome::Failed("the shell refused".to_string())
        );

        records.clear();
        assert_eq!(
            verified(
                existing.clone(),
                Some("could not open the shell item"),
                None,
                &records,
            ),
            RecycleOutcome::Failed("could not open the shell item".to_string())
        );
        assert_eq!(
            verified(existing, None, Some("PerformOperations failed"), &records,),
            RecycleOutcome::Failed("PerformOperations failed".to_string())
        );
    }

    #[test]
    fn a_changed_parent_outside_the_owning_root_is_refused_before_the_delete() {
        let fixture = TempFixture::new("direct-delete-parent");
        let directory = fixture.path();
        let file = directory.join("keep.tmp");
        std::fs::write(&file, b"keep").expect("write fixture file");
        let other_root = TempFixture::new("direct-delete-other-root");

        let (outcome, _timing) = WindowsRecycler
            .permanent_delete_with_timing(std::slice::from_ref(&file), other_root.path());

        match &outcome.outcomes[0] {
            RecycleOutcome::Failed(message) => {
                assert!(message.contains("no longer under"), "{message}");
            }
            other => panic!("expected a failed re-check, got {other:?}"),
        }
        assert!(file.exists(), "nothing outside the root is deleted");
    }

    #[test]
    fn a_file_directly_in_the_root_is_deleted() {
        let fixture = TempFixture::new("direct-delete-root");
        let file = fixture.join("root-file.tmp");
        std::fs::write(&file, b"x").expect("write fixture file");

        let (outcome, _timing) = WindowsRecycler
            .permanent_delete_with_timing(std::slice::from_ref(&file), fixture.path());

        assert_eq!(outcome.outcomes, vec![RecycleOutcome::Deleted]);
        assert!(!file.exists());
    }

    /// A differently spelled root (as CI's short RUNNER~1 path behaves) must be
    /// canonicalized before the comparison, and a direct child must pass.
    #[test]
    fn a_non_canonical_root_still_allows_a_direct_child() {
        let fixture = TempFixture::new("direct-delete-root-uncanonical");
        let file = fixture.join("root-file.tmp");
        std::fs::write(&file, b"x").expect("write fixture file");
        let dotted_root = fixture.path().join(".");

        let (outcome, _timing) =
            WindowsRecycler.permanent_delete_with_timing(std::slice::from_ref(&file), &dotted_root);

        assert_eq!(outcome.outcomes, vec![RecycleOutcome::Deleted]);
        assert!(!file.exists());
    }

    /// CI runs under an 8.3 short path (`RUNNER~1`). A short root and a
    /// canonical parent must still compare equal once both are canonicalized.
    #[test]
    fn a_short_name_root_still_allows_a_direct_child() {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};

        use windows::Win32::Storage::FileSystem::GetShortPathNameW;
        use windows::core::PCWSTR;

        let fixture = TempFixture::new("direct-delete-short-root");
        let file = fixture.join("root-file.tmp");
        std::fs::write(&file, b"x").expect("write fixture file");

        let wide: Vec<u16> = fixture
            .path()
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut buffer = vec![0u16; 1024];
        let length =
            unsafe { GetShortPathNameW(PCWSTR(wide.as_ptr()), Some(&mut buffer)) } as usize;
        if length == 0 || length >= buffer.len() {
            eprintln!("8.3 short names are unavailable; test skipped");
            return;
        }
        let short = PathBuf::from(std::ffi::OsString::from_wide(&buffer[..length]));
        if short == fixture.path() {
            eprintln!("this volume has no 8.3 alias for the fixture; test skipped");
            return;
        }

        let (outcome, _timing) =
            WindowsRecycler.permanent_delete_with_timing(std::slice::from_ref(&file), &short);

        assert_eq!(outcome.outcomes, vec![RecycleOutcome::Deleted]);
        assert!(!file.exists());
    }

    #[test]
    fn a_file_in_a_subdirectory_is_deleted() {
        let fixture = TempFixture::new("direct-delete-subdir");
        let subdirectory = fixture.join("nested");
        std::fs::create_dir(&subdirectory).expect("create subdirectory");
        let file = subdirectory.join("nested-file.tmp");
        std::fs::write(&file, b"x").expect("write fixture file");

        let (outcome, _timing) = WindowsRecycler
            .permanent_delete_with_timing(std::slice::from_ref(&file), fixture.path());

        assert_eq!(outcome.outcomes, vec![RecycleOutcome::Deleted]);
        assert!(!file.exists());
    }

    #[test]
    fn direct_delete_removes_a_fixture_file() {
        let fixture = TempFixture::new("direct-delete");
        let first = fixture.join("one.tmp");
        let second = fixture.join("two.tmp");
        std::fs::write(&first, b"x").expect("write first fixture");
        std::fs::write(&second, b"y").expect("write second fixture");

        let (outcome, timing) = WindowsRecycler
            .permanent_delete_with_timing(&[first.clone(), second.clone()], fixture.path());

        assert_eq!(
            outcome.outcomes,
            vec![RecycleOutcome::Deleted, RecycleOutcome::Deleted]
        );
        assert!(!outcome.aborted);
        assert!(!first.exists() && !second.exists());
        assert_eq!(timing.queue, Duration::ZERO, "there is no queue phase");
        assert!(timing.perform > Duration::ZERO);
    }

    #[test]
    fn a_locked_file_fails_and_the_next_file_still_deletes() {
        use std::os::windows::fs::OpenOptionsExt;

        const FILE_SHARE_READ: u32 = 0x0000_0001;
        let fixture = TempFixture::new("direct-delete-locked");
        let locked = fixture.join("locked.tmp");
        let next = fixture.join("next.tmp");
        std::fs::write(&locked, b"locked").expect("write locked fixture");
        std::fs::write(&next, b"next").expect("write next fixture");
        // A handle without FILE_SHARE_DELETE makes `remove_file` fail.
        let _handle = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&locked)
            .expect("open the locked fixture");

        let (outcome, _timing) = WindowsRecycler
            .permanent_delete_with_timing(&[locked.clone(), next.clone()], fixture.path());

        assert!(
            matches!(outcome.outcomes[0], RecycleOutcome::Failed(_)),
            "a locked file must fail: {:?}",
            outcome.outcomes[0]
        );
        assert_eq!(outcome.outcomes[1], RecycleOutcome::Deleted);
        assert!(locked.exists(), "the locked file stays in place");
        assert!(!next.exists(), "the next file is still deleted");
        assert!(!outcome.aborted, "a locked file is not an abort");
    }

    #[test]
    // The test set the read-only bit itself and only restores it so the
    // fixture directory can be removed. On Windows this is the intended API.
    #[allow(clippy::permissions_set_readonly_false)]
    fn a_read_only_file_fails_without_aborting_the_batch() {
        let fixture = TempFixture::new("direct-delete-readonly");
        let readonly = fixture.join("readonly.tmp");
        let next = fixture.join("next.tmp");
        std::fs::write(&readonly, b"read only").expect("write readonly fixture");
        std::fs::write(&next, b"next").expect("write next fixture");
        let mut permissions = std::fs::metadata(&readonly)
            .expect("readonly metadata")
            .permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&readonly, permissions).expect("make the fixture read-only");

        let (outcome, _timing) = WindowsRecycler
            .permanent_delete_with_timing(&[readonly.clone(), next.clone()], fixture.path());

        assert!(
            matches!(outcome.outcomes[0], RecycleOutcome::Failed(_)),
            "a read-only file must fail: {:?}",
            outcome.outcomes[0]
        );
        assert_eq!(outcome.outcomes[1], RecycleOutcome::Deleted);
        assert!(readonly.exists(), "no attributes are cleared");
        assert!(!next.exists(), "the next file is still deleted");
        assert!(!outcome.aborted);

        // The fixture cleanup cannot remove a read-only file, so undo it.
        let mut permissions = std::fs::metadata(&readonly)
            .expect("readonly metadata")
            .permissions();
        permissions.set_readonly(false);
        std::fs::set_permissions(&readonly, permissions).expect("restore the fixture");
    }

    #[test]
    fn the_progress_sink_can_be_advised_without_deleting_anything() {
        let _com = ComGuard::init();
        let records = Arc::new(Mutex::new(HashMap::new()));
        let sink: IFileOperationProgressSink = RecycleSink { records }.into();

        unsafe {
            let operation: IFileOperation =
                CoCreateInstance(&FileOperation, None, CLSCTX_ALL).expect("IFileOperation");
            let cookie = operation.Advise(&sink).expect("advise the sink");
            operation.Unadvise(cookie).expect("unadvise the sink");
        }
    }

    #[test]
    fn the_progress_sink_classifies_permanent_and_recycled_deletions() {
        // Use the test executable as a shell item: it exists, it is not
        // deleted, and no temp fixture is needed.
        let file = std::env::current_exe().expect("current executable");
        let _com = ComGuard::init();
        let records = Arc::new(Mutex::new(HashMap::new()));
        let sink: IFileOperationProgressSink = RecycleSink {
            records: Arc::clone(&records),
        }
        .into();
        let wide = wide_for_shell(&file);
        let item: IShellItem =
            unsafe { SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None::<&IBindCtx>) }
                .expect("create a shell item for the test executable");

        unsafe {
            sink.PostDeleteItem(0, &item, windows::core::HRESULT(0), None::<&IShellItem>)
                .expect("permanent callback");
        }
        assert!(
            matches!(
                records.lock().expect("records").get(&path_key(&file)),
                Some(SinkOutcome::Permanent)
            ),
            "a missing psiNewlyCreated must classify as permanent"
        );

        unsafe {
            sink.PostDeleteItem(0, &item, windows::core::HRESULT(0), Some(&item))
                .expect("recycled callback");
        }
        assert!(
            matches!(
                records.lock().expect("records").get(&path_key(&file)),
                Some(SinkOutcome::Recycled)
            ),
            "a present psiNewlyCreated must classify as recycled"
        );

        // 0x80270027 has no FormatMessageW text, so the error must still carry
        // the code and a readable fallback instead of ending after the colon.
        let locked = 0x8027_0027u32 as i32;
        unsafe {
            sink.PostDeleteItem(
                0,
                &item,
                windows::core::HRESULT(locked),
                None::<&IShellItem>,
            )
            .expect("failed callback");
        }
        match records.lock().expect("records").get(&path_key(&file)) {
            Some(SinkOutcome::Failed(message)) => {
                assert!(message.contains("0x80270027"), "{message}");
                assert!(
                    !message.trim_end().ends_with(':'),
                    "the error must include a readable fallback: {message}"
                );
            }
            other => panic!("expected a failure with the HRESULT code, got {other:?}"),
        }
    }

    #[test]
    fn an_unresolved_sink_record_is_not_attempted_not_moved() {
        // No sink record and no shell error means the shell never reported an
        // outcome for this path; it is not a real delete failure.
        let records = HashMap::new();
        let outcome = verified(
            PathBuf::from(r"C:\void-does-not-exist\gone.tmp"),
            None,
            None,
            &records,
        );

        assert_eq!(outcome, RecycleOutcome::NotAttempted);
    }

    /// Local-only check: run with
    /// `cargo test real_recycler_moves_a_temp_fixture_to_the_recycle_bin -- --ignored --nocapture`.
    #[test]
    #[ignore = "moves a real file to the Recycle Bin; run locally on Windows"]
    fn real_recycler_moves_a_temp_fixture_to_the_recycle_bin() {
        use crate::scanner::fsops::{FileOps, RealFs};

        let fixture_dir = TempFixture::new("recycler");
        let fixture = fixture_dir.join("void-recycler-fixture.txt");
        std::fs::write(&fixture, b"void recycler test").expect("write fixture file");
        // Production roots are canonical verbatim paths; exercise that shape.
        let fixture = std::fs::canonicalize(&fixture).expect("canonicalize fixture");

        let before = RealFs
            .query_recycle_bin()
            .expect("query Recycle Bin before");
        let outcome = WindowsRecycler
            .recycle_batch(std::slice::from_ref(&fixture))
            .expect("recycle the fixture");
        let after = RealFs.query_recycle_bin().expect("query Recycle Bin after");

        println!(
            "fixture={} before_items={} after_items={} outcomes={:?}",
            fixture.display(),
            before.items,
            after.items,
            outcome.outcomes
        );

        assert_eq!(outcome.outcomes, vec![RecycleOutcome::Moved]);
        assert!(
            !fixture.exists(),
            "the fixture file should have left its path"
        );
        assert!(
            after.items > before.items,
            "the Recycle Bin item count should grow: {} -> {}",
            before.items,
            after.items
        );
    }

    /// Local-only benchmark of both shell paths on the same fixture. Run with
    /// `cargo test real_shell_benchmark_permanent_versus_recycle -- --ignored --nocapture`.
    ///
    /// It seeds 100 small files in two directories, permanently deletes them,
    /// then seeds another 100 and recycles them. The Recycle Bin is not
    /// emptied, and nothing outside each run's own temp fixture is touched.
    #[test]
    #[ignore = "deletes 200 real temp fixture files with the Windows shell; run locally on Windows"]
    fn real_shell_benchmark_permanent_versus_recycle() {
        use crate::scanner::fsops::{FileOps, RealFs};

        const PER_DIRECTORY: usize = 50;

        fn seed(first: &Path, second: &Path) -> Vec<PathBuf> {
            let mut paths = Vec::with_capacity(PER_DIRECTORY * 2);
            for directory in [first, second] {
                for index in 0..PER_DIRECTORY {
                    let path = directory.join(format!("file-{index:03}.tmp"));
                    std::fs::write(&path, b"void benchmark fixture").expect("write benchmark file");
                    paths.push(std::fs::canonicalize(&path).expect("canonicalize fixture"));
                }
            }
            paths
        }

        fn per_file(duration: Duration, files: usize) -> f64 {
            duration.as_secs_f64() * 1000.0 / files as f64
        }

        let first_fixture = TempFixture::new("bench-permanent-a");
        let second_fixture = TempFixture::new("bench-permanent-b");
        let first = first_fixture.path();
        let second = second_fixture.path();

        let permanent_paths = seed(first, second);
        let (permanent_outcome, permanent_timing) = WindowsRecycler
            .permanent_delete_with_timing(&permanent_paths, first.parent().expect("temp root"));
        let permanent_files = permanent_paths.len();
        assert_eq!(
            permanent_outcome
                .outcomes
                .iter()
                .filter(|outcome| **outcome == RecycleOutcome::Deleted)
                .count(),
            permanent_files,
            "every permanent fixture must report Deleted: {:?}",
            permanent_outcome.outcomes
        );
        assert!(
            permanent_paths.iter().all(|path| !path.exists()),
            "permanent fixtures must leave their paths"
        );

        let recycled_paths = seed(first, second);
        let before = RealFs
            .query_recycle_bin()
            .expect("query Recycle Bin before the benchmark");
        let (recycled_outcome, recycled_timing) = WindowsRecycler
            .recycle_with_timing(&recycled_paths)
            .expect("recycle benchmark batch");
        let recycled_files = recycled_paths.len();
        let after = RealFs
            .query_recycle_bin()
            .expect("query Recycle Bin after the benchmark");
        assert_eq!(
            recycled_outcome
                .outcomes
                .iter()
                .filter(|outcome| **outcome == RecycleOutcome::Moved)
                .count(),
            recycled_files,
            "every recycled fixture must report Moved: {:?}",
            recycled_outcome.outcomes
        );
        assert!(
            recycled_paths.iter().all(|path| !path.exists()),
            "recycled fixtures must leave their paths"
        );
        assert!(
            after.items >= before.items + recycled_files as u64,
            "the recycled fixtures must be in the Recycle Bin: {} -> {}",
            before.items,
            after.items
        );

        for (label, timing, files) in [
            ("permanent", permanent_timing, permanent_files),
            ("recycle", recycled_timing, recycled_files),
        ] {
            println!(
                "{label}: files={files} queue={:?} ({:.3} ms/file) perform={:?} ({:.3} ms/file) total={:?} ({:.3} ms/file)",
                timing.queue,
                per_file(timing.queue, files),
                timing.perform,
                per_file(timing.perform, files),
                timing.total(),
                per_file(timing.total(), files),
            );
        }
        let permanent_total = permanent_timing.total().as_secs_f64();
        let recycled_total = recycled_timing.total().as_secs_f64();
        if permanent_total > 0.0 {
            println!(
                "permanent is {:.2}x faster than recycle on this fixture",
                recycled_total / permanent_total
            );
        }
    }
}
