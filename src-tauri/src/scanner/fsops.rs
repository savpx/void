//! Filesystem boundary for the scanner.
//!
//! The scanner never calls `std::fs` directly. Tests use an in-memory
//! [`FileOps`] implementation so no test touches the real user profile.

use std::fs;
use std::io;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

use windows::Win32::UI::Shell::{SHQUERYRBINFO, SHQueryRecycleBinW};
use windows::core::PCWSTR;

use super::paths::ComGuard;

/// `FILE_ATTRIBUTE_REPARSE_POINT`; symlinks, junctions and other reparse
/// points must never be traversed by the scanner.
pub const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;

/// Kind of a directory entry, without following reparse points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Directory,
    Other,
}

/// Metadata for a single path. Only metadata is read, never file contents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileMeta {
    pub kind: EntryKind,
    pub len: u64,
    pub attributes: u32,
}

/// One entry passed to a streaming directory visitor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntryInfo {
    pub path: PathBuf,
    pub meta: FileMeta,
}

/// Recycle Bin totals for the current user.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RecycleBinInfo {
    pub bytes: u64,
    pub items: u64,
}

/// All filesystem access used by the scanner goes through this trait.
pub trait FileOps {
    /// Visit one directory level without collecting it.
    ///
    /// The visitor receives each entry with metadata for the entry itself;
    /// reparse points are not followed. Returning
    /// [`std::ops::ControlFlow::Break`] stops the visit early and returns
    /// `Ok(())`.
    ///
    /// An entry whose name or metadata cannot be read aborts this directory
    /// listing with an error. The scanner skips a `NotFound` listing silently
    /// because the directory can vanish from `%TEMP%` at any time. Other
    /// errors record one capped error and count the abandoned directory once
    /// as skipped; entries already visited keep their counts.
    fn for_each_entry(
        &self,
        path: &Path,
        visit: &mut dyn FnMut(DirEntryInfo) -> std::ops::ControlFlow<()>,
    ) -> io::Result<()>;

    /// Read metadata for a path without following reparse points.
    fn metadata(&self, path: &Path) -> io::Result<FileMeta>;

    /// Query the current user's Recycle Bin. A null root asks the shell for
    /// the totals across all drives.
    fn query_recycle_bin(&self) -> io::Result<RecycleBinInfo>;

    /// Whether the entry is a reparse point. Implementations may override
    /// this, but the attribute check is the same for the real filesystem.
    fn is_reparse_point(&self, meta: &FileMeta) -> bool {
        meta.attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
}

/// Injectable provider for the asynchronous Recycle Bin probe.
///
/// `SHQueryRecycleBinW` can take many seconds on a large bin, so the scanner
/// runs this query on its own worker and never waits for it. Any [`FileOps`]
/// that is safe to move across threads gets this implementation for free;
/// tests can implement it with a fake and control the timing.
pub trait RecycleBinProvider: Send + Sync {
    fn query(&self) -> io::Result<RecycleBinInfo>;
}

impl<T: FileOps + Send + Sync> RecycleBinProvider for T {
    fn query(&self) -> io::Result<RecycleBinInfo> {
        self.query_recycle_bin()
    }
}

/// Real Windows filesystem implementation.
#[derive(Debug, Clone, Copy, Default)]
pub struct RealFs;

impl FileOps for RealFs {
    fn for_each_entry(
        &self,
        path: &Path,
        visit: &mut dyn FnMut(DirEntryInfo) -> std::ops::ControlFlow<()>,
    ) -> io::Result<()> {
        for entry in fs::read_dir(path)? {
            let entry = entry.map_err(|error| {
                io::Error::new(error.kind(), format!("directory entry: {error}"))
            })?;
            let entry_path = entry.path();
            let metadata = entry.metadata().map_err(|error| {
                io::Error::new(error.kind(), format!("{}: {error}", entry_path.display()))
            })?;

            if visit(DirEntryInfo {
                path: entry_path,
                meta: file_meta(&metadata),
            })
            .is_break()
            {
                break;
            }
        }

        Ok(())
    }

    fn metadata(&self, path: &Path) -> io::Result<FileMeta> {
        fs::symlink_metadata(path).map(|metadata| file_meta(&metadata))
    }

    fn query_recycle_bin(&self) -> io::Result<RecycleBinInfo> {
        let _com = ComGuard::init();
        let mut info = SHQUERYRBINFO {
            cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
            i64Size: 0,
            i64NumItems: 0,
        };

        unsafe { SHQueryRecycleBinW(PCWSTR::null(), &mut info) }
            .map_err(|error| io::Error::other(format!("SHQueryRecycleBinW failed: {error}")))?;

        Ok(RecycleBinInfo {
            bytes: u64::try_from(info.i64Size).unwrap_or(0),
            items: u64::try_from(info.i64NumItems).unwrap_or(0),
        })
    }
}

pub(crate) fn file_meta(metadata: &fs::Metadata) -> FileMeta {
    let kind = if metadata.is_dir() {
        EntryKind::Directory
    } else if metadata.is_file() {
        EntryKind::File
    } else {
        EntryKind::Other
    };

    FileMeta {
        kind,
        len: metadata.len(),
        attributes: metadata.file_attributes(),
    }
}
