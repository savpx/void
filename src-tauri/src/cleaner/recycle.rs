//! Recycle-Bin-only moves through the Windows shell.
//!
//! Every user file goes through `IFileOperation` with `FOF_ALLOWUNDO`,
//! `FOFX_RECYCLEONDELETE` and `FOF_WANTNUKEWARNING`. When a volume or the bin
//! cannot hold a file the shell may delete it permanently; a progress sink
//! observes `PostDeleteItem` and such paths are reported as
//! [`RecycleOutcome::PermanentDeleted`], never as moved. There is no delete
//! fallback and no retry here.

use std::collections::HashMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, IBindCtx};
use windows::Win32::UI::Shell::{
    FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING,
    FOFX_RECYCLEONDELETE, FileOperation, IFileOperation, IFileOperationProgressSink,
    IFileOperationProgressSink_Impl, IShellItem, SHCreateItemFromParsingName, SHERB_NOCONFIRMATION,
    SHERB_NOPROGRESSUI, SHERB_NOSOUND, SHEmptyRecycleBinW, SIGDN_FILESYSPATH,
};
use windows::core::{IUnknownImpl, PCWSTR, Result as WinResult, implement};

use crate::scanner::paths::ComGuard;
use crate::scanner::scan::path_key;

/// Result for one path handed to the recycler.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecycleOutcome {
    Moved,
    /// The shell deleted the file permanently because the Recycle Bin could
    /// not hold it. This is never reported as a move.
    PermanentDeleted,
    Failed(String),
}

/// Result of one batched shell operation. `outcomes` has one entry per input
/// path, in the same order. `aborted` mirrors `IFileOperation`'s
/// `GetAnyOperationsAborted`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchOutcome {
    pub aborted: bool,
    pub outcomes: Vec<RecycleOutcome>,
}

/// Recycle-bin operations used by the cleaner. Tests substitute a fake.
pub(crate) trait Recycler: Send + Sync {
    /// Move a batch of paths to the Recycle Bin. Implementations must report
    /// a per-path outcome, distinguish a permanent deletion, and never delete
    /// a path on our behalf outside the shell request.
    fn recycle_batch(&self, paths: &[PathBuf]) -> Result<BatchOutcome, String>;

    /// Permanently empty the Recycle Bin. Only the `recycle_bin` category
    /// calls this.
    fn empty_recycle_bin(&self) -> Result<(), String>;
}

/// Production implementation backed by the Windows shell.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct WindowsRecycler;

impl Recycler for WindowsRecycler {
    fn recycle_batch(&self, paths: &[PathBuf]) -> Result<BatchOutcome, String> {
        if paths.is_empty() {
            return Ok(BatchOutcome {
                aborted: false,
                outcomes: Vec::new(),
            });
        }

        let paths = paths.to_vec();
        std::thread::Builder::new()
            .name("void-recycler".to_string())
            .spawn(move || recycle_on_sta_thread(&paths))
            .map_err(|error| format!("could not start the recycler thread: {error}"))?
            .join()
            .map_err(|_| "the recycler thread panicked".to_string())?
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
                hrdelete.message()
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

fn shell_path_key(item: &IShellItem) -> Option<String> {
    let name = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }.ok()?;
    let key = unsafe { name.to_string() }
        .ok()
        .map(|text| path_key(Path::new(&text)));
    unsafe { CoTaskMemFree(Some(name.0.cast())) };
    key
}

fn recycle_on_sta_thread(paths: &[PathBuf]) -> Result<BatchOutcome, String> {
    let _com = ComGuard::init();
    let records: Arc<Mutex<HashMap<String, SinkOutcome>>> = Arc::new(Mutex::new(HashMap::new()));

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

        let perform_error = operation
            .PerformOperations()
            .err()
            .map(|error| format!("PerformOperations failed: {error}"));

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

        Ok(BatchOutcome { aborted, outcomes })
    }
}

struct QueuedPath {
    path: PathBuf,
    queue_error: Option<String>,
}

/// The progress sink decides whether a path was recycled or permanently
/// deleted. A missing path without a recycle record is never reported as
/// moved. There is deliberately no delete fallback.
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
        None => RecycleOutcome::Failed(
            queued
                .queue_error
                .or_else(|| perform_error.map(str::to_string))
                .unwrap_or_else(|| "the shell did not report a delete outcome".to_string()),
        ),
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

    #[test]
    fn permanent_sink_outcomes_are_never_reported_as_moved() {
        let fixture = TempFixture::new("recycle-verify");
        let existing = fixture.join("still-there.tmp");
        std::fs::write(&existing, b"x").expect("write fixture file");
        let missing = fixture.join("already-gone.tmp");
        let mut records = HashMap::new();

        records.insert(path_key(&missing), SinkOutcome::Permanent);
        assert_eq!(
            verify_outcome(
                QueuedPath {
                    path: missing.clone(),
                    queue_error: None,
                },
                None,
                &records,
            ),
            RecycleOutcome::PermanentDeleted
        );

        // A sink that claims a permanent delete while the file is still there
        // is a failure, not a permanent deletion.
        records.clear();
        records.insert(path_key(&existing), SinkOutcome::Permanent);
        assert_eq!(
            verify_outcome(
                QueuedPath {
                    path: existing.clone(),
                    queue_error: None,
                },
                None,
                &records,
            ),
            RecycleOutcome::Failed(
                "the shell reported a permanent delete but the file still exists".to_string()
            )
        );

        records.clear();
        records.insert(path_key(&missing), SinkOutcome::Recycled);
        assert_eq!(
            verify_outcome(
                QueuedPath {
                    path: missing,
                    queue_error: None,
                },
                None,
                &records,
            ),
            RecycleOutcome::Moved
        );

        records.clear();
        records.insert(path_key(&existing), SinkOutcome::Recycled);
        assert!(matches!(
            verify_outcome(
                QueuedPath {
                    path: existing.clone(),
                    queue_error: None,
                },
                None,
                &records,
            ),
            RecycleOutcome::Failed(_)
        ));

        records.clear();
        records.insert(
            path_key(&existing),
            SinkOutcome::Failed("the shell refused".to_string()),
        );
        assert_eq!(
            verify_outcome(
                QueuedPath {
                    path: existing.clone(),
                    queue_error: None,
                },
                None,
                &records,
            ),
            RecycleOutcome::Failed("the shell refused".to_string())
        );

        records.clear();
        assert_eq!(
            verify_outcome(
                QueuedPath {
                    path: existing.clone(),
                    queue_error: Some("could not open the shell item".to_string()),
                },
                None,
                &records,
            ),
            RecycleOutcome::Failed("could not open the shell item".to_string())
        );
        assert_eq!(
            verify_outcome(
                QueuedPath {
                    path: existing,
                    queue_error: None,
                },
                Some("PerformOperations failed"),
                &records,
            ),
            RecycleOutcome::Failed("PerformOperations failed".to_string())
        );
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
    }

    #[test]
    fn the_progress_sink_can_name_an_item_after_it_leaves_its_path() {
        let fixture = TempFixture::new("sink-after-move");
        let original = fixture.join("gone.tmp");
        let renamed = fixture.join("renamed.tmp");
        std::fs::write(&original, b"x").expect("write fixture file");

        let _com = ComGuard::init();
        let records = Arc::new(Mutex::new(HashMap::new()));
        let sink: IFileOperationProgressSink = RecycleSink {
            records: Arc::clone(&records),
        }
        .into();
        let wide = wide_for_shell(&original);
        let item: IShellItem =
            unsafe { SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None::<&IBindCtx>) }
                .expect("create a shell item for the fixture");

        // The shell item was created before the path disappeared.
        std::fs::rename(&original, &renamed).expect("move the fixture out of the way");
        unsafe {
            sink.PostDeleteItem(0, &item, windows::core::HRESULT(0), None::<&IShellItem>)
                .expect("permanent callback");
        }

        assert!(
            matches!(
                records.lock().expect("records").get(&path_key(&original)),
                Some(SinkOutcome::Permanent)
            ),
            "the sink must still resolve the original path after the file is gone"
        );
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
}
