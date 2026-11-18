//! Advisory lock for mutating a live session's branch set.
//!
//! `git paw add` and `git paw remove` both splice panes into / out of a
//! running tmux session and rewrite the session JSON. Two of these running
//! concurrently — or one racing a supervisor sweep that is itself sending
//! keys to panes — can corrupt the grid or the session receipt (design
//! "Risks / Trade-offs: Race: add/remove while a sweep is mutating panes").
//!
//! The mitigation is a single advisory lock under the repo's `.git-paw/`
//! directory, taken by both subcommands. It is *advisory*: it guards git-paw's
//! own `add`/`remove` invocations against each other, not arbitrary external
//! tmux activity. Acquisition is a non-blocking OS file lock — the first caller
//! wins, a second concurrent caller gets a clear "operation in progress"
//! error rather than interleaving its mutations. The OS releases the lock when
//! the [`SessionLock`] guard drops or the holding process exits for any
//! reason, so a crash never leaves a stale lock. The lock file itself persists
//! between invocations and is never removed.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};

use crate::error::PawError;

/// File name of the add/remove advisory lock within `<repo>/.git-paw/`.
pub const LOCK_FILE_NAME: &str = ".add-remove.lock";

/// Returns the advisory lock path for a repository:
/// `<repo>/.git-paw/.add-remove.lock`.
#[must_use]
pub fn lock_path(repo_root: &Path) -> PathBuf {
    repo_root.join(".git-paw").join(LOCK_FILE_NAME)
}

/// RAII guard for the add/remove advisory lock.
///
/// Acquired with [`SessionLock::acquire`]; dropping it releases the lock.
/// Hold it for the entire mutate-the-session critical section of
/// `commands::add::add` / `commands::remove::remove`, taken before the session
/// state is read. It is taken before any session lock, never after one (see
/// [`crate::session::store::SessionStore`]).
#[derive(Debug)]
pub struct SessionLock {
    _file: File,
}

impl SessionLock {
    /// Attempts to acquire the advisory lock for `repo_root`, without waiting.
    ///
    /// Creates `<repo>/.git-paw/` and the lock file if needed, then takes an
    /// exclusive OS lock on it.
    ///
    /// # Errors
    ///
    /// Returns [`PawError::SessionError`] with an "operation in progress"
    /// message naming the lock file when another process holds the lock, or
    /// when the lock file cannot be opened.
    pub fn acquire(repo_root: &Path) -> Result<Self, PawError> {
        let path = lock_path(repo_root);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| {
                PawError::SessionError(format!(
                    "failed to create lock directory {}: {e}",
                    parent.display()
                ))
            })?;
        }

        let file = open_no_follow(&path).map_err(|e| {
            PawError::SessionError(format!(
                "failed to open session lock {} (a symlink there is refused): {e}",
                path.display()
            ))
        })?;
        match file.try_lock() {
            Ok(()) => Ok(Self { _file: file }),
            Err(TryLockError::WouldBlock) => Err(PawError::SessionError(format!(
                "another `git paw add` / `git paw remove` operation is in progress for this \
                 repository (lock: {}).\n\
                 \n\
                 Wait for it to finish, then retry.",
                path.display()
            ))),
            Err(TryLockError::Error(e)) => Err(PawError::SessionError(format!(
                "failed to acquire session lock {}: {e}",
                path.display()
            ))),
        }
    }
}

/// `O_NOFOLLOW` for the targets git-paw ships on; std does not export it and
/// `libc` is not an approved dependency.
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
const O_NOFOLLOW: i32 = 0x0100;
#[cfg(all(
    any(target_os = "linux", target_os = "android"),
    any(
        target_arch = "arm",
        target_arch = "aarch64",
        target_arch = "powerpc64"
    )
))]
const O_NOFOLLOW: i32 = 0o100_000;
#[cfg(all(
    any(target_os = "linux", target_os = "android"),
    not(any(
        target_arch = "arm",
        target_arch = "aarch64",
        target_arch = "powerpc64"
    ))
))]
const O_NOFOLLOW: i32 = 0o400_000;

/// Opens (creating if absent) the lock file without following a symlink, so a
/// link planted at `.git-paw/.add-remove.lock` cannot make git-paw create or
/// lock a file elsewhere.
fn open_no_follow(path: &Path) -> std::io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(O_NOFOLLOW);
    }
    opts.open(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn lock_path_is_under_git_paw_dir() {
        let repo = TempDir::new().unwrap();
        let p = lock_path(repo.path());
        assert_eq!(p, repo.path().join(".git-paw").join(".add-remove.lock"));
    }

    #[test]
    fn acquire_creates_the_lock_file() {
        let repo = TempDir::new().unwrap();
        let _guard = SessionLock::acquire(repo.path()).expect("first acquire should succeed");
        assert!(
            lock_path(repo.path()).exists(),
            "lock file should exist while the guard is held"
        );
    }

    #[test]
    fn second_concurrent_acquire_errors_with_in_progress_message() {
        let repo = TempDir::new().unwrap();
        let _guard = SessionLock::acquire(repo.path()).expect("first acquire should succeed");

        let err = SessionLock::acquire(repo.path())
            .expect_err("second concurrent acquire must fail while the first is held");
        let msg = err.to_string();
        assert!(
            msg.contains("in progress"),
            "second acquire should report an operation in progress; got: {msg}"
        );
        assert!(
            msg.contains(".add-remove.lock"),
            "error should name the lock file; got: {msg}"
        );
    }

    #[test]
    fn released_lock_can_be_reacquired_and_its_file_persists() {
        let repo = TempDir::new().unwrap();
        {
            let _guard = SessionLock::acquire(repo.path()).expect("acquire");
        }
        let _again = SessionLock::acquire(repo.path())
            .expect("re-acquire after the previous guard dropped should succeed");
        assert!(
            lock_path(repo.path()).exists(),
            "the lock file persists between holders"
        );
    }

    #[test]
    fn in_progress_error_has_no_rm_hint() {
        let repo = TempDir::new().unwrap();
        let _guard = SessionLock::acquire(repo.path()).expect("acquire");
        let msg = SessionLock::acquire(repo.path())
            .expect_err("held")
            .to_string();
        assert!(
            !msg.contains("rm "),
            "a crashed holder releases the lock, so no manual removal is advised; got: {msg}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn acquire_refuses_a_symlinked_lock_file_and_creates_nothing_through_it() {
        let repo = TempDir::new().unwrap();
        let elsewhere = TempDir::new().unwrap();
        let victim = elsewhere.path().join("victim");
        fs::create_dir_all(repo.path().join(".git-paw")).unwrap();
        std::os::unix::fs::symlink(&victim, lock_path(repo.path())).unwrap();

        let msg = SessionLock::acquire(repo.path())
            .expect_err("a symlinked lock file must be refused")
            .to_string();

        assert!(msg.contains(".add-remove.lock"), "{msg}");
        assert!(!victim.exists(), "nothing may be created through the link");
    }

    #[test]
    fn acquire_creates_git_paw_dir_when_absent() {
        let repo = TempDir::new().unwrap();
        // No .git-paw/ yet.
        assert!(!repo.path().join(".git-paw").exists());
        let _guard = SessionLock::acquire(repo.path()).expect("acquire should create .git-paw/");
        assert!(repo.path().join(".git-paw").is_dir());
    }
}
