//! Append-only clean logs.
//!
//! One file per real clean in `%LOCALAPPDATA%\Void\logs`, one line per
//! attempted path. Dry runs never create a log. Retention keeps the newest
//! ten files by name; the caller recycles older logs so the cleaner itself
//! never permanently deletes anything.

use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, ErrorKind, Write};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::scanner::fsops::FILE_ATTRIBUTE_REPARSE_POINT;

/// How many clean logs stay on disk.
pub(crate) const KEEP_LOGS: usize = 10;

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

/// Clean logs older than the newest `keep`, ordered oldest first. The caller
/// creates the new log first so it is included in the count.
pub(crate) fn stale_logs(directory: &Path, keep: usize) -> io::Result<Vec<PathBuf>> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };

    let mut logs: Vec<(String, PathBuf)> = Vec::new();
    for entry in entries {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if !file_type.is_file() || file_type.is_symlink() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_clean_log(&name) {
            logs.push((name, entry.path()));
        }
    }

    logs.sort_by_key(|left| log_sort_key(&left.0));
    if logs.len() <= keep {
        return Ok(Vec::new());
    }

    let stale = logs.len() - keep;
    Ok(logs.into_iter().take(stale).map(|(_, path)| path).collect())
}

/// Sort by base timestamp first, then by the collision suffix number, so a
/// `-1` log of the same second still counts as newer than the base file.
fn log_sort_key(name: &str) -> (String, u32) {
    let stem = name
        .strip_prefix(LOG_PREFIX)
        .and_then(|name| name.strip_suffix(LOG_SUFFIX))
        .unwrap_or(name);

    if stem.len() > 15 && stem.as_bytes()[15] == b'-' {
        (stem[..15].to_string(), stem[16..].parse().unwrap_or(0))
    } else {
        (stem.to_string(), 0)
    }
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
    fn retention_keeps_the_newest_ten_clean_logs() {
        let fixture = TempFixture::new("log-retention");
        let directory = fixture.path();
        for index in 0..12 {
            let name = format!("clean-20260101-{:06}.log", index);
            std::fs::write(directory.join(name), b"x").expect("write log fixture");
        }
        std::fs::write(directory.join("notes.txt"), b"x").expect("write unrelated file");

        let stale = stale_logs(directory, KEEP_LOGS).expect("list stale logs");
        let names: Vec<String> = stale
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();

        assert_eq!(
            names,
            vec![
                "clean-20260101-000000.log".to_string(),
                "clean-20260101-000001.log".to_string()
            ]
        );
    }
}
