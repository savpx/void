//! Per-user autostart through the Windows Run key.
//!
//! The only source of truth is the `Void` value under
//! `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`. Nothing about
//! autostart is stored in `settings.json`. The value name must stay exactly
//! `Void`, because the stock Tauri uninstaller removes `${PRODUCTNAME}` from
//! this key when it is not updating.
//!
//! Only the installed build owns an entry: the portable ZIP ships without
//! `uninstall.exe`, so its toggle is refused.

use std::io;
use std::path::Path;

use serde::Serialize;
use windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS, WIN32_ERROR,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_EXPAND_SZ,
    REG_OPTION_NON_VOLATILE, REG_SAM_FLAGS, REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW,
    RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::core::PCWSTR;

/// The per-user Run key shared by every Windows sign-in entry.
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// The value name. It must stay `Void`.
const VALUE_NAME: &str = "Void";

/// Written next to `Void.exe` by the per-user installer only.
const UNINSTALLER: &str = "uninstall.exe";

/// A Run value is a short command line. Anything larger is not one, and this
/// cap keeps a damaged registry from driving a large allocation.
const MAX_VALUE_BYTES: u32 = 64 * 1024;

/// Live autostart state exposed to the settings screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AutostartStatus {
    pub available: bool,
    /// `None` when the Run value could not be read. An unreadable value is
    /// unknown, never a guessed `false`.
    pub enabled: Option<bool>,
}

impl AutostartStatus {
    /// A build that never reads the Run key: the portable ZIP, or a process
    /// whose executable path could not be resolved.
    pub(crate) fn unavailable() -> Self {
        Self {
            available: false,
            enabled: None,
        }
    }
}

/// True only when the running executable sits next to `uninstall.exe`, which
/// marks the installed build. An uncertain answer is `false`.
pub(crate) fn is_available(executable: &Path) -> bool {
    executable
        .parent()
        .is_some_and(|directory| directory.join(UNINSTALLER).is_file())
}

/// The live state for the settings screen. A portable build never reads the
/// registry, and a value that points at another copy of Void counts as off.
pub(crate) fn status(key: &dyn RunKey, executable: &Path) -> AutostartStatus {
    if !is_available(executable) {
        return AutostartStatus::unavailable();
    }
    AutostartStatus {
        available: true,
        enabled: enabled(key, executable).ok(),
    }
}

/// Whether the Run value starts this executable.
pub(crate) fn enabled(key: &dyn RunKey, executable: &Path) -> io::Result<bool> {
    let Some(entry) = key.read_entry()? else {
        return Ok(false);
    };
    // Windows expands `%NAME%` in a `REG_EXPAND_SZ` value before running it,
    // so an entry that uses a variable still starts this build.
    let command = if entry.expandable {
        expand_environment(&entry.command)
    } else {
        entry.command
    };
    Ok(points_at(&command, executable))
}

/// Expand `%NAME%` the way Windows does at sign-in. An unknown name stays
/// literal, exactly as `ExpandEnvironmentStrings` leaves it, which then fails
/// the path comparison instead of inventing a match.
fn expand_environment(command: &str) -> String {
    let mut expanded = String::with_capacity(command.len());
    let mut rest = command;
    while let Some(start) = rest.find('%') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('%') else {
            break;
        };
        expanded.push_str(&rest[..start]);
        let name = &after[..end];
        match std::env::var(name) {
            Ok(value) if !name.is_empty() => expanded.push_str(&value),
            _ => expanded.push_str(&rest[start..=start + 1 + end]),
        }
        rest = &after[end + 1..];
    }
    expanded.push_str(rest);
    expanded
}

/// Compare a stored command line with the running executable. A stale entry
/// that points at another copy of Void does not start this build.
fn points_at(command: &str, executable: &Path) -> bool {
    let command = command.trim();
    if command.is_empty() {
        return false;
    }
    let expected = executable.display().to_string();
    // Our own writes are quoted. A value written by hand may be bare or carry
    // arguments, so the first token is compared as well.
    let unquoted = command.trim_matches('"');
    let first = match command.strip_prefix('"') {
        Some(rest) => rest.split('"').next().unwrap_or_default(),
        None => command,
    };
    unquoted.eq_ignore_ascii_case(&expected) || first.eq_ignore_ascii_case(&expected)
}

/// Turn the entry on with the quoted path of the running executable, or off
/// by deleting the value. Callers check [`is_available`] first.
pub(crate) fn set_enabled(key: &dyn RunKey, enabled: bool, executable: &Path) -> io::Result<()> {
    if enabled {
        key.write(&command_for(executable))
    } else {
        key.delete()
    }
}

/// The Run value is a command line, so the executable path is quoted to keep
/// a path with spaces as one argument.
fn command_for(executable: &Path) -> String {
    format!("\"{}\"", executable.display())
}

/// A stored Run value and whether Windows expands `%NAME%` in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunEntry {
    pub(crate) command: String,
    /// True for `REG_EXPAND_SZ`, which Windows expands at sign-in.
    pub(crate) expandable: bool,
}

/// Read and write the Run value. Tests replace the registry with an
/// in-memory fake.
pub(crate) trait RunKey {
    /// The stored command line, or `None` when the value does not exist.
    fn read(&self) -> io::Result<Option<String>>;
    /// The stored value with its registry type. The in-memory fake never
    /// writes `REG_EXPAND_SZ`, so it keeps this default.
    fn read_entry(&self) -> io::Result<Option<RunEntry>> {
        Ok(self.read()?.map(|command| RunEntry {
            command,
            expandable: false,
        }))
    }
    fn write(&self, command: &str) -> io::Result<()>;
    /// Deleting a missing value is not an error.
    fn delete(&self) -> io::Result<()>;
}

/// One string value under `HKEY_CURRENT_USER`. The app points it at the Run
/// value; the tests point it at a scratch key, so no test ever writes the real
/// Run key.
pub(crate) struct WindowsRunKey {
    subkey: String,
    value: String,
}

impl WindowsRunKey {
    /// The Run value Windows reads at sign-in.
    pub(crate) fn run() -> Self {
        Self {
            subkey: RUN_KEY.to_string(),
            value: VALUE_NAME.to_string(),
        }
    }

    /// The same code against a scratch key, for the real-registry test.
    #[cfg(test)]
    fn scratch(subkey: &str) -> Self {
        Self {
            subkey: subkey.to_string(),
            value: VALUE_NAME.to_string(),
        }
    }
}

impl WindowsRunKey {
    /// The stored value and its registry type.
    fn query(&self) -> io::Result<Option<RunEntry>> {
        let key = match RegistryKey::open(&self.subkey, KEY_QUERY_VALUE) {
            Ok(key) => key,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let name = wide(&self.value);

        let mut kind = REG_SZ;
        let mut size = 0u32;
        let status = unsafe {
            RegQueryValueExW(
                key.0,
                PCWSTR(name.as_ptr()),
                None,
                Some(&mut kind),
                None,
                Some(&mut size),
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        check(status)?;
        if size > MAX_VALUE_BYTES {
            return Err(too_long());
        }

        let (buffer, kind, used) = read_value(key.0, &name, size)?;
        // The Run key holds a command line. `REG_EXPAND_SZ` is accepted because
        // Windows expands it at sign-in and other tools write it that way.
        if kind != REG_SZ && kind != REG_EXPAND_SZ {
            return Ok(None);
        }

        let mut units = (used as usize).min(buffer.len() * 2) / 2;
        while units > 0 && buffer[units - 1] == 0 {
            units -= 1;
        }
        Ok(Some(RunEntry {
            command: String::from_utf16_lossy(&buffer[..units]),
            expandable: kind == REG_EXPAND_SZ,
        }))
    }
}

impl RunKey for WindowsRunKey {
    fn read(&self) -> io::Result<Option<String>> {
        Ok(self.query()?.map(|entry| entry.command))
    }

    fn read_entry(&self) -> io::Result<Option<RunEntry>> {
        self.query()
    }

    fn write(&self, command: &str) -> io::Result<()> {
        // The Run key exists on every Windows install. Opening it keeps a
        // normal write from needing create permission; only a genuinely
        // missing key is created.
        let key = match RegistryKey::open(&self.subkey, KEY_SET_VALUE) {
            Ok(key) => key,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                RegistryKey::create(&self.subkey)?
            }
            Err(error) => return Err(error),
        };
        let name = wide(&self.value);
        let data = wide(command);
        let bytes = unsafe {
            std::slice::from_raw_parts(
                data.as_ptr().cast::<u8>(),
                std::mem::size_of_val(data.as_slice()),
            )
        };
        check(unsafe { RegSetValueExW(key.0, PCWSTR(name.as_ptr()), None, REG_SZ, Some(bytes)) })
    }

    fn delete(&self) -> io::Result<()> {
        let key = match RegistryKey::open(&self.subkey, KEY_SET_VALUE) {
            Ok(key) => key,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        let name = wide(&self.value);
        let status = unsafe { RegDeleteValueW(key.0, PCWSTR(name.as_ptr())) };

        if status == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            check(status)
        }
    }
}

/// Read the value data, retrying once when the value grew between the size
/// query and the read. The buffer never exceeds [`MAX_VALUE_BYTES`].
fn read_value(key: HKEY, name: &[u16], size: u32) -> io::Result<(Vec<u16>, REG_VALUE_TYPE, u32)> {
    let mut wanted = (size as usize).min(MAX_VALUE_BYTES as usize);
    let mut retried = false;
    loop {
        let mut buffer = vec![0u16; wanted.div_ceil(2) + 1];
        let mut used = (buffer.len() * 2) as u32;
        let mut kind = REG_SZ;
        let status = unsafe {
            RegQueryValueExW(
                key,
                PCWSTR(name.as_ptr()),
                None,
                Some(&mut kind),
                Some(buffer.as_mut_ptr().cast()),
                Some(&mut used),
            )
        };
        if status == ERROR_MORE_DATA && !retried {
            // The registry grew between the two calls; ask once more with the
            // size it just reported, still within the cap.
            retried = true;
            wanted = (used as usize).min(MAX_VALUE_BYTES as usize);
            continue;
        }
        check(status)?;
        return Ok((buffer, kind, used));
    }
}

fn too_long() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "the startup entry is longer than 64 KiB",
    )
}

/// Close a key handle on every exit path, including a failed registry call.
struct RegistryKey(HKEY);

impl RegistryKey {
    fn open(subkey: &str, access: REG_SAM_FLAGS) -> io::Result<Self> {
        let subkey = wide(subkey);
        let mut key = HKEY(std::ptr::null_mut());
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                None,
                access,
                &mut key,
            )
        };
        check(status)?;
        Ok(Self(key))
    }

    fn create(subkey: &str) -> io::Result<Self> {
        let subkey = wide(subkey);
        let mut key = HKEY(std::ptr::null_mut());
        let status = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut key,
                None,
            )
        };
        check(status)?;
        Ok(Self(key))
    }
}

impl Drop for RegistryKey {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

fn check(status: WIN32_ERROR) -> io::Result<()> {
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(status.0 as i32))
    }
}

/// An in-memory Run key for the command and module tests.
#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    pub(crate) struct FakeRunKey {
        pub(crate) value: Mutex<Option<String>>,
        pub(crate) reads: AtomicUsize,
        pub(crate) fail_read: bool,
        pub(crate) fail_write: bool,
        pub(crate) fail_delete: bool,
    }

    impl FakeRunKey {
        pub(crate) fn with_value(value: &str) -> Self {
            Self {
                value: Mutex::new(Some(value.to_string())),
                ..Self::default()
            }
        }

        pub(crate) fn stored(&self) -> Option<String> {
            self.value.lock().expect("fake registry").clone()
        }

        pub(crate) fn reads(&self) -> usize {
            self.reads.load(Ordering::SeqCst)
        }
    }

    impl RunKey for FakeRunKey {
        fn read(&self) -> io::Result<Option<String>> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            if self.fail_read {
                return Err(io::Error::other("read denied"));
            }
            Ok(self.stored())
        }

        fn write(&self, command: &str) -> io::Result<()> {
            if self.fail_write {
                return Err(io::Error::other("write denied"));
            }
            *self.value.lock().expect("fake registry") = Some(command.to_string());
            Ok(())
        }

        fn delete(&self) -> io::Result<()> {
            if self.fail_delete {
                return Err(io::Error::other("delete denied"));
            }
            *self.value.lock().expect("fake registry") = None;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::autostart::test_support::FakeRunKey;
    use crate::cleaner::test_support::TempFixture;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use windows::Win32::System::Registry::{RegDeleteKeyW, RegQueryInfoKeyW};

    /// The test parent of the scratch keys. It is never the Run key.
    const SCRATCH_PARENT: &str = r"Software\Void";

    /// A unique `HKCU` scratch key, removed again on every exit path,
    /// including a failed assertion or a panic.
    struct ScratchKey {
        path: String,
        parent: &'static str,
    }

    impl ScratchKey {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let id = NEXT.fetch_add(1, Ordering::SeqCst);
            Self {
                path: format!(r"{SCRATCH_PARENT}\test-run-{}-{id}", std::process::id()),
                parent: SCRATCH_PARENT,
            }
        }

        fn path(&self) -> &str {
            &self.path
        }
    }

    impl Drop for ScratchKey {
        fn drop(&mut self) {
            let _ = WindowsRunKey::scratch(&self.path).delete();
            let _ = delete_key(&self.path);
            // `RegCreateKeyExW` creates `Software\Void` too. Removing it only
            // when it is empty keeps parallel tests from racing, and never
            // touches a key that holds anything.
            let _ = delete_key_if_empty(self.parent);
        }
    }

    /// Delete a scratch key. A missing key is not an error.
    fn delete_key(subkey: &str) -> io::Result<()> {
        let path = wide(subkey);
        let status = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(path.as_ptr())) };
        if status == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            check(status)
        }
    }

    /// Delete a key only when it holds no values and no subkeys, so a real key
    /// that happens to share the path is never removed.
    fn delete_key_if_empty(subkey: &str) -> io::Result<()> {
        let key = RegistryKey::open(subkey, KEY_QUERY_VALUE)?;
        let mut values = 0u32;
        let mut children = 0u32;
        check(unsafe {
            RegQueryInfoKeyW(
                key.0,
                None,
                None,
                None,
                Some(&mut children),
                None,
                None,
                Some(&mut values),
                None,
                None,
                None,
                None,
            )
        })?;
        if children > 0 || values > 0 {
            return Ok(());
        }
        drop(key);
        delete_key(subkey)
    }

    /// Write the scratch value as `REG_EXPAND_SZ`, which [`RunKey::write`]
    /// never does.
    fn write_expand_sz(subkey: &str, command: &str) -> io::Result<()> {
        let key = RegistryKey::create(subkey)?;
        let name = wide(VALUE_NAME);
        let data = wide(command);
        let bytes = unsafe {
            std::slice::from_raw_parts(
                data.as_ptr().cast::<u8>(),
                std::mem::size_of_val(data.as_slice()),
            )
        };
        check(unsafe {
            RegSetValueExW(
                key.0,
                PCWSTR(name.as_ptr()),
                None,
                REG_EXPAND_SZ,
                Some(bytes),
            )
        })
    }

    /// An executable path that looks like an installed build.
    fn installed_fixture(name: &str) -> (TempFixture, std::path::PathBuf) {
        let fixture = TempFixture::new(name);
        let executable = fixture.join("Void.exe");
        std::fs::write(&executable, b"").expect("write Void.exe");
        std::fs::write(fixture.join(UNINSTALLER), b"").expect("write uninstall.exe");
        (fixture, executable)
    }

    #[test]
    fn the_registry_location_matches_the_stock_uninstaller() {
        // The stock NSIS uninstaller removes `${PRODUCTNAME}` from this exact
        // key when it is not updating, so neither name may drift.
        assert_eq!(RUN_KEY, r"Software\Microsoft\Windows\CurrentVersion\Run");
        assert_eq!(VALUE_NAME, "Void");
        assert_eq!(WindowsRunKey::run().subkey, RUN_KEY);
        assert_eq!(WindowsRunKey::run().value, VALUE_NAME);
    }

    #[test]
    fn a_missing_value_is_off() {
        let key = FakeRunKey::default();

        assert!(!enabled(&key, Path::new(r"C:\Void\Void.exe")).expect("read a missing value"));
    }

    #[test]
    fn a_present_value_is_on() {
        let key = FakeRunKey::with_value("\"C:\\Void\\Void.exe\"");

        assert!(enabled(&key, Path::new(r"C:\Void\Void.exe")).expect("read a present value"));
    }

    #[test]
    fn an_unquoted_value_with_arguments_is_on() {
        let key = FakeRunKey::with_value(r#""C:\Program Files\Void\Void.exe" --hidden"#);

        assert!(enabled(&key, Path::new(r"C:\Program Files\Void\Void.exe")).expect("read it"));
    }

    #[test]
    fn a_value_for_another_copy_is_off() {
        let key = FakeRunKey::with_value("\"D:\\Old\\Void.exe\"");

        assert!(!enabled(&key, Path::new(r"C:\Void\Void.exe")).expect("read a stale value"));
    }

    #[test]
    fn a_value_that_matches_ignoring_case_is_on() {
        let key = FakeRunKey::with_value(r#""c:\void\VOID.EXE""#);

        assert!(enabled(&key, Path::new(r"C:\Void\Void.exe")).expect("read the value"));
    }

    #[test]
    fn enabling_writes_the_quoted_executable_path() {
        let key = FakeRunKey::default();
        let executable = Path::new(r"C:\Program Files\Void\Void.exe");

        set_enabled(&key, true, executable).expect("enable autostart");

        assert_eq!(
            key.stored().as_deref(),
            Some(r#""C:\Program Files\Void\Void.exe""#)
        );
        assert!(enabled(&key, executable).expect("read back the written value"));
    }

    #[test]
    fn disabling_deletes_the_value() {
        let key = FakeRunKey::with_value("\"C:\\Void\\Void.exe\"");

        set_enabled(&key, false, Path::new(r"C:\Void\Void.exe")).expect("disable autostart");

        assert_eq!(key.stored(), None);
        assert!(!enabled(&key, Path::new(r"C:\Void\Void.exe")).expect("read a missing value"));
    }

    #[test]
    fn a_failed_write_leaves_the_previous_value() {
        let key = FakeRunKey {
            fail_write: true,
            ..FakeRunKey::with_value("old")
        };

        let error =
            set_enabled(&key, true, Path::new(r"C:\Void\Void.exe")).expect_err("write is denied");

        assert_eq!(error.to_string(), "write denied");
        assert_eq!(key.stored().as_deref(), Some("old"));
    }

    #[test]
    fn a_failed_delete_keeps_the_value() {
        let key = FakeRunKey {
            fail_delete: true,
            ..FakeRunKey::with_value("\"C:\\Void\\Void.exe\"")
        };

        set_enabled(&key, false, Path::new(r"C:\Void\Void.exe")).expect_err("delete is denied");

        assert!(key.stored().is_some());
    }

    #[test]
    fn a_failed_read_is_reported() {
        let key = FakeRunKey {
            fail_read: true,
            ..FakeRunKey::default()
        };

        assert!(enabled(&key, Path::new(r"C:\Void\Void.exe")).is_err());
    }

    #[test]
    fn a_failed_read_is_shown_as_unknown() {
        let (_fixture, executable) = installed_fixture("autostart-unreadable");
        let key = FakeRunKey {
            fail_read: true,
            ..FakeRunKey::default()
        };

        assert_eq!(
            status(&key, &executable),
            AutostartStatus {
                available: true,
                enabled: None,
            }
        );
    }

    #[test]
    fn a_stale_value_is_shown_as_off() {
        let (_fixture, executable) = installed_fixture("autostart-stale");
        let key = FakeRunKey::with_value("\"D:\\Old\\Void.exe\"");

        assert_eq!(
            status(&key, &executable),
            AutostartStatus {
                available: true,
                enabled: Some(false),
            }
        );
    }

    #[test]
    fn a_portable_build_never_reads_the_registry() {
        let fixture = TempFixture::new("autostart-portable");
        let executable = fixture.join("Void.exe");
        std::fs::write(&executable, b"").expect("write Void.exe");
        let key = FakeRunKey::with_value("\"C:\\Void\\Void.exe\"");

        let status = status(&key, &executable);

        assert_eq!(status, AutostartStatus::unavailable());
        assert_eq!(key.reads(), 0);
    }

    #[test]
    fn the_portable_build_is_not_available() {
        let fixture = TempFixture::new("autostart-portable-check");
        let executable = fixture.join("Void.exe");
        std::fs::write(&executable, b"").expect("write Void.exe");

        assert!(!is_available(&executable));
    }

    #[test]
    fn the_installed_build_is_available() {
        let (_fixture, executable) = installed_fixture("autostart-installed");

        assert!(is_available(&executable));
    }

    #[test]
    fn a_directory_named_uninstall_exe_is_not_an_installer() {
        let fixture = TempFixture::new("autostart-directory");
        let executable = fixture.join("Void.exe");
        std::fs::write(&executable, b"").expect("write Void.exe");
        std::fs::create_dir(fixture.join(UNINSTALLER)).expect("create a directory");

        assert!(!is_available(&executable));
    }

    #[test]
    fn the_real_registry_round_trips_through_a_scratch_key() {
        let scratch = ScratchKey::new();
        assert!(
            !scratch.path().contains(r"CurrentVersion\Run"),
            "the scratch key must never be the real Run key"
        );
        let key = WindowsRunKey::scratch(scratch.path());

        assert_eq!(key.read().expect("read a missing scratch value"), None);

        key.write("\"C:\\Void\\Void.exe\"")
            .expect("write the scratch value");
        assert_eq!(
            key.read().expect("read the scratch value back").as_deref(),
            Some("\"C:\\Void\\Void.exe\"")
        );

        key.delete().expect("delete the scratch value");
        assert_eq!(key.read().expect("read the deleted value"), None);
        key.delete()
            .expect("deleting a missing value is not an error");
    }

    #[test]
    fn an_expand_sz_scratch_value_is_read() {
        let scratch = ScratchKey::new();
        write_expand_sz(scratch.path(), "\"C:\\Void\\Void.exe\"")
            .expect("write a REG_EXPAND_SZ value");

        let key = WindowsRunKey::scratch(scratch.path());

        assert_eq!(
            key.read().expect("read a REG_EXPAND_SZ value").as_deref(),
            Some("\"C:\\Void\\Void.exe\"")
        );
        assert!(enabled(&key, Path::new(r"C:\Void\Void.exe")).expect("read the entry"));
    }

    #[test]
    fn an_expandable_value_with_a_variable_starts_this_build() {
        let local = std::env::var("LOCALAPPDATA").expect("LOCALAPPDATA is set on Windows");
        let path = format!("{local}\\Void\\Void.exe");
        let executable = Path::new(&path);
        let scratch = ScratchKey::new();
        write_expand_sz(scratch.path(), "\"%LOCALAPPDATA%\\Void\\Void.exe\"")
            .expect("write a REG_EXPAND_SZ value");
        let key = WindowsRunKey::scratch(scratch.path());

        assert!(
            enabled(&key, executable).expect("read the expandable entry"),
            "Windows expands the variable and starts this path"
        );
    }

    #[test]
    fn environment_expansion_keeps_unknown_names_literal() {
        assert_eq!(expand_environment("no variables"), "no variables");
        assert_eq!(expand_environment("%%"), "%%");
        assert_eq!(expand_environment("100%"), "100%");
        assert_eq!(
            expand_environment(r"%VOID_UNSET_NAME%\Void.exe"),
            r"%VOID_UNSET_NAME%\Void.exe"
        );
    }

    #[test]
    fn a_scratch_value_over_the_cap_is_refused() {
        let scratch = ScratchKey::new();
        let key = WindowsRunKey::scratch(scratch.path());
        let huge = "x".repeat(MAX_VALUE_BYTES as usize + 1);

        key.write(&huge).expect("write a large scratch value");
        let error = key.read().expect_err("a value over the cap is refused");

        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }
}
