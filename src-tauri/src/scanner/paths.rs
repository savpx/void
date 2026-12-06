//! Known folder resolution through the Windows shell.
//!
//! Every path the scanner uses comes from here (or from a test-provided
//! [`KnownFolders`] value). Most folders come from `SHGetKnownFolderPath`.
//! The temp directory is the one exception: `GetTempPathW` reads `TMP`/`TEMP`,
//! so its result is sanity-checked and falls back to `%LOCALAPPDATA%\Temp`
//! instead of trusting an environment variable blindly.

use std::path::{Component, Path, PathBuf, Prefix};

use windows::Win32::Storage::FileSystem::GetTempPathW;
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_LocalAppData,
    FOLDERID_Music, FOLDERID_OneDrive, FOLDERID_Pictures, FOLDERID_Profile, FOLDERID_ProgramData,
    FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86, FOLDERID_RoamingAppData, FOLDERID_Videos,
    FOLDERID_Windows, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
};
use windows::core::GUID;

use super::scan::{normalize_path, path_key};

/// Known folders used by the scanner. Tests build this value by hand to point
/// at a fake filesystem; production code calls [`KnownFolders::resolve`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KnownFolders {
    pub local_app_data: Option<PathBuf>,
    pub roaming_app_data: Option<PathBuf>,
    pub profile: Option<PathBuf>,
    pub temp: Option<PathBuf>,
    pub windows: Option<PathBuf>,
    pub program_data: Option<PathBuf>,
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
    /// Resolve the profile folders through `SHGetKnownFolderPath` and the temp
    /// directory through `GetTempPathW` after a sanity check.
    pub fn resolve() -> Self {
        let _com = ComGuard::init();

        let mut known = Self {
            local_app_data: known_folder(&FOLDERID_LocalAppData),
            roaming_app_data: known_folder(&FOLDERID_RoamingAppData),
            profile: known_folder(&FOLDERID_Profile),
            temp: None,
            windows: known_folder(&FOLDERID_Windows),
            program_data: known_folder(&FOLDERID_ProgramData),
            program_files: known_folder(&FOLDERID_ProgramFiles),
            program_files_x86: known_folder(&FOLDERID_ProgramFilesX86),
            desktop: known_folder(&FOLDERID_Desktop),
            documents: known_folder(&FOLDERID_Documents),
            downloads: known_folder(&FOLDERID_Downloads),
            pictures: known_folder(&FOLDERID_Pictures),
            videos: known_folder(&FOLDERID_Videos),
            music: known_folder(&FOLDERID_Music),
            onedrive: known_folder(&FOLDERID_OneDrive),
        };
        known.temp = sanitize_temp(temp_path(), &known);
        known
    }
}

/// `GetTempPathW` reads `TMP`/`TEMP`. Refuse a temp path that is a drive or
/// share root, a UNC path, or one of the machine/profile roots; fall back to
/// `%LOCALAPPDATA%\Temp` so a bad environment variable never turns into a
/// whole-drive or system-directory clean.
fn sanitize_temp(temp: Option<PathBuf>, known: &KnownFolders) -> Option<PathBuf> {
    let candidate = temp.filter(|path| !is_dangerous_temp(path, known));
    candidate.or_else(|| fallback_temp(known))
}

fn fallback_temp(known: &KnownFolders) -> Option<PathBuf> {
    let base = known.local_app_data.as_ref()?;
    if normalize_path(base).is_root || is_unc(base) {
        return None;
    }

    let path = base.join("Temp");
    (!is_dangerous_temp(&path, known)).then_some(path)
}

fn is_dangerous_temp(path: &Path, known: &KnownFolders) -> bool {
    if normalize_path(path).is_root || is_unc(path) {
        return true;
    }

    let key = path_key(path);
    let exact = [
        &known.windows,
        &known.local_app_data,
        &known.roaming_app_data,
        &known.profile,
        &known.program_data,
    ];
    if exact
        .into_iter()
        .flatten()
        .any(|root| path_key(root) == key)
    {
        return true;
    }

    // Hardcoded so a broken or missing FOLDERID_Profile cannot open the
    // C:\Users parent of every profile.
    if path_key(Path::new(r"C:\Users")) == key {
        return true;
    }

    // A temp path that is an ancestor of LocalAppData, Roaming or the
    // profile (for example TMP=%LOCALAPPDATA%\..) would clean a whole tree
    // above the allowed roots.
    for base in [
        &known.local_app_data,
        &known.roaming_app_data,
        &known.profile,
    ]
    .into_iter()
    .flatten()
    {
        if is_under(path, base) {
            return true;
        }
    }

    if let Some(windows) = &known.windows
        && is_under(windows, path)
    {
        return true;
    }

    if let Some(program_data) = &known.program_data
        && is_under(program_data, path)
    {
        return true;
    }

    false
}

fn is_unc(path: &Path) -> bool {
    matches!(
        path.components().next(),
        Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..))
    )
}

fn is_under(base: &Path, path: &Path) -> bool {
    let base = path_key(base);
    let path = path_key(path);
    path == base || path.starts_with(&format!("{base}\\"))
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

    fn test_known() -> KnownFolders {
        KnownFolders {
            local_app_data: Some(PathBuf::from(r"C:\Users\tester\AppData\Local")),
            roaming_app_data: Some(PathBuf::from(r"C:\Users\tester\AppData\Roaming")),
            profile: Some(PathBuf::from(r"C:\Users\tester")),
            windows: Some(PathBuf::from(r"C:\Windows")),
            program_data: Some(PathBuf::from(r"C:\ProgramData")),
            ..KnownFolders::default()
        }
    }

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

    #[test]
    fn temp_sanitizer_rejects_roots_and_falls_back_to_local_app_data() {
        let known = test_known();
        let fallback = Some(PathBuf::from(r"C:\Users\tester\AppData\Local\Temp"));
        let rejected = [
            r"C:\",
            r"C:\Windows",
            r"C:\Windows\Temp",
            r"C:\Users\tester\AppData\Local",
            r"C:\Users\tester\AppData\Roaming",
            r"C:\Users\tester",
            r"C:\ProgramData",
            r"C:\ProgramData\Temp",
            r"C:\Users",
            r"C:\Users\tester\AppData",
            r"C:\Users\tester\AppData\Local\..",
            r"\\server\share\Temp",
            r"\\?\C:\Windows\Temp",
        ];

        for path in rejected {
            assert_eq!(
                sanitize_temp(Some(PathBuf::from(path)), &known),
                fallback,
                "{path} should fall back to LocalAppData\\Temp"
            );
        }

        assert_eq!(sanitize_temp(None, &known), fallback);
    }

    #[test]
    fn temp_sanitizer_keeps_a_reasonable_user_temp() {
        let known = test_known();
        let user_temp = PathBuf::from(r"C:\Users\tester\AppData\Local\Temp");
        assert_eq!(
            sanitize_temp(Some(user_temp.clone()), &known),
            Some(user_temp)
        );

        let custom = PathBuf::from(r"D:\Scratch");
        assert_eq!(sanitize_temp(Some(custom.clone()), &known), Some(custom));
    }

    #[test]
    fn temp_sanitizer_rejects_the_users_root_without_a_profile() {
        let known = KnownFolders {
            local_app_data: Some(PathBuf::from(r"C:\Users\tester\AppData\Local")),
            ..KnownFolders::default()
        };
        assert_eq!(
            sanitize_temp(Some(PathBuf::from(r"C:\Users")), &known),
            Some(PathBuf::from(r"C:\Users\tester\AppData\Local\Temp"))
        );
    }

    #[test]
    fn temp_sanitizer_does_not_invent_a_fallback_from_a_bad_base() {
        let known = KnownFolders {
            local_app_data: Some(PathBuf::from(r"C:\")),
            ..KnownFolders::default()
        };
        assert_eq!(sanitize_temp(Some(PathBuf::from(r"C:\")), &known), None);

        let known = KnownFolders::default();
        assert_eq!(sanitize_temp(Some(PathBuf::from(r"C:\")), &known), None);
        assert_eq!(
            sanitize_temp(Some(PathBuf::from(r"\\server\share\Temp")), &known),
            None
        );
    }
}
