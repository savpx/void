//! Append-only clean logs.
//!
//! One file per real clean in `%LOCALAPPDATA%\Void\logs`, one line per
//! attempted path. Dry runs never create a log. Retention keeps clean logs
//! whose UTC filename date is not older than the configured number of days;
//! the caller recycles older logs so the cleaner itself never permanently
//! deletes anything.

use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, ErrorKind, Write};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::scanner::fsops::FILE_ATTRIBUTE_REPARSE_POINT;

/// Hard caps for one log file. Reaching either writes a truncation note.
const MAX_LOG_BYTES: usize = 50 * 1024 * 1024;
const MAX_LOG_LINES: usize = 1_000_000;

const LOG_PREFIX: &str = "clean-";
const LOG_SUFFIX: &str = ".log";
const SCAN_LOG: &str = "scan.log";

/// Outcome written for one attempted path.
pub(crate) enum AttemptResult<'a> {
    Moved,
    /// The shell deleted the file permanently instead of recycling it.
    Permanent(&'a str),
    Failed(&'a str),
}

/// Sink used by the cleaner. Tests substitute an in-memory implementation.
pub(crate) trait LogSink {
    fn record(&mut self, category_id: &str, path: &Path, result: AttemptResult<'_>);
    /// Free-form note: planned totals, missing optional roots, the permanent
    /// Recycle Bin action and interrupted categories.
    fn note(&mut self, category_id: &str, message: &str);
    /// Flush buffered lines. Called after every batch.
    fn flush(&mut self);
}

/// Real log file.
pub(crate) struct CleanLog {
    path: PathBuf,
    writer: BufWriter<File>,
    timestamp: String,
    lines: usize,
    bytes: usize,
    truncated: bool,
    max_bytes: usize,
    max_lines: usize,
}

impl CleanLog {
    /// Create the log directory if needed and open a new log file.
    pub(crate) fn create(directory: &Path, now: SystemTime) -> io::Result<Self> {
        Self::create_with_limits(directory, now, MAX_LOG_BYTES, MAX_LOG_LINES)
    }

    fn create_with_limits(
        directory: &Path,
        now: SystemTime,
        max_bytes: usize,
        max_lines: usize,
    ) -> io::Result<Self> {
        std::fs::create_dir_all(directory)?;
        let metadata = std::fs::symlink_metadata(directory)?;
        if !metadata.is_dir() {
            return Err(io::Error::other(format!(
                "{}: the clean log path is not a directory",
                directory.display()
            )));
        }
        if is_reparse_attributes(metadata.file_attributes()) {
            return Err(io::Error::other(format!(
                "{}: the clean log directory is a reparse point",
                directory.display()
            )));
        }

        let (date, time, timestamp) = utc_parts(now);
        let stem = format!("{LOG_PREFIX}{date}-{time}");
        let mut path = directory.join(format!("{stem}{LOG_SUFFIX}"));
        let mut attempt = 0u32;

        let file = loop {
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => break file,
                Err(error) if error.kind() == ErrorKind::AlreadyExists && attempt < 99 => {
                    attempt += 1;
                    path = directory.join(format!("{stem}-{attempt}{LOG_SUFFIX}"));
                }
                Err(error) => return Err(error),
            }
        };

        Ok(Self {
            path,
            writer: BufWriter::new(file),
            timestamp,
            lines: 0,
            bytes: 0,
            truncated: false,
            max_bytes,
            max_lines,
        })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }

    fn write_line(&mut self, line: &str) {
        if self.truncated {
            return;
        }

        let line_bytes = line.len() + 1;
        if self.lines >= self.max_lines || self.bytes.saturating_add(line_bytes) > self.max_bytes {
            let note = format!(
                "{} [log] note log truncated: line or size limit reached\n",
                self.timestamp
            );
            let _ = self.writer.write_all(note.as_bytes());
            self.truncated = true;
            return;
        }

        let _ = self.writer.write_all(line.as_bytes());
        let _ = self.writer.write_all(b"\n");
        self.lines += 1;
        self.bytes = self.bytes.saturating_add(line_bytes);
    }
}

impl LogSink for CleanLog {
    fn record(&mut self, category_id: &str, path: &Path, result: AttemptResult<'_>) {
        let (status, error) = match result {
            AttemptResult::Moved => ("OK", None),
            AttemptResult::Permanent(message) => ("PERM", Some(message)),
            AttemptResult::Failed(error) => ("FAIL", Some(error)),
        };

        let mut line = format!(
            "{} [{category_id}] {status} {}",
            self.timestamp,
            path.display().to_string().replace(['\r', '\n'], " ")
        );
        if let Some(error) = error {
            line.push(' ');
            line.push_str(&error.replace(['\r', '\n'], " "));
        }
        self.write_line(&line);
    }

    fn note(&mut self, category_id: &str, message: &str) {
        let message = message.replace(['\r', '\n'], " ");
        let line = format!("{} [{category_id}] NOTE {message}", self.timestamp);
        self.write_line(&line);
    }

    fn flush(&mut self) {
        let _ = self.writer.flush();
    }
}

/// Append one NOTE to the scan diagnostic log. Scan notes are separate from
/// clean logs and are not part of clean-log retention.
pub(crate) fn note_scan(directory: &Path, message: &str) -> io::Result<()> {
    std::fs::create_dir_all(directory)?;
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(directory.join(SCAN_LOG))?;

    let timestamp = utc_parts(SystemTime::now()).2;
    writeln!(
        file,
        "{timestamp} [scan] NOTE {}",
        message.replace(['\r', '\n'], " ")
    )
}

/// Attributes-only helper so the reparse rejection can be tested without
/// creating a real reparse point.
fn is_reparse_attributes(attributes: u32) -> bool {
    attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

/// Clean logs whose UTC filename date is older than `retention_days`,
/// ordered oldest first. `scan.log`, unrelated files and reparse points are
/// never returned.
pub(crate) fn stale_logs(directory: &Path, retention_days: u32) -> io::Result<Vec<PathBuf>> {
    stale_logs_at(directory, retention_days, SystemTime::now())
}

fn stale_logs_at(
    directory: &Path,
    retention_days: u32,
    now: SystemTime,
) -> io::Result<Vec<PathBuf>> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };

    let seconds = now
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let today = i64::try_from(seconds / 86_400).unwrap_or(0);
    let retention_days = i64::from(retention_days);

    let mut logs: Vec<(i64, PathBuf)> = Vec::new();
    for entry in entries {
        let entry = entry?;
        // `metadata` does not follow reparse points, so its attributes expose
        // a symlink, a junction or a cloud placeholder. One entry that cannot
        // be read must not abort retention of the others.
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(day) = stale_day(&name, metadata.is_file(), metadata.file_attributes()) else {
            continue;
        };
        if today - day > retention_days {
            logs.push((day, entry.path()));
        }
    }

    logs.sort_by(|(left_day, left_path), (right_day, right_path)| {
        left_day
            .cmp(right_day)
            .then_with(|| left_path.cmp(right_path))
    });
    Ok(logs.into_iter().map(|(_, path)| path).collect())
}

/// Days since the Unix epoch encoded by a clean-log name that retention may
/// recycle. Anything that is not a regular file, and every reparse point
/// (symlink, junction or cloud placeholder), returns `None` even when the name
/// looks like an old log.
fn stale_day(name: &str, is_file: bool, attributes: u32) -> Option<i64> {
    if !is_file || is_reparse_attributes(attributes) || !is_clean_log(name) {
        return None;
    }
    log_day(name)
}

/// Days since the Unix epoch encoded by the leading `YYYYMMDD` of a clean log
/// name. Returns `None` for a date that is not a real calendar day.
fn log_day(name: &str) -> Option<i64> {
    let stem = name
        .strip_prefix(LOG_PREFIX)
        .and_then(|name| name.strip_suffix(LOG_SUFFIX))?;
    let date = stem.get(..8)?;
    let year: i64 = date.get(..4)?.parse().ok()?;
    let month: u32 = date.get(4..6)?.parse().ok()?;
    let day: u32 = date.get(6..8)?.parse().ok()?;

    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let days = days_from_civil(year, month, day);
    // Reject nonsense such as 20260231 by converting back.
    (civil_from_days(days) == (year, u64::from(month), u64::from(day))).then_some(days)
}

/// Inverse of [`civil_from_days`] for the same non-negative day range.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_prime = (i64::from(month) + 9) % 12;
    let day_of_year = (153 * month_prime + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn is_clean_log(name: &str) -> bool {
    let Some(stem) = name
        .strip_prefix(LOG_PREFIX)
        .and_then(|name| name.strip_suffix(LOG_SUFFIX))
    else {
        return false;
    };

    let bytes = stem.as_bytes();
    if bytes.len() < 15 {
        return false;
    }

    let digits = |slice: &[u8]| slice.iter().all(u8::is_ascii_digit);
    if !digits(&bytes[..8]) || bytes[8] != b'-' || !digits(&bytes[9..15]) {
        return false;
    }

    bytes.len() == 15 || (bytes[15] == b'-' && bytes.len() > 16 && digits(&bytes[16..]))
}

/// UTC date, time and ISO timestamp without pulling in a date crate.
fn utc_parts(now: SystemTime) -> (String, String, String) {
    let seconds = now
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);

    let days = i64::try_from(seconds / 86_400).unwrap_or(0);
    let remainder = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    let hour = remainder / 3_600;
    let minute = (remainder % 3_600) / 60;
    let second = remainder % 60;

    (
        format!("{year:04}{month:02}{day:02}"),
        format!("{hour:02}{minute:02}{second:02}"),
        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z"),
    )
}

/// Howard Hinnant's days-to-civil conversion, valid for non-negative days.
fn civil_from_days(days: i64) -> (i64, u64, u64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    };

    (
        if month <= 2 { year + 1 } else { year },
        u64::try_from(month).unwrap_or(0),
        u64::try_from(day).unwrap_or(0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleaner::test_support::TempFixture;
    use std::time::Duration;

    #[test]
    fn timestamps_are_utc_and_stable_for_a_known_instant() {
        let (date, time, stamp) = utc_parts(UNIX_EPOCH);
        assert_eq!(date, "19700101");
        assert_eq!(time, "000000");
        assert_eq!(stamp, "1970-01-01T00:00:00Z");

        let (date, time, stamp) = utc_parts(UNIX_EPOCH + Duration::from_secs(1_767_225_600));
        assert_eq!(date, "20260101");
        assert_eq!(time, "000000");
        assert_eq!(stamp, "2026-01-01T00:00:00Z");
    }

    #[test]
    fn reparse_log_directories_are_rejected() {
        assert!(!is_reparse_attributes(0));
        assert!(!is_reparse_attributes(0x0000_0010));
        assert!(is_reparse_attributes(FILE_ATTRIBUTE_REPARSE_POINT));
        assert!(is_reparse_attributes(
            FILE_ATTRIBUTE_REPARSE_POINT | 0x0000_0010
        ));
    }

    #[test]
    fn retention_skips_reparse_point_entries() {
        // A symlink or a cloud placeholder can carry an old clean-log name.
        // Its attributes, not `is_symlink()`, decide that it is not ours.
        let name = "clean-20200101-120000.log";
        assert!(stale_day(name, true, 0).is_some());
        assert_eq!(stale_day(name, true, FILE_ATTRIBUTE_REPARSE_POINT), None);
        assert_eq!(
            stale_day(name, true, FILE_ATTRIBUTE_REPARSE_POINT | 0x0000_0020),
            None
        );
        assert_eq!(stale_day(name, false, 0), None);
    }

    #[test]
    fn real_log_writes_one_line_per_attempt() {
        let fixture = TempFixture::new("log-lines");
        let mut log = CleanLog::create(fixture.path(), UNIX_EPOCH).expect("create log");
        let path = log.path().to_path_buf();

        log.record(
            "user_temp",
            Path::new(r"C:\Temp\ok.tmp"),
            AttemptResult::Moved,
        );
        log.record(
            "user_temp",
            Path::new(r"C:\Temp\locked.tmp"),
            AttemptResult::Failed("access denied\nsecond line"),
        );
        log.record(
            "user_temp",
            Path::new(r"C:\Temp\nuked.tmp"),
            AttemptResult::Permanent("the shell permanently deleted it"),
        );
        log.flush().expect("flush log");

        let content = std::fs::read_to_string(path).expect("read log");
        let lines: Vec<&str> = content.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(
            lines[0].contains("[user_temp] OK C:\\Temp\\ok.tmp"),
            "{}",
            lines[0]
        );
        assert!(
            lines[1].contains("[user_temp] FAIL C:\\Temp\\locked.tmp access denied second line")
        );
        assert!(lines[2].contains("[user_temp] PERM C:\\Temp\\nuked.tmp"));
    }

    #[test]
    fn notes_are_written_and_the_log_caps_itself() {
        let fixture = TempFixture::new("log-cap");
        let mut log =
            CleanLog::create_with_limits(fixture.path(), UNIX_EPOCH, 200, 2).expect("create log");
        let path = log.path().to_path_buf();

        log.note(
            "recycle_bin",
            "permanently emptied the Recycle Bin: 3 items",
        );
        log.record(
            "user_temp",
            Path::new(r"C:\Temp\one.tmp"),
            AttemptResult::Moved,
        );
        log.record(
            "user_temp",
            Path::new(r"C:\Temp\two.tmp"),
            AttemptResult::Moved,
        );
        log.record(
            "user_temp",
            Path::new(r"C:\Temp\three.tmp"),
            AttemptResult::Moved,
        );
        log.flush().expect("flush log");

        let content = std::fs::read_to_string(path).expect("read log");
        assert!(content.contains("NOTE permanently emptied the Recycle Bin"));
        assert_eq!(
            content
                .lines()
                .filter(|line| line.contains("log truncated"))
                .count(),
            1
        );
        assert!(!content.contains("three.tmp"));
    }

    #[test]
    fn scan_notes_are_appended_as_one_line_each() {
        let fixture = TempFixture::new("scan-note");
        note_scan(fixture.path(), "Recycle Bin probe exceeded 5 s").expect("write first scan note");
        note_scan(fixture.path(), "second\nnote").expect("write second scan note");

        let content =
            std::fs::read_to_string(fixture.path().join("scan.log")).expect("read scan log");
        let lines: Vec<&str> = content.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("[scan] NOTE Recycle Bin probe exceeded 5 s"));
        assert!(lines[1].contains("[scan] NOTE second note"));
    }

    #[test]
    fn path_newlines_are_sanitized_to_one_line() {
        let fixture = TempFixture::new("log-path-injection");
        let mut log = CleanLog::create(fixture.path(), UNIX_EPOCH).expect("create log");
        let path = log.path().to_path_buf();

        log.record(
            "user_temp",
            Path::new("C:\\Temp\\evil\r\nC:\\Temp\\victim.tmp"),
            AttemptResult::Moved,
        );
        log.flush().expect("flush log");

        let content = std::fs::read_to_string(path).expect("read log");
        assert_eq!(content.lines().count(), 1);
        assert!(content.contains("evil  C:\\Temp\\victim.tmp"));
    }

    #[test]
    fn days_from_civil_round_trips_known_dates() {
        for (date, days) in [
            ("19700101", 0),
            ("20260101", 20_454),
            ("20260201", 20_485),
            ("20240229", 19_782),
        ] {
            let year: i64 = date[..4].parse().expect("year");
            let month: u32 = date[4..6].parse().expect("month");
            let day: u32 = date[6..8].parse().expect("day");
            assert_eq!(days_from_civil(year, month, day), days, "{date}");
            assert_eq!(
                civil_from_days(days),
                (year, u64::from(month), u64::from(day)),
                "{date}"
            );
        }
    }

    #[test]
    fn retention_deletes_only_clean_logs_older_than_the_configured_days() {
        let fixture = TempFixture::new("log-retention");
        let directory = fixture.path();
        for name in [
            "clean-20251201-120000.log",
            "clean-20260101-000000.log",
            "clean-20260101-000000-1.log",
            "clean-20260102-000000.log",
            "clean-20260131-235959.log",
        ] {
            std::fs::write(directory.join(name), b"x").expect("write log fixture");
        }
        std::fs::write(directory.join("notes.txt"), b"x").expect("write unrelated file");
        std::fs::write(directory.join("scan.log"), b"x").expect("write scan log");

        // 2026-02-01T00:00:00Z, so 30 days covers 2026-01-02 and newer.
        let now = UNIX_EPOCH + Duration::from_secs(1_769_904_000);
        let stale = stale_logs_at(directory, 30, now).expect("list stale logs");
        let names: Vec<String> = stale
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();

        assert_eq!(
            names,
            vec![
                "clean-20251201-120000.log".to_string(),
                "clean-20260101-000000-1.log".to_string(),
                "clean-20260101-000000.log".to_string(),
            ]
        );
    }

    #[test]
    fn retention_keeps_recent_and_unrelated_files() {
        let fixture = TempFixture::new("log-retention-keeps");
        let directory = fixture.path();
        std::fs::write(directory.join("clean-20260131-235959.log"), b"x").expect("recent log");
        std::fs::write(directory.join("clean-20260102-000000.log"), b"x").expect("boundary log");
        std::fs::write(directory.join("notes.txt"), b"x").expect("unrelated file");
        std::fs::write(directory.join("scan.log"), b"x").expect("scan log");
        std::fs::write(directory.join("clean-not-a-date.log"), b"x").expect("malformed name");

        let now = UNIX_EPOCH + Duration::from_secs(1_769_904_000);
        let stale = stale_logs_at(directory, 30, now).expect("list stale logs");

        assert!(stale.is_empty(), "{stale:?}");
    }

    #[test]
    fn retention_leaves_a_clean_log_with_an_impossible_date_alone() {
        let fixture = TempFixture::new("log-retention-impossible-date");
        let directory = fixture.path();
        let path = directory.join("clean-20260231-120000.log");
        std::fs::write(&path, b"x").expect("write impossible-date log");

        // 2026-06-01: a naive parser would treat 2026-02-31 as March and
        // recycle this file, so this proves the date is validated.
        let now = UNIX_EPOCH + Duration::from_secs(1_780_272_000);
        let stale = stale_logs_at(directory, 30, now).expect("list stale logs");

        assert!(stale.is_empty(), "{stale:?}");
        assert!(path.exists(), "the malformed log must be left in place");
    }
}
