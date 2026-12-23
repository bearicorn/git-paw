//! The [`Files`] port over the local file system.

use std::path::{Path, PathBuf};

use crate::error::{PawError, Result};
use crate::ports::Files;

/// Files on the local disk.
pub struct FsFiles;

/// Whether the folder `rel` is in, as far as it exists, is really under
/// `root`: a branch's own `conf -> ~/.config` leads out of it.
fn within(root: &Path, rel: &str) -> bool {
    let Ok(top) = root.canonicalize() else {
        // Not there yet, so there is no link in it.
        return true;
    };
    let path = root.join(rel);
    path.ancestors()
        .skip(1)
        .find(|d| d.symlink_metadata().is_ok())
        .and_then(|d| d.canonicalize().ok())
        .is_some_and(|d| d.starts_with(&top))
}

/// Makes the folder for `rel` in a folder and gives the file's path there;
/// refuses one a symlink leads out of it.
fn inside(root: &Path, rel: &str) -> Result<PathBuf> {
    let path = root.join(rel);
    if !within(root, rel) {
        return Err(PawError::refused(format!(
            "{} leads out of {} through a symlink; git-paw does not write there",
            path.display(),
            root.display()
        )));
    }
    std::fs::create_dir_all(path.parent().unwrap_or(root))?;
    Ok(path)
}

impl Files for FsFiles {
    fn read_file(&self, wt: &Path, rel: &str) -> Result<Option<String>> {
        match std::fs::read_to_string(wt.join(rel)) {
            Ok(t) => Ok(Some(t)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(PawError::failed(format!("{}: {e}", wt.join(rel).display()))),
        }
    }

    fn write_file(&self, wt: &Path, rel: &str, text: &str) -> Result<()> {
        let path = inside(wt, rel)?;
        if path
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink())
        {
            return Err(PawError::refused(format!(
                "{} is a symlink; git-paw does not write through one",
                path.display()
            )));
        }
        std::fs::write(&path, text)?;
        Ok(())
    }

    fn copy_file(&self, from: &Path, to: &Path, rel: &str) -> Result<bool> {
        let src = from.join(rel);
        if !src.is_file() {
            return Ok(false);
        }
        let dst = inside(to, rel)?;
        match dst.symlink_metadata() {
            // Copying onto a link would write to what it points at, such as
            // the main checkout's own file.
            Ok(m) if m.file_type().is_symlink() => std::fs::remove_file(&dst)?,
            // Edited there since, or the branch's own.
            Ok(_) => return Ok(false),
            Err(_) => {}
        }
        std::fs::copy(&src, &dst)?;
        Ok(true)
    }

    fn link_shared(&self, main: &Path, wt: &Path, rel: &str) -> Result<bool> {
        let src = main.join(rel);
        let dst = wt.join(rel);
        if !src.exists() {
            return Ok(false);
        }
        if let Ok(m) = dst.symlink_metadata() {
            // Reached through another link, it isn't the worktree's own.
            return Ok(m.file_type().is_symlink() && within(wt, rel));
        }
        std::os::unix::fs::symlink(&src, inside(wt, rel)?)?;
        Ok(true)
    }

    fn unlink_shared(&self, wt: &Path, rel: &str) -> Result<()> {
        let dst = wt.join(rel);
        if within(wt, rel)
            && dst
                .symlink_metadata()
                .is_ok_and(|m| m.file_type().is_symlink())
        {
            std::fs::remove_file(&dst)?;
        }
        Ok(())
    }

    fn within(&self, dir: &Path, rel: &str) -> bool {
        within(dir, rel)
    }

    fn exists(&self, path: &Path) -> bool {
        path.exists()
    }

    fn list_dir(&self, dir: &Path) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
            .map(|rd| rd.filter_map(|e| e.ok().map(|e| e.path())).collect())
            .unwrap_or_default();
        out.sort();
        out
    }

    fn remove_path(&self, path: &Path) -> Result<()> {
        match path.symlink_metadata() {
            Ok(m) if m.is_dir() => std::fs::remove_dir_all(path)?,
            Ok(_) => std::fs::remove_file(path)?,
            Err(_) => {}
        }
        Ok(())
    }

    fn make_executable(&self, path: &Path) -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    /// A main checkout with a `.env`, a worktree, and a folder outside both.
    fn folders() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let [main, wt, out] = ["main", "wt", "out"].map(|n| tmp.path().join(n));
        for d in [&main, &wt, &out] {
            std::fs::create_dir(d).unwrap();
        }
        std::fs::write(main.join(".env"), "KEY=1\n").unwrap();
        (tmp, main, wt, out)
    }

    #[test]
    fn a_copy_replaces_a_link_and_leaves_what_it_points_at() {
        let (_tmp, main, wt, out) = folders();
        let theirs = out.join("zshrc");
        std::fs::write(&theirs, "mine\n").unwrap();
        for target in [main.join(".env"), theirs.clone()] {
            symlink(&target, wt.join(".env")).unwrap();
            assert!(FsFiles.copy_file(&main, &wt, ".env").unwrap());
            assert!(!wt.join(".env").symlink_metadata().unwrap().is_symlink());
            std::fs::remove_file(wt.join(".env")).unwrap();
        }
        assert_eq!(
            std::fs::read_to_string(main.join(".env")).unwrap(),
            "KEY=1\n"
        );
        assert_eq!(std::fs::read_to_string(theirs).unwrap(), "mine\n");
    }

    #[test]
    fn a_file_already_in_the_worktree_stays_as_it_is() {
        let (_tmp, main, wt, _out) = folders();
        std::fs::write(wt.join(".env"), "KEY=edited\n").unwrap();
        assert!(!FsFiles.copy_file(&main, &wt, ".env").unwrap());
        assert_eq!(
            std::fs::read_to_string(wt.join(".env")).unwrap(),
            "KEY=edited\n"
        );
    }

    #[test]
    fn nothing_is_put_through_a_folder_that_leads_out_of_the_worktree() {
        let (_tmp, main, wt, out) = folders();
        std::fs::create_dir_all(main.join("conf/cache")).unwrap();
        std::fs::write(main.join("conf/.env"), "KEY=1\n").unwrap();
        symlink(&out, wt.join("conf")).unwrap();
        let err = FsFiles.copy_file(&main, &wt, "conf/.env").unwrap_err();
        assert!(err.to_string().contains("through a symlink"), "{err}");
        assert!(FsFiles.link_shared(&main, &wt, "conf/cache").is_err());
        assert!(FsFiles.write_file(&wt, "conf/x", "x\n").is_err());
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 0);
    }

    #[test]
    fn a_link_outside_the_worktree_is_neither_taken_for_a_shared_one_nor_removed() {
        let (_tmp, main, wt, out) = folders();
        std::fs::create_dir_all(main.join("packages/cache")).unwrap();
        std::fs::create_dir(out.join("real")).unwrap();
        symlink(out.join("real"), out.join("cache")).unwrap();
        symlink(&out, wt.join("packages")).unwrap();
        assert!(!FsFiles.link_shared(&main, &wt, "packages/cache").unwrap());
        FsFiles.unlink_shared(&wt, "packages/cache").unwrap();
        assert!(out.join("cache").is_symlink());
    }
}
