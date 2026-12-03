//! One session's record on disk and the lifecycle writes the launcher side
//! makes to it.
//!
//! Every write here is best-effort for the caller: a record that cannot be
//! written (a full disk, a symbolic link planted at a record path) is
//! reported as an error to warn about, never a reason to fail a launch.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::manifest::{Manifest, ManifestAgent};
use super::private::{RecordWrite, ensure_private_dir, is_symlink};
use crate::config::LoggingConfig;
use crate::domain::SessionName;
use crate::error::PawError;
use crate::session::{Session, WorktreeEntry};

/// The extension of a timed capture; a legacy capture's is `log`.
pub const CAST_EXTENSION: &str = "cast";

/// The broker event record's file name inside a record.
pub const EVENTS_FILE: &str = "events.jsonl";

/// Reads a worktree's `HEAD` commit; `None` when it cannot be read.
pub type HeadReader<'a> = &'a dyn Fn(&Path) -> Option<String>;

/// A session's record directory and what is captured into it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRecord {
    /// The record directory.
    pub dir: PathBuf,
    /// Whether coding agents' terminal output is captured.
    pub capture_terminal: bool,
    /// How many records a fresh launch keeps (`[logging] retain_sessions`);
    /// `None` keeps them all.
    pub retain_sessions: Option<std::num::NonZeroU32>,
}

/// An error for a record path left alone because it is a symbolic link.
fn refused(path: &Path) -> PawError {
    PawError::SessionError(format!(
        "refusing to write session record path {} through a symbolic link",
        path.display()
    ))
}

/// `Ok` when `write` happened, the refusal error when `path` was a link.
pub(crate) fn require_written(write: RecordWrite, path: &Path) -> Result<(), PawError> {
    match write {
        RecordWrite::Written => Ok(()),
        RecordWrite::RefusedSymlink => Err(refused(path)),
    }
}

impl SessionRecord {
    /// The record for a session started at `created_at`, or `None` when
    /// `[logging]` is absent or disabled.
    #[must_use]
    pub fn when_enabled(
        logging: Option<&LoggingConfig>,
        repo_root: &Path,
        session_name: &SessionName,
        created_at: SystemTime,
    ) -> Option<Self> {
        let logging = logging.filter(|l| l.enabled)?;
        Some(Self {
            dir: super::record_dir(repo_root, session_name, created_at),
            capture_terminal: logging.captures_terminal(),
            retain_sessions: logging.retain_sessions,
        })
    }

    /// The record for `session`, or `None` when `[logging]` is disabled.
    #[must_use]
    pub fn for_session(logging: Option<&LoggingConfig>, session: &Session) -> Option<Self> {
        Self::when_enabled(
            logging,
            &session.repo_path,
            &session.session_name,
            session.created_at,
        )
    }

    /// The record `session` already has on disk, whatever `[logging]` says
    /// now, or `None` when it has none. Ending an agent or the session only
    /// updates a record that exists.
    #[must_use]
    pub fn existing(session: &Session) -> Option<Self> {
        let dir = super::record_dir(
            &session.repo_path,
            &session.session_name,
            session.created_at,
        );
        (!is_symlink(&dir) && dir.is_dir()).then_some(Self {
            dir,
            capture_terminal: false,
            retain_sessions: None,
        })
    }

    /// Creates the record directory (`0700`), reusing an existing one.
    ///
    /// # Errors
    /// Returns [`PawError::SessionError`] when it cannot be created or is a
    /// symbolic link.
    pub fn create(&self) -> Result<(), PawError> {
        require_written(ensure_private_dir(&self.dir)?, &self.dir)
    }

    /// The timed recording of `branch`'s terminal output.
    #[must_use]
    pub fn capture_path(&self, branch: &str) -> PathBuf {
        self.dir.join(format!(
            "{}.{CAST_EXTENSION}",
            super::sanitize_branch_for_filename(branch)
        ))
    }

    /// Deletes the oldest per-run records beyond `retain_sessions`, never
    /// this one. Only a fresh launch calls this, after creating the record.
    /// Returns how many were deleted (`0` when retention is unset).
    ///
    /// # Errors
    /// Returns [`PawError::SessionError`] when the logs directory cannot be
    /// read.
    pub fn prune_older(&self) -> Result<usize, PawError> {
        let (Some(keep), Some(logs), Some(current)) = (
            self.retain_sessions,
            self.dir.parent(),
            self.dir.file_name().and_then(|n| n.to_str()),
        ) else {
            return Ok(0);
        };
        // The record lives at `<repo>/.git-paw/logs/<name>`.
        let Some(repo_root) = logs.parent().and_then(Path::parent) else {
            return Ok(0);
        };
        super::prune_records(repo_root, keep, current)
    }

    /// The broker event record.
    #[must_use]
    pub fn events_path(&self) -> PathBuf {
        self.dir.join(EVENTS_FILE)
    }

    fn save(&self, manifest: &Manifest) -> Result<(), PawError> {
        require_written(
            manifest.save(&self.dir)?,
            &self.dir.join(super::manifest::MANIFEST_FILE),
        )
    }

    fn update(
        &self,
        session: &Session,
        change: impl FnOnce(&mut Manifest),
    ) -> Result<(), PawError> {
        let mut manifest = Manifest::load(&self.dir)?
            .unwrap_or_else(|| Manifest::new(session, session.created_at));
        change(&mut manifest);
        self.save(&manifest)
    }

    /// Writes a fresh launch's manifest: the session and every agent in it,
    /// attached at `now` with its worktree's `HEAD`.
    ///
    /// # Errors
    /// Returns [`PawError::SessionError`] when the manifest cannot be written.
    pub fn write_launch_manifest(
        &self,
        session: &Session,
        head: HeadReader<'_>,
        now: SystemTime,
    ) -> Result<(), PawError> {
        let mut manifest = Manifest::new(session, session.created_at);
        for entry in &session.worktrees {
            manifest.attach(agent(entry, head, now));
        }
        self.save(&manifest)
    }

    /// Adds `entry` to the manifest, attached at `now`.
    ///
    /// # Errors
    /// Returns [`PawError::SessionError`] when the manifest cannot be read or
    /// written.
    pub fn record_attach(
        &self,
        session: &Session,
        entry: &WorktreeEntry,
        head: HeadReader<'_>,
        now: SystemTime,
    ) -> Result<(), PawError> {
        self.update(session, |m| m.attach(agent(entry, head, now)))
    }

    /// Writes a manifest listing every agent of `session` when the record
    /// has none yet — a session launched before records existed, or with
    /// logging off — and leaves an existing one untouched.
    ///
    /// # Errors
    /// Returns [`PawError::SessionError`] when the manifest cannot be read or
    /// written.
    pub fn ensure_manifest(
        &self,
        session: &Session,
        head: HeadReader<'_>,
        now: SystemTime,
    ) -> Result<(), PawError> {
        if Manifest::load(&self.dir)?.is_some() {
            return Ok(());
        }
        let mut manifest = Manifest::new(session, now);
        for entry in &session.worktrees {
            manifest.attach(agent(entry, head, now));
        }
        self.save(&manifest)
    }

    /// Marks `branch` detached at `now` with `end_commit`.
    ///
    /// # Errors
    /// Returns [`PawError::SessionError`] when the manifest cannot be read or
    /// written.
    pub fn record_detach(
        &self,
        session: &Session,
        branch: &str,
        end_commit: Option<String>,
        now: SystemTime,
    ) -> Result<(), PawError> {
        self.update(session, |m| {
            m.detach(branch, end_commit, now);
        })
    }

    /// Ends the record at `now`, first detaching every agent still attached
    /// with the tip `end_commit` reads for its branch.
    ///
    /// # Errors
    /// Returns [`PawError::SessionError`] when the manifest cannot be read or
    /// written.
    pub fn record_end(
        &self,
        session: &Session,
        end_commit: &dyn Fn(&str) -> Option<String>,
        now: SystemTime,
    ) -> Result<(), PawError> {
        self.update(session, |m| {
            for entry in &session.worktrees {
                m.detach(&entry.branch, end_commit(&entry.branch), now);
            }
            m.end(now);
        })
    }
}

fn agent(entry: &WorktreeEntry, head: HeadReader<'_>, now: SystemTime) -> ManifestAgent {
    let start_commit = head(entry.worktree_path.as_path()).unwrap_or_default();
    ManifestAgent::new(entry, start_commit, now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::WorktreePath;
    use std::time::Duration;
    use tempfile::TempDir;

    fn at(secs: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_792_314_900 + secs)
    }

    fn entry(branch: &str, cli: &str, id: Option<&str>) -> WorktreeEntry {
        WorktreeEntry {
            branch: branch.into(),
            worktree_path: WorktreePath::new(PathBuf::from(format!("/wt/{branch}"))),
            cli: cli.into(),
            cli_session_id: id.map(String::from),
            ..crate::session::test_support::worktree_entry()
        }
    }

    fn session(repo: &Path, worktrees: Vec<WorktreeEntry>) -> Session {
        Session {
            session_name: SessionName::from_recorded("paw-x".into()),
            repo_path: repo.to_path_buf(),
            created_at: at(0),
            worktrees,
            ..crate::session::test_support::session()
        }
    }

    fn enabled() -> LoggingConfig {
        LoggingConfig {
            enabled: true,
            ..Default::default()
        }
    }

    /// Each worktree's `HEAD` is `head-of-<its path>`.
    #[allow(clippy::unnecessary_wraps)] // Matches the `HeadReader` shape.
    fn head(wt: &Path) -> Option<String> {
        Some(format!("head-of-{}", wt.display()))
    }

    fn manifest(record: &SessionRecord) -> Manifest {
        Manifest::load(&record.dir).unwrap().unwrap()
    }

    #[test]
    fn record_is_resolved_only_when_logging_is_enabled() {
        let repo = Path::new("/repo");
        let s = session(repo, vec![]);
        let off = LoggingConfig::default();
        let no_capture = LoggingConfig {
            capture_terminal: Some(false),
            ..enabled()
        };
        assert_eq!(SessionRecord::for_session(None, &s), None);
        assert_eq!(SessionRecord::for_session(Some(&off), &s), None);
        let record = SessionRecord::for_session(Some(&no_capture), &s).unwrap();
        assert_eq!(
            record.dir,
            PathBuf::from("/repo/.git-paw/logs/paw-x-20261018T091500Z")
        );
        assert!(!record.capture_terminal);
        assert_eq!(
            record.capture_path("feat/a"),
            record.dir.join("feat--a.cast")
        );
    }

    #[test]
    fn manifest_written_at_fresh_launch() {
        let tmp = TempDir::new().unwrap();
        let s = session(
            tmp.path(),
            vec![
                entry("feat/a", "claude", Some("id-a")),
                entry("feat/b", "codex", None),
            ],
        );
        let record = SessionRecord::for_session(Some(&enabled()), &s).unwrap();
        record.create().unwrap();
        record.write_launch_manifest(&s, &head, at(1)).unwrap();

        let m = manifest(&record);
        assert_eq!(m.version, 1);
        assert_eq!(m.session, "paw-x");
        assert_eq!(SystemTime::from(m.started_at), at(0));
        let summary: Vec<_> = m
            .agents
            .iter()
            .map(|a| {
                (
                    a.branch.as_str(),
                    a.cli.as_str(),
                    a.cli_session_id.as_deref(),
                    a.start_commit.as_str(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                ("feat/a", "claude", Some("id-a"), "head-of-/wt/feat/a"),
                ("feat/b", "codex", None, "head-of-/wt/feat/b"),
            ]
        );
        let raw = std::fs::read_to_string(record.dir.join("manifest.json")).unwrap();
        assert_eq!(raw.matches("cli_session_id").count(), 1, "{raw}");
    }

    #[test]
    fn agent_lifecycle_is_recorded() {
        let tmp = TempDir::new().unwrap();
        let mut s = session(
            tmp.path(),
            vec![
                entry("feat/a", "claude", None),
                entry("feat/b", "claude", None),
            ],
        );
        let record = SessionRecord::for_session(Some(&enabled()), &s).unwrap();
        record.create().unwrap();
        record.write_launch_manifest(&s, &head, at(1)).unwrap();

        // Hot-attach appends an entry.
        let c = entry("feat/c", "claude", None);
        s.worktrees.push(c.clone());
        record.record_attach(&s, &c, &head, at(2)).unwrap();
        let m = manifest(&record);
        assert_eq!(m.agents.len(), 3);
        assert_eq!(m.agents[2].start_commit, "head-of-/wt/feat/c");
        assert_eq!(SystemTime::from(m.agents[2].attached_at), at(2));

        // Remove records the end of an agent.
        record
            .record_detach(&s, "feat/b", Some("tip-b".into()), at(3))
            .unwrap();
        let b = &manifest(&record).agents[1];
        assert_eq!(b.end_commit.as_deref(), Some("tip-b"));
        assert_eq!(b.detached_at.map(SystemTime::from), Some(at(3)));
        s.worktrees.retain(|w| w.branch != "feat/b");

        // Recovery does not duplicate entries.
        record.ensure_manifest(&s, &head, at(4)).unwrap();
        assert_eq!(manifest(&record).agents.len(), 3);

        // Purge ends the record.
        let tip = |branch: &str| Some(format!("tip-of-{branch}"));
        record.record_end(&s, &tip, at(5)).unwrap();
        let m = manifest(&record);
        assert_eq!(m.ended_at.map(SystemTime::from), Some(at(5)));
        assert!(m.agents.iter().all(|a| a.detached_at.is_some()));
        let ends: Vec<_> = m.agents.iter().map(|a| a.end_commit.as_deref()).collect();
        assert_eq!(
            ends,
            [Some("tip-of-feat/a"), Some("tip-b"), Some("tip-of-feat/c")]
        );
    }

    #[test]
    fn recovery_creates_a_manifest_only_when_missing() {
        let tmp = TempDir::new().unwrap();
        let s = session(tmp.path(), vec![entry("feat/a", "claude", None)]);
        let record = SessionRecord::for_session(Some(&enabled()), &s).unwrap();
        record.create().unwrap();
        record.ensure_manifest(&s, &head, at(9)).unwrap();
        let m = manifest(&record);
        assert_eq!(SystemTime::from(m.started_at), at(9));
        assert_eq!(m.agents.len(), 1);
    }

    #[test]
    fn existing_finds_only_a_record_on_disk() {
        let tmp = TempDir::new().unwrap();
        let s = session(tmp.path(), vec![]);
        assert_eq!(SessionRecord::existing(&s), None);
        SessionRecord::for_session(Some(&enabled()), &s)
            .unwrap()
            .create()
            .unwrap();
        assert!(SessionRecord::existing(&s).is_some());
    }

    #[test]
    fn symlinked_manifest_is_refused() {
        let tmp = TempDir::new().unwrap();
        let s = session(tmp.path(), vec![]);
        let record = SessionRecord::for_session(Some(&enabled()), &s).unwrap();
        record.create().unwrap();
        let target = tmp.path().join("outside.json");
        std::fs::write(&target, "keep").unwrap();
        std::os::unix::fs::symlink(&target, record.dir.join("manifest.json")).unwrap();

        let err = record.write_launch_manifest(&s, &head, at(1)).unwrap_err();
        assert!(err.to_string().contains("symbolic link"), "{err}");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");
    }
}
