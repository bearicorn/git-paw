//! Locked writes to the global session files.
//!
//! Every creation, read-modify-write and deletion of a session file runs under
//! an exclusive advisory lock on `<sessions_dir>/<session_name>.lock`, so two
//! git-paw processes mutating one session never lose an update. Reads stay
//! lock-free: a write is an atomic rename, so a reader always sees a complete
//! file.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::{Session, delete_session_in, load_session_from, save_session_in, sessions_dir};
use crate::domain::SessionName;
use crate::error::PawError;

/// How long a writer waits for another process to release a session's lock.
pub const LOCK_TIMEOUT: Duration = Duration::from_secs(10);

/// How often a waiting writer retries the lock.
const RETRY_INTERVAL: Duration = Duration::from_millis(50);

/// The session-file store: every session write goes through it.
///
/// # Lock order
///
/// A session lock is held only for the read-modify-write of the file itself
/// (plus the per-repo discovery file derived from it) — never across tmux
/// calls, readiness waits, sleeps, or a drive-loop sweep. The one exception is
/// `git paw doctor --fix`, which makes a single non-waiting liveness probe
/// under the lock so it never marks stopped a session that came back since it
/// was observed. When an operation
/// also needs the repository's add/remove lock ([`crate::lock::SessionLock`]),
/// it takes that lock FIRST and the session lock second, never the reverse.
/// A process must not nest two store operations on one session: the second
/// would wait on the first's lock until it times out.
///
/// Lock files are never deleted. Unlinking one while another process waits on
/// it would let a third process lock a fresh inode, so two holders would exist
/// at once.
#[derive(Debug, Clone)]
pub struct SessionStore {
    dir: PathBuf,
    timeout: Duration,
}

/// A held session lock. Dropping it releases the lock; the operating system
/// also releases it if the holding process exits for any reason.
#[derive(Debug)]
pub struct SessionStoreLock {
    _file: File,
}

impl SessionStore {
    /// The store over the user's sessions directory.
    ///
    /// # Errors
    ///
    /// Returns [`PawError::SessionError`] when the data directory cannot be
    /// determined.
    pub fn open() -> Result<Self, PawError> {
        Ok(Self::in_dir(sessions_dir()?))
    }

    /// The store over `dir`, waiting up to [`LOCK_TIMEOUT`] for a lock.
    #[must_use]
    pub fn in_dir(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            timeout: LOCK_TIMEOUT,
        }
    }

    /// Replaces how long a writer waits for a held lock.
    #[must_use]
    pub fn with_lock_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// The sessions directory this store writes to.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The lock file for `session_name`: `<dir>/<session_name>.lock`.
    #[must_use]
    pub fn lock_path(&self, session_name: &SessionName) -> PathBuf {
        self.dir.join(format!("{session_name}.lock"))
    }

    /// Takes the exclusive lock for `session_name`, retrying every 50 ms until
    /// the store's timeout.
    ///
    /// # Errors
    ///
    /// Returns [`PawError::SessionError`] naming the session and the lock file
    /// when another process still holds the lock at the timeout, or when the
    /// lock file cannot be opened.
    pub fn lock(&self, session_name: &SessionName) -> Result<SessionStoreLock, PawError> {
        let path = self.lock_path(session_name);
        let file = open_lock_file(&self.dir, &path)?;
        let deadline = Instant::now() + self.timeout;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(SessionStoreLock { _file: file }),
                Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                    std::thread::sleep(RETRY_INTERVAL);
                }
                Err(TryLockError::WouldBlock) => {
                    return Err(PawError::SessionError(format!(
                        "session state for '{session_name}' is locked by another git-paw \
                         process (lock: {}); retry when it finishes",
                        path.display()
                    )));
                }
                Err(TryLockError::Error(e)) => {
                    return Err(PawError::SessionError(format!(
                        "cannot take the session lock {}: {e}",
                        path.display()
                    )));
                }
            }
        }
    }

    /// Writes a new session file under its lock, then runs `after_save` (the
    /// per-repo discovery file write) before releasing it.
    ///
    /// Refusing to replace a different live session is the caller's job.
    ///
    /// # Errors
    ///
    /// Returns [`PawError::SessionError`] when the lock cannot be taken or the
    /// file cannot be written.
    pub fn create(
        &self,
        session: &Session,
        after_save: impl FnOnce(&Session),
    ) -> Result<(), PawError> {
        let _lock = self.lock(&session.session_name)?;
        save_session_in(session, &self.dir)?;
        after_save(session);
        Ok(())
    }

    /// Re-reads `session_name` under its lock, applies `mutate`, and saves the
    /// result. Nothing is saved when `mutate` fails.
    ///
    /// # Errors
    ///
    /// Returns [`PawError::SessionError`] when the lock cannot be taken, the
    /// session no longer exists, or the file cannot be read or written; or
    /// whatever `mutate` returns.
    pub fn update<T>(
        &self,
        session_name: &SessionName,
        mutate: impl FnOnce(&mut Session) -> Result<T, PawError>,
    ) -> Result<T, PawError> {
        self.update_then(session_name, mutate, |_| {})
    }

    /// [`Self::update`], then runs `after_save` on the saved session before
    /// releasing the lock — so the per-repo discovery file is written from
    /// exactly the state just saved.
    ///
    /// # Errors
    ///
    /// As [`Self::update`].
    pub fn update_then<T>(
        &self,
        session_name: &SessionName,
        mutate: impl FnOnce(&mut Session) -> Result<T, PawError>,
        after_save: impl FnOnce(&Session),
    ) -> Result<T, PawError> {
        let _lock = self.lock(session_name)?;
        let mut session = load_session_from(session_name, &self.dir)?.ok_or_else(|| {
            PawError::SessionError(format!("session '{session_name}' no longer exists"))
        })?;
        let value = mutate(&mut session)?;
        save_session_in(&session, &self.dir)?;
        after_save(&session);
        Ok(value)
    }

    /// Deletes `session_name`'s file (and its authority hand-off) under its
    /// lock. The lock file itself is kept.
    ///
    /// # Errors
    ///
    /// Returns [`PawError::SessionError`] when the lock cannot be taken or the
    /// file cannot be removed.
    pub fn delete(&self, session_name: &SessionName) -> Result<(), PawError> {
        let _lock = self.lock(session_name)?;
        delete_session_in(session_name, &self.dir)
    }
}

/// Opens (creating if absent) a lock file, owner-only on Unix.
fn open_lock_file(dir: &Path, path: &Path) -> Result<File, PawError> {
    #[cfg(unix)]
    use std::os::unix::fs::OpenOptionsExt;

    fs::create_dir_all(dir)
        .map_err(|e| PawError::SessionError(format!("failed to create sessions dir: {e}")))?;
    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    opts.mode(0o600);
    opts.open(path).map_err(|e| {
        PawError::SessionError(format!(
            "cannot open the session lock {}: {e}",
            path.display()
        ))
    })
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
