//! Session records: one directory per run under `.git-paw/logs/`.
//!
//! A record's name is derived from the saved session alone —
//! `<session-name>-<YYYYMMDDTHHMMSSZ>`, the session's `created_at` in UTC —
//! so every writer (launch, `add`, recovery, the broker host, `remove`,
//! `purge`) finds the same record without storing its path, and a fresh
//! launch, which gets a new `created_at`, starts a new one. Directories
//! named any other way were written by earlier releases, one per session
//! name for every run, and are listed as legacy records.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use chrono::{DateTime, NaiveDateTime, Utc};

use crate::domain::SessionName;
use crate::error::PawError;

/// The `strftime` form of a record's start time.
const STARTED_FORMAT: &str = "%Y%m%dT%H%M%SZ";
/// Length of a formatted start time (`YYYYMMDDTHHMMSSZ`).
const STARTED_LEN: usize = 16;

/// One session record found under `.git-paw/logs/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordInfo {
    /// The record's directory name.
    pub name: String,
    /// The session the record belongs to.
    pub session_name: String,
    /// When the run started: parsed from the name, or the directory's
    /// modification time for a legacy record.
    pub started_at: SystemTime,
    /// Whether the directory predates per-run records.
    pub legacy: bool,
}

/// The record directory name for a session started at `created_at`:
/// `<session_name>-<YYYYMMDDTHHMMSSZ>` in UTC, to the second.
#[must_use]
pub fn record_dir_name(session_name: &SessionName, created_at: SystemTime) -> String {
    let started: DateTime<Utc> = created_at.into();
    format!(
        "{}-{}",
        session_name.as_str(),
        started.format(STARTED_FORMAT)
    )
}

/// Splits a per-run record name into its session name and start time, or
/// `None` for any other name (a legacy record).
#[must_use]
pub fn parse_record_name(name: &str) -> Option<(String, SystemTime)> {
    let split = name.len().checked_sub(STARTED_LEN + 1)?;
    let (session, started) = (name.get(..split)?, name.get(split + 1..)?);
    if session.is_empty() || name.as_bytes()[split] != b'-' {
        return None;
    }
    let naive = NaiveDateTime::parse_from_str(started, STARTED_FORMAT).ok()?;
    Some((session.to_owned(), naive.and_utc().into()))
}

/// The record directory for a session started at `created_at`.
#[must_use]
pub fn record_dir(repo_root: &Path, session_name: &SessionName, created_at: SystemTime) -> PathBuf {
    super::logs_dir(repo_root).join(record_dir_name(session_name, created_at))
}

/// Lists the session records under `.git-paw/logs/`, newest first.
///
/// Only real directories are records; symbolic links and files are skipped.
/// A missing logs directory is an empty list, not an error.
///
/// # Errors
/// Returns [`PawError::SessionError`] when the logs directory exists but
/// cannot be read.
pub fn list_records(repo_root: &Path) -> Result<Vec<RecordInfo>, PawError> {
    let logs = super::logs_dir(repo_root);
    let entries = match std::fs::read_dir(&logs) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => {
            return Err(PawError::SessionError(format!(
                "failed to read logs directory {}: {e}",
                logs.display()
            )));
        }
    };

    let mut records = Vec::new();
    for entry in entries {
        let entry = entry
            .map_err(|e| PawError::SessionError(format!("failed to read directory entry: {e}")))?;
        // `DirEntry::file_type` does not follow symbolic links.
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        records.push(match parse_record_name(&name) {
            Some((session_name, started_at)) => RecordInfo {
                name,
                session_name,
                started_at,
                legacy: false,
            },
            None => RecordInfo {
                session_name: name.clone(),
                name,
                started_at: entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(SystemTime::UNIX_EPOCH),
                legacy: true,
            },
        });
    }
    sort_newest_first(&mut records);
    Ok(records)
}

/// Newest start time first; equal times by name so the order is stable.
fn sort_newest_first(records: &mut [RecordInfo]) {
    records.sort_by(|a, b| {
        b.started_at
            .cmp(&a.started_at)
            .then_with(|| a.name.cmp(&b.name))
    });
}

/// The records to delete so that at most `keep` remain, oldest first.
///
/// Only per-run records are candidates and counted: a legacy directory may
/// hold something other than a session record (the delegate run ledger, a
/// headless hand-off's escalation log), so it is never deleted. `current`,
/// the record being launched, is always kept.
#[must_use]
pub fn select_records_to_prune(
    records: &[RecordInfo],
    keep: std::num::NonZeroU32,
    current: &str,
) -> Vec<String> {
    let mut candidates: Vec<&RecordInfo> = records.iter().filter(|r| !r.legacy).collect();
    candidates.sort_by(|a, b| {
        b.started_at
            .cmp(&a.started_at)
            .then_with(|| a.name.cmp(&b.name))
    });
    let keep = usize::try_from(keep.get()).unwrap_or(usize::MAX);
    // The current record always survives and takes one of the kept slots.
    let others = keep.saturating_sub(usize::from(candidates.iter().any(|r| r.name == current)));
    candidates
        .into_iter()
        .filter(|r| r.name != current)
        .skip(others)
        .map(|r| r.name.clone())
        .collect()
}

/// Deletes the oldest per-run records under `.git-paw/logs/` so that at most
/// `keep` remain, never `current`. Each is re-checked to be a real
/// directory before `remove_dir_all`, which does not follow symbolic links
/// inside it. Returns how many were deleted.
///
/// # Errors
/// Returns [`PawError::SessionError`] when the logs directory cannot be
/// read. A record that cannot be deleted is skipped.
pub fn prune_records(
    repo_root: &Path,
    keep: std::num::NonZeroU32,
    current: &str,
) -> Result<usize, PawError> {
    let logs = super::logs_dir(repo_root);
    let mut pruned = 0;
    for name in select_records_to_prune(&list_records(repo_root)?, keep, current) {
        let dir = logs.join(&name);
        let is_real_dir = std::fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_dir());
        if is_real_dir && std::fs::remove_dir_all(&dir).is_ok() {
            pruned += 1;
        }
    }
    Ok(pruned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tempfile::TempDir;

    /// 2026-10-18T09:15:00Z.
    fn oct18() -> SystemTime {
        "2026-10-18T09:15:00Z"
            .parse::<DateTime<Utc>>()
            .unwrap()
            .into()
    }

    #[test]
    fn record_names_round_trip() {
        for (session, name) in [
            ("paw-myproject", "paw-myproject-20261018T091500Z"),
            ("paw-my-app", "paw-my-app-20261018T091500Z"),
            ("paw-my-app-2", "paw-my-app-2-20261018T091500Z"),
        ] {
            let built = record_dir_name(&SessionName::from_recorded(session.into()), oct18());
            assert_eq!(built, name);
            assert_eq!(parse_record_name(name), Some((session.to_owned(), oct18())));
        }
    }

    #[test]
    fn record_name_drops_sub_second_precision() {
        let name = record_dir_name(
            &SessionName::from_recorded("paw-x".into()),
            oct18() + Duration::from_millis(999),
        );
        assert_eq!(name, "paw-x-20261018T091500Z");
    }

    #[test]
    fn non_record_names_are_legacy() {
        for name in [
            "paw-other",
            "paw-myproject-2",
            "20261018T091500Z",
            "-20261018T091500Z",
            "paw-x_20261018T091500Z",
            "paw-x-20261318T091500Z",
            "paw-x-20261018T091500",
            "paw-x-2026101809150000",
        ] {
            assert_eq!(parse_record_name(name), None, "{name}");
        }
    }

    #[test]
    fn multiple_sessions_logged_are_listed_newest_first() {
        let tmp = TempDir::new().unwrap();
        let logs = tmp.path().join(".git-paw/logs");
        std::fs::create_dir_all(logs.join("paw-myproject-20261017T080000Z")).unwrap();
        std::fs::create_dir_all(logs.join("paw-myproject-20261018T091500Z")).unwrap();

        let records = list_records(tmp.path()).unwrap();
        let names: Vec<_> = records.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "paw-myproject-20261018T091500Z",
                "paw-myproject-20261017T080000Z"
            ]
        );
        assert!(
            records
                .iter()
                .all(|r| r.session_name == "paw-myproject" && !r.legacy)
        );
        assert_eq!(records[0].started_at, oct18());
    }

    #[test]
    fn legacy_record_is_recognized() {
        let tmp = TempDir::new().unwrap();
        let legacy = tmp.path().join(".git-paw/logs/paw-other");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join("main.log"), "x").unwrap();

        let records = list_records(tmp.path()).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].name, "paw-other");
        assert_eq!(records[0].session_name, "paw-other");
        assert!(records[0].legacy);
        assert_eq!(
            records[0].started_at,
            std::fs::metadata(&legacy).unwrap().modified().unwrap()
        );
    }

    #[test]
    fn only_real_directories_are_records() {
        let tmp = TempDir::new().unwrap();
        let logs = tmp.path().join(".git-paw/logs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(logs.join("paw-x-20261018T091500Z"), "").unwrap();
        let outside = tmp.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, logs.join("paw-y-20261018T091500Z")).unwrap();

        assert!(list_records(tmp.path()).unwrap().is_empty());
    }

    #[test]
    fn no_records_is_an_empty_list() {
        let tmp = TempDir::new().unwrap();
        assert!(list_records(tmp.path()).unwrap().is_empty());
        std::fs::create_dir_all(tmp.path().join(".git-paw/logs")).unwrap();
        assert!(list_records(tmp.path()).unwrap().is_empty());
    }

    fn info(name: &str, secs: u64, legacy: bool) -> RecordInfo {
        RecordInfo {
            name: name.into(),
            session_name: "paw-x".into(),
            started_at: SystemTime::UNIX_EPOCH + Duration::from_secs(secs),
            legacy,
        }
    }

    #[test]
    fn oldest_records_are_selected_for_pruning() {
        let keep = |n| std::num::NonZeroU32::new(n).unwrap();
        let records = [
            info("r1", 1, false),
            info("r4", 4, false),
            info("r2", 2, false),
            info("r3", 3, false),
            info("legacy-old", 0, true),
            info("legacy-new", 9, true),
        ];
        // (case, keep, current, expected)
        for (case, n, current, expected) in [
            ("keep two, newest is current", 2, "r4", vec!["r2", "r1"]),
            ("keep one", 1, "r4", vec!["r3", "r2", "r1"]),
            ("keep more than exist", 10, "r4", vec![]),
            ("current is never selected", 1, "r1", vec!["r4", "r3", "r2"]),
        ] {
            assert_eq!(
                select_records_to_prune(&records, keep(n), current),
                expected,
                "{case}"
            );
        }
    }

    #[test]
    fn pruning_deletes_only_old_record_directories() {
        let tmp = TempDir::new().unwrap();
        let logs = tmp.path().join(".git-paw/logs");
        for name in [
            "paw-x-20261016T000000Z",
            "paw-x-20261017T000000Z",
            "paw-x-20261018T000000Z",
            "paw-x-20261019T000000Z",
            "delegates",
            "paw-x",
        ] {
            std::fs::create_dir_all(logs.join(name)).unwrap();
        }
        // A link inside an old record, a link and a file beside the records.
        let outside = tmp.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("keep"), "x").unwrap();
        std::os::unix::fs::symlink(&outside, logs.join("paw-x-20261016T000000Z/link")).unwrap();
        std::os::unix::fs::symlink(&outside, logs.join("paw-y-20261001T000000Z")).unwrap();
        std::fs::write(logs.join("paw-z-20261001T000000Z"), "file").unwrap();

        let keep = std::num::NonZeroU32::new(2).unwrap();
        let pruned = prune_records(tmp.path(), keep, "paw-x-20261019T000000Z").unwrap();

        assert_eq!(pruned, 2);
        let mut left: Vec<_> = std::fs::read_dir(&logs)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(
            left,
            [
                "delegates",
                "paw-x",
                "paw-x-20261018T000000Z",
                "paw-x-20261019T000000Z",
                "paw-y-20261001T000000Z",
                "paw-z-20261001T000000Z",
            ]
        );
        assert!(outside.join("keep").exists());
    }
}
