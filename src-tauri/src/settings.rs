//! Persistent user settings in `%LOCALAPPDATA%\Void\settings.json`.
//!
//! The schema is versioned so a future release can migrate it. A missing or
//! unreadable file yields defaults without writing anything. A file that is
//! read but fails to parse or validate is replaced with defaults marked
//! `corrupt_recovered`, which lets the UI tell the user once; the next save
//! clears the flag.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

/// Current schema version. Older or unknown versions are treated as corrupt.
pub(crate) const SCHEMA_VERSION: u32 = 1;

const MIN_RETENTION_DAYS: u32 = 1;
const MAX_RETENTION_DAYS: u32 = 365;
const LANGUAGE: &str = "en";
const SETTINGS_FILE: &str = "settings.json";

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
    pub log_retention_days: u32,
    pub language: String,
    pub corrupt_recovered: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: SCHEMA_VERSION,
            dry_run_default: false,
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
}

/// Load the settings from `data_dir`, falling back to defaults.
///
/// Only a successful read that fails to parse or validate recovers the file:
/// defaults carrying `corrupt_recovered: true` replace it on disk. A read
/// error, a missing file and a file from a newer schema version all use
/// defaults in memory and leave the file untouched.
pub(crate) fn load(data_dir: &Path) -> Settings {
    let path = data_dir.join(SETTINGS_FILE);
    // A missing file, a sharing violation or a permission error is not
    // corruption: never overwrite a file that could not be read.
    let Ok(raw) = fs::read(&path) else {
        return Settings::default();
    };

    let Ok(settings) = serde_json::from_slice::<Settings>(&raw) else {
        return recover(data_dir);
    };

    if settings.version > SCHEMA_VERSION {
        // A newer schema is not corrupt. The release that introduces it owns
        // the migration, so nothing is rewritten with v1 defaults here.
        return Settings::default();
    }

    if settings.is_valid() {
        settings
    } else {
        recover(data_dir)
    }
}

fn recover(data_dir: &Path) -> Settings {
    let settings = Settings {
        corrupt_recovered: true,
        ..Settings::default()
    };
    let _ = save(data_dir, &settings);
    settings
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
/// build must not replace it with v1 defaults, so the save is refused and the
/// file is left untouched.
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
        assert_eq!(json["version"], 1);
        assert_eq!(json["dry_run_default"], true);
        assert_eq!(json["log_retention_days"], 90);
        assert_eq!(json["language"], "en");
        assert_eq!(json["corrupt_recovered"], false);
        assert_eq!(load(&directory), settings);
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
        assert_eq!(
            recovered,
            Settings {
                corrupt_recovered: true,
                ..Settings::default()
            }
        );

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
                Settings {
                    corrupt_recovered: true,
                    ..Settings::default()
                },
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

        assert_eq!(settings, Settings::default());
        assert!(
            entry.is_dir(),
            "an unreadable settings entry must be left in place"
        );
    }

    #[test]
    fn a_future_version_is_read_as_defaults_without_a_rewrite() {
        let (_fixture, directory) = data_dir("settings-future");
        fs::create_dir_all(&directory).expect("create data directory");
        let raw = r#"{"version":2,"dry_run_default":true,"log_retention_days":7,"language":"en"}"#;
        fs::write(directory.join(SETTINGS_FILE), raw).expect("write future settings");

        let settings = load(&directory);

        assert_eq!(settings, Settings::default());
        assert_eq!(
            fs::read_to_string(directory.join(SETTINGS_FILE)).expect("read future settings"),
            raw,
            "a newer schema must not be rewritten with v1 defaults"
        );
    }

    #[test]
    fn saving_never_downgrades_a_newer_file() {
        let (_fixture, directory) = data_dir("settings-save-future");
        fs::create_dir_all(&directory).expect("create data directory");
        let raw =
            r#"{"version":2,"dry_run_default":false,"log_retention_days":30,"language":"en"}"#;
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
