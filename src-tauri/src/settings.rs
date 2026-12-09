//! Persistent user settings in `%LOCALAPPDATA%\Void\settings.json`.
//!
//! The schema is versioned so a future release can migrate it. A missing file
//! yields defaults without writing anything. A corrupt or invalid file is
//! replaced with defaults marked `corrupt_recovered`, which lets the UI tell
//! the user once and clear the flag with the next save.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};

/// Current schema version. Older or unknown versions are treated as corrupt.
pub(crate) const SCHEMA_VERSION: u32 = 1;

const MIN_RETENTION_DAYS: u32 = 1;
const MAX_RETENTION_DAYS: u32 = 365;
const LANGUAGE: &str = "en";
const SETTINGS_FILE: &str = "settings.json";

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
/// A missing file is not written back. A corrupt or invalid file is replaced
/// with defaults carrying `corrupt_recovered: true`; if that rewrite fails the
/// app still runs on the in-memory defaults.
pub(crate) fn load(data_dir: &Path) -> Settings {
    let path = data_dir.join(SETTINGS_FILE);
    let raw = match fs::read(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Settings::default(),
        Err(_) => return recover(data_dir),
    };

    match serde_json::from_slice::<Settings>(&raw) {
        Ok(settings) if settings.is_valid() => settings,
        _ => recover(data_dir),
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
/// The JSON is written to a temporary file in the same directory, flushed,
/// then renamed over the target. A failed save removes its temporary file.
pub(crate) fn save(data_dir: &Path, settings: &Settings) -> io::Result<()> {
    if !settings.is_valid() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "settings failed validation",
        ));
    }

    fs::create_dir_all(data_dir)?;
    let path = data_dir.join(SETTINGS_FILE);
    let temporary = data_dir.join(format!("{SETTINGS_FILE}.tmp-{}", std::process::id()));

    let result = write_and_rename(&temporary, &path, settings);
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn write_and_rename(temporary: &Path, path: &Path, settings: &Settings) -> io::Result<()> {
    let json = serde_json::to_string_pretty(settings).map_err(io::Error::other)?;
    let mut file = File::create(temporary)?;
    file.write_all(json.as_bytes())?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    drop(file);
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
            r#"{"version":2,"dry_run_default":true,"log_retention_days":30,"language":"en"}"#,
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
