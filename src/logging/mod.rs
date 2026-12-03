//! Session logging via tmux pipe-pane.
//!
//! Records per-pane terminal output to `.git-paw/logs/<record>/<branch>.cast`
//! (see [`cast`]), where `<record>` is a per-run session record (see
//! [`record`]). Records written before timed capture hold `<branch>.log`.
//! Provides log directory management and record/log enumeration.

pub mod cast;
pub mod manifest;
pub mod private;
pub mod record;
pub mod session_record;

use std::path::{Path, PathBuf};

pub use record::{
    RecordInfo, list_records, parse_record_name, prune_records, record_dir, record_dir_name,
    select_records_to_prune,
};
pub use session_record::SessionRecord;

use crate::domain::{BranchName, SessionName};
use crate::error::PawError;

/// A single capture file entry, pairing a branch name with its path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogEntry {
    /// The original branch name (e.g. `feat/add-auth`), recovered from the sanitized filename.
    pub branch: String,
    /// Absolute path to the capture file.
    pub path: PathBuf,
    /// Whether the capture is a timed `.cast` recording rather than a
    /// legacy `.log` of bare bytes.
    pub timed: bool,
}

/// Replace `/` with `--` so the branch name is safe for use as a filename.
pub fn sanitize_branch_for_filename(branch: &str) -> String {
    BranchName::new(branch).log_file_stem()
}

/// Reverse [`sanitize_branch_for_filename`]: replace `--` with `/` and strip the `.cast` or
/// `.log` suffix.
pub fn unsanitize_branch_from_filename(filename: &str) -> String {
    BranchName::from_log_file_stem(filename).into_string()
}

/// Build the full capture file path for a branch within a session.
///
/// Returns `<repo_root>/.git-paw/logs/<session_id>/<sanitized-branch>.cast`.
pub fn log_file_path(repo_root: &Path, session_id: &SessionName, branch: &str) -> PathBuf {
    repo_root
        .join(".git-paw")
        .join("logs")
        .join(session_id.as_str())
        .join(format!(
            "{}.{}",
            sanitize_branch_for_filename(branch),
            session_record::CAST_EXTENSION
        ))
}

/// Create the session log directory, returning its path.
///
/// Creates `.git-paw/logs/<session_id>/` under `repo_root`. Idempotent — succeeds
/// if the directory already exists.
pub fn ensure_log_dir(repo_root: &Path, session_id: &SessionName) -> Result<PathBuf, PawError> {
    let dir = repo_root
        .join(".git-paw")
        .join("logs")
        .join(session_id.as_str());
    std::fs::create_dir_all(&dir).map_err(|e| {
        PawError::SessionError(format!(
            "failed to create log directory {}: {e}",
            dir.display()
        ))
    })?;
    Ok(dir)
}

/// Returns the logs directory path (`.git-paw/logs/`) under the given repo root.
pub fn logs_dir(repo_root: &Path) -> PathBuf {
    repo_root.join(".git-paw").join("logs")
}

/// List capture files within a session directory, `.cast` recordings and
/// legacy `.log` captures, returning [`LogEntry`] items sorted by branch, a
/// branch's recording before its legacy capture.
///
/// Returns `PawError::SessionError` if the session directory does not exist.
pub fn list_logs_for_session(
    repo_root: &Path,
    session: &SessionName,
) -> Result<Vec<LogEntry>, PawError> {
    let session_dir = repo_root
        .join(".git-paw")
        .join("logs")
        .join(session.as_str());
    if !session_dir.exists() {
        return Err(PawError::SessionError(format!(
            "session directory not found: {session}"
        )));
    }

    let mut entries = Vec::new();
    let dir_entries = std::fs::read_dir(&session_dir)
        .map_err(|e| PawError::SessionError(format!("failed to read session directory: {e}")))?;

    for entry in dir_entries {
        let entry = entry
            .map_err(|e| PawError::SessionError(format!("failed to read directory entry: {e}")))?;
        let path = entry.path();
        // The headless orchestrator hand-off's log shares the session
        // directory but is not a pane log, so it is not listed as a branch.
        let extension = |name: &str| {
            Path::new(name)
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase)
        };
        if path.is_file()
            && let Some(filename) = path.file_name().and_then(|f| f.to_str())
            && filename != crate::supervisor::escalation::ESCALATION_LOG_FILE
            && let Some(ext) = extension(filename)
            && (ext == "log" || ext == session_record::CAST_EXTENSION)
        {
            entries.push(LogEntry {
                branch: unsanitize_branch_from_filename(filename),
                path,
                timed: ext == session_record::CAST_EXTENSION,
            });
        }
    }

    entries.sort_by(|a, b| a.branch.cmp(&b.branch).then(b.timed.cmp(&a.timed)));
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn session(name: &str) -> SessionName {
        SessionName::from_recorded(name.to_string())
    }

    /// A record directory `paw-test` holding empty `files`.
    fn record_with(files: &[&str]) -> TempDir {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join(".git-paw/logs/paw-test");
        std::fs::create_dir_all(&dir).unwrap();
        for file in files {
            std::fs::write(dir.join(file), "").unwrap();
        }
        tmp
    }

    fn listed(tmp: &TempDir) -> Vec<(String, bool)> {
        list_logs_for_session(tmp.path(), &session("paw-test"))
            .unwrap()
            .into_iter()
            .map(|e| (e.branch, e.timed))
            .collect()
    }

    // -- sanitize / unsanitize ------------------------------------------------

    #[test]
    fn log_name_round_trips_through_wrappers_and_branch_name() {
        for (branch, filename) in [
            ("add-auth", "add-auth"),
            ("feat/add-auth", "feat--add-auth"),
            ("feat/auth/jwt", "feat--auth--jwt"),
        ] {
            assert_eq!(sanitize_branch_for_filename(branch), filename);
            assert_eq!(BranchName::new(branch).log_file_stem(), filename);
            for ext in ["cast", "log"] {
                let file = format!("{filename}.{ext}");
                assert_eq!(unsanitize_branch_from_filename(&file), branch);
                assert_eq!(BranchName::from_log_file_stem(&file).as_str(), branch);
            }
        }
    }

    // -- log_file_path --------------------------------------------------------

    #[test]
    fn log_file_path_derives_a_cast_per_branch() {
        for (branch, file) in [
            ("add-auth", "add-auth.cast"),
            ("feat/add-auth", "feat--add-auth.cast"),
            ("feat/auth/jwt", "feat--auth--jwt.cast"),
        ] {
            assert_eq!(
                log_file_path(Path::new("/repo"), &session("paw-myproject"), branch),
                PathBuf::from("/repo/.git-paw/logs/paw-myproject").join(file)
            );
        }
    }

    // -- ensure_log_dir -------------------------------------------------------

    #[test]
    fn ensure_log_dir_creates_directory() {
        let tmp = TempDir::new().unwrap();
        let dir = ensure_log_dir(tmp.path(), &session("paw-test")).unwrap();
        assert!(dir.is_dir());
        assert_eq!(dir, tmp.path().join(".git-paw/logs/paw-test"));
    }

    #[test]
    fn ensure_log_dir_is_idempotent() {
        let tmp = TempDir::new().unwrap();
        let first = ensure_log_dir(tmp.path(), &session("paw-test")).unwrap();
        let second = ensure_log_dir(tmp.path(), &session("paw-test")).unwrap();
        assert_eq!(first, second);
        assert!(second.is_dir());
    }

    // -- list_logs_for_session ------------------------------------------------

    #[test]
    fn session_with_multiple_logs() {
        let tmp = record_with(&["main.cast", "feat--auth.cast", "feat--api--v2.cast"]);
        assert_eq!(
            listed(&tmp),
            [
                ("feat/api/v2".to_string(), true),
                ("feat/auth".to_string(), true),
                ("main".to_string(), true),
            ]
        );
    }

    #[test]
    fn legacy_record() {
        let tmp = record_with(&["main.log", "feat--auth.log"]);
        assert_eq!(
            listed(&tmp),
            [
                ("feat/auth".to_string(), false),
                ("main".to_string(), false)
            ]
        );
    }

    /// A legacy record recovered after the upgrade holds both; the
    /// recording is listed first, so it is the one a branch resolves to.
    #[test]
    fn a_branchs_recording_is_listed_before_its_legacy_capture() {
        let tmp = record_with(&["main.log", "main.cast"]);
        assert_eq!(
            listed(&tmp),
            [("main".to_string(), true), ("main".to_string(), false)]
        );
    }

    /// The headless hand-off's escalation log is not a pane log, so it is
    /// never listed as a branch to replay.
    #[test]
    fn list_logs_for_session_skips_the_escalation_log() {
        let tmp = record_with(&["main.cast", "orchestrator-escalations.log"]);
        assert_eq!(listed(&tmp), [("main".to_string(), true)]);
    }

    #[test]
    fn session_directory_empty() {
        let tmp = record_with(&["manifest.json", "events.jsonl"]);
        assert!(listed(&tmp).is_empty());
    }

    #[test]
    fn session_directory_does_not_exist() {
        let tmp = TempDir::new().unwrap();
        let msg = list_logs_for_session(tmp.path(), &session("paw-nonexistent"))
            .unwrap_err()
            .to_string();
        assert!(msg.contains("paw-nonexistent"), "{msg}");
    }

    // -- LogEntry branch derivation -------------------------------------------

    #[test]
    fn log_entry_branch_from_filename() {
        for (file, branch) in [
            ("add-auth.log", "add-auth"),
            ("feat--add-auth.log", "feat/add-auth"),
            ("feat--add-auth.cast", "feat/add-auth"),
        ] {
            assert_eq!(unsanitize_branch_from_filename(file), branch, "{file}");
        }
    }
}
