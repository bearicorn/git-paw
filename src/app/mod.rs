//! Use cases: each reads facts through the ports, asks `core/` what to do,
//! carries it out and saves state.

pub mod clean;
pub mod config_check;
pub mod doctor;
pub mod help;
pub mod init;
pub mod land;
pub mod provision;
pub mod records;
pub mod status;
pub mod verify;

use std::path::{Path, PathBuf};

use crate::adapters::clock_sys::SystemClock;
use crate::adapters::git_cli::SystemGit;
use crate::adapters::procs_unix::UnixProcs;
use crate::adapters::store_fs::FsStore;
use crate::cli::output::Output;
use crate::config::load::{LoadFrom, Loaded, load, state_dir};
use crate::error::{PawError, Result};
use crate::ports::{Clock, Git, Procs, Store};

/// The oldest git git-paw runs with, for `git merge-tree --write-tree`.
pub const MIN_GIT: (u32, u32, u32) = (2, 38, 0);

/// Everything a use case works with.
pub struct Env {
    /// Git, run in the main checkout.
    pub git: Box<dyn Git>,
    /// Processes.
    pub procs: Box<dyn Procs>,
    /// The repository's state folder.
    pub store: Box<dyn Store>,
    /// The clock.
    pub clock: Box<dyn Clock>,
    /// The main checkout.
    pub main: PathBuf,
    /// Where the command was run.
    pub cwd: PathBuf,
    /// The config.
    pub loaded: Loaded,
}

/// Refuses a git older than [`MIN_GIT`], naming the version found.
pub fn check_git_version(v: (u32, u32, u32)) -> Result<()> {
    if v < MIN_GIT {
        return Err(PawError::refused(format!(
            "git {}.{}.{} is older than 2.38, which git-paw needs for `git merge-tree --write-tree`; upgrade git (Ubuntu 22.04 ships 2.34: install a newer one first, such as from the git-core PPA)",
            v.0, v.1, v.2
        )));
    }
    Ok(())
}

/// Opens the repository the command runs in, with the real adapters.
pub fn open(catch_signals: bool) -> Result<Env> {
    let cwd = std::env::current_dir()?;
    let probe = SystemGit::new(&cwd);
    check_git_version(probe.version()?)?;
    let main = probe.main_checkout(&cwd)?;
    let git = SystemGit::new(&main);
    let loaded = load(&git, &LoadFrom::standard(&main))?;
    let procs = if catch_signals {
        UnixProcs::catching_signals()?
    } else {
        UnixProcs::new()
    };
    Ok(Env {
        git: Box::new(git),
        procs: Box::new(procs),
        store: Box::new(FsStore::new(state_dir(&main))),
        clock: Box::new(SystemClock),
        main,
        cwd,
        loaded,
    })
}

impl Env {
    /// Prints the config's notices: on stderr, with the version 2 one at
    /// most once a day.
    pub fn print_notes(&self, out: &mut Output) {
        for n in &self.loaded.notes {
            if n.contains("version 2 config, skipped") && !records::once_a_day(self, "v2-base") {
                continue;
            }
            out.note(&format!("note: {n}"));
        }
    }

    /// The worktree folder git-paw makes worktrees in, relative paths taken
    /// from the main checkout.
    pub fn abs(&self, p: &str) -> PathBuf {
        let path = Path::new(p);
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.main.join(path)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_git_older_than_2_38() {
        assert!(check_git_version((2, 34, 1)).is_err());
        assert!(check_git_version((2, 38, 0)).is_ok());
        assert!(check_git_version((3, 0, 0)).is_ok());
        let msg = check_git_version((2, 34, 1)).unwrap_err().to_string();
        assert!(msg.contains("2.34.1") && msg.contains("2.38"), "{msg}");
    }
}
