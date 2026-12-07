//! Scanner core: category registry, filesystem boundary, known folders and
//! the read-only walk. No deletion code lives here.

pub mod category;
pub mod fsops;
pub mod paths;
pub mod scan;

pub use category::{CATEGORIES, CategoryDef, Risk};
pub use fsops::{
    DirEntryInfo, EntryKind, FILE_ATTRIBUTE_REPARSE_POINT, FileMeta, FileOps, RealFs,
    RecycleBinInfo, RecycleBinProvider,
};
pub use paths::KnownFolders;
pub use scan::{
    PROGRESS_INTERVAL, Progress, RECYCLE_BIN_TIMEOUT_MS, RecycleBinProbe, RecycleBinUpdate,
    ScanItem, ScanResult, probe_recycle_bin, scan_all, scan_all_with_bin,
};
