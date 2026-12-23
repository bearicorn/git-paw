//! The four ports: everything outside git-paw goes through one of these.
//!
//! `core/` never uses them; `app/` reaches git, processes, state files and the
//! clock only through them; `adapters/` implements them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::error::Result;

/// A commit id.
pub type Sha = String;

/// One linked or main worktree, as `git worktree list --porcelain` reports it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WorktreeEntry {
    /// Its folder.
    pub path: PathBuf,
    /// The commit checked out.
    pub head: Option<Sha>,
    /// The branch checked out, without `refs/heads/`.
    pub branch: Option<String>,
    /// Whether this is the main checkout.
    pub main: bool,
    /// Whether git can prune it (its folder is gone).
    pub prunable: bool,
}

/// A local branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchInfo {
    /// Its name, without `refs/heads/`.
    pub name: String,
    /// Its tip.
    pub tip: Sha,
    /// Its upstream, such as `origin/feat/x`, when one is set.
    pub upstream: Option<String>,
}

/// What an in-memory merge of two commits found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeTree {
    /// The paths that conflict; empty when the merge is clean.
    pub conflicts: Vec<String>,
}

/// How a rebase ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RebaseOutcome {
    /// Done; the branch is at this commit.
    Done(Sha),
    /// Stopped on a conflict in these paths, with the rebase still in progress.
    Conflict(Vec<String>),
}

/// How to push.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lease {
    /// A plain push, which git refuses unless it fast-forwards.
    None,
    /// A force-push only while the remote branch is at this commit
    /// (`--force-with-lease=<branch>:<sha>`); `None` means it must not exist.
    Expect(Option<Sha>),
}

/// The git port.
pub trait Git {
    /// The installed git's version.
    fn version(&self) -> Result<(u32, u32, u32)>;
    /// The main checkout of the repository containing `dir`.
    fn main_checkout(&self, dir: &Path) -> Result<PathBuf>;
    /// The repository's shared git folder.
    fn common_dir(&self) -> Result<PathBuf>;
    /// The git folder of the worktree at `wt`.
    fn git_dir(&self, wt: &Path) -> Result<PathBuf>;
    /// The commit `rev` names, if any.
    fn tip(&self, rev: &str) -> Result<Option<Sha>>;
    /// Whether `ancestor` is in `rev`'s history.
    fn is_ancestor(&self, ancestor: &str, rev: &str) -> Result<bool>;
    /// The best common ancestor of two commits.
    fn merge_base(&self, a: &str, b: &str) -> Result<Option<Sha>>;
    /// Commits in `b` not in `a`, and in `a` not in `b`.
    fn ahead_behind(&self, a: &str, b: &str) -> Result<(usize, usize)>;
    /// An in-memory merge of two commits (`git merge-tree --write-tree`).
    fn merge_tree(&self, a: &str, b: &str) -> Result<MergeTree>;
    /// A file's content at a revision.
    fn show_file(&self, rev: &str, path: &str) -> Result<Option<String>>;
    /// Paths that differ between two revisions.
    fn changed_paths(&self, a: &str, b: &str) -> Result<Vec<String>>;
    /// Local branches.
    fn branches(&self) -> Result<Vec<BranchInfo>>;
    /// The remotes.
    fn remotes(&self) -> Result<Vec<String>>;
    /// The branch `refs/remotes/<remote>/HEAD` points at, without the remote.
    fn remote_default(&self, remote: &str) -> Result<Option<String>>;
    /// Fetches branches from a remote; missing remote branches are not an error.
    fn fetch(&self, remote: &str, branches: &[String]) -> Result<()>;
    /// The worktrees git knows.
    fn worktrees(&self) -> Result<Vec<WorktreeEntry>>;
    /// Adds a worktree: for an existing branch, a new branch from `start`, or
    /// a detached one at `start` when `branch` is `None`.
    fn worktree_add(&self, path: &Path, branch: Option<&str>, start: Option<&str>) -> Result<()>;
    /// Removes a worktree.
    fn worktree_remove(&self, path: &Path, force: bool) -> Result<()>;
    /// Prunes entries whose folders are gone.
    fn worktree_prune(&self) -> Result<()>;
    /// `git status --porcelain` paths in a worktree, ignored files left out.
    fn dirty_paths(&self, wt: &Path) -> Result<Vec<String>>;
    /// Rebases the branch checked out in `wt` onto `onto`; with `upstream`,
    /// only the commits after it (`git rebase --onto`).
    fn rebase(&self, wt: &Path, onto: &str, upstream: Option<&str>) -> Result<RebaseOutcome>;
    /// Stages files and continues a stopped rebase.
    fn rebase_continue(&self, wt: &Path, paths: &[String]) -> Result<RebaseOutcome>;
    /// Aborts a rebase in progress.
    fn rebase_abort(&self, wt: &Path) -> Result<()>;
    /// Whether a rebase is in progress in `wt`.
    fn rebase_in_progress(&self, wt: &Path) -> Result<bool>;
    /// Moves the checked-out branch (or detached head) and the files in `wt`
    /// to `rev`.
    fn reset_hard(&self, wt: &Path, rev: &str) -> Result<()>;
    /// Detaches `wt` at `rev`.
    fn checkout_detached(&self, wt: &Path, rev: &str) -> Result<()>;
    /// Fast-forwards the branch checked out in `wt` to `rev`.
    fn merge_ff(&self, wt: &Path, rev: &str) -> Result<()>;
    /// Sets a ref, only if it is still at `expect` when given.
    fn update_ref(&self, name: &str, new: &str, expect: Option<&str>) -> Result<()>;
    /// Deletes a ref.
    fn delete_ref(&self, name: &str) -> Result<()>;
    /// Creates a branch at `start`.
    fn create_branch(&self, name: &str, start: &str) -> Result<()>;
    /// Deletes a local branch.
    fn delete_branch(&self, name: &str) -> Result<()>;
    /// Pushes `branch` to `remote`, setting its upstream when asked.
    fn push(
        &self,
        remote: &str,
        branch: &str,
        sha: &str,
        lease: &Lease,
        upstream: bool,
    ) -> Result<()>;
    /// Deletes a branch on a remote, only while it is at `expect`.
    fn delete_remote_branch(&self, remote: &str, branch: &str, expect: &str) -> Result<()>;
    /// A git config value.
    fn config_get(&self, key: &str) -> Result<Option<String>>;
    /// Sets a config value, in the repository or (`worktree`) for one worktree.
    fn config_set(&self, key: &str, value: &str, worktree: Option<&Path>) -> Result<()>;
}

/// Options for running one program.
#[derive(Debug, Clone, Default)]
pub struct RunOpts {
    /// Working directory.
    pub cwd: Option<PathBuf>,
    /// Extra environment.
    pub env: BTreeMap<String, String>,
    /// Text written to its stdin; empty stdin otherwise.
    pub stdin: Option<String>,
    /// Killed with its whole process group once this much awake time passed.
    pub timeout: Option<Duration>,
    /// Where its combined output goes, besides being returned.
    pub log: Option<PathBuf>,
    /// Pass stdin, stdout and stderr through to the terminal instead.
    pub inherit: bool,
}

/// What a program did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunOutput {
    /// Its exit code; `None` when a signal ended it.
    pub code: Option<i32>,
    /// Its stdout.
    pub stdout: String,
    /// Its stderr.
    pub stderr: String,
    /// Whether it was killed for passing its timeout.
    pub timed_out: bool,
    /// How long it ran.
    pub elapsed: Duration,
}

impl RunOutput {
    /// Whether it exited 0.
    pub fn ok(&self) -> bool {
        self.code == Some(0) && !self.timed_out
    }
}

/// A process found working inside a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcInfo {
    /// Its pid.
    pub pid: u32,
    /// Its command name.
    pub name: String,
}

/// What a lookup of processes working inside a folder found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Activity {
    /// These processes have their working directory in the folder or below.
    Found(Vec<ProcInfo>),
    /// None do.
    NoneFound,
    /// The lookup failed, for this reason.
    Unknown(String),
}

/// The process port.
pub trait Procs {
    /// Runs a program and waits for it.
    fn run(&self, argv: &[String], opts: &RunOpts) -> Result<RunOutput>;
    /// The full path of a program on `PATH`, or the path itself when it
    /// contains a `/` and exists.
    fn which(&self, program: &str) -> Option<PathBuf>;
    /// The person's processes, other than git-paw and its children, whose
    /// working directory is `dir` or below it.
    fn working_under(&self, dir: &Path) -> Activity;
    /// The signal that asked git-paw to stop, if one arrived.
    fn interrupted(&self) -> Option<i32>;
}

/// A held lock; dropping it releases it.
pub trait LockGuard {}

/// The state port: files under the repository's state folder, by relative
/// path.
pub trait Store {
    /// The state folder.
    fn root(&self) -> &Path;
    /// A file's bytes, if it exists.
    fn read(&self, rel: &str) -> Result<Option<String>>;
    /// Writes a file atomically (temporary file, fsync, rename).
    fn write(&self, rel: &str, text: &str) -> Result<()>;
    /// Appends one whole line.
    fn append(&self, rel: &str, line: &str) -> Result<()>;
    /// Removes a file or folder; a missing one is not an error.
    fn remove(&self, rel: &str) -> Result<()>;
    /// File names in a folder, sorted.
    fn list(&self, rel: &str) -> Result<Vec<String>>;
    /// Takes the named lock, waiting up to `wait`; fails naming its holder.
    fn lock(&self, name: &str, wait: Duration) -> Result<Box<dyn LockGuard>>;
}

/// The clock port.
pub trait Clock {
    /// Seconds since the Unix epoch.
    fn now(&self) -> u64;
    /// Time the machine has been awake, which stops while it sleeps.
    fn awake(&self) -> Duration;
}
