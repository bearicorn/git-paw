//! The ports: everything outside git-paw goes through one of these.
//!
//! `core/` never uses them; `app/` reaches git, worktree files, processes,
//! state, the clock and the person at the terminal only through them;
//! `adapters/` implements them, and `cli/` wires the adapters together, so a
//! test can hand a use case fakes instead.

use std::collections::{BTreeMap, BTreeSet};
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
    /// The branch a rebase or bisect stopped in it belongs to: nothing is
    /// checked out there meanwhile, and git keeps the branch for it.
    pub stopped: Option<String>,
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
    /// The merged tree's id, when the merge is clean.
    pub tree: Option<Sha>,
}

/// How a rebase ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RebaseOutcome {
    /// Done; the branch is at this commit.
    Done(Sha),
    /// Stopped on a conflict in these paths, with the rebase still in progress.
    Conflict(Vec<String>),
    /// Stopped by anything else, such as a hook or a commit signer that
    /// failed; git's own words.
    Failed(String),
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

/// What moved a branch to a tip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Move {
    /// A commit made on it.
    Made,
    /// A rebase of its commits onto this one.
    Rebased(Sha),
    /// Its commits were written anew, onto what the log doesn't say, such as by
    /// the `--update-refs` of a rebase of another branch, or by another tool.
    Rewritten,
    /// The branch was made there, from what this names.
    Started(String),
    /// Anything else, to a commit that was there already.
    Other,
}

/// The tips a branch had that a rebase or an amend replaced since.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Past {
    /// All of them and those before, newest first.
    pub tips: Vec<Sha>,
    /// The ones of its own that were amended, each with what it became.
    pub amended: BTreeMap<Sha, Sha>,
    /// The ones made here that a reset took off it since, and the one it was
    /// only started at when that was amended.
    pub undone: BTreeSet<Sha>,
    /// Every tip that was the branch's own work: committed or rebased there, or
    /// fetched as its remote copy.
    pub own: BTreeSet<Sha>,
    /// Those of them committed or rebased here: a tip it started from or fetched
    /// may be the work of the branch it was made on elsewhere.
    pub made: BTreeSet<Sha>,
    /// The tip before its last rebase, and the commit that put it on.
    pub rebased: Option<(Sha, Sha)>,
    /// The tips of its own before each of its rebases, and before a reset to a
    /// newer remote copy of it.
    pub moved: BTreeSet<Sha>,
}

impl Past {
    /// Whether a branch with the past `other` that has `sha` has it from this
    /// one: it was this one's own work, and that one didn't make it itself.
    #[must_use]
    pub fn lent(&self, sha: &str, other: Option<&Past>) -> bool {
        self.own.contains(sha) && !other.is_some_and(|o| o.made.contains(sha))
    }
}

/// A commit and who made it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Authored {
    /// Its id.
    pub sha: Sha,
    /// Who made it, when and its subject: an amended or rebased one keeps those.
    pub by: String,
    /// Whether it is a merge commit.
    pub merge: bool,
}

/// The git port.
pub trait Git {
    /// The installed git's version.
    fn version(&self) -> Result<(u32, u32, u32)>;
    /// The main checkout of the repository containing `dir`, and the folder
    /// its records go by. They are the same one, but for a bare repository
    /// with worktrees: the worktree with the default branch, which may move,
    /// and the repository itself.
    fn main_checkout(&self, dir: &Path) -> Result<(PathBuf, PathBuf)>;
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
    /// Each path that differs, after how many lines it gains and loses.
    fn line_counts(&self, a: &str, b: &str) -> Result<Vec<String>>;
    /// Paths in one commit that another lacks, renamed ones included.
    fn deleted_paths(&self, a: &str, b: &str) -> Result<Vec<String>>;
    /// Local branches.
    fn branches(&self) -> Result<Vec<BranchInfo>>;
    /// The remotes.
    fn remotes(&self) -> Result<Vec<String>>;
    /// The branch `refs/remotes/<remote>/HEAD` points at, without the remote.
    fn remote_default(&self, remote: &str) -> Result<Option<String>>;
    /// Fetches branches from a remote. One the remote no longer has is not an
    /// error: its tracking ref goes, so nothing reads a stale copy.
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
    /// `git status --porcelain` paths in a worktree, ignored files left out,
    /// untracked ones only when asked.
    fn dirty_paths(&self, wt: &Path, untracked: bool) -> Result<Vec<String>>;
    /// Every uncommitted change in a worktree, also in submodules whose
    /// changes the project tells git to leave out.
    fn all_changes(&self, wt: &Path) -> Result<Vec<String>>;
    /// Rebases the branch checked out in `wt` onto `onto`; with `upstream`,
    /// only the commits after it (`git rebase --onto`).
    fn rebase(&self, wt: &Path, onto: &str, upstream: Option<&str>) -> Result<RebaseOutcome>;
    /// Stages files and continues a stopped rebase.
    fn rebase_continue(&self, wt: &Path, paths: &[String]) -> Result<RebaseOutcome>;
    /// Aborts a rebase in progress.
    fn rebase_abort(&self, wt: &Path) -> Result<()>;
    /// Whether someone resolved the conflict a rebase git-paw started stopped
    /// at in `wt`; none when no rebase is under way, or someone else's is.
    fn own_rebase(&self, wt: &Path) -> Result<Option<bool>>;
    /// The tip a branch had before the last thing that moved it, when that
    /// was a rebase of git-paw's.
    fn rebased_from(&self, branch: &str) -> Result<Option<Sha>>;
    /// Moves the checked-out branch and the files in `wt` to `rev`, keeping
    /// uncommitted changes; an error, with nothing moved, when one is in a
    /// file the move would change.
    fn reset_keep(&self, wt: &Path, rev: &str) -> Result<()>;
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
    /// How many commits `other` has that `have` lacks, as such or as the very
    /// same change under another id, one for one, leaving out those in `not`.
    fn lacking(&self, have: &str, other: &str, not: Option<&str>) -> Result<usize>;
    /// The commits of `rev` that none of `not` has and that make the very same
    /// change as one of `of`, each with that one, newest first.
    fn copies(&self, rev: &str, not: &[String], of: &[Sha]) -> Result<Vec<(Sha, Sha)>>;
    /// The commits of `rev` that none of `not` has, newest first.
    fn authored(&self, rev: &str, not: &[String]) -> Result<Vec<Authored>>;
    /// As [`Git::lacking`], but going by who made each commit, when and with
    /// what subject.
    fn dropped(&self, have: &str, other: &str, not: Option<&str>) -> Result<usize>;
    /// The commits that `git revert` undid in what `rev` has and `not` lacks, by
    /// what those commits say, unless that was reverted in turn.
    fn reverts(&self, rev: &str, not: &str) -> Result<Vec<Sha>>;
    /// The commit under the merges of commits in the history of a `known` one
    /// on top of `rev`, such as those a host's "update branch" button makes; a
    /// merge that holds anything else, like a conflict someone resolved, stays.
    fn under_merges_of(&self, rev: &str, known: &[Sha]) -> Result<Sha>;
    /// Whether `by` took in all of `rev`: some commit on its way since they
    /// parted has it, whatever came after.
    fn took_in(&self, by: &str, rev: &str) -> Result<bool>;
    /// Merges in `rev`'s history that none of `not` has and that hold something a
    /// clean merge of their parents wouldn't, such as a conflict someone
    /// resolved: a rebase drops it. Each with the paths; none when git can't
    /// redo the merge.
    fn own_merges(&self, rev: &str, not: &[String]) -> Result<Vec<(Sha, Vec<String>)>>;
    /// Local branches whose tip is in `rev`'s history.
    fn branches_within(&self, rev: &str) -> Result<Vec<String>>;
    /// The branches of `remote`, each with its tip, whose tip is in `rev`'s
    /// history and in that of none of `not`; those with the newest one first.
    fn copies_within(&self, remote: &str, rev: &str, not: &[String]) -> Result<Vec<(String, Sha)>>;
    /// A branch's log, newest first: each tip it had, and what moved it there.
    fn moves(&self, branch: &str) -> Result<Vec<(Sha, Move)>>;
    /// Per branch, the tips it had before a rebase or an amend, as its log has
    /// them. One it was put back on counts from there.
    fn past(&self) -> Result<BTreeMap<String, Past>>;
    /// A commit with the files of `onto` on top of both: a rebase that starts
    /// after it leaves out what either has.
    fn joined(&self, onto: &str, up: &str) -> Result<Sha>;
    /// The newest tip the ref `of` had, as far as its log goes, in `rev`'s history.
    fn fork_point(&self, of: &str, rev: &str) -> Result<Option<Sha>>;
    /// The commits of `rev` that none of `not` has.
    fn commits(&self, rev: &str, not: &[String]) -> Result<Vec<Sha>>;
    /// Local branches that hold any commit of `rev` that none of `not` has.
    fn sharing(&self, rev: &str, not: &[String]) -> Result<Vec<String>>;
    /// Pushes `sha` to `branch` on `remote`, and sets the branch's upstream.
    fn push(&self, remote: &str, branch: &str, sha: &str, lease: &Lease) -> Result<()>;
    /// Deletes a branch on a remote, only while it is at `expect`.
    fn delete_remote_branch(&self, remote: &str, branch: &str, expect: &str) -> Result<()>;
    /// A git config value.
    fn config_get(&self, key: &str) -> Result<Option<String>>;
    /// Sets a config value, in the repository or (`worktree`) for one worktree.
    fn config_set(&self, key: &str, value: &str, worktree: Option<&Path>) -> Result<()>;
    /// The three versions of a path a rebase stopped on: the common one, the
    /// one being rebased onto, and the branch's own.
    fn conflict_versions(&self, wt: &Path, path: &str) -> Result<[Option<String>; 3]>;

    /// Whether git ignores this path, relative to the main checkout.
    fn is_ignored(&self, rel: &str) -> Result<bool>;
    /// The files at these paths in `wt`, or below them, that git ignores.
    fn ignored_among(&self, wt: &Path, paths: &[String]) -> Result<Vec<String>>;
    /// Whether a branch, a remote's copy of one or a tag holds this commit.
    fn on_a_ref(&self, sha: &str) -> Result<bool>;
    /// The submodules `wt` has or had with commits none of their remotes has.
    fn unpushed_submodules(&self, wt: &Path) -> Result<Vec<String>>;
    /// Whether git tracks this file, or anything in this folder, in `wt`.
    fn tracks(&self, wt: &Path, rel: &str) -> Result<bool>;
    /// The newest change in a worktree, in seconds since the epoch: its
    /// index, its `HEAD` log, and every file `git status` lists.
    fn newest_change(&self, wt: &Path) -> Result<Option<u64>>;
    /// Whether git's index lock is in the worktree's git folder.
    fn index_locked(&self, wt: &Path) -> Result<bool>;
}

/// Files in worktrees and git-paw's own folders: env copies, shared links,
/// the managed `.env.local` block, resolved conflicts, `init`'s files and
/// what v0.23.0 left behind.
pub trait Files {
    /// A file's text, relative to a folder; none when it doesn't exist.
    fn read_file(&self, dir: &Path, rel: &str) -> Result<Option<String>>;
    /// Writes a file relative to a folder, making its folders, never
    /// through a symlink.
    fn write_file(&self, dir: &Path, rel: &str, text: &str) -> Result<()>;
    /// Copies a file into a worktree, in place of a link there and never
    /// through a folder that leads out of it; false when there is none, or
    /// the worktree has a real file there already.
    fn copy_file(&self, from: &Path, to: &Path, rel: &str) -> Result<bool>;
    /// Links `rel` in a worktree to the main checkout's copy; false when the
    /// main checkout has none or the worktree already has a real file there.
    fn link_shared(&self, main: &Path, wt: &Path, rel: &str) -> Result<bool>;
    /// Removes the links `link_shared` made.
    fn unlink_shared(&self, wt: &Path, rel: &str) -> Result<()>;
    /// Whether the folder `rel` is in is really under `dir`, with no symlink
    /// leading out of it on the way.
    fn within(&self, dir: &Path, rel: &str) -> bool;
    /// Whether a path exists.
    fn exists(&self, path: &Path) -> bool;
    /// The entries of a folder, sorted; none when it doesn't exist.
    fn list_dir(&self, dir: &Path) -> Vec<PathBuf>;
    /// Removes a file or a folder with what is in it; nothing when it's gone.
    fn remove_path(&self, path: &Path) -> Result<()>;
    /// Makes a file git-paw wrote executable by its owner only.
    fn make_executable(&self, path: &Path) -> Result<()>;
}

/// The person at the terminal, for the few questions git-paw asks.
pub trait Ask {
    /// Whether there is a person to ask: stdin and stderr are terminals.
    fn can_ask(&self) -> bool;
    /// A yes or no question; anything but yes is no.
    fn yes_no(&self, question: &str) -> bool;
    /// A numbered choice; `None` when the answer picks none.
    fn choice(&self, question: &str, options: &[&str]) -> Option<usize>;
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
    /// It undoes something: a signal doesn't keep it from running, and gives
    /// it a minute to end. Anything else stops at once, or never starts.
    pub cleanup: bool,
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
    /// This process's id, recorded in journals.
    fn own_pid(&self) -> u32;
    /// Whether a process with this id is running.
    fn pid_alive(&self, pid: u32) -> bool;
}

/// A held lock; dropping it releases it.
pub trait LockGuard {}

/// How long to wait for a lock that is held only while one small file is
/// written. A crashed holder releases its lock at once, so the wait is long
/// only on a machine so busy that other commands keep getting the lock first.
pub const SHORT_TURN: Duration = Duration::from_mins(1);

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
