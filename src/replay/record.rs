//! Reads a session record from disk: its manifest, its broker event record
//! and its terminal captures.

use std::io::BufRead;
use std::path::{Path, PathBuf};

use crate::broker::wire::LogEntry as EventEntry;
use crate::domain::SessionName;
use crate::error::PawError;
use crate::logging::manifest::{MANIFEST_FILE, Manifest};
use crate::logging::session_record::EVENTS_FILE;
use crate::logging::{self, LogEntry as CaptureEntry, RecordInfo};

/// What one session record holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordContents {
    /// The record as the enumeration listed it.
    pub info: RecordInfo,
    /// The record directory.
    pub dir: PathBuf,
    /// The manifest; `None` for a legacy record.
    pub manifest: Option<Manifest>,
    /// Whether the record holds a broker event record.
    pub has_events: bool,
    /// The terminal capture files, by branch.
    pub captures: Vec<CaptureEntry>,
}

impl RecordContents {
    /// The path of the broker event record.
    #[must_use]
    pub fn events_path(&self) -> PathBuf {
        self.dir.join(EVENTS_FILE)
    }

    /// The capture of the agent on `branch`, when there is one; its
    /// recording when it has both a recording and a legacy capture.
    #[must_use]
    pub fn capture_for(&self, branch: &str) -> Option<&CaptureEntry> {
        self.captures.iter().find(|c| c.branch == branch)
    }
}

/// Reads the manifest and lists the captures of record `info`.
///
/// # Errors
/// Returns an error when the record directory cannot be read or its
/// manifest exists but does not parse.
pub fn read_record(repo_root: &Path, info: &RecordInfo) -> Result<RecordContents, PawError> {
    let dir = logging::logs_dir(repo_root).join(&info.name);
    let manifest = if info.legacy && !dir.join(MANIFEST_FILE).exists() {
        None
    } else {
        Manifest::load(&dir)?
    };
    let captures =
        logging::list_logs_for_session(repo_root, &SessionName::from_recorded(info.name.clone()))?;
    Ok(RecordContents {
        info: info.clone(),
        has_events: dir.join(EVENTS_FILE).is_file(),
        dir,
        manifest,
        captures,
    })
}

/// The broker event record's entries and how many lines did not parse.
/// Blank lines are ignored.
pub fn read_events(reader: impl BufRead) -> (Vec<EventEntry>, usize) {
    let mut events = Vec::new();
    let mut skipped = 0;
    for line in reader.lines() {
        let Ok(line) = line else {
            skipped += 1;
            continue;
        };
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<EventEntry>(&line) {
            Ok(entry) => events.push(entry),
            Err(_) => skipped += 1,
        }
    }
    (events, skipped)
}

/// The broker events of `contents` plus a note counting skipped lines.
/// A record without an event record has no events and no note.
///
/// # Errors
/// Returns an error when the event record exists but cannot be opened.
pub fn load_events(
    contents: &RecordContents,
) -> Result<(Vec<EventEntry>, Option<String>), PawError> {
    if !contents.has_events {
        return Ok((Vec::new(), None));
    }
    let path = contents.events_path();
    let file = std::fs::File::open(&path)
        .map_err(|e| PawError::ReplayError(format!("cannot read {}: {e}", path.display())))?;
    let (events, skipped) = read_events(std::io::BufReader::new(file));
    let note = (skipped > 0).then(|| {
        let lines = if skipped == 1 { "line" } else { "lines" };
        format!("skipped {skipped} unreadable broker event {lines} in {EVENTS_FILE}")
    });
    Ok((events, note))
}

/// Writes the terminal output the capture file at `path` holds to `out`:
/// a legacy `.log` byte for byte, a `.cast` recording's output-event data.
///
/// # Errors
/// Returns an error when the file cannot be read or `out` written.
pub fn copy_raw(path: &Path, out: &mut dyn std::io::Write) -> Result<u64, PawError> {
    let read_error =
        |e: std::io::Error| PawError::ReplayError(format!("cannot read {}: {e}", path.display()));
    let write_error =
        |e: std::io::Error| PawError::ReplayError(format!("cannot write the capture: {e}"));
    let timed = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(logging::session_record::CAST_EXTENSION));
    if timed {
        let recording = std::fs::read(path).map_err(read_error)?;
        let output = logging::cast::output_data(&String::from_utf8_lossy(&recording));
        out.write_all(output.as_bytes()).map_err(write_error)?;
        return Ok(output.len() as u64);
    }
    let mut file = std::fs::File::open(path).map_err(read_error)?;
    std::io::copy(&mut file, out).map_err(write_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::broker::messages::BrokerMessage;
    use tempfile::TempDir;

    const STATUS: &str = r#"{"seq":1,"timestamp_unix_secs":1792317601,"message":{"type":"agent.status","agent_id":"feat-a","payload":{"status":"working","modified_files":[]}}}"#;
    const ARTIFACT: &str = r#"{"seq":2,"timestamp_unix_secs":1792317602,"message":{"type":"agent.artifact","agent_id":"feat-a","payload":{"status":"done","exports":[],"modified_files":["src/x.rs"]}}}"#;

    #[test]
    fn broker_events_become_entries() {
        let (events, skipped) = read_events(format!("{STATUS}\n{ARTIFACT}\n").as_bytes());
        assert_eq!(skipped, 0);
        let kinds: Vec<(&str, &str, u64)> = events
            .iter()
            .map(|e| {
                (
                    e.message.agent_id(),
                    crate::broker::summary::type_short(&e.message),
                    e.timestamp_unix_secs,
                )
            })
            .collect();
        assert_eq!(
            kinds,
            [
                ("feat-a", "status", 1_792_317_601),
                ("feat-a", "artifact", 1_792_317_602)
            ]
        );
        assert!(matches!(events[0].message, BrokerMessage::Status { .. }));
    }

    #[test]
    fn malformed_event_line_skipped() {
        let truncated = &ARTIFACT[..40];
        let (events, skipped) = read_events(format!("{STATUS}\n\n{truncated}").as_bytes());
        assert_eq!((events.len(), skipped), (1, 1));
    }

    fn write_record(root: &Path, name: &str, files: &[(&str, &str)]) -> RecordInfo {
        let dir = logging::logs_dir(root).join(name);
        std::fs::create_dir_all(&dir).unwrap();
        for (file, content) in files {
            std::fs::write(dir.join(file), content).unwrap();
        }
        logging::list_records(root)
            .unwrap()
            .into_iter()
            .find(|r| r.name == name)
            .unwrap()
    }

    const MANIFEST: &str = r#"{"version":1,"session":"paw-x","repo_path":"/repo","started_at":"2026-10-18T10:00:00Z","agents":[{"agent_id":"feat-a","branch":"feat/a","cli":"claude","worktree_path":"/wt/a","start_commit":"s","attached_at":"2026-10-18T10:00:00Z"},{"agent_id":"feat-b","branch":"feat/b","cli":"codex","worktree_path":"/wt/b","start_commit":"s","attached_at":"2026-10-18T10:00:00Z"}]}"#;

    #[test]
    fn sparse_record_reads_without_events_or_captures() {
        let tmp = TempDir::new().unwrap();
        let info = write_record(
            tmp.path(),
            "paw-x-20261018T100000Z",
            &[("manifest.json", MANIFEST)],
        );
        let contents = read_record(tmp.path(), &info).unwrap();
        assert_eq!(contents.manifest.unwrap().agents.len(), 2);
        assert!(!contents.has_events && contents.captures.is_empty());
    }

    #[test]
    fn load_events_counts_skipped_lines_in_a_note() {
        let tmp = TempDir::new().unwrap();
        let info = write_record(
            tmp.path(),
            "paw-x-20261018T100000Z",
            &[
                ("manifest.json", MANIFEST),
                ("events.jsonl", &format!("{STATUS}\n{{\"seq\":")),
            ],
        );
        let contents = read_record(tmp.path(), &info).unwrap();
        let (events, note) = load_events(&contents).unwrap();
        assert_eq!(events.len(), 1);
        assert!(note.unwrap().contains("skipped 1 unreadable"));
    }

    #[test]
    fn legacy_record_has_no_manifest_and_lists_its_captures() {
        let tmp = TempDir::new().unwrap();
        let info = write_record(tmp.path(), "paw-other", &[("feat--a.log", "x")]);
        let contents = read_record(tmp.path(), &info).unwrap();
        assert_eq!(contents.manifest, None);
        assert!(contents.capture_for("feat/a").is_some());
    }

    /// Spec scenario "Log file is empty": the empty capture copies nothing.
    #[test]
    fn log_file_is_empty() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("feat--a.log");
        std::fs::write(&path, "").unwrap();
        let mut out = Vec::new();
        assert_eq!(copy_raw(&path, &mut out).unwrap(), 0);
        assert!(out.is_empty());
    }

    #[test]
    fn raw_bytes_are_copied_unmodified() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("feat--a.log");
        std::fs::write(&path, b"\x1b[31mred\x1b[0m\r\n").unwrap();
        let mut out = Vec::new();
        copy_raw(&path, &mut out).unwrap();
        assert_eq!(out, b"\x1b[31mred\x1b[0m\r\n");
    }
}
