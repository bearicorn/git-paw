//! Owner-only creation of session-record paths.
//!
//! A session record can hold secrets (terminal output, prompts, file
//! contents), so its directory is created `0700` and its files `0600`, and
//! nothing is ever created or written through a symbolic link: a link planted
//! at a record path could redirect a capture into a file outside the record.

use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;

use crate::error::PawError;

/// Permission bits of a record directory.
pub const RECORD_DIR_MODE: u32 = 0o700;
/// Permission bits of every file in a record.
pub const RECORD_FILE_MODE: u32 = 0o600;

/// What happened to a record path a helper was asked to create or write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordWrite {
    /// The path was created or written.
    Written,
    /// The path is a symbolic link, so it was left untouched.
    RefusedSymlink,
}

/// Whether `path` itself (not its target) is a symbolic link.
#[must_use]
pub fn is_symlink(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

fn io_error(what: &str, path: &Path, e: &std::io::Error) -> PawError {
    PawError::SessionError(format!("failed to {what} {}: {e}", path.display()))
}

/// Creates the record directory `dir` with mode `0700`, creating its missing
/// parents with default permissions. An existing directory is reused as-is.
///
/// # Errors
/// Returns [`PawError::SessionError`] when the directory cannot be created.
pub fn ensure_private_dir(dir: &Path) -> Result<RecordWrite, PawError> {
    if is_symlink(dir) {
        return Ok(RecordWrite::RefusedSymlink);
    }
    if dir.is_dir() {
        return Ok(RecordWrite::Written);
    }
    if let Some(parent) = dir.parent() {
        std::fs::create_dir_all(parent).map_err(|e| io_error("create directory", parent, &e))?;
    }
    match std::fs::DirBuilder::new().mode(RECORD_DIR_MODE).create(dir) {
        Ok(()) => Ok(RecordWrite::Written),
        // Another launcher created it between the check and the create.
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && dir.is_dir() => {
            Ok(RecordWrite::Written)
        }
        Err(e) => Err(io_error("create directory", dir, &e)),
    }
}

/// Opens `path` for appending, creating it with mode `0600` when missing.
/// Existing content is kept.
fn open_append(path: &Path) -> Result<Option<std::fs::File>, PawError> {
    if is_symlink(path) {
        return Ok(None);
    }
    std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .mode(RECORD_FILE_MODE)
        .open(path)
        .map(Some)
        .map_err(|e| io_error("open", path, &e))
}

/// Creates `path` empty with mode `0600` when it does not exist, so a later
/// writer that would use the umask (the terminal's `cat >>`) appends to an
/// owner-only file. Existing content is kept.
///
/// # Errors
/// Returns [`PawError::SessionError`] when the file cannot be created.
pub fn create_private_file(path: &Path) -> Result<RecordWrite, PawError> {
    Ok(match open_append(path)? {
        Some(_) => RecordWrite::Written,
        None => RecordWrite::RefusedSymlink,
    })
}

/// Appends `bytes` to `path`, creating it with mode `0600` when missing.
///
/// # Errors
/// Returns [`PawError::SessionError`] when the file cannot be opened or
/// written.
pub fn append_private(path: &Path, bytes: &[u8]) -> Result<RecordWrite, PawError> {
    let Some(mut file) = open_append(path)? else {
        return Ok(RecordWrite::RefusedSymlink);
    };
    file.write_all(bytes)
        .map_err(|e| io_error("write", path, &e))?;
    Ok(RecordWrite::Written)
}

/// Replaces `path` with `bytes` atomically: the bytes go to a `0600`
/// temporary file beside it, which is then renamed over `path`, so a reader
/// never sees a torn file.
///
/// # Errors
/// Returns [`PawError::SessionError`] when the temporary file cannot be
/// written or renamed.
pub fn write_private_atomic(path: &Path, bytes: &[u8]) -> Result<RecordWrite, PawError> {
    if is_symlink(path) {
        return Ok(RecordWrite::RefusedSymlink);
    }
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!(".{file_name}.{}.tmp", std::process::id()));
    // A stale temporary from a crashed writer is replaced, never followed.
    if is_symlink(&tmp) || tmp.exists() {
        std::fs::remove_file(&tmp).map_err(|e| io_error("remove", &tmp, &e))?;
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(RECORD_FILE_MODE)
        .open(&tmp)
        .map_err(|e| io_error("create", &tmp, &e))?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|e| io_error("write", &tmp, &e))?;
    std::fs::rename(&tmp, path).map_err(|e| io_error("replace", path, &e))?;
    Ok(RecordWrite::Written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use tempfile::TempDir;

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn record_paths_are_created_owner_only() {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join("logs/rec");
        assert_eq!(ensure_private_dir(&dir).unwrap(), RecordWrite::Written);
        assert_eq!(mode(&dir), 0o700);

        let capture = dir.join("main.log");
        let events = dir.join("events.jsonl");
        let manifest = dir.join("manifest.json");
        create_private_file(&capture).unwrap();
        append_private(&events, b"{}\n").unwrap();
        write_private_atomic(&manifest, b"{}").unwrap();
        for file in [&capture, &events, &manifest] {
            assert_eq!(mode(file), 0o600, "{}", file.display());
        }
    }

    #[test]
    fn existing_content_is_kept_or_replaced_as_each_writer_promises() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("f");
        append_private(&path, b"a").unwrap();
        create_private_file(&path).unwrap();
        append_private(&path, b"b").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "ab");
        write_private_atomic(&path, b"c").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "c");
        // No temporary file is left behind.
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[test]
    fn existing_directory_is_reused() {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join("rec");
        ensure_private_dir(&dir).unwrap();
        std::fs::write(dir.join("keep"), "x").unwrap();
        assert_eq!(ensure_private_dir(&dir).unwrap(), RecordWrite::Written);
        assert!(dir.join("keep").exists());
    }

    #[test]
    fn symlinked_record_paths_are_refused_and_left_unchanged() {
        let tmp = TempDir::new().unwrap();
        let target = tmp.path().join("outside");
        std::fs::write(&target, "secret").unwrap();
        let target_dir = tmp.path().join("outside-dir");
        std::fs::create_dir(&target_dir).unwrap();

        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let dir_link = tmp.path().join("dir-link");
        std::os::unix::fs::symlink(&target_dir, &dir_link).unwrap();

        for result in [
            create_private_file(&link),
            append_private(&link, b"x"),
            write_private_atomic(&link, b"x"),
            ensure_private_dir(&dir_link),
        ] {
            assert_eq!(result.unwrap(), RecordWrite::RefusedSymlink);
        }
        assert!(is_symlink(&link));
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "secret");
        assert_eq!(std::fs::read_dir(&target_dir).unwrap().count(), 0);
    }
}
