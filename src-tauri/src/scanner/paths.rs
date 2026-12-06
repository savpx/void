//! Known folder resolution through the Windows shell.
//!
//! Every path the scanner uses comes from here (or from a test-provided
//! [`KnownFolders`] value), never from environment variables.

use std::path::PathBuf;

use windows::Win32::Storage::FileSystem::GetTempPathW;
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_LocalAppData,
    FOLDERID_Music, FOLDERID_OneDrive, FOLDERID_Pictures, FOLDERID_Profile, FOLDERID_ProgramFiles,
    FOLDERID_ProgramFilesX86, FOLDERID_RoamingAppData, FOLDERID_Videos, FOLDERID_Windows,
    KF_FLAG_DEFAULT, SHGetKnownFolderPath,
};
use windows::core::GUID;

/// Known folders used by the scanner. Tests build this value by hand to point
/// at a fake filesystem; production code calls [`KnownFolders::resolve`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KnownFolders {
    pub local_app_data: Option<PathBuf>,
    pub roaming_app_data: Option<PathBuf>,
    pub profile: Option<PathBuf>,
    pub temp: Option<PathBuf>,
    pub windows: Option<PathBuf>,
    pub program_files: Option<PathBuf>,
    pub program_files_x86: Option<PathBuf>,
    pub desktop: Option<PathBuf>,
    pub documents: Option<PathBuf>,
    pub downloads: Option<PathBuf>,
    pub pictures: Option<PathBuf>,
    pub videos: Option<PathBuf>,
    pub music: Option<PathBuf>,
    pub onedrive: Option<PathBuf>,
}

impl KnownFolders {
    /// Resolve every folder through `SHGetKnownFolderPath`, with the temp
    /// directory coming from `GetTempPathW`.
    pub fn resolve() -> Self {
        let _com = ComGuard::init();

        Self {
            local_app_data: known_folder(&FOLDERID_LocalAppData),
            roaming_app_data: known_folder(&FOLDERID_RoamingAppData),
            profile: known_folder(&FOLDERID_Profile),
            temp: temp_path(),
            windows: known_folder(&FOLDERID_Windows),
            program_files: known_folder(&FOLDERID_ProgramFiles),
            program_files_x86: known_folder(&FOLDERID_ProgramFilesX86),
            desktop: known_folder(&FOLDERID_Desktop),
            documents: known_folder(&FOLDERID_Documents),
            downloads: known_folder(&FOLDERID_Downloads),
            pictures: known_folder(&FOLDERID_Pictures),
            videos: known_folder(&FOLDERID_Videos),
            music: known_folder(&FOLDERID_Music),
            onedrive: known_folder(&FOLDERID_OneDrive),
        }
    }
}

/// Scoped COM initialisation for the shell calls in this module and in
/// [`super::fsops`]. Returns `None`-like behaviour when the thread is already
/// initialised with a different apartment model.
pub(crate) struct ComGuard {
    uninitialize: bool,
}

impl ComGuard {
    pub(crate) fn init() -> Self {
        let result = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        Self {
            uninitialize: result.is_ok(),
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.uninitialize {
            unsafe { CoUninitialize() };
        }
    }
}

fn known_folder(id: &GUID) -> Option<PathBuf> {
    let pointer = unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) }.ok()?;
    if pointer.is_null() {
        return None;
    }

    let path = PathBuf::from(String::from_utf16_lossy(unsafe { pointer.as_wide() }));
    unsafe { CoTaskMemFree(Some(pointer.as_ptr().cast_const().cast())) };

    if path.as_os_str().is_empty() {
        None
    } else {
        Some(path)
    }
}

// GetTempPath2W must not be statically imported: it only exists on Windows 11
// build 22000+ / Server 2022+, so importing it would break Windows 10 at load
// time. For a normal (non-system) process GetTempPathW returns the same
// per-user temp directory.
fn temp_path() -> Option<PathBuf> {
    read_temp_path(GetTempPathW)
}

fn read_temp_path(function: unsafe fn(Option<&mut [u16]>) -> u32) -> Option<PathBuf> {
    let mut buffer = vec![0u16; 1024];

    loop {
        let length = unsafe { function(Some(&mut buffer)) } as usize;
        if length == 0 {
            return None;
        }
        if length < buffer.len() {
            let path = PathBuf::from(String::from_utf16_lossy(&buffer[..length]));
            return if path.as_os_str().is_empty() {
                None
            } else {
                Some(path)
            };
        }
        if length > 32_768 {
            return None;
        }
        buffer.resize(length + 1, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_the_required_folders_on_this_host() {
        let known = KnownFolders::resolve();
        let resolved = [
            ("local_app_data", &known.local_app_data),
            ("roaming_app_data", &known.roaming_app_data),
            ("profile", &known.profile),
            ("temp", &known.temp),
        ];

        for (name, path) in resolved {
            let path = path
                .as_ref()
                .unwrap_or_else(|| panic!("{name} did not resolve"));
            assert!(path.is_absolute(), "{name} is not absolute: {path:?}");
        }
    }
}
