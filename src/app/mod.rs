//! Use cases: each reads facts through the ports, asks `core/` what to do,
//! carries it out and saves state.
//!
//! A use case gets an [`Env`] and an [`Output`] from its caller and builds
//! neither: `cli/` wires the system adapters, and a test hands it fakes.

pub mod checks;
pub mod clean;
pub mod config_check;
pub mod deleted;
pub mod doctor;
pub mod guards;
pub mod help;
pub mod init;
pub mod land;
pub mod leftovers;
pub mod provision;
pub mod records;
pub mod status;
pub mod verify;
pub mod worktree;

use std::cell::Cell;
use std::path::{Path, PathBuf};

use crate::config::load::{LoadFrom, Loaded, Places, load};
use crate::error::{PawError, Result};
use crate::output::Output;
use crate::ports::{Ask, Clock, Files, Git, Procs, Store};

/// The oldest git git-paw runs with, for `git merge-tree --write-tree`.
pub const MIN_GIT: (u32, u32, u32) = (2, 38, 0);

/// Everything a use case works with.
pub struct Env {
    /// Git, run in the main checkout.
    pub git: Box<dyn Git>,
    /// Files in worktrees and git-paw's folders.
    pub files: Box<dyn Files>,
    /// Processes.
    pub procs: Box<dyn Procs>,
    /// The repository's state folder.
    pub store: Box<dyn Store>,
    /// The clock.
    pub clock: Box<dyn Clock>,
    /// The person at the terminal.
    pub ask: Box<dyn Ask>,
    /// The user's config and state folders.
    pub places: Places,
    /// The main checkout.
    pub main: PathBuf,
    /// The folder its records and local config go by: the main checkout, or a
    /// bare repository itself.
    pub home: PathBuf,
    /// Where the command was run.
    pub cwd: PathBuf,
    /// The config.
    pub loaded: Loaded,
    /// A host command ran out of time: the rest of this run doesn't wait for
    /// the host again. Nothing clears it: a command that goes on running needs
    /// a new `Env`, or has to clear it, for each round.
    pub host_silent: Cell<bool>,
}

/// The ports an [`Env`] is built from; the store is made once the main
/// checkout is known.
pub struct Ports {
    /// Git, run in the main checkout.
    pub git: Box<dyn Git>,
    /// Files.
    pub files: Box<dyn Files>,
    /// Processes.
    pub procs: Box<dyn Procs>,
    /// The clock.
    pub clock: Box<dyn Clock>,
    /// The person at the terminal.
    pub ask: Box<dyn Ask>,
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

impl Env {
    /// An environment for the repository with this main checkout and
    /// [`Env::home`]: reads its config through `ports.git`.
    pub fn new(
        ports: Ports,
        store: Box<dyn Store>,
        places: Places,
        (main, home): (PathBuf, PathBuf),
        cwd: PathBuf,
    ) -> Result<Env> {
        let from = LoadFrom::standard(&main, &home, &places);
        let loaded = load(&*ports.git, &from)?;
        Ok(Env {
            git: ports.git,
            files: ports.files,
            procs: ports.procs,
            store,
            clock: ports.clock,
            ask: ports.ask,
            places,
            main,
            home,
            cwd,
            loaded,
            host_silent: Cell::new(false),
        })
    }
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

    /// The real path of a worktree git-paw makes, relative ones taken from the
    /// main checkout: without `..` or a symlink, as git lists it, so a record
    /// and git's own list always name the same folder.
    pub fn abs(&self, p: &str) -> PathBuf {
        Self::real(&self.main.join(p))
    }

    /// A path without `..` or a symlink, whether all of it exists or not.
    pub fn real(path: &Path) -> PathBuf {
        let real = path
            .ancestors()
            .find_map(|a| Some((a, a.canonicalize().ok()?)));
        match real {
            Some((there, real)) => match path.strip_prefix(there) {
                Ok(rest) if rest.as_os_str().is_empty() => real,
                Ok(rest) => real.join(rest),
                Err(_) => path.to_path_buf(),
            },
            None => path.to_path_buf(),
        }
    }
}

impl Env {
    /// A local branch's tip. It goes by the list of branches: a disk that
    /// doesn't tell `Feat/x` from `feat/x` would find one under both names.
    pub fn tip_of(&self, branch: &str) -> Result<Option<crate::ports::Sha>> {
        let all = self.git.branches()?;
        Ok(all.into_iter().find(|b| b.name == branch).map(|b| b.tip))
    }

    /// The worktree the command runs in.
    pub fn here(&self) -> Result<Option<crate::ports::WorktreeEntry>> {
        let here = self.cwd.canonicalize().unwrap_or_else(|_| self.cwd.clone());
        Ok(self
            .git
            .worktrees()?
            .into_iter()
            .filter(|w| here.starts_with(w.path.canonicalize().unwrap_or_else(|_| w.path.clone())))
            .max_by_key(|w| w.path.as_os_str().len()))
    }

    /// The branch checked out where the command runs.
    pub fn current_branch(&self) -> Result<String> {
        self.here()?
            .and_then(|w| w.branch)
            .ok_or_else(|| PawError::refused("no branch is checked out here; name the branches"))
    }

    /// A branch's type: the one `provision` recorded, else the one its name
    /// matches. `Err` lists the types when several match.
    pub fn kind_of(
        &self,
        branch: &str,
    ) -> Result<std::result::Result<Option<String>, Vec<String>>> {
        let recorded = records::Worktrees::load(&*self.store)?
            .for_branch(branch)
            .and_then(|w| w.kind.clone());
        if recorded.is_some() {
            return Ok(Ok(recorded));
        }
        Ok(match self.loaded.config.type_of(branch) {
            crate::config::TypeMatch::One(t, _) => Ok(Some(t)),
            crate::config::TypeMatch::None => Ok(None),
            crate::config::TypeMatch::Several(list) => Err(list),
        })
    }

    /// `{target}`, `{base}` and `{name}` for a branch's checks.
    pub fn check_vars(
        &self,
        branch: &str,
        kind: Option<&str>,
        target: &str,
    ) -> crate::config::template::Vars {
        let mut vars = crate::config::template::Vars::new();
        let name = kind
            .and_then(|k| self.loaded.config.branches.get(k))
            .and_then(|b| b.name.as_deref())
            .and_then(|t| crate::config::template_name(t, branch))
            .unwrap_or_else(|| branch.to_string());
        vars.insert("target", target.to_string());
        vars.insert(
            "base",
            self.loaded
                .base
                .as_ref()
                .map_or_else(String::new, |b| b.name.clone()),
        );
        vars.insert("name", name);
        vars
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_oldest_git_that_will_do_is_2_38() {
        assert!(check_git_version((2, 34, 1)).is_err());
        assert!(check_git_version((2, 38, 0)).is_ok());
        assert!(check_git_version((3, 0, 0)).is_ok());
        let msg = check_git_version((2, 34, 1)).unwrap_err().to_string();
        assert!(msg.contains("2.34.1") && msg.contains("2.38"), "{msg}");
    }
}
