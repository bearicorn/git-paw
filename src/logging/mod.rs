//! Session logging via tmux pipe-pane.
//!
//! Captures per-pane terminal output to `.git-paw/logs/<record>/<branch>.log`,
//! where `<record>` is a per-run session record (see [`record`]).
//! Provides log directory management and record/log enumeration.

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

/// A single log file entry, pairing a branch name with its log path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogEntry {
    /// The original branch name (e.g. `feat/add-auth`), recovered from the sanitized filename.
    pub branch: String,
    /// Absolute path to the log file.
    pub path: PathBuf,
}

/// Replace `/` with `--` so the branch name is safe for use as a filename.
pub fn sanitize_branch_for_filename(branch: &str) -> String {
    BranchName::new(branch).log_file_stem()
}

/// Reverse [`sanitize_branch_for_filename`]: replace `--` with `/` and strip the `.log` suffix.
pub fn unsanitize_branch_from_filename(filename: &str) -> String {
    BranchName::from_log_file_stem(filename).into_string()
}

/// Build the full log file path for a branch within a session.
///
/// Returns `<repo_root>/.git-paw/logs/<session_id>/<sanitized-branch>.log`.
pub fn log_file_path(repo_root: &Path, session_id: &SessionName, branch: &str) -> PathBuf {
    repo_root
        .join(".git-paw")
        .join("logs")
        .join(session_id.as_str())
        .join(format!("{}.log", sanitize_branch_for_filename(branch)))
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

/// List log files within a session directory, returning [`LogEntry`] items.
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
        if path.is_file()
            && let Some(filename) = path.file_name().and_then(|f| f.to_str())
            && filename != crate::supervisor::escalation::ESCALATION_LOG_FILE
            && Path::new(filename)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("log"))
        {
            entries.push(LogEntry {
                branch: unsanitize_branch_from_filename(filename),
                path,
            });
        }
    }

    entries.sort_by(|a, b| a.branch.cmp(&b.branch));
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    // -- sanitize / unsanitize ------------------------------------------------

    #[test]
    fn log_name_round_trips_through_wrappers_and_branch_name() {
        for (branch, filename) in [
            ("add-auth", "add-auth"),
            ("feat/add-auth", "feat--add-auth"),
            ("feat/auth/jwt", "feat--auth--jwt"),
        ] {
            let log = format!("{filename}.log");
            assert_eq!(sanitize_branch_for_filename(branch), filename);
            assert_eq!(BranchName::new(branch).log_file_stem(), filename);
            assert_eq!(unsanitize_branch_from_filename(&log), branch);
            assert_eq!(BranchName::from_log_file_stem(&log).as_str(), branch);
        }
    }

    // -- log_file_path --------------------------------------------------------

    #[test]
    fn log_file_path_produces_correct_structure() {
        let path = log_file_path(
            Path::new("/repo"),
            &crate::domain::SessionName::from_recorded("paw-myproject".to_string()),
            "feat/add-auth",
        );
        assert_eq!(
            path,
            PathBuf::from("/repo/.git-paw/logs/paw-myproject/feat--add-auth.log")
        );
    }

    // -- ensure_log_dir -------------------------------------------------------

    #[test]
    fn ensure_log_dir_creates_directory() {
        let tmp = TempDir::new().unwrap();
        let dir = ensure_log_dir(
            tmp.path(),
            &crate::domain::SessionName::from_recorded("paw-test".to_string()),
        )
        .unwrap();
        assert!(dir.is_dir());
        assert_eq!(dir, tmp.path().join(".git-paw/logs/paw-test"));
    }

    #[test]
    fn ensure_log_dir_is_idempotent() {
        let tmp = TempDir::new().unwrap();
        let first = ensure_log_dir(
            tmp.path(),
            &crate::domain::SessionName::from_recorded("paw-test".to_string()),
        )
        .unwrap();
        let second = ensure_log_dir(
            tmp.path(),
            &crate::domain::SessionName::from_recorded("paw-test".to_string()),
        )
        .unwrap();
        assert_eq!(first, second);
        assert!(second.is_dir());
    }

    // -- list_logs_for_session ------------------------------------------------

    #[test]
    fn list_logs_for_session_returns_entries() {
        let tmp = TempDir::new().unwrap();
        let session_dir = tmp.path().join(".git-paw/logs/paw-test");
        std::fs::create_dir_all(&session_dir).unwrap();
        std::fs::write(session_dir.join("main.log"), "").unwrap();
        std::fs::write(session_dir.join("feat--auth.log"), "").unwrap();
        std::fs::write(session_dir.join("feat--api--v2.log"), "").unwrap();

        let entries = list_logs_for_session(
            tmp.path(),
            &crate::domain::SessionName::from_recorded("paw-test".to_string()),
        )
        .unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].branch, "feat/api/v2");
        assert_eq!(entries[1].branch, "feat/auth");
        assert_eq!(entries[2].branch, "main");
    }

    /// The headless hand-off's escalation log is not a pane log, so it is
    /// never listed as a branch to replay.
    #[test]
    fn list_logs_for_session_skips_the_escalation_log() {
        let tmp = TempDir::new().unwrap();
        let session_dir = tmp.path().join(".git-paw/logs/paw-test");
        std::fs::create_dir_all(&session_dir).unwrap();
        std::fs::write(session_dir.join("main.log"), "").unwrap();
        std::fs::write(session_dir.join("orchestrator-escalations.log"), "").unwrap();

        let entries = list_logs_for_session(
            tmp.path(),
            &crate::domain::SessionName::from_recorded("paw-test".to_string()),
        )
        .unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].branch, "main");
    }

    #[test]
    fn list_logs_for_session_returns_empty_when_no_logs() {
        let tmp = TempDir::new().unwrap();
        std::fs::create_dir_all(tmp.path().join(".git-paw/logs/paw-test")).unwrap();

        let entries = list_logs_for_session(
            tmp.path(),
            &crate::domain::SessionName::from_recorded("paw-test".to_string()),
        )
        .unwrap();
        assert!(entries.is_empty());
    }

    #[test]
    fn list_logs_for_session_errors_when_session_missing() {
        let tmp = TempDir::new().unwrap();
        let result = list_logs_for_session(
            tmp.path(),
            &crate::domain::SessionName::from_recorded("paw-nonexistent".to_string()),
        );
        assert!(result.is_err());
        let msg = result.unwrap_err().to_string();
        assert!(msg.contains("paw-nonexistent"));
    }

    // -- LogEntry branch derivation -------------------------------------------

    #[test]
    fn log_entry_branch_from_sanitized_filename() {
        let entry = LogEntry {
            branch: unsanitize_branch_from_filename("feat--add-auth.log"),
            path: PathBuf::from("/repo/.git-paw/logs/paw-test/feat--add-auth.log"),
        };
        assert_eq!(entry.branch, "feat/add-auth");
    }
}
