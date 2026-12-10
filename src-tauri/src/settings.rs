//! Persistent user settings in `%LOCALAPPDATA%\Void\settings.json`.
//!
//! The schema is versioned so a future release can migrate it. A missing or
//! unreadable file yields defaults without writing anything. A file that is
//! read but fails to parse or validate is replaced with defaults marked
//! `corrupt_recovered`, which lets the UI tell the user once; the next save
//! clears the flag. A version 1 file is migrated in memory to version 2 with
//! the documented defaults and is never treated as corrupt.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

/// Current schema version. A file from a newer version is left untouched, and
/// an older supported version is migrated in memory.
pub(crate) const SCHEMA_VERSION: u32 = 2;

const MIN_RETENTION_DAYS: u32 = 1;
const MAX_RETENTION_DAYS: u32 = 365;
const LANGUAGE: &str = "en";
pub(crate) const SETTINGS_FILE: &str = "settings.json";

/// Sequence for temporary file names, so two overlapping saves never share a
/// temporary file even inside one process.
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// How many taken temporary names one save may skip before giving up.
const MAX_TEMP_ATTEMPTS: u32 = 16;

/// User-visible settings. Field names are part of the serialized contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub version: u32,
    pub dry_run_default: bool,
    /// Delete regenerable categories permanently instead of recycling them.
    pub permanent_delete_regenerable: bool,
    /// The one-time permanent-delete warning was acknowledged.
    pub permanent_delete_ack: bool,
    pub log_retention_days: u32,
    pub language: String,
    pub corrupt_recovered: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: SCHEMA_VERSION,
            dry_run_default: false,
            permanent_delete_regenerable: true,
            permanent_delete_ack: false,
            log_retention_days: 30,
            language: LANGUAGE.to_string(),
            corrupt_recovered: false,
        }
    }
}

impl Settings {
    fn is_valid(&self) -> bool {
        self.version == SCHEMA_VERSION
            && (MIN_RETENTION_DAYS..=MAX_RETENTION_DAYS).contains(&self.log_retention_days)
            && self.language == LANGUAGE
    }

    /// Defaults used when a file exists but cannot be trusted: a newer schema,
    /// an unreadable file, or a file that failed to parse or validate.
    ///
    /// Permanent deletion is off here so a file this build cannot understand
    /// never enables it. A missing file (a fresh install) and a valid v1/v2
    /// file keep the product default, which is on.
    fn untrusted_default() -> Self {
        Self {
            permanent_delete_regenerable: false,
            ..Self::default()
        }
    }
}

/// Bring a supported older schema up to the current one in memory.
///
/// Version 1 is the only older schema this build knows: it has no
/// permanent-delete fields, so `serde` fills them from the defaults, and
/// everything the old file did store is kept as it was. Any other version
/// below the current one fails validation and is recovered as corrupt.
fn migrate(mut settings: Settings) -> Settings {
    if settings.version == 1 {
        settings.version = SCHEMA_VERSION;
    }
    settings
}

/// Load the settings from `data_dir`, falling back to defaults.
///
/// Only a successful read that fails to parse or validate recovers the file:
/// defaults carrying `corrupt_recovered: true` replace it on disk. A read
/// error, a missing file and a file from a newer schema version all use
/// defaults in memory and leave the file untouched. A supported older version
/// is migrated in memory; the next save writes the current version.
///
/// Defaults for a file that exists but cannot be trusted (a read error, a newer
/// schema, corrupt content) keep `permanent_delete_regenerable` off. A missing
/// file is a fresh install and keeps the product default, which is on.
pub(crate) fn load(data_dir: &Path) -> Settings {
    read(data_dir, true)
}

/// Read the settings without ever writing, not even to recover a corrupt file.
///
/// A dry run uses this so it can report the permanent-delete mode without
/// touching `settings.json`. Anything unreadable or invalid becomes untrusted
/// defaults, which keep permanent deletion off.
pub(crate) fn peek(data_dir: &Path) -> Settings {
    read(data_dir, false)
}

fn read(data_dir: &Path, recover_corrupt: bool) -> Settings {
    let path = data_dir.join(SETTINGS_FILE);
    // A missing file is a fresh install and keeps the product defaults. A
    // sharing violation or a permission error is not corruption and not a
    // reason to trust the defaults either: never overwrite that file.
    let raw = match fs::read(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Settings::default(),
        Err(_) => return Settings::untrusted_default(),
    };

    let Ok(settings) = serde_json::from_slice::<Settings>(&raw) else {
        return if recover_corrupt {
            recover(data_dir)
        } else {
            Settings::untrusted_default()
        };
    };

    if settings.version > SCHEMA_VERSION {
        // A newer schema is not corrupt. The release that introduces it owns
        // the migration, so nothing is rewritten with this build's defaults.
        return Settings::untrusted_default();
    }

    let settings = migrate(settings);
    if settings.is_valid() {
        settings
    } else if recover_corrupt {
        recover(data_dir)
    } else {
        Settings::untrusted_default()
    }
}

fn recover(data_dir: &Path) -> Settings {
    let settings = Settings {
        corrupt_recovered: true,
        ..Settings::untrusted_default()
    };
    let _ = save(data_dir, &settings);
    settings
}

/// Load a file that is about to be acknowledged.
///
/// A missing file is a fresh install: it starts from the product defaults
/// (version 2, permanent deletion on, no acknowledgement) and the caller writes
/// the first valid file. An unreadable, corrupt, invalid or newer file is
/// refused with a clear message, so untrusted defaults are never written over a
/// file this build cannot understand.
pub(crate) fn load_acknowledgeable(data_dir: &Path) -> Result<Settings, String> {
    let path = data_dir.join(SETTINGS_FILE);
    let raw = match fs::read(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(Settings::default());
        }
        Err(error) => {
            return Err(format!("{} could not be read: {error}", path.display()));
        }
    };

    let settings = serde_json::from_slice::<Settings>(&raw)
        .map_err(|error| format!("{} is not valid JSON: {error}", path.display()))?;

    if settings.version > SCHEMA_VERSION {
        return Err(format!(
            "{} uses schema version {}, newer than this build supports",
            path.display(),
            settings.version
        ));
    }

    let settings = migrate(settings);
    if !settings.is_valid() {
        return Err(format!(
            "{} is invalid and must be fixed or removed before it can be acknowledged",
            path.display()
        ));
    }

    Ok(settings)
}

/// Validate and atomically replace `settings.json`.
///
/// The JSON is written to a fresh temporary file in the same directory,
/// flushed, then renamed over the target. A failed save removes its temporary
/// file. A file from a newer schema version is never replaced.
pub(crate) fn save(data_dir: &Path, settings: &Settings) -> io::Result<()> {
    if !settings.is_valid() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "settings failed validation",
        ));
    }

    reject_newer_file(data_dir)?;

    fs::create_dir_all(data_dir)?;
    let path = data_dir.join(SETTINGS_FILE);
    let (temporary, mut file) = create_new_temporary(|| temporary_path(data_dir))?;

    let result = write_and_rename(&temporary, &path, settings, &mut file);
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// Create a temporary file under a name the caller has not used yet.
///
/// `create_new` refuses an existing name, so a pre-created file, link or
/// reparse point cannot be followed or truncated. A taken name simply moves to
/// the next candidate.
fn create_new_temporary(mut candidate: impl FnMut() -> PathBuf) -> io::Result<(PathBuf, File)> {
    let mut attempts = 0;
    loop {
        let path = candidate();
        match File::options().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                attempts += 1;
                if attempts >= MAX_TEMP_ATTEMPTS {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "no free name for the temporary settings file",
                    ));
                }
            }
            Err(error) => return Err(error),
        }
    }
}

/// An existing file from a newer schema version belongs to that release. This
/// build must not replace it with older defaults, so the save is refused and
/// the file is left untouched.
fn reject_newer_file(data_dir: &Path) -> io::Result<()> {
    let path = data_dir.join(SETTINGS_FILE);
    // A missing or unreadable file is not a reason to refuse the save.
    let Ok(raw) = fs::read(&path) else {
        return Ok(());
    };

    match serde_json::from_slice::<Settings>(&raw) {
        Ok(existing) if existing.version > SCHEMA_VERSION => Err(io::Error::other(format!(
            "{} uses schema version {}, newer than this build supports; \
             refusing to overwrite it",
            path.display(),
            existing.version
        ))),
        _ => Ok(()),
    }
}

/// Temporary name for one save: the process id plus a process-wide sequence,
/// so two saves that overlap never write the same file.
fn temporary_path(data_dir: &Path) -> PathBuf {
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    data_dir.join(format!(
        "{SETTINGS_FILE}.tmp-{}-{sequence}",
        std::process::id()
    ))
}

fn write_and_rename(
    temporary: &Path,
    path: &Path,
    settings: &Settings,
    file: &mut File,
) -> io::Result<()> {
    let json = serde_json::to_string_pretty(settings).map_err(io::Error::other)?;
    file.write_all(json.as_bytes())?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    fs::rename(temporary, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleaner::test_support::TempFixture;
    use std::path::PathBuf;

    fn data_dir(tag: &str) -> (TempFixture, PathBuf) {
        let fixture = TempFixture::new(tag);
        let directory = fixture.path().join("Void");
        (fixture, directory)
    }

    fn file_names(directory: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(directory)
            .expect("read data directory")
            .map(|entry| {
                entry
                    .expect("directory entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_missing_file_yields_defaults_without_writing() {
        let (_fixture, directory) = data_dir("settings-missing");

        let settings = load(&directory);

        assert_eq!(settings, Settings::default());
        assert!(
            settings.permanent_delete_regenerable,
            "a fresh install keeps the product default on"
        );
        assert!(!directory.join(SETTINGS_FILE).exists());
    }

    #[test]
    fn save_round_trips_the_documented_schema() {
        let (_fixture, directory) = data_dir("settings-round-trip");
        let settings = Settings {
            dry_run_default: true,
            log_retention_days: 90,
            ..Settings::default()
        };

        save(&directory, &settings).expect("save settings");

        let raw = fs::read_to_string(directory.join(SETTINGS_FILE)).expect("read settings");
        let json: serde_json::Value = serde_json::from_str(&raw).expect("settings are valid JSON");
        assert_eq!(json["version"], 2);
        assert_eq!(json["dry_run_default"], true);
        assert_eq!(json["permanent_delete_regenerable"], true);
        assert_eq!(json["permanent_delete_ack"], false);
        assert_eq!(json["log_retention_days"], 90);
        assert_eq!(json["language"], "en");
        assert_eq!(json["corrupt_recovered"], false);
        assert_eq!(load(&directory), settings);
    }

    #[test]
    fn a_v1_file_migrates_to_v2_without_the_corrupt_flag() {
        let (_fixture, directory) = data_dir("settings-migrate-v1");
        fs::create_dir_all(&directory).expect("create data directory");
        let raw = r#"{"version":1,"dry_run_default":true,"log_retention_days":90,"language":"en","corrupt_recovered":false}"#;
        let path = directory.join(SETTINGS_FILE);
        fs::write(&path, raw).expect("write v1 settings");

        let migrated = load(&directory);

        assert_eq!(
            migrated,
            Settings {
                version: 2,
                dry_run_default: true,
                permanent_delete_regenerable: true,
                permanent_delete_ack: false,
                log_retention_days: 90,
                language: "en".to_string(),
                corrupt_recovered: false,
            },
            "a v1 file keeps its values and gains the v2 defaults"
        );
        assert!(
            !migrated.corrupt_recovered,
            "a supported older file is not corruption"
        );
        assert_eq!(
            fs::read_to_string(&path).expect("read the migrated source"),
            raw,
            "loading alone must not rewrite the file"
        );

        save(&directory, &migrated).expect("save the migrated settings");

        let rewritten: Settings =
            serde_json::from_str(&fs::read_to_string(&path).expect("read the saved v2 file"))
                .expect("the saved file is valid JSON");
        assert_eq!(rewritten, migrated);
        assert_eq!(rewritten.version, 2, "the next save writes version 2");
    }

    /// Defaults written when a file existed but was corrupt or invalid.
    fn recovered_defaults() -> Settings {
        Settings {
            corrupt_recovered: true,
            permanent_delete_regenerable: false,
            ..Settings::default()
        }
    }

    /// Defaults for a file that exists but cannot be trusted.
    fn untrusted_defaults() -> Settings {
        Settings {
            permanent_delete_regenerable: false,
            ..Settings::default()
        }
    }

    #[test]
    fn a_v1_file_that_is_invalid_is_still_recovered_as_corrupt() {
        let (_fixture, directory) = data_dir("settings-migrate-invalid");
        fs::create_dir_all(&directory).expect("create data directory");
        fs::write(
            directory.join(SETTINGS_FILE),
            r#"{"version":1,"dry_run_default":true,"log_retention_days":0,"language":"en"}"#,
        )
        .expect("write invalid v1 settings");

        let settings = load(&directory);

        assert!(settings.corrupt_recovered);
        assert_eq!(settings, recovered_defaults());
        assert!(
            !settings.permanent_delete_regenerable,
            "an invalid file must not enable permanent deletion"
        );
    }

    #[test]
    fn an_unknown_older_version_is_still_corrupt() {
        let (_fixture, directory) = data_dir("settings-old-unknown");
        fs::create_dir_all(&directory).expect("create data directory");
        fs::write(
            directory.join(SETTINGS_FILE),
            r#"{"version":0,"dry_run_default":true,"log_retention_days":30,"language":"en"}"#,
        )
        .expect("write unknown-version settings");

        let settings = load(&directory);

        assert!(settings.corrupt_recovered);
        assert!(!settings.dry_run_default, "defaults replace the file");
    }

    #[test]
    fn peek_never_writes_even_for_a_corrupt_file() {
        let (_fixture, directory) = data_dir("settings-peek");
        fs::create_dir_all(&directory).expect("create data directory");
        let path = directory.join(SETTINGS_FILE);

        // A missing file stays missing.
        assert_eq!(peek(&directory), Settings::default());
        assert!(!path.exists(), "peek must not create the file");

        // A corrupt file is read as untrusted defaults and left byte-for-byte
        // alone.
        fs::write(&path, b"{not json").expect("write corrupt settings");
        assert_eq!(peek(&directory), untrusted_defaults());
        assert_eq!(
            fs::read(&path).expect("read the corrupt file"),
            b"{not json"
        );

        // A valid file is read as it is, without the corrupt flag.
        save(&directory, &Settings::default()).expect("save settings");
        assert_eq!(peek(&directory), Settings::default());
    }

    #[test]
    fn an_atomic_save_leaves_only_the_settings_file() {
        let (_fixture, directory) = data_dir("settings-atomic");

        save(&directory, &Settings::default()).expect("first save");
        save(&directory, &Settings::default()).expect("second save");

        assert_eq!(file_names(&directory), vec![SETTINGS_FILE.to_string()]);
    }

    #[test]
    fn corrupt_files_are_recovered_once_and_clear_on_the_next_save() {
        let (_fixture, directory) = data_dir("settings-corrupt");
        fs::create_dir_all(&directory).expect("create data directory");
        fs::write(directory.join(SETTINGS_FILE), b"{not json").expect("write corrupt file");

        let recovered = load(&directory);
        assert_eq!(recovered, recovered_defaults());

        let rewritten: Settings = serde_json::from_str(
            &fs::read_to_string(directory.join(SETTINGS_FILE)).expect("read rewritten settings"),
        )
        .expect("rewritten settings are valid JSON");
        assert_eq!(rewritten, recovered);

        // The flag stays set until the UI saves, so a failed save still warns.
        assert_eq!(load(&directory), recovered);

        save(&directory, &Settings::default()).expect("clear the flag");
        assert_eq!(load(&directory), Settings::default());
    }

    #[test]
    fn invalid_values_fall_back_to_defaults() {
        let cases = [
            r#"{"version":1,"dry_run_default":true,"log_retention_days":0,"language":"en"}"#,
            r#"{"version":1,"dry_run_default":true,"log_retention_days":366,"language":"en"}"#,
            r#"{"version":1,"dry_run_default":true,"log_retention_days":30,"language":"ru"}"#,
        ];

        for (index, case) in cases.into_iter().enumerate() {
            let (_fixture, directory) = data_dir(&format!("settings-invalid-{index}"));
            fs::create_dir_all(&directory).expect("create data directory");
            fs::write(directory.join(SETTINGS_FILE), case).expect("write invalid settings");

            assert_eq!(
                load(&directory),
                recovered_defaults(),
                "case {index} should reset to defaults"
            );
        }
    }

    #[test]
    fn a_parse_error_is_recovered_and_an_unreadable_entry_is_not() {
        let (_fixture, directory) = data_dir("settings-parse-error");
        fs::create_dir_all(&directory).expect("create data directory");
        fs::write(directory.join(SETTINGS_FILE), b"{not json").expect("write corrupt file");
        assert!(load(&directory).corrupt_recovered);

        // A directory in place of the file makes the read fail with a
        // non-`NotFound` error. Defaults stay in memory and nothing is
        // overwritten or removed.
        let (_fixture, unreadable) = data_dir("settings-read-error");
        let entry = unreadable.join(SETTINGS_FILE);
        fs::create_dir_all(&entry).expect("create a directory where settings.json should be");

        let settings = load(&unreadable);

        assert_eq!(settings, untrusted_defaults());
        assert!(
            entry.is_dir(),
            "an unreadable settings entry must be left in place"
        );
    }

    #[test]
    fn a_future_version_is_read_as_defaults_without_a_rewrite() {
        let (_fixture, directory) = data_dir("settings-future");
        fs::create_dir_all(&directory).expect("create data directory");
        let raw = r#"{"version":3,"dry_run_default":true,"log_retention_days":7,"language":"en"}"#;
        fs::write(directory.join(SETTINGS_FILE), raw).expect("write future settings");

        let settings = load(&directory);

        assert_eq!(settings, untrusted_defaults());
        assert!(
            !settings.permanent_delete_regenerable,
            "a newer schema must not enable permanent deletion"
        );
        assert_eq!(
            fs::read_to_string(directory.join(SETTINGS_FILE)).expect("read future settings"),
            raw,
            "a newer schema must not be rewritten with this build's defaults"
        );
    }

    #[test]
    fn saving_never_downgrades_a_newer_file() {
        let (_fixture, directory) = data_dir("settings-save-future");
        fs::create_dir_all(&directory).expect("create data directory");
        let raw =
            r#"{"version":3,"dry_run_default":false,"log_retention_days":30,"language":"en"}"#;
        fs::write(directory.join(SETTINGS_FILE), raw).expect("write future settings");

        let error =
            save(&directory, &Settings::default()).expect_err("a newer file must not be replaced");

        assert!(error.to_string().contains("newer"), "{error}");
        assert_eq!(
            fs::read_to_string(directory.join(SETTINGS_FILE)).expect("read future settings"),
            raw,
            "the newer file must be untouched"
        );
        assert_eq!(file_names(&directory), vec![SETTINGS_FILE.to_string()]);
    }

    #[test]
    fn a_taken_temporary_name_is_skipped() {
        let (_fixture, directory) = data_dir("settings-temp-retry");
        fs::create_dir_all(&directory).expect("create data directory");
        let taken = directory.join("settings.json.tmp-taken");
        let free = directory.join("settings.json.tmp-free");
        fs::write(&taken, b"taken").expect("write the taken name");

        let mut names = [taken.clone(), free.clone()].into_iter();
        let (temporary, _file) = create_new_temporary(|| names.next().expect("a candidate"))
            .expect("the second name is free");

        assert_eq!(temporary, free);
        assert_eq!(
            fs::read_to_string(&taken).expect("the taken file is intact"),
            "taken",
            "a pre-created name must not be truncated"
        );
    }

    #[test]
    fn temporary_names_are_unique() {
        let directory = Path::new("Void");

        let first = temporary_path(directory);
        let second = temporary_path(directory);

        assert_ne!(first, second);
        for name in [&first, &second] {
            let name = name.file_name().unwrap().to_string_lossy();
            assert!(
                name.starts_with(&format!("settings.json.tmp-{}-", std::process::id())),
                "{name}"
            );
        }
    }

    #[test]
    fn invalid_settings_are_never_written() {
        let (_fixture, directory) = data_dir("settings-refused");
        let settings = Settings {
            log_retention_days: 0,
            ..Settings::default()
        };

        assert!(save(&directory, &settings).is_err());
        assert!(!directory.join(SETTINGS_FILE).exists());
    }
}
