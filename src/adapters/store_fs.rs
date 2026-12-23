//! The [`Store`] port over files in the repository's state folder.
//!
//! Folders are created `0700` and files `0600`; nothing is written through a
//! symlink; every write goes to a temporary file, then fsync and rename, under
//! `locks/state.lock`; locks are `flock`, so a killed command leaves none.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use crate::error::{PawError, Result};
use crate::ports::{LockGuard, Store};

/// State files under one folder.
pub struct FsStore {
    root: PathBuf,
}

struct FileLock {
    _file: File,
}

impl LockGuard for FileLock {}

impl FsStore {
    /// A store rooted at `root`, which is created on the first write.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        FsStore { root: root.into() }
    }

    fn path(&self, rel: &str) -> Result<PathBuf> {
        if rel.split('/').any(|c| c == ".." || c.is_empty()) || rel.starts_with('/') {
            return Err(PawError::failed(format!("bad state path: {rel}")));
        }
        Ok(self.root.join(rel))
    }

    #[allow(clippy::unused_self)]
    fn ensure_dir(&self, dir: &Path) -> Result<()> {
        if let Ok(meta) = fs::symlink_metadata(dir) {
            if meta.file_type().is_symlink() {
                return Err(PawError::failed(format!(
                    "{} is a symlink; git-paw never writes state through one",
                    dir.display()
                )));
            }
            return Ok(());
        }
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|e| {
                PawError::failed(format!(
                    "could not create the state folder {}: {e}",
                    dir.display()
                ))
            })
    }

    fn open_lock(&self, name: &str) -> Result<File> {
        let dir = self.root.join("locks");
        self.ensure_dir(&self.root)?;
        self.ensure_dir(&dir)?;
        OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(dir.join(format!("{name}.lock")))
            .map_err(|e| PawError::failed(format!("could not open lock {name}: {e}")))
    }

    fn with_state_lock<T>(&self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        let _guard = self.lock("state", Duration::from_secs(10))?;
        f()
    }
}

fn try_flock(file: &File) -> bool {
    // SAFETY: flock(2) on a descriptor we own; it reads no memory of ours.
    unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 }
}

impl Store for FsStore {
    fn root(&self) -> &Path {
        &self.root
    }

    fn read(&self, rel: &str) -> Result<Option<String>> {
        let path = self.path(rel)?;
        match fs::read_to_string(&path) {
            Ok(text) => Ok(Some(text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(PawError::failed(format!(
                "could not read {}: {e}",
                path.display()
            ))),
        }
    }

    fn write(&self, rel: &str, text: &str) -> Result<()> {
        let path = self.path(rel)?;
        let dir = path.parent().unwrap_or(&self.root).to_path_buf();
        self.ensure_dir(&self.root)?;
        self.ensure_dir(&dir)?;
        self.with_state_lock(|| {
            if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
                return Err(PawError::failed(format!(
                    "{} is a symlink; git-paw never writes state through one",
                    path.display()
                )));
            }
            let tmp = dir.join(format!(".{}.tmp", std::process::id()));
            let mut file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW)
                .open(&tmp)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            fs::rename(&tmp, &path)?;
            Ok(())
        })
    }

    fn append(&self, rel: &str, line: &str) -> Result<()> {
        let path = self.path(rel)?;
        let dir = path.parent().unwrap_or(&self.root).to_path_buf();
        self.ensure_dir(&self.root)?;
        self.ensure_dir(&dir)?;
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&path)?;
        let mut whole = line.trim_end_matches('\n').to_string();
        whole.push('\n');
        file.write_all(whole.as_bytes())?;
        Ok(())
    }

    fn remove(&self, rel: &str) -> Result<()> {
        let path = self.path(rel)?;
        let res = match fs::symlink_metadata(&path) {
            Ok(m) if m.is_dir() => fs::remove_dir_all(&path),
            Ok(_) => fs::remove_file(&path),
            Err(_) => return Ok(()),
        };
        res.map_err(|e| PawError::failed(format!("could not remove {}: {e}", path.display())))
    }

    fn list(&self, rel: &str) -> Result<Vec<String>> {
        let path = self.path(rel)?;
        let Ok(entries) = fs::read_dir(&path) else {
            return Ok(Vec::new());
        };
        let mut names: Vec<String> = entries
            .flatten()
            .filter_map(|e| e.file_name().to_str().map(str::to_string))
            .filter(|n| !n.starts_with('.'))
            .collect();
        names.sort();
        Ok(names)
    }

    fn lock(&self, name: &str, wait: Duration) -> Result<Box<dyn LockGuard>> {
        let mut file = self.open_lock(name)?;
        let start = Instant::now();
        loop {
            if try_flock(&file) {
                let _ = file.set_len(0);
                let me = format!(
                    "{} {}\n",
                    std::process::id(),
                    std::env::args().collect::<Vec<_>>().join(" ")
                );
                let _ = file.write_all(me.as_bytes());
                return Ok(Box::new(FileLock { _file: file }));
            }
            if start.elapsed() >= wait {
                let holder =
                    fs::read_to_string(self.root.join("locks").join(format!("{name}.lock")))
                        .unwrap_or_default();
                let holder = holder.trim();
                let who = if holder.is_empty() {
                    "another git-paw command".to_string()
                } else {
                    format!("pid {holder}")
                };
                return Err(PawError::refused(format!(
                    "{who} holds the {name} lock; try again when it is done"
                )));
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn writes_atomically_with_private_modes() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsStore::new(dir.path().join("state"));
        store.write("branches/a.json", "{}").unwrap();
        assert_eq!(
            store.read("branches/a.json").unwrap().as_deref(),
            Some("{}")
        );
        let mode = fs::metadata(dir.path().join("state/branches/a.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        let dmode = fs::metadata(dir.path().join("state"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(dmode & 0o777, 0o700);
        assert_eq!(store.list("branches").unwrap(), vec!["a.json"]);
        assert_eq!(store.read("missing.json").unwrap(), None);
    }

    #[test]
    fn refuses_to_write_through_a_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsStore::new(dir.path().join("state"));
        store.write("x.json", "1").unwrap();
        fs::remove_file(dir.path().join("state/x.json")).unwrap();
        std::os::unix::fs::symlink(
            dir.path().join("elsewhere"),
            dir.path().join("state/x.json"),
        )
        .unwrap();
        assert!(store.write("x.json", "2").is_err());
        assert!(!dir.path().join("elsewhere").exists());
    }

    #[test]
    fn appends_whole_lines() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsStore::new(dir.path());
        store.append("usage.jsonl", "{\"a\":1}").unwrap();
        store.append("usage.jsonl", "{\"a\":2}\n").unwrap();
        assert_eq!(
            store.read("usage.jsonl").unwrap().unwrap(),
            "{\"a\":1}\n{\"a\":2}\n"
        );
    }

    #[test]
    fn a_held_lock_refuses_a_second_taker_naming_the_holder() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsStore::new(dir.path());
        let held = store
            .lock("target-main", Duration::from_millis(10))
            .unwrap();
        // flock is per open file, so a second open in the same process conflicts too.
        let err = store
            .lock("target-main", Duration::from_millis(150))
            .err()
            .unwrap();
        assert!(err.to_string().contains("target-main lock"), "{err}");
        drop(held);
        assert!(store.lock("target-main", Duration::from_millis(10)).is_ok());
    }

    #[test]
    fn rejects_paths_that_leave_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsStore::new(dir.path());
        assert!(store.write("../x", "1").is_err());
        assert!(store.read("/etc/passwd").is_err());
    }
}
