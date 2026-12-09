//! Git operations.
//!
//! Validates git repositories, lists branches, creates and removes worktrees,
//! and derives worktree directory names from project and branch names.
//!
//! Every git invocation here goes through the [`CommandRunner`] seam. Each
//! public entry point keeps its original signature and delegates to a
//! `*_with(runner, …)` sibling wired to [`RealCommandRunner`], so callers are
//! untouched while the argv and the success/failure branches become assertable
//! without spawning a real `git` (`git-command-runner-seam` D1). The real runner
//! performs exactly what the previous inline `Command::new("git")` calls did.
//!
//! # Working directory
//!
//! Every call here targets a specific repository or worktree, which the inline
//! calls expressed as `Command::current_dir(<path>)`. [`CommandRunner`] models
//! only `(program, argv)`, so the same working directory is carried as a leading
//! `-C <path>` — git chdirs there before anything else, so the effective
//! behaviour (repo discovery, relative pathspecs, inherited env) is unchanged
//! (`git-command-runner-seam` D2). Paths enter argv via
//! [`Path::to_string_lossy`]; in practice every path git-paw handles is already
//! UTF-8, because the repository root it derives them from is itself decoded
//! lossily out of `git rev-parse --show-toplevel` in [`validate_repo`].

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use crate::command_runner::{CommandRunner, RealCommandRunner};
use crate::config::WorktreePlacement;
use crate::domain::WorktreePath;
use crate::error::PawError;
use crate::specs::{SpecEntry, SpecLocation};

/// Validates that the given path is inside a git repository.
///
/// Returns the absolute path to the repository root.
pub fn validate_repo(path: &Path) -> Result<PathBuf, PawError> {
    validate_repo_with(&RealCommandRunner, path)
}

/// [`validate_repo`] against an injected runner.
pub(crate) fn validate_repo_with(
    runner: &dyn CommandRunner,
    path: &Path,
) -> Result<PathBuf, PawError> {
    let cwd = path.to_string_lossy();
    let output = runner
        .run("git", &["-C", &cwd, "rev-parse", "--show-toplevel"])
        .map_err(|e| PawError::BranchError(format!("failed to run git: {e}")))?;

    if !output.success {
        return Err(PawError::NotAGitRepo);
    }

    let root = String::from_utf8_lossy(&output.stdout).trim().to_string();
    Ok(PathBuf::from(root))
}

/// Lists all branches (local and remote), deduplicated, sorted, with remote
/// prefixes stripped.
///
/// Remote branches like `origin/main` are included as `main`. If a branch
/// exists both locally and remotely, only one entry appears. `HEAD` pointers
/// are excluded.
pub fn list_branches(repo_root: &Path) -> Result<Vec<String>, PawError> {
    list_branches_with(&RealCommandRunner, repo_root)
}

/// [`list_branches`] against an injected runner.
pub(crate) fn list_branches_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
) -> Result<Vec<String>, PawError> {
    let cwd = repo_root.to_string_lossy();
    let output = runner
        .run(
            "git",
            &["-C", &cwd, "branch", "-a", "--format=%(refname:short)"],
        )
        .map_err(|e| PawError::BranchError(format!("failed to run git branch: {e}")))?;

    if !output.success {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(PawError::BranchError(format!(
            "git branch failed: {stderr}"
        )));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let branches: BTreeSet<String> = stdout
        .lines()
        .filter(|line| !line.trim().is_empty() && !line.contains("HEAD"))
        .map(|line| {
            // Strip remote prefix (e.g., "origin/main" -> "main")
            let mut branch_name = line.trim().to_string();

            // Handle full ref format: refs/remotes/origin/branch -> branch
            if let Some(stripped) = branch_name.strip_prefix("refs/remotes/") {
                branch_name = stripped.to_string();
            }
            // Handle short format: origin/branch -> branch
            if let Some(stripped) = branch_name.strip_prefix("origin/") {
                branch_name = stripped.to_string();
            }

            branch_name
        })
        .collect();

    // Remove duplicates that can arise from local+remote branches with same name
    let mut unique: Vec<String> = branches.into_iter().collect();
    unique.sort();
    Ok(unique)
}

/// Derives a worktree directory name from project and branch names.
///
/// The format is: `<project>-<branch>` with non-alphanumeric characters replaced by `-`.
pub fn worktree_dir_name(project: &str, branch: &str) -> String {
    let project_safe: String = project
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect();
    let branch_safe: String = branch
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect();
    format!("{project_safe}-{branch_safe}")
}

/// Derives the child-layout worktree slug from a branch name alone.
///
/// Replaces `/` with `-` and strips every character outside the safe set
/// of ASCII letters, digits, dot, dash, and underscore (`[A-Za-z0-9._-]`).
/// Unlike [`worktree_dir_name`] the project name is NOT prepended, because a
/// child worktree already lives under that project's `.git-paw/worktrees/`,
/// so the prefix would be redundant. Thus `feat/auth-flow` → `feat-auth-flow`
/// and `fix/issue#42` → `fix-issue42`.
#[must_use]
pub fn branch_slug(branch: &str) -> String {
    crate::domain::BranchName::new(branch)
        .worktree_slug()
        .into_string()
}

/// Returns the name of the default branch (usually "main" or "master").
///
/// The single resolver every launch path (`start`, resume, `add`, and the
/// rebase step) uses (GP-12), so none of them can disagree. Prefers
/// `refs/remotes/origin/HEAD` when set; when it is absent — a repository
/// with local commits but no configured remote HEAD — falls back
/// deterministically instead of aborting: a local `main`, else a local
/// `master`, else the checked-out branch. A launch that resolved a default
/// branch once therefore resolves the same one on resume in the same
/// repository state.
pub fn default_branch(repo_root: &Path) -> Result<String, PawError> {
    default_branch_with(&RealCommandRunner, repo_root)
}

/// [`default_branch`] against an injected runner.
pub(crate) fn default_branch_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
) -> Result<String, PawError> {
    let cwd = repo_root.to_string_lossy();
    let output = runner
        .run(
            "git",
            &["-C", &cwd, "symbolic-ref", "refs/remotes/origin/HEAD"],
        )
        .map_err(|e| PawError::BranchError(format!("failed to run git symbolic-ref: {e}")))?;

    if output.success {
        let ref_name = String::from_utf8_lossy(&output.stdout).trim().to_string();
        return match ref_name.strip_prefix("refs/remotes/origin/") {
            Some(branch) => Ok(branch.to_string()),
            None => Err(PawError::BranchError(format!(
                "unexpected ref format: {ref_name}"
            ))),
        };
    }

    // origin/HEAD is not set. Fall back deterministically rather than
    // aborting: a repository with local-only commits (no remote, or a
    // remote whose HEAD was never configured) otherwise fails resume even
    // though the first launch succeeded (GP-12).
    if branch_exists_locally_with(runner, repo_root, "main")? {
        return Ok("main".to_string());
    }
    if branch_exists_locally_with(runner, repo_root, "master")? {
        return Ok("master".to_string());
    }
    let checked_out = runner
        .run("git", &["-C", &cwd, "symbolic-ref", "--short", "HEAD"])
        .map_err(|e| PawError::BranchError(format!("failed to run git symbolic-ref: {e}")))?;
    if checked_out.success {
        let branch = String::from_utf8_lossy(&checked_out.stdout)
            .trim()
            .to_string();
        if !branch.is_empty() {
            return Ok(branch);
        }
    }

    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(PawError::BranchError(format!(
        "cannot resolve default branch: no origin/HEAD, no local main/master, \
         and no checked-out branch ({stderr})"
    )))
}

/// Whether `branch` exists as a local branch (`refs/heads/<branch>`).
fn branch_exists_locally_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    branch: &str,
) -> Result<bool, PawError> {
    let cwd = repo_root.to_string_lossy();
    let branch_ref = format!("refs/heads/{branch}");
    let output = runner
        .run("git", &["-C", &cwd, "rev-parse", "--verify", &branch_ref])
        .map_err(|e| PawError::BranchError(format!("failed to run git rev-parse: {e}")))?;
    Ok(output.success)
}

/// Returns the short name of the current branch (e.g., "main", "feat/add-auth").
pub fn current_branch(repo_root: &Path) -> Result<String, PawError> {
    current_branch_with(&RealCommandRunner, repo_root)
}

/// [`current_branch`] against an injected runner.
pub(crate) fn current_branch_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
) -> Result<String, PawError> {
    let cwd = repo_root.to_string_lossy();
    let output = runner
        .run("git", &["-C", &cwd, "branch", "--show-current"])
        .map_err(|e| PawError::BranchError(format!("failed to run git branch: {e}")))?;

    if !output.success {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(PawError::BranchError(format!(
            "git branch failed: {stderr}"
        )));
    }

    let branch = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if branch.is_empty() {
        return Err(PawError::BranchError(
            "not on any branch (detached HEAD)".to_string(),
        ));
    }
    Ok(branch)
}

/// Returns the name of the project (directory name of the git repository).
pub fn project_name(repo_root: &Path) -> String {
    repo_root
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .unwrap_or("unknown")
        .to_string()
}

/// Result of creating a worktree, including whether the branch was newly created.
#[derive(Debug)]
pub struct WorktreeCreation {
    /// Path to the created worktree directory.
    pub path: PathBuf,
    /// Whether git-paw created the branch (true) or it already existed (false).
    pub branch_created: bool,
    /// Why the creation-time rebase was skipped, or `None` when it ran or was
    /// not requested. Set when the tree the rebase would run in has
    /// uncommitted work or could not be checked; callers report it.
    pub rebase_skipped: Option<String>,
}

/// Returns the path of the worktree (main repo or any sibling worktree) that
/// currently has `branch` checked out, if any.
///
/// Reached from [`rebase_branch_onto_default_with`], the creation-time
/// uncommitted-work check and `git paw finish`, all of which pass a runner —
/// so unlike the public entry points there is no no-runner wrapper.
pub(crate) fn worktree_for_branch_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    branch: &str,
) -> Result<Option<PathBuf>, PawError> {
    let cwd = repo_root.to_string_lossy();
    let list = runner
        .run("git", &["-C", &cwd, "worktree", "list", "--porcelain"])
        .map_err(|e| PawError::WorktreeError(format!("failed to run git worktree list: {e}")))?;
    if !list.success {
        return Ok(None);
    }
    let listing = String::from_utf8_lossy(&list.stdout);
    let expected_branch_ref = format!("refs/heads/{branch}");
    let mut current_path: Option<PathBuf> = None;
    for line in listing.lines() {
        if let Some(rest) = line.strip_prefix("worktree ") {
            current_path = Some(PathBuf::from(rest));
        } else if let Some(rest) = line.strip_prefix("branch ")
            && rest == expected_branch_ref
            && let Some(p) = current_path.take()
        {
            return Ok(Some(p));
        }
    }
    Ok(None)
}

/// Parses `git worktree list --porcelain` output into the main working tree's
/// path: the first `worktree` entry. Pure.
///
/// Returns `None` when the listing is empty or garbled (its first line is not
/// a `worktree <path>` record) or when the first entry is `bare` (the
/// repository has no main working tree).
#[must_use]
pub fn parse_main_worktree(porcelain: &str) -> Option<PathBuf> {
    let mut lines = porcelain.lines();
    let path = lines.next()?.strip_prefix("worktree ")?;
    if path.is_empty() {
        return None;
    }
    for line in lines {
        if line.is_empty() {
            break;
        }
        if line == "bare" {
            return None;
        }
    }
    Some(PathBuf::from(path))
}

/// Returns the main working tree of the repository containing `path`, or
/// `None` when it cannot be determined (not a repository, a bare repository,
/// git failed or printed something unparseable).
#[must_use]
pub fn main_worktree_root(path: &Path) -> Option<PathBuf> {
    main_worktree_root_with(&RealCommandRunner, path)
}

/// [`main_worktree_root`] over an injected [`CommandRunner`].
pub(crate) fn main_worktree_root_with(runner: &dyn CommandRunner, path: &Path) -> Option<PathBuf> {
    let cwd = path.to_string_lossy();
    let out = runner
        .run("git", &["-C", &cwd, "worktree", "list", "--porcelain"])
        .ok()?;
    if !out.success {
        return None;
    }
    parse_main_worktree(&String::from_utf8_lossy(&out.stdout))
}

/// Prefix of the [`PawError::WorktreeError`] that
/// [`rebase_branch_onto_default_with`] returns when the rebase fails. Callers
/// that react to that failure match on this constant, so rewording it cannot
/// silently break them.
pub(crate) const REBASE_FAILED: &str = "rebase onto main failed";

/// The environment git-paw's own history-writing git calls run with: the
/// commit hooks then publish nothing, so a rebase git-paw makes in an agent's
/// worktree is never announced as that agent's work.
const ORCHESTRATOR_ACTOR_ENV: &[(&str, &str)] =
    &[(crate::agents::ACTOR_ENV, crate::agents::ORCHESTRATOR_ACTOR)];

/// Rebases `branch` onto the repo's default branch, running inside a live
/// worktree if `branch` is checked out mid-session.
///
/// Called both from [`create_worktree_with`] at worktree-creation time and
/// from [`rebase_branch_onto_default`] for a mid-session refresh of a branch
/// already checked out in a running agent's worktree
/// (`supervisor-branch-refresh`) — the same mechanics apply either way, only
/// the caller and the moment differ.
///
/// Runs the rebase inside the worktree where `branch` is currently checked out
/// (the main repo or one of its sibling worktrees). If `branch` is not checked
/// out anywhere, the main repo's HEAD is switched to it for the rebase and
/// restored afterwards so the subsequent `git worktree add` call still works.
///
/// On rebase failure, runs `git rebase --abort` (best-effort), restores the
/// main repo's HEAD if it was switched, and returns a `WorktreeError`
/// containing git's stderr. The branch is left at its pre-rebase HEAD. When
/// `branch` is already at or ahead of the default branch, `git rebase` exits
/// zero with no rewrite, which this function treats as success.
pub(crate) fn rebase_branch_onto_default_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    branch: &str,
) -> Result<(), PawError> {
    let default = default_branch_with(runner, repo_root)?;
    rebase_branch_onto_with(runner, repo_root, branch, &default)
}

/// Rebases `branch` onto `target`, with the mechanics of
/// [`rebase_branch_onto_default_with`]: inside the worktree holding `branch`
/// (or the main repo, switched and restored), `git rebase --abort` on failure
/// and a [`REBASE_FAILED`] error leaving `branch` at its pre-rebase tip.
///
/// # Errors
/// Returns [`PawError::WorktreeError`] if the rebase fails or git cannot be
/// spawned.
pub(crate) fn rebase_branch_onto_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    branch: &str,
    target: &str,
) -> Result<(), PawError> {
    let default = target.to_string();
    let repo_cwd = repo_root.to_string_lossy();

    let occupied_at = worktree_for_branch_with(runner, repo_root, branch)?;
    let (workdir, original_head): (PathBuf, Option<String>) = if let Some(wt) = occupied_at {
        (wt, None)
    } else {
        let original = runner
            .run("git", &["-C", &repo_cwd, "symbolic-ref", "--short", "HEAD"])
            .ok()
            .filter(|o| o.success)
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
        (repo_root.to_path_buf(), original)
    };

    let workdir_cwd = workdir.to_string_lossy();
    let mut rebase_argv: Vec<&str> = vec!["-C", &workdir_cwd, "rebase", &default];
    if original_head.is_some() {
        rebase_argv.push(branch);
    }
    let output = runner
        .run_with_env("git", &rebase_argv, ORCHESTRATOR_ACTOR_ENV)
        .map_err(|e| PawError::WorktreeError(format!("failed to run git rebase: {e}")))?;

    if !output.success {
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        let _ = runner.run("git", &["-C", &workdir_cwd, "rebase", "--abort"]);
        if let Some(orig) = &original_head
            && orig != branch
        {
            let _ = runner.run("git", &["-C", &repo_cwd, "checkout", orig]);
        }
        return Err(PawError::WorktreeError(format!(
            "{REBASE_FAILED}: {stderr}"
        )));
    }

    if let Some(orig) = original_head
        && orig != branch
    {
        let _ = runner.run("git", &["-C", &repo_cwd, "checkout", &orig]);
    }

    Ok(())
}

/// Mid-session rebase of a live worker branch onto the repo's default branch
/// (`git-operations` "Mid-session rebase runs in the worktree holding the branch").
///
/// Separate from `create_worktree`'s creation-time `rebase_onto_main`, which
/// runs once when a worktree is (re)created. This entry point is called
/// against a branch already checked out in a **live, running** worktree — the
/// supervisor invokes it after a successful merge into the default branch,
/// once every refresh precondition (clean working tree, idle pane, held pane
/// claim, conflict-free prediction, branch behind the default) has passed.
///
/// Delegates entirely to [`rebase_branch_onto_default_with`], so it shares
/// every mechanic already covered there: the rebase runs inside the worktree
/// where `branch` is checked out, a non-zero exit triggers `git rebase
/// --abort` and returns an error leaving the branch at its pre-rebase HEAD,
/// and a branch already at or ahead of the default branch is a successful
/// no-op. `create_worktree`'s own contract (ordering relative to the
/// existence check, idempotent resume behaviour) is untouched by this
/// addition.
///
/// # Errors
/// Returns [`PawError::WorktreeError`] if the rebase fails (see above) or the
/// default branch cannot be resolved.
pub(crate) fn rebase_branch_onto_default(repo_root: &Path, branch: &str) -> Result<(), PawError> {
    rebase_branch_onto_default_with(&RealCommandRunner, repo_root, branch)
}

/// Paths changed between `base` and branch `side` —
/// `git diff --name-only -z <base>..refs/heads/<side>` — so a path with a
/// newline stays one entry.
///
/// # Errors
/// Returns [`PawError::WorktreeError`] if git cannot be spawned or fails.
pub(crate) fn changed_paths_since_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    base: &str,
    side: &str,
) -> Result<Vec<String>, PawError> {
    let cwd = repo_root.to_string_lossy();
    let range = format!("{base}..{}", heads_ref(side));
    let output = runner
        .run("git", &["-C", &cwd, "diff", "--name-only", "-z", &range])
        .map_err(|e| PawError::WorktreeError(format!("failed to run git diff: {e}")))?;
    if !output.success {
        return Err(PawError::WorktreeError(format!(
            "git diff --name-only {range} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect())
}

/// Rebases the branch checked out in `worktree` onto branch `target` for the
/// finish queue: `git -c rebase.autoStash=false -c rebase.updateRefs=false
/// rebase refs/heads/<target>`, so user config can neither stash uncommitted
/// work into the rebase nor move other local branches, and a same-named tag
/// cannot stand in for the target.
///
/// When the rebase stops on conflicts, `resolve` is asked for each unmerged
/// path with its common version (stage 1), the rebased side (stage 2) and
/// the replayed commit (stage 3). If it returns content for every path, that
/// content is written and staged and the rebase continues, at most once per
/// replayed commit. Any other stop is aborted, leaving the branch at its
/// pre-rebase tip.
///
/// # Errors
/// Returns [`PawError::WorktreeError`] with git's first error line when the
/// rebase fails or git cannot be spawned.
pub(crate) fn rebase_worktree_onto_with(
    runner: &dyn CommandRunner,
    worktree: &Path,
    target: &str,
    resolve: &dyn Fn(&str, &str, &str, &str) -> Option<String>,
) -> Result<(), PawError> {
    let cwd = worktree.to_string_lossy();
    let target_ref = heads_ref(target);
    let replayed = runner
        .run(
            "git",
            &[
                "-C",
                &cwd,
                "rev-list",
                "--count",
                &format!("{target_ref}..HEAD"),
            ],
        )
        .ok()
        .filter(|o| o.success)
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .trim()
                .parse::<usize>()
                .ok()
        })
        .unwrap_or(0);
    let mut output = runner
        .run(
            "git",
            &[
                "-C",
                &cwd,
                "-c",
                "rebase.autoStash=false",
                "-c",
                "rebase.updateRefs=false",
                "rebase",
                &target_ref,
            ],
        )
        .map_err(|e| PawError::WorktreeError(format!("failed to run git rebase: {e}")))?;
    for _ in 0..replayed {
        if output.success || !resolve_stop(runner, worktree, resolve) {
            break;
        }
        output = runner
            .run(
                "git",
                &["-C", &cwd, "-c", "core.editor=true", "rebase", "--continue"],
            )
            .map_err(|e| PawError::WorktreeError(format!("failed to run git rebase: {e}")))?;
    }
    if output.success {
        return Ok(());
    }
    let _ = runner.run("git", &["-C", &cwd, "rebase", "--abort"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let why = stderr
        .lines()
        .chain(stdout.lines())
        .find(|l| !l.trim().is_empty())
        .unwrap_or("git rebase exited non-zero")
        .trim()
        .to_string();
    Err(PawError::WorktreeError(why))
}

/// Resolves a stopped rebase in `worktree` through `resolve` and stages the
/// result. `false`, with nothing written, when there is no unmerged path or
/// `resolve` declines any of them.
fn resolve_stop(
    runner: &dyn CommandRunner,
    worktree: &Path,
    resolve: &dyn Fn(&str, &str, &str, &str) -> Option<String>,
) -> bool {
    let cwd = worktree.to_string_lossy();
    let Some(unmerged) = runner
        .run(
            "git",
            &["-C", &cwd, "diff", "--name-only", "-z", "--diff-filter=U"],
        )
        .ok()
        .filter(|o| o.success)
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .split('\0')
                .filter(|p| !p.is_empty())
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
    else {
        return false;
    };
    let stage = |n: u8, path: &str| {
        runner
            .run(
                "git",
                &["-C", &cwd, "cat-file", "blob", &format!(":{n}:{path}")],
            )
            .ok()
            .filter(|o| o.success)
            .and_then(|o| String::from_utf8(o.stdout).ok())
    };
    let mut merged = Vec::with_capacity(unmerged.len());
    for path in &unmerged {
        let (Some(base), Some(ours), Some(theirs)) =
            (stage(1, path), stage(2, path), stage(3, path))
        else {
            return false;
        };
        let Some(content) = resolve(path, &base, &ours, &theirs) else {
            return false;
        };
        merged.push((path, content));
    }
    if merged.is_empty() {
        return false;
    }
    for (path, content) in merged {
        let staged = std::fs::write(worktree.join(path), content).is_ok()
            && runner
                .run("git", &["-C", &cwd, "add", "--", path])
                .is_ok_and(|o| o.success);
        if !staged {
            return false;
        }
    }
    true
}

/// The text of `path` at commit `rev`, `None` when it does not exist there
/// or is not UTF-8.
pub(crate) fn file_at_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    rev: &str,
    path: &str,
) -> Option<String> {
    let cwd = repo_root.to_string_lossy();
    runner
        .run(
            "git",
            &["-C", &cwd, "cat-file", "blob", &format!("{rev}:{path}")],
        )
        .ok()
        .filter(|o| o.success)
        .and_then(|o| String::from_utf8(o.stdout).ok())
}

/// Returns `branch`, checked out in `worktree`, from `after` (the tip a
/// rebase produced) to `before`. A rebase left in progress is aborted first.
/// Nothing is reset unless the worktree is on `branch` at exactly `after`
/// with no uncommitted tracked changes, so the reset cannot discard work; a
/// branch already back at `before` is left alone.
///
/// # Errors
/// Returns [`PawError::WorktreeError`] naming `before` when the worktree is
/// not in a state that can be reset safely, or the reset fails.
pub(crate) fn restore_branch_tip_with(
    runner: &dyn CommandRunner,
    worktree: &Path,
    branch: &str,
    before: &str,
    after: &str,
) -> Result<(), PawError> {
    let cwd = worktree.to_string_lossy();
    if let Ok(Some(git_dir)) = worktree_git_dir(runner, worktree)
        && REBASE_STATE_DIRS.iter().any(|d| git_dir.join(d).exists())
    {
        let _ = runner.run("git", &["-C", &cwd, "rebase", "--abort"]);
    }
    let undo = format!(
        "restore it by hand with `git -C {} reset --hard {before}` once the worktree is safe to reset",
        worktree.display()
    );
    let head = runner
        .run("git", &["-C", &cwd, "rev-parse", "HEAD"])
        .ok()
        .filter(|o| o.success)
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    let on_branch = runner
        .run(
            "git",
            &["-C", &cwd, "symbolic-ref", "--short", "-q", "HEAD"],
        )
        .ok()
        .filter(|o| o.success)
        .is_some_and(|o| String::from_utf8_lossy(&o.stdout).trim() == branch);
    if on_branch && head.as_deref() == Some(before) {
        return Ok(());
    }
    if !on_branch || head.as_deref() != Some(after) {
        return Err(PawError::WorktreeError(format!(
            "'{branch}' was rebased but its worktree is no longer on it at {after}; {undo}"
        )));
    }
    let tracked = tracked_changes_with(runner, worktree)?;
    if !tracked.is_empty() {
        return Err(PawError::WorktreeError(format!(
            "'{branch}' was rebased to {after}, but its worktree now has uncommitted tracked \
             changes ({}), so it was not reset; {undo}",
            tracked.join(", ")
        )));
    }
    let output = runner
        .run("git", &["-C", &cwd, "reset", "--hard", "-q", before])
        .map_err(|e| PawError::WorktreeError(format!("failed to run git reset: {e}")))?;
    if !output.success {
        return Err(PawError::WorktreeError(format!(
            "could not restore '{branch}' to {before}: {}; {undo}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(())
}

/// Whether `branch` has been published: it has an upstream, or any of its
/// commits since `base` is reachable from a remote-tracking ref. Rebasing it
/// would rewrite history someone else may have.
///
/// # Errors
/// Returns [`PawError::WorktreeError`] if git cannot be spawned or fails.
pub(crate) fn is_published_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    branch: &str,
    base: &str,
) -> Result<bool, PawError> {
    let cwd = repo_root.to_string_lossy();
    let branch_ref = heads_ref(branch);
    let query = |args: &[&str]| -> Result<String, PawError> {
        let output = runner
            .run("git", args)
            .map_err(|e| PawError::WorktreeError(format!("failed to run git: {e}")))?;
        if !output.success {
            return Err(PawError::WorktreeError(format!(
                "git {} failed: {}",
                args.get(2).copied().unwrap_or_default(),
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    };
    let upstream = query(&[
        "-C",
        &cwd,
        "for-each-ref",
        "--format=%(upstream)",
        &branch_ref,
    ])?;
    if !upstream.is_empty() {
        return Ok(true);
    }
    let range = format!("{base}..{branch_ref}");
    let own = query(&["-C", &cwd, "rev-list", "--count", &range])?;
    let unpushed = query(&[
        "-C",
        &cwd,
        "rev-list",
        "--count",
        &range,
        "--not",
        "--remotes",
    ])?;
    Ok(own != unpushed)
}

/// Fast-forwards the branch checked out in `worktree` to exactly `sha` —
/// `git merge --ff-only <sha>` — so what lands is the commit that was
/// checked, whatever the source branch points at by now.
///
/// # Errors
/// Returns [`PawError::WorktreeError`] when the fast-forward fails.
pub(crate) fn fast_forward_in_worktree_with(
    runner: &dyn CommandRunner,
    worktree: &Path,
    sha: &str,
) -> Result<(), PawError> {
    let cwd = worktree.to_string_lossy();
    let output = runner
        .run("git", &["-C", &cwd, "merge", "--ff-only", "-q", sha])
        .map_err(|e| PawError::WorktreeError(format!("failed to run git merge: {e}")))?;
    if output.success {
        return Ok(());
    }
    Err(PawError::WorktreeError(format!(
        "git merge --ff-only {sha} in {} failed: {}",
        worktree.display(),
        String::from_utf8_lossy(&output.stderr).trim()
    )))
}

/// Predicts whether rebasing `branch` onto `default_branch` would conflict,
/// WITHOUT starting a rebase or touching any worktree (`supervisor-branch-
/// refresh` D2).
///
/// Runs `git merge-tree --write-tree <default_branch> <branch>` in
/// `repo_root` — a pure ref-to-ref simulation that needs no checkout and
/// leaves every worktree untouched. Git resolves the merge base itself; a
/// non-zero exit means the simulated merge produced conflicts, which this
/// function reports as a predicted conflict so the caller can skip the branch
/// before the worktree ever enters an in-progress rebase state that a live
/// agent could observe.
///
/// The prediction is a heuristic, not a guarantee: a rebase replays each of
/// `branch`'s commits individually against `default_branch`, which can differ
/// from merging the two tips in one step when interacting changes span
/// multiple commits. [`rebase_branch_onto_default_with`]'s `git rebase
/// --abort` recovery remains the backstop for a clean prediction that proves
/// wrong once the rebase actually runs.
///
/// # Errors
/// Returns [`PawError::WorktreeError`] only if `git merge-tree` cannot be
/// spawned at all (e.g. `git` missing from `PATH`).
pub(crate) fn predict_rebase_conflict_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    branch: &str,
    default_branch: &str,
) -> Result<bool, PawError> {
    let cwd = repo_root.to_string_lossy();
    let output = runner
        .run(
            "git",
            &[
                "-C",
                &cwd,
                "merge-tree",
                "--write-tree",
                default_branch,
                branch,
            ],
        )
        .map_err(|e| PawError::WorktreeError(format!("failed to run git merge-tree: {e}")))?;
    Ok(!output.success)
}

/// [`predict_rebase_conflict_with`] against [`RealCommandRunner`].
pub(crate) fn predict_rebase_conflict(
    repo_root: &Path,
    branch: &str,
    default_branch: &str,
) -> Result<bool, PawError> {
    predict_rebase_conflict_with(&RealCommandRunner, repo_root, branch, default_branch)
}

/// Whether `branch` is behind `default_branch` — i.e. `default_branch` has
/// commits `branch` does not — the last of the five refresh preconditions
/// (`supervisor-branch-refresh`).
///
/// Implemented as `git merge-base --is-ancestor <default_branch> <branch>`:
/// exit `0` means `default_branch` is fully contained in `branch`'s history
/// (already current, not behind); exit `1` means it is not (behind, or
/// diverged — either way the refresh is warranted). Any other exit (a bad
/// ref, a corrupt object) is surfaced as an error rather than guessed at, so
/// an unresolvable comparison skips the branch instead of assuming either
/// answer.
///
/// # Errors
/// Returns [`PawError::WorktreeError`] if `git merge-base` cannot be spawned,
/// or exits with a code other than `0` or `1`.
pub(crate) fn branch_is_behind_default_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    branch: &str,
    default_branch: &str,
) -> Result<bool, PawError> {
    let cwd = repo_root.to_string_lossy();
    let output = runner
        .run(
            "git",
            &[
                "-C",
                &cwd,
                "merge-base",
                "--is-ancestor",
                default_branch,
                branch,
            ],
        )
        .map_err(|e| PawError::WorktreeError(format!("failed to run git merge-base: {e}")))?;
    match output.code {
        Some(0) => Ok(false),
        Some(1) => Ok(true),
        _ => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            Err(PawError::WorktreeError(format!(
                "git merge-base --is-ancestor could not compare {branch} against \
                 {default_branch}: {stderr}"
            )))
        }
    }
}

/// [`branch_is_behind_default_with`] against [`RealCommandRunner`].
pub(crate) fn branch_is_behind_default(
    repo_root: &Path,
    branch: &str,
    default_branch: &str,
) -> Result<bool, PawError> {
    branch_is_behind_default_with(&RealCommandRunner, repo_root, branch, default_branch)
}

/// The fully-qualified ref for a local branch.
///
/// Every merge comparison and tip lookup goes through this. A bare name is
/// resolved by git's `rev-parse` precedence, which tries `refs/tags/<name>`
/// **before** `refs/heads/<name>` — so a tag sharing an agent branch's name
/// (an annotated release tag, a tag pushed by a hook) would silently answer
/// the merge question on the tag's history. A tag on merged history would make
/// an unmerged branch look deletable, and the "was <sha>" line would print the
/// tag's SHA, not the branch's. Qualifying the ref removes the ambiguity: a
/// `refs/heads/<name>` that does not exist fails the comparison outright,
/// which the callers already treat as "retain".
fn heads_ref(branch: &str) -> String {
    format!("refs/heads/{branch}")
}

/// Whether `branch` is merged into `default_branch` — the exit-summary merge
/// truth (`drive-loop-exit-summary-truth`).
///
/// Both sides are qualified as `refs/heads/<name>` ([`heads_ref`]), so a
/// same-named tag can never stand in for either branch.
///
/// Implemented as `git merge-base --is-ancestor <branch> <default_branch>`:
/// exit `0` means `branch` is fully contained in `default_branch`'s history
/// (merged); exit `1` means it is not. Any other exit (a bad ref, a corrupt
/// object) is surfaced as an error rather than guessed at — callers must
/// treat an unresolvable comparison as unmerged (the fail-safe direction),
/// not silently skip the branch.
///
/// # Errors
/// Returns [`PawError::WorktreeError`] if `git merge-base` cannot be spawned,
/// or exits with a code other than `0` or `1`.
pub(crate) fn branch_is_merged_into_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    branch: &str,
    default_branch: &str,
) -> Result<bool, PawError> {
    let cwd = repo_root.to_string_lossy();
    let branch_ref = heads_ref(branch);
    let default_ref = heads_ref(default_branch);
    let output = runner
        .run(
            "git",
            &[
                "-C",
                &cwd,
                "merge-base",
                "--is-ancestor",
                &branch_ref,
                &default_ref,
            ],
        )
        .map_err(|e| PawError::WorktreeError(format!("failed to run git merge-base: {e}")))?;
    match output.code {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            Err(PawError::WorktreeError(format!(
                "git merge-base --is-ancestor could not compare {branch_ref} against \
                 {default_ref}: {stderr}"
            )))
        }
    }
}

/// [`branch_is_merged_into_with`] against [`RealCommandRunner`].
///
/// # Errors
/// Propagates the errors of [`branch_is_merged_into_with`].
pub fn branch_is_merged_into(
    repo_root: &Path,
    branch: &str,
    default_branch: &str,
) -> Result<bool, PawError> {
    branch_is_merged_into_with(&RealCommandRunner, repo_root, branch, default_branch)
}

/// Whether commit `sha` is an ancestor of `default_branch` — `git merge-base
/// --is-ancestor <sha> refs/heads/<default_branch>`. Used to tell that a
/// branch was merged at a recorded tip even after it gained commits since.
///
/// # Errors
/// Returns [`PawError::WorktreeError`] if `git merge-base` cannot be spawned
/// or cannot make the comparison (an unknown commit, a missing branch).
pub fn commit_is_merged_into(
    repo_root: &Path,
    sha: &str,
    default_branch: &str,
) -> Result<bool, PawError> {
    commit_is_merged_into_with(&RealCommandRunner, repo_root, sha, default_branch)
}

/// [`commit_is_merged_into`] over an injected [`CommandRunner`].
pub(crate) fn commit_is_merged_into_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    sha: &str,
    default_branch: &str,
) -> Result<bool, PawError> {
    let cwd = repo_root.to_string_lossy();
    let commit = format!("{sha}^{{commit}}");
    let default_ref = heads_ref(default_branch);
    let output = runner
        .run(
            "git",
            &[
                "-C",
                &cwd,
                "merge-base",
                "--is-ancestor",
                &commit,
                &default_ref,
            ],
        )
        .map_err(|e| PawError::WorktreeError(format!("failed to run git merge-base: {e}")))?;
    match output.code {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(PawError::WorktreeError(format!(
            "git merge-base --is-ancestor could not compare {sha} against {default_ref}: {}",
            String::from_utf8_lossy(&output.stderr)
        ))),
    }
}

/// The number of commits on `branch` that are not on `default_branch` —
/// `git rev-list --count <default_branch>..<branch>` — used to annotate an
/// unmerged branch in the exit summary.
///
/// # Errors
/// Returns [`PawError::WorktreeError`] if `git rev-list` cannot be spawned,
/// exits non-zero, or prints output that does not parse as a count.
pub(crate) fn unmerged_commit_count_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    branch: &str,
    default_branch: &str,
) -> Result<usize, PawError> {
    let cwd = repo_root.to_string_lossy();
    let range = format!("{}..{}", heads_ref(default_branch), heads_ref(branch));
    let output = runner
        .run("git", &["-C", &cwd, "rev-list", "--count", &range])
        .map_err(|e| PawError::WorktreeError(format!("failed to run git rev-list: {e}")))?;
    if output.code != Some(0) {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(PawError::WorktreeError(format!(
            "git rev-list --count {range} failed: {stderr}"
        )));
    }
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse::<usize>()
        .map_err(|e| {
            PawError::WorktreeError(format!(
                "git rev-list --count {range} printed a non-numeric count: {e}"
            ))
        })
}

/// [`unmerged_commit_count_with`] against [`RealCommandRunner`].
///
/// # Errors
/// Propagates the errors of [`unmerged_commit_count_with`].
pub fn unmerged_commit_count(
    repo_root: &Path,
    branch: &str,
    default_branch: &str,
) -> Result<usize, PawError> {
    unmerged_commit_count_with(&RealCommandRunner, repo_root, branch, default_branch)
}

/// Whether an ignore rule of the working tree at `repo_root` matches
/// `relative` — `git check-ignore -q --no-index -- <relative>[/]`.
///
/// With `as_directory` the path is passed with a trailing slash, so a
/// directory-only pattern (`cache/`) matches even when the directory does not
/// exist. Without it, a path that does not exist is judged as a plain file — the
/// way git sees a symlink — so a directory-only pattern does not match it.
/// `--no-index` judges the rules alone, whether or not files under the path are
/// tracked; [`tracked_files_under_with`] answers that separately.
///
/// # Errors
/// Returns [`PawError::WorktreeError`] if `git check-ignore` cannot be spawned
/// or exits with a code other than `0` (ignored) or `1` (not ignored).
pub(crate) fn check_ignore_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    relative: &Path,
    as_directory: bool,
) -> Result<bool, PawError> {
    let cwd = repo_root.to_string_lossy();
    let mut path = relative.to_string_lossy().into_owned();
    if as_directory {
        path.push('/');
    }
    let output = runner
        .run(
            "git",
            &["-C", &cwd, "check-ignore", "-q", "--no-index", "--", &path],
        )
        .map_err(|e| PawError::WorktreeError(format!("failed to run git check-ignore: {e}")))?;
    match output.code {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(PawError::WorktreeError(format!(
            "git check-ignore failed for '{path}': {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))),
    }
}

/// The tracked files under `relative` in the index of the working tree at
/// `repo_root` — `git ls-files -- <relative>`. Empty when nothing under it is
/// tracked.
///
/// # Errors
/// Returns [`PawError::WorktreeError`] if `git ls-files` cannot be spawned or
/// exits non-zero.
pub(crate) fn tracked_files_under_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    relative: &Path,
) -> Result<Vec<String>, PawError> {
    let cwd = repo_root.to_string_lossy();
    let path = relative.to_string_lossy();
    let output = runner
        .run("git", &["-C", &cwd, "ls-files", "--", &path])
        .map_err(|e| PawError::WorktreeError(format!("failed to run git ls-files: {e}")))?;
    if !output.success {
        return Err(PawError::WorktreeError(format!(
            "git ls-files failed for '{path}': {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect())
}

/// The commit `git merge-base` finds for branches `a` and `b`.
///
/// # Errors
/// Returns [`PawError::WorktreeError`] if `git merge-base` cannot be spawned
/// or exits non-zero (an unknown branch, or no common history).
pub(crate) fn merge_base_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    a: &str,
    b: &str,
) -> Result<String, PawError> {
    let cwd = repo_root.to_string_lossy();
    let (a_ref, b_ref) = (heads_ref(a), heads_ref(b));
    let output = runner
        .run("git", &["-C", &cwd, "merge-base", &a_ref, &b_ref])
        .map_err(|e| PawError::WorktreeError(format!("failed to run git merge-base: {e}")))?;
    if output.code != Some(0) {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(PawError::WorktreeError(format!(
            "git merge-base {a_ref} {b_ref} failed: {stderr}"
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// [`merge_base_with`] against [`RealCommandRunner`].
///
/// # Errors
/// Propagates the errors of [`merge_base_with`].
pub fn merge_base(repo_root: &Path, a: &str, b: &str) -> Result<String, PawError> {
    merge_base_with(&RealCommandRunner, repo_root, a, b)
}

/// Files changed, insertions and deletions between two commits, as
/// `git diff --shortstat` reports them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ShortStat {
    /// Number of files changed.
    pub files_changed: usize,
    /// Number of inserted lines.
    pub insertions: usize,
    /// Number of deleted lines.
    pub deletions: usize,
}

/// Parses one `git diff --shortstat` line, such as
/// `3 files changed, 10 insertions(+), 2 deletions(-)`. Git leaves out a part
/// that is zero and prints nothing for an empty diff, so every part is
/// optional and a missing one counts as zero.
fn parse_shortstat(line: &str) -> Option<ShortStat> {
    let mut stat = ShortStat::default();
    for part in line.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (count, label) = part.split_once(' ')?;
        let count = count.parse::<usize>().ok()?;
        if label.starts_with("file") {
            stat.files_changed = count;
        } else if label.starts_with("insertion") {
            stat.insertions = count;
        } else if label.starts_with("deletion") {
            stat.deletions = count;
        } else {
            return None;
        }
    }
    Some(stat)
}

/// `git diff --shortstat <base>..<branch>`: what `branch` changed since the
/// commit `base`.
///
/// # Errors
/// Returns [`PawError::WorktreeError`] if `git diff` cannot be spawned, exits
/// non-zero, or prints a line that does not parse as a shortstat.
pub(crate) fn diff_shortstat_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    base: &str,
    branch: &str,
) -> Result<ShortStat, PawError> {
    let cwd = repo_root.to_string_lossy();
    let range = format!("{base}..{}", heads_ref(branch));
    let output = runner
        .run("git", &["-C", &cwd, "diff", "--shortstat", &range])
        .map_err(|e| PawError::WorktreeError(format!("failed to run git diff: {e}")))?;
    if output.code != Some(0) {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(PawError::WorktreeError(format!(
            "git diff --shortstat {range} failed: {stderr}"
        )));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_shortstat(stdout.trim()).ok_or_else(|| {
        PawError::WorktreeError(format!(
            "git diff --shortstat {range} printed an unreadable summary: {}",
            stdout.trim()
        ))
    })
}

/// [`diff_shortstat_with`] against [`RealCommandRunner`].
///
/// # Errors
/// Propagates the errors of [`diff_shortstat_with`].
pub fn diff_shortstat(repo_root: &Path, base: &str, branch: &str) -> Result<ShortStat, PawError> {
    diff_shortstat_with(&RealCommandRunner, repo_root, base, branch)
}

/// A short SHA for `branch`'s tip — `git rev-parse --short <branch>` — used
/// to identify an unmerged branch in the exit summary.
///
/// # Errors
/// Returns [`PawError::WorktreeError`] if `git rev-parse` cannot be spawned
/// or exits non-zero (e.g. the branch was deleted mid-wave).
pub(crate) fn branch_tip_short_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    branch: &str,
) -> Result<String, PawError> {
    let cwd = repo_root.to_string_lossy();
    let branch_ref = heads_ref(branch);
    let output = runner
        .run("git", &["-C", &cwd, "rev-parse", "--short", &branch_ref])
        .map_err(|e| PawError::WorktreeError(format!("failed to run git rev-parse: {e}")))?;
    if output.code != Some(0) {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(PawError::WorktreeError(format!(
            "git rev-parse --short {branch_ref} failed: {stderr}"
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// [`branch_tip_short_with`] against [`RealCommandRunner`].
///
/// # Errors
/// Propagates the errors of [`branch_tip_short_with`].
pub fn branch_tip_short(repo_root: &Path, branch: &str) -> Result<String, PawError> {
    branch_tip_short_with(&RealCommandRunner, repo_root, branch)
}

/// The full SHA of `branch`'s tip — `git rev-parse --verify <branch>` — which
/// the unattended drive loop compares tick to tick to observe progress. Full,
/// not abbreviated, so two different tips can never compare equal.
///
/// # Errors
/// Returns [`PawError::WorktreeError`] if `git rev-parse` cannot be spawned
/// or exits non-zero (e.g. the branch was deleted mid-wave).
pub(crate) fn branch_tip_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    branch: &str,
) -> Result<String, PawError> {
    let cwd = repo_root.to_string_lossy();
    let branch_ref = heads_ref(branch);
    let output = runner
        .run("git", &["-C", &cwd, "rev-parse", "--verify", &branch_ref])
        .map_err(|e| PawError::WorktreeError(format!("failed to run git rev-parse: {e}")))?;
    if output.code != Some(0) {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(PawError::WorktreeError(format!(
            "git rev-parse --verify {branch_ref} failed: {stderr}"
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// [`branch_tip_with`] against [`RealCommandRunner`].
///
/// # Errors
/// Propagates the errors of [`branch_tip_with`].
pub fn branch_tip(repo_root: &Path, branch: &str) -> Result<String, PawError> {
    branch_tip_with(&RealCommandRunner, repo_root, branch)
}

/// The full commit SHA `rev` resolves to in `worktree` — `HEAD` there is that
/// worktree's checked-out commit.
///
/// # Errors
/// Returns [`PawError::WorktreeError`] if `git rev-parse` cannot be spawned
/// or exits non-zero (an unknown revision).
pub(crate) fn rev_parse_with(
    runner: &dyn CommandRunner,
    worktree: &Path,
    rev: &str,
) -> Result<String, PawError> {
    let cwd = worktree.to_string_lossy();
    let output = runner
        .run("git", &["-C", &cwd, "rev-parse", "--verify", rev])
        .map_err(|e| PawError::WorktreeError(format!("failed to run git rev-parse: {e}")))?;
    if output.code != Some(0) {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(PawError::WorktreeError(format!(
            "git rev-parse --verify {rev} failed: {stderr}"
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// [`rev_parse_with`] against [`RealCommandRunner`].
///
/// # Errors
/// Propagates the errors of [`rev_parse_with`].
pub fn rev_parse(worktree: &Path, rev: &str) -> Result<String, PawError> {
    rev_parse_with(&RealCommandRunner, worktree, rev)
}

/// Resolves the absolute worktree directory path for `branch` under the
/// given `placement`.
///
/// [`WorktreePlacement::Child`] resolves to
/// `<repo_root>/.git-paw/worktrees/<branch-slug>`, creating the
/// `.git-paw/worktrees/` parent if absent. [`WorktreePlacement::Sibling`]
/// resolves to `<repo_parent>/<project>-<branch-slug>` (the v0.7.0 layout)
/// and creates nothing. Factored out of [`create_worktree`] so the path
/// derivation stays readable and independently testable.
/// Computes the absolute worktree directory path for `branch` under `placement`
/// **without creating anything** — a pure derivation safe for previews such as
/// `git paw start --dry-run`.
///
/// [`WorktreePlacement::Child`] → `<repo_root>/.git-paw/worktrees/<branch-slug>`;
/// [`WorktreePlacement::Sibling`] → `<repo_parent>/<project>-<branch-slug>`.
pub fn worktree_path_for(
    repo_root: &Path,
    branch: &str,
    placement: WorktreePlacement,
) -> Result<PathBuf, PawError> {
    match placement {
        WorktreePlacement::Child => Ok(repo_root
            .join(".git-paw")
            .join("worktrees")
            .join(branch_slug(branch))),
        WorktreePlacement::Sibling => {
            let project = project_name(repo_root);
            let dir_name = worktree_dir_name(&project, branch);
            let parent = repo_root.parent().ok_or_else(|| {
                PawError::WorktreeError("cannot determine parent directory of repo".to_string())
            })?;
            Ok(parent.join(&dir_name))
        }
    }
}

/// A short, human-readable rendering of the worktree path for `--dry-run`
/// previews: relative to the repo root for a child worktree
/// (`.git-paw/worktrees/<slug>`), or `../<name>` for a sibling. Reflects the
/// configured [`WorktreePlacement`] rather than assuming the sibling layout.
pub fn worktree_display_path(
    repo_root: &Path,
    branch: &str,
    placement: WorktreePlacement,
) -> Result<String, PawError> {
    let path = worktree_path_for(repo_root, branch, placement)?;
    Ok(path.strip_prefix(repo_root).map_or_else(
        |_| {
            path.file_name().map_or_else(
                || path.display().to_string(),
                |n| format!("../{}", n.to_string_lossy()),
            )
        },
        |rel| rel.display().to_string(),
    ))
}

fn resolve_worktree_path(
    repo_root: &Path,
    branch: &str,
    placement: WorktreePlacement,
) -> Result<WorktreePath, PawError> {
    // A child worktree needs its `.git-paw/worktrees/` parent to exist before
    // `git worktree add`; the resolved path itself is the pure derivation.
    if placement == WorktreePlacement::Child {
        let worktrees_dir = repo_root.join(".git-paw").join("worktrees");
        std::fs::create_dir_all(&worktrees_dir).map_err(|e| {
            PawError::WorktreeError(format!(
                "failed to create '{}': {e}",
                worktrees_dir.display()
            ))
        })?;
    }
    Ok(WorktreePath::new(worktree_path_for(
        repo_root, branch, placement,
    )?))
}

/// Creates a git worktree for `branch`.
///
/// If the branch already exists, checks it out in a new worktree. If the
/// branch does not exist, creates it from HEAD with `git worktree add -b`.
/// Returns both the worktree path and whether the branch was newly created,
/// so the session can track which branches to delete on purge.
///
/// When `rebase_onto_main` is `true` and the target branch already exists in
/// the local repository, the branch is rebased onto `default_branch()` BEFORE
/// the existence check. The rebase resolves drift between supervisor work on
/// main and live agent branches (MILESTONE.md drift item 48: agents otherwise
/// commit on a stale baseline). On rebase conflict the function runs
/// `git rebase --abort` and returns `PawError::WorktreeError`; the branch is
/// left at its pre-rebase HEAD. When `rebase_onto_main` is `false` or the
/// branch does not yet exist locally, the rebase step is skipped.
///
/// The rebase always runs inside the branch's own worktree, never in the main
/// checkout: a branch no worktree holds gets its worktree first and is rebased
/// there, and that worktree is removed again if the rebase fails. A worktree
/// that already holds the branch and has uncommitted work, or cannot be
/// checked, is not rebased; nothing is stashed or discarded and the reason is
/// returned in [`WorktreeCreation::rebase_skipped`].
///
/// `placement` selects where the worktree directory is created (see
/// [`WorktreePlacement`]). [`WorktreePlacement::Child`] resolves to
/// `<repo_root>/.git-paw/worktrees/<branch-slug>` (creating
/// `.git-paw/worktrees/` if absent); [`WorktreePlacement::Sibling`] resolves
/// to `<repo_parent>/<project>-<branch-slug>`, matching the v0.7.0 layout.
/// Only the resolved target path varies with placement; all other behaviour
/// is identical.
pub fn create_worktree(
    repo_root: &Path,
    branch: &str,
    rebase_onto_main: bool,
    placement: WorktreePlacement,
) -> Result<WorktreeCreation, PawError> {
    create_worktree_with(
        &RealCommandRunner,
        repo_root,
        branch,
        rebase_onto_main,
        placement,
    )
}

/// Why the creation-time rebase of `branch` must not run, or `None` when it
/// may.
///
/// A failed status check counts as dirty. Skipping a rebase loses nothing;
/// rebasing over unseen work might.
///
/// # Errors
/// Returns [`PawError::WorktreeError`] when `git worktree list` cannot run.
pub(crate) fn rebase_skip_reason(
    repo_root: &Path,
    branch: &str,
) -> Result<Option<String>, PawError> {
    rebase_skip_reason_with(&RealCommandRunner, repo_root, branch)
}

/// [`rebase_skip_reason`] against an injected runner. A branch no worktree
/// holds has nothing to check: its rebase runs in the worktree created for it.
fn rebase_skip_reason_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    branch: &str,
) -> Result<Option<String>, PawError> {
    // A branch held by the main checkout is refused by `create_worktree`
    // itself, so there is no skip to report for it here.
    Ok(worktree_for_branch_with(runner, repo_root, branch)?
        .filter(|worktree| !same_path(worktree, repo_root))
        .and_then(|worktree| worktree_skip_reason(runner, &worktree)))
}

/// Refuses `branch` when the main checkout has it checked out: git-paw never
/// rebases there and git cannot also check it out in a worktree.
///
/// # Errors
/// Returns [`PawError::WorktreeError`] when the main checkout holds `branch`,
/// or when `git worktree list` cannot run.
pub(crate) fn refuse_main_checkout_branch(repo_root: &Path, branch: &str) -> Result<(), PawError> {
    match worktree_for_branch_with(&RealCommandRunner, repo_root, branch)? {
        Some(worktree) if same_path(&worktree, repo_root) => {
            Err(main_checkout_branch_error(branch))
        }
        _ => Ok(()),
    }
}

fn main_checkout_branch_error(branch: &str) -> PawError {
    PawError::WorktreeError(format!(
        "branch '{branch}' is checked out in the main checkout, which git-paw never rebases \
         and git cannot also check out in a worktree; switch the main checkout to another \
         branch, then retry"
    ))
}

/// Whether `a` and `b` name the same directory, comparing canonical paths
/// when both resolve.
fn same_path(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// Why `worktree` must not be rebased, or `None` when it is clean.
fn worktree_skip_reason(runner: &dyn CommandRunner, worktree: &Path) -> Option<String> {
    match uncommitted_files_with(runner, worktree) {
        Ok(files)
            if files
                .iter()
                .any(|f| !crate::agents::is_managed_path(worktree, f)) =>
        {
            Some("its worktree has uncommitted changes, which are left untouched".to_string())
        }
        Ok(_) => rebase_in_progress_reason(runner, worktree),
        Err(e) => Some(format!(
            "could not check its worktree for uncommitted changes ({})",
            e.to_string().trim_end()
        )),
    }
}

/// Why `worktree` must not be rebased because a rebase already stopped in it
/// (at an `edit` or `break`, with a clean status), or `None`. A new rebase
/// would fail there, and its `git rebase --abort` would discard that rebase.
fn rebase_in_progress_reason(runner: &dyn CommandRunner, worktree: &Path) -> Option<String> {
    let git_dir = match worktree_git_dir(runner, worktree) {
        Ok(Some(dir)) => dir,
        Ok(None) => return None,
        Err(e) => {
            return Some(format!(
                "could not check its worktree for a rebase in progress ({e})"
            ));
        }
    };
    REBASE_STATE_DIRS
        .iter()
        .any(|state| git_dir.join(state).exists())
        .then(|| {
            "a rebase is already in progress in its worktree, which is left untouched".to_string()
        })
}

/// The directories git keeps a stopped rebase's state in, inside a
/// worktree's git dir.
const REBASE_STATE_DIRS: [&str; 2] = ["rebase-merge", "rebase-apply"];

/// `worktree`'s git dir, or `None` when git reports none.
fn worktree_git_dir(
    runner: &dyn CommandRunner,
    worktree: &Path,
) -> Result<Option<PathBuf>, String> {
    let cwd = worktree.to_string_lossy();
    match runner.run("git", &["-C", &cwd, "rev-parse", "--git-dir"]) {
        Ok(out) if out.success => {
            let dir = String::from_utf8_lossy(&out.stdout).trim().to_string();
            Ok((!dir.is_empty()).then(|| worktree.join(dir)))
        }
        Ok(out) => Err(String::from_utf8_lossy(&out.stderr).trim_end().to_string()),
        Err(e) => Err(e.to_string()),
    }
}

/// The branch ref a rebase stopped in `worktree` is rebasing, if any. Such a
/// worktree has a detached HEAD, so `git worktree list` does not name it.
fn rebasing_branch_ref(runner: &dyn CommandRunner, worktree: &Path) -> Option<String> {
    let git_dir = worktree_git_dir(runner, worktree).ok().flatten()?;
    REBASE_STATE_DIRS.iter().find_map(|state| {
        std::fs::read_to_string(git_dir.join(state).join("head-name"))
            .ok()
            .map(|name| name.trim().to_string())
    })
}

/// The registered worktree, at whatever path, whose stopped rebase is
/// rebasing `branch`, or `None`. Walks `git worktree list --porcelain` and
/// reads the rebase state of each detached worktree. A listing that fails
/// finds nothing: the `git worktree add` that follows reports any conflict.
pub(crate) fn find_rebasing_worktree_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    branch: &str,
) -> Option<PathBuf> {
    let cwd = repo_root.to_string_lossy();
    let list = runner
        .run("git", &["-C", &cwd, "worktree", "list", "--porcelain"])
        .ok()
        .filter(|out| out.success)?;
    let expected = format!("refs/heads/{branch}");
    let listing = String::from_utf8_lossy(&list.stdout);
    let mut current: Option<PathBuf> = None;
    for line in listing.lines() {
        if let Some(rest) = line.strip_prefix("worktree ") {
            current = Some(PathBuf::from(rest));
        } else if line == "detached"
            && let Some(path) = &current
            && rebasing_branch_ref(runner, path).as_deref() == Some(expected.as_str())
        {
            return Some(path.clone());
        }
    }
    None
}

/// Rebases the branch checked out in `workdir` onto the default branch, inside
/// `workdir` only. On failure the rebase is aborted and a [`REBASE_FAILED`]
/// error returned, leaving the branch at its pre-rebase HEAD.
fn rebase_in_worktree_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    workdir: &Path,
) -> Result<(), PawError> {
    let default = default_branch_with(runner, repo_root)?;
    let cwd = workdir.to_string_lossy();
    let output = runner
        .run_with_env(
            "git",
            &["-C", &cwd, "rebase", &default],
            ORCHESTRATOR_ACTOR_ENV,
        )
        .map_err(|e| PawError::WorktreeError(format!("failed to run git rebase: {e}")))?;
    if !output.success {
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        let _ = runner.run("git", &["-C", &cwd, "rebase", "--abort"]);
        return Err(PawError::WorktreeError(format!(
            "{REBASE_FAILED}: {stderr}"
        )));
    }
    Ok(())
}

/// [`create_worktree`] against an injected runner.
pub(crate) fn create_worktree_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    branch: &str,
    rebase_onto_main: bool,
    placement: WorktreePlacement,
) -> Result<WorktreeCreation, PawError> {
    let worktree_path = resolve_worktree_path(repo_root, branch, placement)?.into_path_buf();
    let cwd = repo_root.to_string_lossy();

    // Rebase agent branch onto the repo's default branch BEFORE the
    // idempotency check. Resolves MILESTONE.md drift item 48: the supervisor
    // advances main while agents are running, so on resume (or fresh launch
    // of an existing branch) the agent's worktree would otherwise be N
    // commits behind main and every subsequent commit chains from a stale
    // baseline. Order matters: rebasing before the idempotency check means a
    // surviving worktree's branch ref is updated transparently on resume.
    // Never rebase over uncommitted work: a dirty worktree keeps the branch on
    // its current HEAD and the reason goes back to the caller. A branch no
    // worktree holds is rebased in the fresh (clean) worktree created for it,
    // never in the main checkout.
    let mut rebase_skipped = None;
    let mut rebase_after_create = false;
    if rebase_onto_main {
        let branch_ref = format!("refs/heads/{branch}");
        let branch_exists = runner
            .run("git", &["-C", &cwd, "rev-parse", "--verify", &branch_ref])
            .is_ok_and(|o| o.success);
        if branch_exists {
            match worktree_for_branch_with(runner, repo_root, branch)? {
                Some(worktree) if same_path(&worktree, repo_root) => {
                    return Err(main_checkout_branch_error(branch));
                }
                Some(worktree) => {
                    rebase_skipped = worktree_skip_reason(runner, &worktree);
                    if rebase_skipped.is_none() {
                        rebase_in_worktree_with(runner, repo_root, &worktree)?;
                    }
                }
                None => match find_rebasing_worktree_with(runner, repo_root, branch) {
                    // A rebase stopped in a worktree at any path, perhaps one
                    // made under the other placement: it holds the branch.
                    Some(held) => {
                        let rebase_skipped = worktree_skip_reason(runner, &held);
                        if rebase_skipped.is_none() {
                            rebase_in_worktree_with(runner, repo_root, &held)?;
                        }
                        return Ok(WorktreeCreation {
                            path: held,
                            branch_created: false,
                            rebase_skipped,
                        });
                    }
                    None => rebase_after_create = true,
                },
            }
        }
    }

    let (path, branch_created, reused) =
        add_or_reuse_worktree(runner, repo_root, branch, worktree_path)?;
    if rebase_after_create && reused {
        // Reused although no worktree listed the branch: a rebase stopped in
        // it (detached HEAD). Judge it like any held worktree.
        rebase_skipped = worktree_skip_reason(runner, &path);
        if rebase_skipped.is_none() {
            rebase_in_worktree_with(runner, repo_root, &path)?;
        }
    } else if rebase_after_create && let Err(e) = rebase_in_worktree_with(runner, repo_root, &path)
    {
        // The worktree was created just now for this rebase and holds nothing
        // else, so removing it leaves the repo as it was.
        let target = path.to_string_lossy();
        let _ = runner.run(
            "git",
            &["-C", &cwd, "worktree", "remove", "--force", &target],
        );
        return Err(e);
    }
    Ok(WorktreeCreation {
        path,
        branch_created,
        rebase_skipped,
    })
}

/// Reuses the worktree registered for `branch` at `worktree_path`, or adds
/// one, returning its path, whether the branch was created and whether an
/// existing worktree was reused.
fn add_or_reuse_worktree(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    branch: &str,
    worktree_path: PathBuf,
) -> Result<(PathBuf, bool, bool), PawError> {
    let cwd = repo_root.to_string_lossy();

    // If a worktree already exists at this path AND is registered with git for
    // the same branch, treat it as a successful (idempotent) creation. This is
    // the resume / crash-recovery path — the worktree survived a previous
    // session and `git paw start` should reuse it instead of bailing on
    // "already exists".
    if worktree_path.exists() {
        // Canonicalize the expected path so symlink-resolved porcelain output
        // (e.g. macOS's `/private/var/folders/...` vs `/var/folders/...`)
        // compares equal to the path git-paw computed for the worktree.
        let expected_canonical = std::fs::canonicalize(&worktree_path).ok();
        let list = runner
            .run("git", &["-C", &cwd, "worktree", "list", "--porcelain"])
            .map_err(|e| {
                PawError::WorktreeError(format!("failed to run git worktree list: {e}"))
            })?;
        if list.success {
            let listing = String::from_utf8_lossy(&list.stdout);
            let expected_branch_ref = format!("refs/heads/{branch}");
            // Parse porcelain blocks separated by blank lines. Each block has
            // `worktree <path>` and `branch <ref>` lines.
            let mut current_path: Option<PathBuf> = None;
            for line in listing.lines() {
                if let Some(rest) = line.strip_prefix("worktree ") {
                    current_path = std::fs::canonicalize(PathBuf::from(rest)).ok();
                    continue;
                }
                let path_matches = match (&current_path, &expected_canonical) {
                    (Some(p), Some(e)) => p == e,
                    _ => false,
                };
                if !path_matches {
                    continue;
                }
                if let Some(rest) = line.strip_prefix("branch ")
                    && rest == expected_branch_ref
                {
                    return Ok((worktree_path, false, true));
                }
                // A rebase stopped in the worktree detaches its HEAD; it still
                // belongs to `branch` when that rebase is rebasing it.
                if line == "detached"
                    && rebasing_branch_ref(runner, &worktree_path).as_deref()
                        == Some(expected_branch_ref.as_str())
                {
                    return Ok((worktree_path, false, true));
                }
            }
        }
        // Path exists but not as a git worktree for this branch — let the
        // `git worktree add` call below produce its usual error so the user
        // sees something actionable.
    }

    // Try with existing branch first.
    let target = worktree_path.to_string_lossy();
    let output = runner
        .run("git", &["-C", &cwd, "worktree", "add", &target, branch])
        .map_err(|e| PawError::WorktreeError(format!("failed to run git worktree add: {e}")))?;

    if output.success {
        return Ok((worktree_path, false, false));
    }

    let stderr = String::from_utf8_lossy(&output.stderr);

    // If the branch doesn't exist, create it with -b.
    if stderr.contains("invalid reference") {
        let output = runner
            .run(
                "git",
                &["-C", &cwd, "worktree", "add", "-b", branch, &target],
            )
            .map_err(|e| {
                PawError::WorktreeError(format!("failed to run git worktree add -b: {e}"))
            })?;

        if output.success {
            return Ok((worktree_path, true, false));
        }

        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(PawError::WorktreeError(format!(
            "git worktree add -b failed for branch '{branch}': {stderr}"
        )));
    }

    Err(PawError::WorktreeError(format!(
        "git worktree add failed for branch '{branch}': {stderr}"
    )))
}

/// Removes the worktree at the given path.
///
/// The path should be the worktree directory path, not a branch name.
pub fn remove_worktree(repo_root: &Path, worktree_path: &Path) -> Result<(), PawError> {
    remove_worktree_with(&RealCommandRunner, repo_root, worktree_path)
}

/// [`remove_worktree`] against an injected runner.
///
/// `worktree_path` reaches argv via [`Path::to_string_lossy`], so a
/// (Unix-legal) non-UTF-8 path is passed to `git` with its invalid bytes
/// replaced rather than verbatim — the removal then fails cleanly instead of
/// panicking. git-paw never produces such a path itself: it derives every
/// worktree path from a repository root that [`validate_repo`] already decoded
/// lossily, plus an ASCII-safe [`branch_slug`].
pub(crate) fn remove_worktree_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    worktree_path: &Path,
) -> Result<(), PawError> {
    // Always pass --force per `git-operations/spec.md`'s "SHALL force-remove a
    // worktree" requirement. `remove_worktree` is only called from purge,
    // which is destructive by nature: an agent that produced uncommitted or
    // untracked files in its worktree would otherwise trip "contains modified
    // or untracked files, use --force to delete it" and leak the worktree on
    // disk even though the user already typed `--force` at the CLI.
    let cwd = repo_root.to_string_lossy();
    let target = worktree_path.to_string_lossy();
    let output = runner
        .run(
            "git",
            &["-C", &cwd, "worktree", "remove", "--force", &target],
        )
        .map_err(|e| {
            PawError::WorktreeError(format!(
                "failed to remove worktree at {}: {e}",
                worktree_path.display()
            ))
        })?;

    if !output.success {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(PawError::WorktreeError(format!(
            "git worktree remove failed for worktree at {}: {stderr}",
            worktree_path.display()
        )));
    }

    Ok(())
}

/// Prunes stale worktree registrations from the git worktree list.
///
/// This should be called before creating new worktrees to avoid conflicts.
pub fn prune_worktrees(repo_root: &Path) -> Result<(), PawError> {
    prune_worktrees_with(&RealCommandRunner, repo_root)
}

/// [`prune_worktrees`] against an injected runner.
pub(crate) fn prune_worktrees_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
) -> Result<(), PawError> {
    let cwd = repo_root.to_string_lossy();
    let output = runner
        .run("git", &["-C", &cwd, "worktree", "prune"])
        .map_err(|e| PawError::WorktreeError(format!("failed to prune worktrees: {e}")))?;

    if !output.success {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(PawError::WorktreeError(format!(
            "git worktree prune failed: {stderr}"
        )));
    }

    Ok(())
}

/// One worktree registration from `git worktree list --porcelain`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeRegistration {
    /// The registered worktree path.
    pub path: PathBuf,
    /// Whether git marks it `prunable` (its directory is gone).
    pub prunable: bool,
}

/// Parses `git worktree list --porcelain` into its registrations. Pure.
#[must_use]
pub fn parse_worktree_registrations(porcelain: &str) -> Vec<WorktreeRegistration> {
    let mut out: Vec<WorktreeRegistration> = Vec::new();
    for line in porcelain.lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            out.push(WorktreeRegistration {
                path: PathBuf::from(path),
                prunable: false,
            });
        } else if (line == "prunable" || line.starts_with("prunable "))
            && let Some(last) = out.last_mut()
        {
            last.prunable = true;
        }
    }
    out
}

/// Every worktree `repo_root`'s repository registers.
///
/// # Errors
///
/// Returns [`PawError::WorktreeError`] when `git worktree list` cannot run or
/// fails.
pub fn worktree_registrations(repo_root: &Path) -> Result<Vec<WorktreeRegistration>, PawError> {
    worktree_registrations_with(&RealCommandRunner, repo_root)
}

/// [`worktree_registrations`] against an injected runner.
pub(crate) fn worktree_registrations_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
) -> Result<Vec<WorktreeRegistration>, PawError> {
    let cwd = repo_root.to_string_lossy();
    let out = runner
        .run("git", &["-C", &cwd, "worktree", "list", "--porcelain"])
        .map_err(|e| PawError::WorktreeError(format!("failed to run git worktree list: {e}")))?;
    if !out.success {
        return Err(PawError::WorktreeError(format!(
            "git worktree list failed: {}",
            String::from_utf8_lossy(&out.stderr)
        )));
    }
    Ok(parse_worktree_registrations(&String::from_utf8_lossy(
        &out.stdout,
    )))
}

/// Parses the ids of the registrations `git worktree prune --dry-run
/// --verbose` would remove, from lines `Removing worktrees/<id>: <reason>`.
/// Pure.
#[must_use]
pub fn parse_prune_dry_run(output: &str) -> Vec<String> {
    output
        .lines()
        .filter_map(|line| {
            let rest = line.trim().strip_prefix("Removing worktrees/")?;
            let id = rest.split_once(':').map_or(rest, |(id, _)| id).trim();
            (!id.is_empty()).then(|| id.to_string())
        })
        .collect()
}

/// A registration `git worktree prune` would remove.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PruneCandidate {
    /// The id under git's `worktrees/` metadata directory.
    pub id: String,
    /// The worktree path the registration points at, when it can be read and
    /// `git worktree list` lists it.
    pub path: Option<PathBuf>,
}

/// What `git worktree prune` would remove in `repo_root`'s repository,
/// without removing anything.
///
/// Each id is mapped to its worktree path through the registration's
/// `gitdir` file, and the mapping is kept only when `git worktree list`
/// lists that path, so an id that cannot be placed stays unmapped.
///
/// # Errors
///
/// Returns [`PawError::WorktreeError`] when a git call cannot run or fails.
pub fn prune_dry_run(repo_root: &Path) -> Result<Vec<PruneCandidate>, PawError> {
    prune_dry_run_with(&RealCommandRunner, repo_root)
}

/// [`prune_dry_run`] against an injected runner.
pub(crate) fn prune_dry_run_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
) -> Result<Vec<PruneCandidate>, PawError> {
    let cwd = repo_root.to_string_lossy();
    let out = runner
        .run(
            "git",
            &["-C", &cwd, "worktree", "prune", "--dry-run", "--verbose"],
        )
        .map_err(|e| PawError::WorktreeError(format!("failed to run git worktree prune: {e}")))?;
    if !out.success {
        return Err(PawError::WorktreeError(format!(
            "git worktree prune --dry-run failed: {}",
            String::from_utf8_lossy(&out.stderr)
        )));
    }
    let mut text = String::from_utf8_lossy(&out.stderr).into_owned();
    text.push('\n');
    text.push_str(&String::from_utf8_lossy(&out.stdout));
    let ids = parse_prune_dry_run(&text);
    if ids.is_empty() {
        return Ok(Vec::new());
    }

    let common = runner
        .run("git", &["-C", &cwd, "rev-parse", "--git-common-dir"])
        .map_err(|e| PawError::WorktreeError(format!("failed to run git rev-parse: {e}")))?;
    let common_dir = common.success.then(|| {
        let raw = String::from_utf8_lossy(&common.stdout).trim().to_string();
        let p = PathBuf::from(raw);
        if p.is_absolute() {
            p
        } else {
            repo_root.join(p)
        }
    });
    let listed: Vec<PathBuf> = worktree_registrations_with(runner, repo_root)?
        .into_iter()
        .map(|r| r.path)
        .collect();

    Ok(ids
        .into_iter()
        .map(|id| {
            let path = common_dir
                .as_ref()
                .and_then(|dir| {
                    std::fs::read_to_string(dir.join("worktrees").join(&id).join("gitdir")).ok()
                })
                .map(|gitdir| {
                    let gitdir = PathBuf::from(gitdir.trim());
                    match gitdir.file_name() {
                        Some(name) if name == ".git" => gitdir
                            .parent()
                            .map_or_else(|| gitdir.clone(), Path::to_path_buf),
                        _ => gitdir,
                    }
                })
                .filter(|p| listed.contains(p));
            PruneCandidate { id, path }
        })
        .collect())
}

/// Checks the selected specs for uncommitted changes.
///
/// Returns the ids of the specs that have modified, added or untracked files.
/// Each spec is probed with `git status --porcelain` at the location its
/// format's backend reports for it (`locations`, keyed by spec id, as
/// [`crate::specs::locate_specs`] returns it), relative to `repo_root`. A spec
/// with no location is skipped.
pub fn check_uncommitted_specs<S: std::hash::BuildHasher>(
    repo_root: &Path,
    specs: &[SpecEntry],
    locations: &HashMap<String, SpecLocation, S>,
) -> Result<Vec<String>, PawError> {
    check_uncommitted_specs_with(&RealCommandRunner, repo_root, specs, locations)
}

/// Whether the relative path `rel` stays inside the directory it is
/// relative to, read lexically: not absolute, and no `..` climbs above it.
fn stays_inside(rel: &Path) -> bool {
    let mut depth = 0usize;
    for part in rel.components() {
        match part {
            std::path::Component::Normal(_) => depth += 1,
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                let Some(up) = depth.checked_sub(1) else {
                    return false;
                };
                depth = up;
            }
            std::path::Component::RootDir | std::path::Component::Prefix(_) => return false,
        }
    }
    true
}

/// `path` relative to `repo_root` when it lies inside the repository, or
/// `None` when it lies outside. The lexical reading decides first; a path
/// that reads as outside is resolved through symlinks (`/var` and
/// `/private/var`, a linked specs directory) before it is ruled out.
fn path_in_repo(repo_root: &Path, path: &Path) -> Option<PathBuf> {
    let rel = path.strip_prefix(repo_root).unwrap_or(path);
    if stays_inside(rel) {
        return Some(rel.to_path_buf());
    }
    let root = repo_root.canonicalize().ok()?;
    let resolved = path.canonicalize().ok()?;
    resolved.strip_prefix(&root).ok().map(Path::to_path_buf)
}

/// [`check_uncommitted_specs`] against an injected runner.
pub(crate) fn check_uncommitted_specs_with<S: std::hash::BuildHasher>(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    specs: &[SpecEntry],
    locations: &HashMap<String, SpecLocation, S>,
) -> Result<Vec<String>, PawError> {
    let mut uncommitted_specs = Vec::new();

    let cwd = repo_root.to_string_lossy();

    for spec in specs {
        let Some(location) = locations.get(&spec.id) else {
            continue;
        };
        // A spec kept outside the repository (`[specs] dir = "../shared"`)
        // is not git's to report on here, and `git status` would fail.
        let Some(rel) = path_in_repo(repo_root, &location.path) else {
            continue;
        };
        let porcelain_target = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");

        let output = runner
            .run(
                "git",
                &["-C", &cwd, "status", "--porcelain", "--", &porcelain_target],
            )
            .map_err(|e| {
                PawError::BranchError(format!(
                    "failed to run git status for spec {}: {e}",
                    spec.id
                ))
            })?;

        if !output.success {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(PawError::BranchError(format!(
                "git status failed for spec {}: {stderr}",
                spec.id
            )));
        }

        let status_output = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !status_output.is_empty() {
            uncommitted_specs.push(spec.id.clone());
        }
    }

    Ok(uncommitted_specs)
}

/// Returns the list of files with uncommitted changes in `worktree_root`.
///
/// Runs `git --no-optional-locks status --porcelain -z` inside the worktree —
/// without the optional index refresh, so probing a worktree a running agent
/// is using never takes its `index.lock` — and parses each
/// NUL-terminated record's path (the portion after the 3-character XY-status
/// prefix). NUL-delimiting — rather than newline-splitting — is what makes
/// this robust: with `-z`, git emits paths verbatim (never quoted) and never
/// wraps a record across delimiters, so a path that itself contains a newline,
/// or file content that would otherwise bleed across lines, always stays a
/// single record. Newline-splitting `git status --porcelain` (the prior
/// implementation) could mis-read such a fragment as a phantom "file" — which
/// surfaced as `git paw remove` refusing a clean just-started worktree over a
/// bogus dirty entry. Untracked, modified, staged, and renamed entries are all
/// included. An empty vec means the worktree is clean. Used by `git paw
/// remove`'s uncommitted-work safety check (design D7).
pub fn uncommitted_files(worktree_root: &Path) -> Result<Vec<String>, PawError> {
    uncommitted_files_with(&RealCommandRunner, worktree_root)
}

/// [`uncommitted_files`] against an injected runner.
pub(crate) fn uncommitted_files_with(
    runner: &dyn CommandRunner,
    worktree_root: &Path,
) -> Result<Vec<String>, PawError> {
    let cwd = worktree_root.to_string_lossy();
    let output = runner
        .run(
            "git",
            &[
                "--no-optional-locks",
                "-C",
                &cwd,
                "status",
                "--porcelain",
                "-z",
            ],
        )
        .map_err(|e| {
            PawError::WorktreeError(format!(
                "failed to run git status in {}: {e}",
                worktree_root.display()
            ))
        })?;

    if !output.success {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(PawError::WorktreeError(format!(
            "git status failed in {}: {stderr}",
            worktree_root.display()
        )));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    // Porcelain v1 with `-z`: each entry is a NUL-terminated record `XY <path>`
    // (status in bytes 0..2, a space at byte 2, path from byte 3). A
    // rename/copy carries `R`/`C` in the index (X) column and is followed by a
    // SECOND NUL-terminated field holding the original path; report the new
    // path and consume that origin field. Splitting on NUL (not newlines) means
    // a path containing a newline stays one record, so content can never be
    // mistaken for a filename.
    let mut files = Vec::new();
    let mut records = stdout.split('\0');
    while let Some(rec) = records.next() {
        if rec.len() <= 3 {
            continue;
        }
        let is_rename_or_copy = matches!(rec.as_bytes()[0], b'R' | b'C');
        files.push(rec[3..].to_string());
        if is_rename_or_copy {
            // The origin path occupies the next NUL-delimited field.
            let _ = records.next();
        }
    }
    Ok(files)
}

/// Merges the specified branch into the current branch.
///
/// Returns `true` if the merge was successful, `false` if there were conflicts.
pub fn merge_branch(repo_root: &Path, branch: &str) -> Result<bool, PawError> {
    merge_branch_with(&RealCommandRunner, repo_root, branch)
}

/// [`merge_branch`] against an injected runner.
pub(crate) fn merge_branch_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    branch: &str,
) -> Result<bool, PawError> {
    let cwd = repo_root.to_string_lossy();
    let output = runner
        .run(
            "git",
            &["-C", &cwd, "merge", "--no-ff", "--no-commit", branch],
        )
        .map_err(|e| {
            PawError::WorktreeError(format!("failed to run git merge for branch {branch}: {e}"))
        })?;

    if !output.success {
        let stderr = String::from_utf8_lossy(&output.stderr);
        // Check if this is a conflict (exit code 1) vs other error
        if output.code == Some(1) {
            return Ok(false);
        }
        return Err(PawError::WorktreeError(format!(
            "git merge failed for branch {branch}: {stderr}"
        )));
    }

    Ok(true)
}

/// Whether `ancestor` is an ancestor of (or equal to) `descendant` —
/// `git merge-base --is-ancestor <ancestor> <descendant>`.
///
/// Both arguments are revisions as git reads them (a full ref or a SHA);
/// callers pass `refs/heads/<name>` so a same-named tag cannot answer.
///
/// # Errors
/// Returns [`PawError::WorktreeError`] if `git merge-base` cannot be spawned,
/// or exits with a code other than `0` or `1` (a bad revision).
pub(crate) fn is_ancestor_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    ancestor: &str,
    descendant: &str,
) -> Result<bool, PawError> {
    let cwd = repo_root.to_string_lossy();
    let output = runner
        .run(
            "git",
            &[
                "-C",
                &cwd,
                "merge-base",
                "--is-ancestor",
                ancestor,
                descendant,
            ],
        )
        .map_err(|e| PawError::WorktreeError(format!("failed to run git merge-base: {e}")))?;
    match output.code {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(PawError::WorktreeError(format!(
            "git merge-base --is-ancestor could not compare {ancestor} against {descendant}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))),
    }
}

/// Moves `refs/heads/<branch>` to `new` only if it still points at `old` —
/// `git update-ref refs/heads/<branch> <new> <old>`. With `old` set to the
/// all-zero object name the ref must not exist yet.
///
/// # Errors
/// Returns [`PawError::BranchError`] when git cannot be spawned or refuses the
/// update, which includes the ref having moved away from `old`.
pub(crate) fn update_ref_cas_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    branch: &str,
    new: &str,
    old: &str,
) -> Result<(), PawError> {
    let cwd = repo_root.to_string_lossy();
    let branch_ref = heads_ref(branch);
    let output = runner
        .run("git", &["-C", &cwd, "update-ref", &branch_ref, new, old])
        .map_err(|e| PawError::BranchError(format!("failed to run git update-ref: {e}")))?;
    if !output.success {
        return Err(PawError::BranchError(format!(
            "could not move {branch_ref} from {old} to {new} (did it move meanwhile?): {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(())
}

/// Whether `name` is a valid branch name — `git check-ref-format --branch`.
///
/// # Errors
/// Returns [`PawError::BranchError`] only if git cannot be spawned.
pub(crate) fn check_ref_format_branch_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    name: &str,
) -> Result<bool, PawError> {
    let cwd = repo_root.to_string_lossy();
    let output = runner
        .run("git", &["-C", &cwd, "check-ref-format", "--branch", name])
        .map_err(|e| PawError::BranchError(format!("failed to run git check-ref-format: {e}")))?;
    Ok(output.success)
}

/// What `git merge-tree --write-tree` found for merging two branches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MergeTree {
    /// The merge is clean; the merged tree's object name.
    Clean(String),
    /// The merge conflicts in these paths.
    Conflict(Vec<String>),
}

/// Merges `branch` into `target` in memory —
/// `git merge-tree --write-tree --name-only --no-messages` — touching no
/// checkout, index or ref.
///
/// # Errors
/// Returns [`PawError::WorktreeError`] if git cannot be spawned or fails for a
/// reason other than a conflict.
pub(crate) fn merge_tree_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    target: &str,
    branch: &str,
) -> Result<MergeTree, PawError> {
    merge_tree_revs_with(runner, repo_root, &heads_ref(target), &heads_ref(branch))
}

/// [`merge_tree_with`] over two revisions as git reads them.
fn merge_tree_revs_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    ours: &str,
    theirs: &str,
) -> Result<MergeTree, PawError> {
    let cwd = repo_root.to_string_lossy();
    let output = runner
        .run(
            "git",
            &[
                "-C",
                &cwd,
                "merge-tree",
                "--write-tree",
                "--name-only",
                "--no-messages",
                ours,
                theirs,
            ],
        )
        .map_err(|e| PawError::WorktreeError(format!("failed to run git merge-tree: {e}")))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut lines = stdout.lines();
    let tree = lines.next().unwrap_or_default().trim().to_string();
    match output.code {
        Some(0) if !tree.is_empty() => Ok(MergeTree::Clean(tree)),
        Some(1) => {
            let mut paths: Vec<String> = lines
                .take_while(|l| !l.is_empty())
                .map(str::to_string)
                .collect();
            paths.dedup();
            Ok(MergeTree::Conflict(paths))
        }
        _ => Err(PawError::WorktreeError(format!(
            "git merge-tree could not merge {theirs} into {ours}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))),
    }
}

/// Tracked files with uncommitted changes in `worktree` —
/// `git status --porcelain --untracked-files=no`. Untracked files are left
/// out: a merge in that checkout cannot lose them (git refuses to overwrite
/// one).
///
/// # Errors
/// Returns [`PawError::WorktreeError`] if git cannot be spawned or fails.
pub(crate) fn tracked_changes_with(
    runner: &dyn CommandRunner,
    worktree: &Path,
) -> Result<Vec<String>, PawError> {
    let cwd = worktree.to_string_lossy();
    let output = runner
        .run(
            "git",
            &[
                "--no-optional-locks",
                "-C",
                &cwd,
                "status",
                "--porcelain",
                "--untracked-files=no",
            ],
        )
        .map_err(|e| PawError::WorktreeError(format!("failed to run git status: {e}")))?;
    if !output.success {
        return Err(PawError::WorktreeError(format!(
            "git status failed in {}: {}",
            worktree.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|l| l.len() > 3)
        .map(|l| l[3..].to_string())
        .collect())
}

/// How [`merge_in_worktree_with`] integrates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorktreeMerge {
    /// `git merge --no-ff --no-edit -m <message>`.
    MergeCommit,
}

/// Merges `branch` into whatever `worktree` has checked out, inside that
/// worktree, so its files follow the ref. A failed merge is aborted
/// (`git merge --abort`) before the error is returned, so no merge state or
/// conflict marker is left behind.
///
/// # Errors
/// Returns [`PawError::WorktreeError`] if git cannot be spawned or the merge
/// fails.
pub(crate) fn merge_in_worktree_with(
    runner: &dyn CommandRunner,
    worktree: &Path,
    branch: &str,
    how: WorktreeMerge,
    message: &str,
) -> Result<(), PawError> {
    let cwd = worktree.to_string_lossy();
    let branch_ref = heads_ref(branch);
    let mut argv: Vec<&str> = vec!["-C", &cwd, "merge"];
    match how {
        WorktreeMerge::MergeCommit => {
            argv.extend(["--no-ff", "--no-edit", "-m", message, &branch_ref]);
        }
    }
    let output = runner
        .run("git", &argv)
        .map_err(|e| PawError::WorktreeError(format!("failed to run git merge: {e}")))?;
    if output.success {
        return Ok(());
    }
    if how == WorktreeMerge::MergeCommit {
        // Best effort: nothing to abort when the merge never started.
        let _ = runner.run("git", &["-C", &cwd, "merge", "--abort"]);
    }
    Err(PawError::WorktreeError(format!(
        "git merge of {branch} in {} failed: {}",
        worktree.display(),
        String::from_utf8_lossy(&output.stderr).trim()
    )))
}

/// Creates a merge commit of `branch` into `target` without a checkout:
/// `git merge-tree --write-tree` → `git commit-tree <tree> -p <target_tip>
/// -p <branch>` → a compare-and-swap `update-ref` of `target` from
/// `target_tip`. Returns the new commit's object name.
///
/// # Errors
/// Returns [`PawError::IntegrationRefused`] naming the paths when the merge
/// conflicts (nothing is written), and [`PawError::WorktreeError`] /
/// [`PawError::BranchError`] when git fails or the target moved away from
/// `target_tip`.
pub(crate) fn merge_commit_without_checkout_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    target: &str,
    target_tip: &str,
    branch: &str,
    message: &str,
) -> Result<String, PawError> {
    // Merge against the observed tip, the commit the merge will name as its
    // first parent, so the tree and the parents always agree.
    let tree = match merge_tree_revs_with(runner, repo_root, target_tip, &heads_ref(branch))? {
        MergeTree::Clean(tree) => tree,
        MergeTree::Conflict(paths) => {
            return Err(PawError::IntegrationRefused(format!(
                "merging '{branch}' into '{target}' conflicts in: {}",
                paths.join(", ")
            )));
        }
    };
    let cwd = repo_root.to_string_lossy();
    let branch_ref = heads_ref(branch);
    let output = runner
        .run(
            "git",
            &[
                "-C",
                &cwd,
                "commit-tree",
                &tree,
                "-p",
                target_tip,
                "-p",
                &branch_ref,
                "-m",
                message,
            ],
        )
        .map_err(|e| PawError::WorktreeError(format!("failed to run git commit-tree: {e}")))?;
    let commit = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if !output.success || commit.is_empty() {
        return Err(PawError::WorktreeError(format!(
            "git commit-tree failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    update_ref_cas_with(runner, repo_root, target, &commit, target_tip)?;
    Ok(commit)
}

/// Deletes a branch.
pub fn delete_branch(repo_root: &Path, branch: &str) -> Result<(), PawError> {
    delete_branch_with(&RealCommandRunner, repo_root, branch)
}

/// [`delete_branch`] against an injected runner.
pub(crate) fn delete_branch_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    branch: &str,
) -> Result<(), PawError> {
    let cwd = repo_root.to_string_lossy();
    let output = runner
        .run("git", &["-C", &cwd, "branch", "-D", branch])
        .map_err(|e| PawError::BranchError(format!("failed to delete branch {branch}: {e}")))?;

    if !output.success {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(PawError::BranchError(format!(
            "git branch -D failed for branch {branch}: {stderr}"
        )));
    }

    Ok(())
}

/// Excludes a file from git tracking by adding it to `info/exclude`.
///
/// This prevents the file from being tracked by git without modifying the
/// repository's `.gitignore` file, which is useful for worktree-specific
/// files that should not be committed. Idempotent: an entry already present is
/// not duplicated.
///
/// **Linked worktrees.** Git reads `info/exclude` from the *common* git
/// directory, never the per-worktree git directory, so for a linked worktree
/// (`<worktree>/.git` is a file pointing at `<common>/worktrees/<id>`) the
/// entry is written to the common dir's `info/exclude`. Writing it to the
/// per-worktree dir — as an earlier version did — has no effect: git silently
/// ignores it, so the path would remain stageable.
pub fn exclude_from_git(worktree_root: &Path, filename: &str) -> Result<(), PawError> {
    // Resolve the effective `info/exclude` path. For a normal repo this is
    // `<worktree>/.git/info/exclude`; for a linked worktree it is the common
    // dir's `info/exclude`.
    let dot_git = worktree_root.join(".git");
    let exclude_file = if dot_git.is_file() {
        let gitdir = std::fs::read_to_string(&dot_git)
            .ok()
            .and_then(|s| s.strip_prefix("gitdir: ").map(|s| s.trim().to_owned()))
            .unwrap_or_default();
        // A linked worktree's git dir is `<common>/worktrees/<id>`; strip the
        // last two components to reach the common dir.
        let worktree_git_dir = PathBuf::from(&gitdir);
        let common_dir = worktree_git_dir
            .parent()
            .and_then(Path::parent)
            .map_or_else(|| worktree_git_dir.clone(), Path::to_path_buf);
        common_dir.join("info").join("exclude")
    } else {
        dot_git.join("info").join("exclude")
    };

    // Read existing exclude patterns
    let existing = if exclude_file.exists() {
        std::fs::read_to_string(&exclude_file).unwrap_or_default()
    } else {
        String::new()
    };

    // Add the filename if not already present
    if !existing.lines().any(|line| line.trim() == filename) {
        let mut updated = existing;
        if !updated.ends_with('\n') && !updated.is_empty() {
            updated.push('\n');
        }
        updated.push_str(filename);
        updated.push('\n');

        // Create the `info/` directory if it doesn't exist.
        if let Some(parent) = exclude_file.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                PawError::SessionError(format!("failed to create .git/info directory: {e}"))
            })?;
        }

        std::fs::write(&exclude_file, updated).map_err(|e| {
            PawError::SessionError(format!("failed to write to .git/info/exclude: {e}"))
        })?;
    }

    Ok(())
}

/// Marks a file as assume-unchanged in git's index.
///
/// This prevents `git add -A`, `git add .`, and `git commit -a` from
/// staging the file. Returns `Ok` even if the command fails, as this
/// is a belt-and-suspenders measure.
pub fn assume_unchanged(worktree_root: &Path, filename: &str) -> Result<(), PawError> {
    assume_unchanged_with(&RealCommandRunner, worktree_root, filename)
}

/// [`assume_unchanged`] against an injected runner.
// Always-`Ok` by design: the wrap mirrors the public sibling's `Result`
// contract, which callers already use with `?`, and this call is
// belt-and-suspenders so its failure is deliberately silent.
#[allow(clippy::unnecessary_wraps)]
pub(crate) fn assume_unchanged_with(
    runner: &dyn CommandRunner,
    worktree_root: &Path,
    filename: &str,
) -> Result<(), PawError> {
    // `CommandRunner::run` (captured) rather than `run_inheriting_stdio` so
    // git's "fatal: Unable to mark file" stderr (emitted when the file isn't
    // tracked) doesn't bleed through to the parent process. This is
    // belt-and-suspenders — failure is silent by design because
    // `exclude_from_git` is the primary protection for untracked AGENTS.md.
    let cwd = worktree_root.to_string_lossy();
    let _ = runner.run(
        "git",
        &["-C", &cwd, "update-index", "--assume-unchanged", filename],
    );
    Ok(())
}

/// Clears the assume-unchanged bit on a file in git's index.
///
/// Undoes a prior `git update-index --assume-unchanged`, so the file is
/// reported by `git status` and staged by `git add -A` again. Returns `Ok`
/// even if the command fails (e.g. the file is untracked, or no bit was set),
/// because this is a self-healing measure: worktrees created by an older
/// git-paw version may carry a stale assume-unchanged bit on `AGENTS.md`, and
/// clearing it on every start makes the upgrade transparent to the user.
pub fn no_assume_unchanged(worktree_root: &Path, filename: &str) -> Result<(), PawError> {
    no_assume_unchanged_with(&RealCommandRunner, worktree_root, filename)
}

/// [`no_assume_unchanged`] against an injected runner.
// Always-`Ok` by design — see [`assume_unchanged_with`].
#[allow(clippy::unnecessary_wraps)]
pub(crate) fn no_assume_unchanged_with(
    runner: &dyn CommandRunner,
    worktree_root: &Path,
    filename: &str,
) -> Result<(), PawError> {
    // `CommandRunner::run` (captured) rather than `run_inheriting_stdio` so
    // git's stderr (emitted when the file isn't tracked) doesn't bleed through
    // to the parent process.
    let cwd = worktree_root.to_string_lossy();
    let _ = runner.run(
        "git",
        &[
            "-C",
            &cwd,
            "update-index",
            "--no-assume-unchanged",
            filename,
        ],
    );
    Ok(())
}

/// One commit read by [`commits_in_range`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitSummary {
    /// The full commit id.
    pub sha: String,
    /// The abbreviated commit id.
    pub short_sha: String,
    /// The author date, strict ISO 8601 (`%aI`).
    pub author_date: String,
    /// The subject line.
    pub subject: String,
}

/// The commits reachable from `to` but not from `from`, oldest first
/// (`git log --reverse from..to`).
///
/// # Errors
/// Returns [`PawError::BranchError`] when git cannot run or either end does
/// not resolve.
pub fn commits_in_range(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    from: &str,
    to: &str,
) -> Result<Vec<CommitSummary>, PawError> {
    let cwd = repo_root.to_string_lossy();
    let range = format!("{from}..{to}");
    let output = runner
        .run(
            "git",
            &[
                "-C",
                &cwd,
                "log",
                "--reverse",
                "--format=%H%x1f%h%x1f%aI%x1f%s",
                // A recorded ref is data: it must never parse as an option.
                "--end-of-options",
                &range,
            ],
        )
        .map_err(|e| PawError::BranchError(format!("failed to run git log: {e}")))?;
    if !output.success {
        return Err(PawError::BranchError(format!(
            "git log {range} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(parse_commit_log(&String::from_utf8_lossy(&output.stdout)))
}

/// Parses `%H%x1f%h%x1f%aI%x1f%s` lines. The unit separator never occurs in
/// the first three fields, so the subject keeps any text it holds.
fn parse_commit_log(stdout: &str) -> Vec<CommitSummary> {
    stdout
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(4, '\u{1f}');
            Some(CommitSummary {
                sha: fields.next()?.to_owned(),
                short_sha: fields.next()?.to_owned(),
                author_date: fields.next()?.to_owned(),
                subject: fields.next().unwrap_or_default().to_owned(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use tempfile::TempDir;

    /// A spec reached through a symlink outside the repository that
    /// resolves inside it is inside; a plain `../` path is outside.
    #[cfg(unix)]
    #[test]
    fn a_path_is_judged_inside_the_repository_after_resolving_symlinks() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("repo");
        std::fs::create_dir_all(root.join("specs")).unwrap();
        std::fs::write(root.join("specs").join("a.md"), "x").unwrap();
        std::os::unix::fs::symlink(root.join("specs"), tmp.path().join("alias")).unwrap();
        std::fs::create_dir_all(tmp.path().join("shared")).unwrap();
        std::fs::write(tmp.path().join("shared").join("b.md"), "x").unwrap();

        assert_eq!(
            super::path_in_repo(&root, &root.join("../alias/a.md")),
            Some(PathBuf::from("specs/a.md"))
        );
        assert_eq!(
            super::path_in_repo(&root, &root.join("../shared/b.md")),
            None
        );
        assert_eq!(
            super::path_in_repo(&root, &root.join("specs/a.md")),
            Some(PathBuf::from("specs/a.md"))
        );
    }

    use crate::config::WorktreePlacement;
    use crate::error::PawError;
    use crate::git::{
        WorktreeCreation, branch_slug, create_worktree, worktree_display_path, worktree_path_for,
    };

    /// Sets up a temp repo with `origin/HEAD` pointing to `refs/heads/main`,
    /// an initial commit on `main`, and the `feat/example` branch at the same
    /// commit. The fixture is what `create_worktree` expects when called with
    /// `rebase_onto_main = true`.
    struct RebaseRepo {
        _sandbox: TempDir,
        repo: PathBuf,
    }

    impl RebaseRepo {
        fn path(&self) -> &Path {
            &self.repo
        }
    }

    fn run_git(dir: &Path, args: &[&str]) {
        let output = Command::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .expect("run git command");
        assert!(
            output.status.success(),
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn capture_git(dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .expect("run git command");
        assert!(
            output.status.success(),
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    /// Builds a repo with `origin/main` tracking set up so `default_branch()`
    /// resolves cleanly. The repo is on `main` at one commit; `feat/example`
    /// is created at the same commit (caller advances either side as needed).
    fn setup_rebase_repo() -> RebaseRepo {
        let sandbox = TempDir::new().expect("tempdir");
        let bare = sandbox.path().join("bare.git");
        let repo = sandbox.path().join("repo");
        std::fs::create_dir_all(&bare).unwrap();

        run_git(&bare, &["init", "--bare", "-b", "main"]);

        // Clone the bare repo as a worktree-capable working repo.
        let status = Command::new("git")
            .args([
                "clone",
                bare.to_str().unwrap(),
                repo.to_str().unwrap(),
                "--origin",
                "origin",
            ])
            .status()
            .expect("git clone");
        assert!(status.success());

        run_git(&repo, &["config", "user.email", "test@test.com"]);
        run_git(&repo, &["config", "user.name", "Test"]);
        run_git(&repo, &["checkout", "-b", "main"]);
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        run_git(&repo, &["add", "."]);
        run_git(&repo, &["commit", "-m", "init"]);
        run_git(&repo, &["push", "-u", "origin", "main"]);
        run_git(&bare, &["symbolic-ref", "HEAD", "refs/heads/main"]);
        run_git(&repo, &["remote", "set-head", "origin", "main"]);
        run_git(&repo, &["branch", "feat/example"]);

        RebaseRepo {
            _sandbox: sandbox,
            repo,
        }
    }

    fn advance_main(repo: &Path, commits: usize) {
        for i in 0..commits {
            std::fs::write(repo.join(format!("main-{i}.txt")), format!("v{i}\n")).unwrap();
            run_git(repo, &["add", "."]);
            run_git(repo, &["commit", "-m", &format!("main commit {i}")]);
        }
    }

    fn head_sha(repo: &Path, branch: &str) -> String {
        capture_git(repo, &["rev-parse", branch])
    }

    #[test]
    fn create_worktree_rebases_branch_when_behind_main() {
        let r = setup_rebase_repo();
        advance_main(r.path(), 2);

        let result = create_worktree(r.path(), "feat/example", true, WorktreePlacement::Sibling)
            .expect("rebase succeeds");
        assert!(
            matches!(
                result,
                WorktreeCreation {
                    branch_created: false,
                    ..
                }
            ),
            "branch existed, branch_created must be false"
        );
        assert!(result.path.exists(), "worktree directory must be created");

        // feat/example contains main's commits → 0 commits in feat..main.
        let count = capture_git(r.path(), &["rev-list", "--count", "feat/example..main"]);
        assert_eq!(count, "0", "feat/example must include main's commits");
    }

    #[test]
    fn create_worktree_rebase_noop_when_branch_up_to_date() {
        let r = setup_rebase_repo();
        // Branch is already at main HEAD — rebase is a no-op.
        let before = head_sha(r.path(), "feat/example");
        let _result = create_worktree(r.path(), "feat/example", true, WorktreePlacement::Sibling)
            .expect("noop rebase succeeds");
        let after = head_sha(r.path(), "feat/example");
        assert_eq!(before, after, "noop rebase must not change HEAD");
    }

    #[test]
    fn create_worktree_rebase_conflict_aborts_and_errors() {
        let r = setup_rebase_repo();

        // Diverge: modify a.txt on feat/example, then modify the same line on
        // main with a different content. Rebase will conflict.
        run_git(r.path(), &["checkout", "feat/example"]);
        std::fs::write(r.path().join("a.txt"), "feat-version\n").unwrap();
        run_git(r.path(), &["add", "."]);
        run_git(r.path(), &["commit", "-m", "feat edit"]);
        run_git(r.path(), &["checkout", "main"]);
        std::fs::write(r.path().join("a.txt"), "main-version\n").unwrap();
        run_git(r.path(), &["add", "."]);
        run_git(r.path(), &["commit", "-m", "main edit"]);

        let pre = head_sha(r.path(), "feat/example");
        let result = create_worktree(r.path(), "feat/example", true, WorktreePlacement::Sibling);
        let err = result.expect_err("rebase must error on conflict");
        match err {
            PawError::WorktreeError(msg) => assert!(
                msg.contains("rebase onto main failed"),
                "expected 'rebase onto main failed' in error, got: {msg}"
            ),
            other => panic!("expected WorktreeError, got {other:?}"),
        }

        let post = head_sha(r.path(), "feat/example");
        assert_eq!(pre, post, "branch HEAD must be restored after abort");

        let git_dir = r.path().join(".git");
        assert!(
            !git_dir.join("rebase-merge").exists(),
            "rebase-merge dir must not survive abort"
        );
        assert!(
            !git_dir.join("rebase-apply").exists(),
            "rebase-apply dir must not survive abort"
        );

        // The worktree created for the rebase is removed, and the main
        // checkout never left its own branch.
        let listing = capture_git(r.path(), &["worktree", "list", "--porcelain"]);
        assert!(
            !listing.contains("refs/heads/feat/example"),
            "no worktree may survive a failed rebase:\n{listing}"
        );
        assert_eq!(capture_git(r.path(), &["branch", "--show-current"]), "main");
    }

    #[test]
    fn create_worktree_refuses_a_branch_checked_out_in_the_main_checkout() {
        let r = setup_rebase_repo();
        advance_main(r.path(), 1);
        run_git(r.path(), &["checkout", "feat/example"]);
        let before = head_sha(r.path(), "feat/example");

        let err = create_worktree(r.path(), "feat/example", true, WorktreePlacement::Sibling)
            .expect_err("the main checkout's branch is refused");
        assert!(
            matches!(&err, PawError::WorktreeError(m)
                if m.contains("checked out in the main checkout") && m.contains("another branch")),
            "unexpected error: {err:?}"
        );
        assert_eq!(head_sha(r.path(), "feat/example"), before, "not rebased");
        assert_eq!(
            capture_git(r.path(), &["branch", "--show-current"]),
            "feat/example",
            "the main checkout stays on its branch"
        );
        assert!(
            !capture_git(r.path(), &["worktree", "list", "--porcelain"]).contains("feat-example"),
            "no worktree is created"
        );
    }

    /// git-paw's own rebase runs with the orchestrator actor marker, so the
    /// commit hooks never announce it as the agent's work.
    #[test]
    fn git_paws_own_rebase_runs_as_the_orchestrator() {
        let r = setup_rebase_repo();
        let seen = r.path().join("actor-seen");
        let hook = r.path().join(".git").join("hooks").join("post-rewrite");
        std::fs::write(
            &hook,
            format!(
                "#!/bin/sh\necho \"${{GIT_PAW_ACTOR:-unset}}\" > '{}'\n",
                seen.display()
            ),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        run_git(r.path(), &["checkout", "feat/example"]);
        std::fs::write(r.path().join("feat.txt"), "f\n").unwrap();
        run_git(r.path(), &["add", "."]);
        run_git(r.path(), &["commit", "-m", "feat"]);
        run_git(r.path(), &["checkout", "main"]);
        advance_main(r.path(), 1);

        crate::git::rebase_branch_onto_default(r.path(), "feat/example").expect("rebase");

        assert_eq!(
            std::fs::read_to_string(&seen)
                .expect("post-rewrite ran")
                .trim(),
            "orchestrator"
        );
    }

    #[test]
    fn create_worktree_never_aborts_a_rebase_already_in_progress() {
        let r = setup_rebase_repo();
        let wt = create_worktree(r.path(), "feat/example", false, WorktreePlacement::Sibling)
            .expect("worktree created")
            .path;
        std::fs::write(wt.join("work.txt"), "work\n").unwrap();
        run_git(&wt, &["add", "work.txt"]);
        run_git(&wt, &["commit", "-m", "agent work"]);
        // Stop a rebase part-way with a clean tree: `--exec false` halts it
        // after replaying the commit.
        let stopped = Command::new("git")
            .current_dir(&wt)
            .args(["rebase", "--force-rebase", "--exec", "false", "HEAD~1"])
            .output()
            .expect("run git rebase");
        assert!(!stopped.status.success(), "the rebase must stop");
        let git_dir = PathBuf::from(capture_git(&wt, &["rev-parse", "--absolute-git-dir"]));
        assert!(
            git_dir.join("rebase-merge").exists(),
            "a rebase is in progress"
        );
        advance_main(r.path(), 1);

        let created = create_worktree(r.path(), "feat/example", true, WorktreePlacement::Sibling)
            .expect("the worktree is reused");
        let reason = created.rebase_skipped.expect("the skip is reported");
        assert!(
            reason.contains("rebase is already in progress"),
            "reason: {reason}"
        );
        assert!(
            git_dir.join("rebase-merge").exists(),
            "the rebase in progress must not be aborted"
        );
    }

    /// Scenario "A stopped rebase under the previous placement is reused".
    #[test]
    fn create_worktree_reuses_a_stopped_rebase_made_under_the_other_placement() {
        let r = setup_rebase_repo();
        let sibling = create_worktree(r.path(), "feat/example", false, WorktreePlacement::Sibling)
            .expect("sibling worktree created")
            .path;
        std::fs::write(sibling.join("work.txt"), "work\n").unwrap();
        run_git(&sibling, &["add", "work.txt"]);
        run_git(&sibling, &["commit", "-m", "agent work"]);
        // Stop an interactive rebase at an `edit` of the last commit.
        let stopped = Command::new("git")
            .current_dir(&sibling)
            .env("GIT_SEQUENCE_EDITOR", "sed -i.bak 1s/^pick/edit/")
            .args(["rebase", "-i", "HEAD~1"])
            .output()
            .expect("run git rebase -i");
        assert!(
            stopped.status.success(),
            "the rebase stops at the edit: {}",
            String::from_utf8_lossy(&stopped.stderr)
        );
        let git_dir = PathBuf::from(capture_git(&sibling, &["rev-parse", "--absolute-git-dir"]));
        assert!(
            git_dir.join("rebase-merge").exists(),
            "a rebase is in progress"
        );
        advance_main(r.path(), 1);
        let child =
            super::resolve_worktree_path(r.path(), "feat/example", WorktreePlacement::Child)
                .unwrap()
                .into_path_buf();

        // Git refuses to check the branch out again while it is being rebased
        // elsewhere: the path the old code took fails with raw git stderr.
        let refused = Command::new("git")
            .current_dir(r.path())
            .args(["worktree", "add", &child.to_string_lossy(), "feat/example"])
            .output()
            .expect("run git worktree add");
        assert!(!refused.status.success(), "git refuses the second checkout");
        assert!(!child.exists(), "git's refusal leaves no child worktree");

        let created = create_worktree(r.path(), "feat/example", true, WorktreePlacement::Child)
            .expect("the stopped rebase's worktree is reused");

        assert!(
            super::same_path(&created.path, &sibling),
            "got {}",
            created.path.display()
        );
        assert!(!created.branch_created);
        let reason = created.rebase_skipped.expect("the skip is reported");
        assert!(
            reason.contains("rebase is already in progress"),
            "reason: {reason}"
        );
        assert!(!child.exists(), "no worktree is added at the child path");
        assert!(
            git_dir.join("rebase-merge").exists(),
            "the stopped rebase is still in progress"
        );
    }

    #[test]
    fn create_worktree_no_rebase_preserves_v0_5_behaviour() {
        let r = setup_rebase_repo();
        advance_main(r.path(), 2);

        let before = head_sha(r.path(), "feat/example");
        let result = create_worktree(r.path(), "feat/example", false, WorktreePlacement::Sibling)
            .expect("no-rebase path succeeds");
        let after = head_sha(r.path(), "feat/example");
        assert_eq!(before, after, "rebase_onto_main=false must not change HEAD");
        assert!(result.path.exists(), "worktree directory must be created");
    }

    #[test]
    fn create_worktree_new_branch_skips_rebase_regardless_of_flag() {
        let r = setup_rebase_repo();
        // feat/new does NOT exist locally.
        let result = create_worktree(r.path(), "feat/new", true, WorktreePlacement::Sibling)
            .expect("new-branch creation succeeds");
        assert!(
            matches!(
                result,
                WorktreeCreation {
                    branch_created: true,
                    ..
                }
            ),
            "new branch must report branch_created=true"
        );
        assert!(result.path.exists(), "worktree directory must be created");
    }

    #[cfg(unix)]
    #[test]
    fn remove_worktree_does_not_panic_on_non_utf8_path() {
        // Regression test for the previous `worktree_path.to_str().unwrap()`
        // panic at the call site in `remove_worktree`. A `PathBuf` built from
        // non-UTF-8 bytes (legal on Unix) must reach argv without ever
        // unwrapping to `&str` — today via `to_string_lossy()`, which replaces
        // the invalid bytes rather than panicking. The `git` invocation is
        // expected to fail (the path does not exist); the test asserts only
        // that we reach the failure path without panicking.
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        use std::path::PathBuf;

        use super::remove_worktree;

        let repo = tempfile::tempdir().expect("tempdir");

        // 0x66 0x80 0x66 — 0x80 is an invalid UTF-8 start byte.
        let non_utf8 = OsString::from_vec(vec![b'f', 0x80, b'f']);
        let worktree_path = PathBuf::from(non_utf8);

        // The call must return Err, not panic. `git worktree remove` will
        // fail because the path doesn't exist, but argv must be constructed
        // without unwrapping a non-UTF-8 path.
        let result = remove_worktree(repo.path(), &worktree_path);
        assert!(result.is_err(), "expected Err for non-existent worktree");
    }

    // --- worktree placement (worktree-embedded-placement) ---

    #[test]
    fn branch_slug_matches_branch_name_worktree_slug() {
        for (branch, slug) in [
            ("feat/auth-flow", "feat-auth-flow"),
            ("a/b/c", "a-b-c"),
            // `#` is outside [A-Za-z0-9._-] and is stripped (not replaced).
            ("fix/issue#42", "fix-issue42"),
            // dot, underscore, and dash are all in the safe set.
            ("release/v1.2_rc-3", "release-v1.2_rc-3"),
        ] {
            assert_eq!(branch_slug(branch), slug, "branch_slug({branch:?})");
            assert_eq!(
                crate::domain::BranchName::new(branch)
                    .worktree_slug()
                    .as_str(),
                slug,
                "BranchName::worktree_slug({branch:?})"
            );
        }
    }

    #[test]
    fn create_worktree_child_placement_creates_inside_repo() {
        let r = setup_rebase_repo();

        let result = create_worktree(r.path(), "feat/auth-flow", false, WorktreePlacement::Child)
            .expect("child worktree creation succeeds");

        let expected = r
            .path()
            .join(".git-paw")
            .join("worktrees")
            .join("feat-auth-flow");
        assert_eq!(result.path, expected, "child worktree path mismatch");
        assert!(result.path.exists(), "child worktree directory must exist");
        assert!(
            r.path().join(".git-paw").join("worktrees").is_dir(),
            ".git-paw/worktrees/ must be created"
        );
    }

    #[test]
    fn worktree_display_path_reflects_placement() {
        let r = setup_rebase_repo();
        // Child: rendered relative to the repo root — NOT as a `../` sibling
        // (the `--dry-run` bug this fixes: it hardcoded `../<dir>` regardless).
        let child = worktree_display_path(r.path(), "feat/auth-flow", WorktreePlacement::Child)
            .expect("child display path");
        assert_eq!(child, ".git-paw/worktrees/feat-auth-flow");
        assert!(
            !child.starts_with("../"),
            "a child worktree must not render as a sibling: {child}"
        );
        // Sibling: rendered as `../<project>-<slug>` beside the repo.
        let sibling = worktree_display_path(r.path(), "feat/auth-flow", WorktreePlacement::Sibling)
            .expect("sibling display path");
        assert!(
            sibling.starts_with("../") && sibling.ends_with("-feat-auth-flow"),
            "a sibling worktree renders beside the repo: {sibling}"
        );
    }

    #[test]
    fn worktree_path_for_creates_nothing() {
        let r = setup_rebase_repo();
        let path = worktree_path_for(r.path(), "feat/x", WorktreePlacement::Child)
            .expect("pure path derivation");
        // The preview derivation must not create the worktree (dry-run safety).
        assert!(
            !path.exists(),
            "worktree_path_for must not create anything: {}",
            path.display()
        );
    }

    #[test]
    fn create_worktree_child_slug_strips_unsafe_characters() {
        let r = setup_rebase_repo();

        let result = create_worktree(r.path(), "fix/issue#42", false, WorktreePlacement::Child)
            .expect("child worktree creation succeeds");

        assert!(
            result.path.ends_with(".git-paw/worktrees/fix-issue42"),
            "expected slug-derived child path, got {}",
            result.path.display()
        );
    }

    #[test]
    fn create_worktree_sibling_placement_creates_beside_repo() {
        let r = setup_rebase_repo();
        let project = super::project_name(r.path());

        let result = create_worktree(r.path(), "feature/test", false, WorktreePlacement::Sibling)
            .expect("sibling worktree creation succeeds");

        let expected = r
            .path()
            .parent()
            .unwrap()
            .join(format!("{project}-feature-test"));
        assert_eq!(result.path, expected, "sibling worktree path mismatch");
        assert!(
            result.path.exists(),
            "sibling worktree directory must exist"
        );
    }

    #[test]
    fn create_worktree_child_and_sibling_differ_for_same_branch() {
        // Sanity: the two placements resolve to different locations for the
        // same branch — child under the repo, sibling in the parent.
        let r = setup_rebase_repo();

        let child =
            create_worktree(r.path(), "feat/x", false, WorktreePlacement::Child).expect("child");
        let sibling = create_worktree(r.path(), "feat/y", false, WorktreePlacement::Sibling)
            .expect("sibling");

        assert!(
            child.path.starts_with(r.path()),
            "child must be inside repo"
        );
        assert!(
            !sibling.path.starts_with(r.path()),
            "sibling must be outside repo"
        );
    }

    /// Regression: a `git status --porcelain` entry whose path contains a
    /// newline must stay ONE record, not split into phantom "files." The old
    /// newline-splitting parser bled such content into bogus entries, which
    /// made `git paw remove` refuse a clean just-started worktree over a
    /// non-existent dirty file. `-z` (NUL-delimited) parsing fixes it.
    #[test]
    fn uncommitted_files_keeps_newline_bearing_path_as_one_record() {
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path();
        run_git(repo, &["init", "-b", "main"]);
        run_git(repo, &["config", "user.email", "test@test.com"]);
        run_git(repo, &["config", "user.name", "Test"]);
        std::fs::write(repo.join("tracked.txt"), "x\n").unwrap();
        run_git(repo, &["add", "."]);
        run_git(repo, &["commit", "-m", "init"]);

        // One untracked file whose NAME embeds a newline plus the exact boot
        // warning text that previously surfaced as a phantom `**WARNING:` path.
        let evil = repo.join("evil\n**WARNING: Do NOT publish");
        std::fs::write(&evil, "content\n").unwrap();

        let files = crate::git::uncommitted_files(repo).expect("uncommitted_files");
        assert_eq!(
            files.len(),
            1,
            "newline-bearing path must be one record, not split into phantoms: {files:?}"
        );
        assert!(
            files[0].contains("evil") && files[0].contains("**WARNING"),
            "the single record should carry the whole path: {files:?}"
        );
    }

    #[test]
    fn shortstat_lines_parse_with_every_part_optional() {
        let stat = |files_changed, insertions, deletions| crate::git::ShortStat {
            files_changed,
            insertions,
            deletions,
        };
        for (line, expected) in [
            (
                "3 files changed, 10 insertions(+), 2 deletions(-)",
                Some(stat(3, 10, 2)),
            ),
            ("1 file changed, 1 insertion(+)", Some(stat(1, 1, 0))),
            ("1 file changed, 4 deletions(-)", Some(stat(1, 0, 4))),
            ("", Some(stat(0, 0, 0))),
            ("three files changed", None),
            ("3 widgets changed", None),
        ] {
            assert_eq!(super::parse_shortstat(line), expected, "line: {line:?}");
        }
    }

    /// A branch two commits past `main`, with `main` itself one commit
    /// further on: the shortstat against the merge base counts only the
    /// branch's own work, never the upstream drift.
    #[test]
    fn diff_shortstat_against_the_merge_base_counts_only_the_branchs_work() {
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path();
        run_git(repo, &["init", "-b", "main"]);
        run_git(repo, &["config", "user.email", "test@test.com"]);
        run_git(repo, &["config", "user.name", "Test"]);
        std::fs::write(repo.join("base.txt"), "base\n").unwrap();
        run_git(repo, &["add", "."]);
        run_git(repo, &["commit", "-m", "init"]);
        let fork_point = capture_git(repo, &["rev-parse", "HEAD"]);

        run_git(repo, &["checkout", "-b", "feat/x"]);
        std::fs::write(repo.join("a.txt"), "one\ntwo\n").unwrap();
        run_git(repo, &["add", "."]);
        run_git(repo, &["commit", "-m", "a"]);
        std::fs::write(repo.join("base.txt"), "changed\n").unwrap();
        run_git(repo, &["commit", "-am", "b"]);

        run_git(repo, &["checkout", "main"]);
        std::fs::write(repo.join("upstream.txt"), "u1\nu2\nu3\n").unwrap();
        run_git(repo, &["add", "."]);
        run_git(repo, &["commit", "-m", "upstream"]);

        let runner = crate::command_runner::RealCommandRunner;
        let base = super::merge_base_with(&runner, repo, "main", "feat/x").unwrap();
        assert_eq!(base, fork_point, "the merge base is where feat/x forked");

        let stat = super::diff_shortstat_with(&runner, repo, &base, "feat/x").unwrap();
        assert_eq!(
            stat,
            crate::git::ShortStat {
                files_changed: 2,
                insertions: 3,
                deletions: 1,
            }
        );
    }

    #[test]
    fn merge_base_and_shortstat_fail_on_an_unknown_branch() {
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path();
        run_git(repo, &["init", "-b", "main"]);
        run_git(repo, &["config", "user.email", "test@test.com"]);
        run_git(repo, &["config", "user.name", "Test"]);
        std::fs::write(repo.join("base.txt"), "base\n").unwrap();
        run_git(repo, &["add", "."]);
        run_git(repo, &["commit", "-m", "init"]);
        let head = capture_git(repo, &["rev-parse", "HEAD"]);

        let runner = crate::command_runner::RealCommandRunner;
        assert!(matches!(
            super::merge_base_with(&runner, repo, "main", "feat/gone"),
            Err(PawError::WorktreeError(m)) if m.contains("git merge-base")
        ));
        assert!(matches!(
            super::diff_shortstat_with(&runner, repo, &head, "feat/gone"),
            Err(PawError::WorktreeError(m)) if m.contains("git diff --shortstat")
        ));
    }

    // --- CommandRunner seam (git-command-runner-seam) ---
    //
    // These exercise the `*_with(runner, …)` entry points against a
    // `FakeCommandRunner`: the argv each function hands to `git` is the
    // observable outbound contract of this module, and the scripted exit
    // status / stdout / stderr drives each success and failure branch. No real
    // `git` is spawned.

    mod seam {
        use std::collections::HashMap;
        use std::path::Path;

        use tempfile::TempDir;

        use crate::command_runner::CommandOutput;
        use crate::command_runner::test_support::FakeCommandRunner;
        use crate::config::WorktreePlacement;
        use crate::error::PawError;
        use crate::specs::{SpecBackendKind, SpecEntry, SpecLocation};

        /// A scripted git result: exit 0 with the given stdout.
        fn ok_with(stdout: &str) -> CommandOutput {
            CommandOutput {
                success: true,
                code: Some(0),
                stdout: stdout.as_bytes().to_vec(),
                stderr: Vec::new(),
                ..Default::default()
            }
        }

        /// A scripted git result: exit `code` with the given stderr.
        fn fail_with(code: i32, stderr: &str) -> CommandOutput {
            CommandOutput {
                success: false,
                code: Some(code),
                stdout: Vec::new(),
                stderr: stderr.as_bytes().to_vec(),
                ..Default::default()
            }
        }

        /// A runner that cannot spawn `git` at all.
        fn unspawnable() -> FakeCommandRunner {
            FakeCommandRunner::scripted(|_, _| {
                Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "git missing",
                ))
            })
        }

        /// The single `(program, argv)` the fake recorded.
        fn only_call(fake: &FakeCommandRunner) -> (String, Vec<String>) {
            let calls = fake.calls();
            assert_eq!(calls.len(), 1, "expected exactly one git invocation");
            calls.into_iter().next().unwrap()
        }

        /// Every recorded argv, in call order.
        fn argv_sequence(fake: &FakeCommandRunner) -> Vec<Vec<String>> {
            fake.calls().into_iter().map(|(_, argv)| argv).collect()
        }

        fn spec_entry(id: &str) -> SpecEntry {
            SpecEntry {
                id: id.to_string(),
                backend: SpecBackendKind::OpenSpec,
                branch: format!("feat/{id}"),
                cli: None,
                profile: None,
                prompt: String::new(),
                owned_files: None,
                ..crate::specs::test_support::spec_entry()
            }
        }

        /// One row per single-shot entry point: the exact argv it builds,
        /// including the leading `-C <cwd>` that carries the working directory
        /// the inline calls set with `Command::current_dir`.
        #[test]
        #[allow(clippy::too_many_lines)] // one row per entry point — a data table
        fn each_entry_point_builds_its_exact_git_argv() {
            type Invoke = Box<dyn Fn(&FakeCommandRunner)>;
            let repo = Path::new("/repo");
            let cases: Vec<(&str, Vec<&str>, Invoke)> = vec![
                (
                    "validate_repo",
                    vec!["-C", "/repo", "rev-parse", "--show-toplevel"],
                    Box::new(|r| {
                        let _ = super::super::validate_repo_with(r, repo);
                    }),
                ),
                (
                    "list_branches",
                    vec!["-C", "/repo", "branch", "-a", "--format=%(refname:short)"],
                    Box::new(|r| {
                        let _ = super::super::list_branches_with(r, repo);
                    }),
                ),
                (
                    "default_branch",
                    vec!["-C", "/repo", "symbolic-ref", "refs/remotes/origin/HEAD"],
                    Box::new(|r| {
                        let _ = super::super::default_branch_with(r, repo);
                    }),
                ),
                (
                    "current_branch",
                    vec!["-C", "/repo", "branch", "--show-current"],
                    Box::new(|r| {
                        let _ = super::super::current_branch_with(r, repo);
                    }),
                ),
                (
                    "worktree_for_branch",
                    vec!["-C", "/repo", "worktree", "list", "--porcelain"],
                    Box::new(|r| {
                        let _ = super::super::worktree_for_branch_with(r, repo, "feat/x");
                    }),
                ),
                (
                    "remove_worktree",
                    vec![
                        "-C",
                        "/repo",
                        "worktree",
                        "remove",
                        "--force",
                        "/repo/.git-paw/worktrees/feat-x",
                    ],
                    Box::new(|r| {
                        let _ = super::super::remove_worktree_with(
                            r,
                            repo,
                            Path::new("/repo/.git-paw/worktrees/feat-x"),
                        );
                    }),
                ),
                (
                    "prune_worktrees",
                    vec!["-C", "/repo", "worktree", "prune"],
                    Box::new(|r| {
                        let _ = super::super::prune_worktrees_with(r, repo);
                    }),
                ),
                (
                    "uncommitted_files",
                    vec![
                        "--no-optional-locks",
                        "-C",
                        "/repo",
                        "status",
                        "--porcelain",
                        "-z",
                    ],
                    Box::new(|r| {
                        let _ = super::super::uncommitted_files_with(r, repo);
                    }),
                ),
                (
                    "merge_branch",
                    vec!["-C", "/repo", "merge", "--no-ff", "--no-commit", "feat/x"],
                    Box::new(|r| {
                        let _ = super::super::merge_branch_with(r, repo, "feat/x");
                    }),
                ),
                (
                    "delete_branch",
                    vec!["-C", "/repo", "branch", "-D", "feat/x"],
                    Box::new(|r| {
                        let _ = super::super::delete_branch_with(r, repo, "feat/x");
                    }),
                ),
                (
                    "assume_unchanged",
                    vec![
                        "-C",
                        "/repo",
                        "update-index",
                        "--assume-unchanged",
                        "AGENTS.md",
                    ],
                    Box::new(|r| {
                        let _ = super::super::assume_unchanged_with(r, repo, "AGENTS.md");
                    }),
                ),
                (
                    "no_assume_unchanged",
                    vec![
                        "-C",
                        "/repo",
                        "update-index",
                        "--no-assume-unchanged",
                        "AGENTS.md",
                    ],
                    Box::new(|r| {
                        let _ = super::super::no_assume_unchanged_with(r, repo, "AGENTS.md");
                    }),
                ),
            ];

            for (label, expected, invoke) in cases {
                let fake = FakeCommandRunner::succeeding("");
                invoke(&fake);
                let (program, argv) = only_call(&fake);
                assert_eq!(program, "git", "{label}: must invoke git");
                assert_eq!(argv, expected, "{label}: argv mismatch");
            }
        }

        #[test]
        fn worktree_listing_and_prune_dry_run_parse_registrations() {
            use super::super::{
                WorktreeRegistration, parse_prune_dry_run, parse_worktree_registrations,
            };
            use std::path::PathBuf;
            let porcelain = "worktree /repo\nHEAD abc\nbranch refs/heads/main\n\n\
                             worktree /repo/.git-paw/worktrees/a\nHEAD abc\nbranch refs/heads/a\n\
                             prunable gitdir file points to non-existent location\n\n\
                             worktree /scratch\nHEAD abc\ndetached\n\n";
            assert_eq!(
                parse_worktree_registrations(porcelain),
                vec![
                    WorktreeRegistration {
                        path: PathBuf::from("/repo"),
                        prunable: false
                    },
                    WorktreeRegistration {
                        path: PathBuf::from("/repo/.git-paw/worktrees/a"),
                        prunable: true
                    },
                    WorktreeRegistration {
                        path: PathBuf::from("/scratch"),
                        prunable: false
                    },
                ]
            );

            for (output, expected) in [
                (
                    "Removing worktrees/a: gitdir file points to non-existent location\n",
                    vec!["a"],
                ),
                (
                    "Removing worktrees/a: gitdir file points to non-existent location\n\
                     Removing worktrees/b1: not a valid directory\n",
                    vec!["a", "b1"],
                ),
                ("", vec![]),
                ("warning: something else\n", vec![]),
            ] {
                assert_eq!(parse_prune_dry_run(output), expected, "output: {output:?}");
            }
        }

        #[test]
        fn main_worktree_root_is_the_first_non_bare_worktree_entry() {
            use std::path::PathBuf;
            let cases: &[(&str, &str, Option<&str>)] = &[
                (
                    "main only",
                    "worktree /repo\nHEAD abc\nbranch refs/heads/main\n\n",
                    Some("/repo"),
                ),
                (
                    "listing from a linked worktree still names main first",
                    "worktree /repo\nHEAD abc\nbranch refs/heads/main\n\n\
                     worktree /repo/.git-paw/worktrees/feat-x\nHEAD def\n\
                     branch refs/heads/feat/x\n\n",
                    Some("/repo"),
                ),
                (
                    "bare repository has no main working tree",
                    "worktree /srv/repo.git\nbare\n\n\
                     worktree /srv/wt\nHEAD abc\nbranch refs/heads/main\n\n",
                    None,
                ),
                ("empty", "", None),
                ("garbled", "fatal: something\nworktree /repo\n", None),
                ("empty path", "worktree \n", None),
            ];
            for (label, porcelain, expected) in cases {
                assert_eq!(
                    super::super::parse_main_worktree(porcelain),
                    expected.map(PathBuf::from),
                    "{label}"
                );
                let fake = FakeCommandRunner::succeeding(porcelain);
                assert_eq!(
                    super::super::main_worktree_root_with(&fake, Path::new("/repo/sub")),
                    expected.map(PathBuf::from),
                    "{label} (through the runner)"
                );
            }
            let failing = FakeCommandRunner::failing("fatal: not a git repository");
            assert_eq!(
                super::super::main_worktree_root_with(&failing, Path::new("/tmp")),
                None
            );
            let unspawnable = unspawnable();
            assert_eq!(
                super::super::main_worktree_root_with(&unspawnable, Path::new("/tmp")),
                None
            );
        }

        #[test]
        fn validate_repo_reports_the_toplevel_and_maps_failure_to_not_a_git_repo() {
            let inside = FakeCommandRunner::succeeding("/repo/root\n");
            assert_eq!(
                super::super::validate_repo_with(&inside, Path::new("/repo/root/sub")).unwrap(),
                Path::new("/repo/root")
            );

            let outside = FakeCommandRunner::failing("fatal: not a git repository");
            assert!(
                matches!(
                    super::super::validate_repo_with(&outside, Path::new("/tmp")),
                    Err(PawError::NotAGitRepo)
                ),
                "a non-zero rev-parse means the path is not in a repo"
            );
        }

        #[test]
        fn list_branches_dedupes_strips_remote_prefixes_and_drops_head() {
            let fake = FakeCommandRunner::succeeding(
                "main\nfeat/x\norigin/main\norigin/feat/y\nrefs/remotes/origin/feat/z\norigin/HEAD\n\n",
            );
            assert_eq!(
                super::super::list_branches_with(&fake, Path::new("/repo")).unwrap(),
                ["feat/x", "feat/y", "feat/z", "main"],
                "remote prefixes strip, duplicates collapse, HEAD pointers drop"
            );

            let broken = FakeCommandRunner::failing("fatal: not a git repository");
            let err = super::super::list_branches_with(&broken, Path::new("/repo")).unwrap_err();
            assert!(
                matches!(&err, PawError::BranchError(m)
                    if m.contains("git branch failed") && m.contains("not a git repository")),
                "the failure must carry git's stderr: {err:?}"
            );
        }

        #[test]
        fn default_branch_strips_the_ref_prefix_and_rejects_an_unexpected_ref() {
            let fake = FakeCommandRunner::succeeding("refs/remotes/origin/trunk\n");
            assert_eq!(
                super::super::default_branch_with(&fake, Path::new("/repo")).unwrap(),
                "trunk"
            );

            let odd = FakeCommandRunner::succeeding("refs/heads/main\n");
            let err = super::super::default_branch_with(&odd, Path::new("/repo")).unwrap_err();
            assert!(
                matches!(&err, PawError::BranchError(m) if m.contains("unexpected ref format")),
                "a ref outside refs/remotes/origin/ is not a default branch: {err:?}"
            );
        }

        #[test]
        fn default_branch_still_honours_origin_head_when_present() {
            // Scenario "origin/HEAD is still honoured when present": unchanged
            // from prior behaviour — the fallback chain below is never consulted.
            let fake = FakeCommandRunner::scripted(|_, args| match args {
                [.., "symbolic-ref", "refs/remotes/origin/HEAD"] => {
                    Ok(ok_with("refs/remotes/origin/main\n"))
                }
                _ => panic!("origin/HEAD present — no fallback call should run: {args:?}"),
            });
            assert_eq!(
                super::super::default_branch_with(&fake, Path::new("/repo")).unwrap(),
                "main"
            );
        }

        #[test]
        fn default_branch_falls_back_to_local_main_without_origin_head() {
            // GP-12, scenario "Resolution succeeds without origin/HEAD": a
            // repository with local commits and no configured remote HEAD
            // resolves via the local `main` branch instead of aborting.
            let fake = FakeCommandRunner::scripted(|_, args| match args {
                [.., "symbolic-ref", "refs/remotes/origin/HEAD"] => Ok(fail_with(
                    128,
                    "fatal: ref refs/remotes/origin/HEAD is not a symbolic ref",
                )),
                [.., "rev-parse", "--verify", "refs/heads/main"] => Ok(ok_with("deadbeef\n")),
                _ => panic!("unexpected call: {args:?}"),
            });
            assert_eq!(
                super::super::default_branch_with(&fake, Path::new("/repo")).unwrap(),
                "main"
            );
        }

        #[test]
        fn default_branch_resolves_identically_on_a_second_call_in_the_same_repo_state() {
            // GP-12, scenario "First launch and resume resolve identically":
            // a single resolver used by every launch path means two calls
            // against the same repository state (first launch, then a later
            // resume) can never disagree — proven here by calling it twice
            // against the same origin/HEAD-absent state and asserting the
            // same fallback branch both times, rather than the first call
            // succeeding and a later one aborting.
            let fake = FakeCommandRunner::scripted(|_, args| match args {
                [.., "symbolic-ref", "refs/remotes/origin/HEAD"] => Ok(fail_with(
                    128,
                    "fatal: ref refs/remotes/origin/HEAD is not a symbolic ref",
                )),
                [.., "rev-parse", "--verify", "refs/heads/main"] => Ok(ok_with("deadbeef\n")),
                _ => panic!("unexpected call: {args:?}"),
            });
            let first = super::super::default_branch_with(&fake, Path::new("/repo")).unwrap();
            let second = super::super::default_branch_with(&fake, Path::new("/repo")).unwrap();
            assert_eq!(first, "main");
            assert_eq!(
                first, second,
                "a resume must resolve the same default branch as the first launch"
            );
        }

        #[test]
        fn default_branch_falls_back_to_local_master_when_main_is_absent() {
            let fake = FakeCommandRunner::scripted(|_, args| match args {
                [.., "symbolic-ref", "refs/remotes/origin/HEAD"] => {
                    Ok(fail_with(128, "fatal: no origin/HEAD"))
                }
                [.., "rev-parse", "--verify", "refs/heads/main"] => {
                    Ok(fail_with(128, "fatal: needed a single revision"))
                }
                [.., "rev-parse", "--verify", "refs/heads/master"] => Ok(ok_with("deadbeef\n")),
                _ => panic!("unexpected call: {args:?}"),
            });
            assert_eq!(
                super::super::default_branch_with(&fake, Path::new("/repo")).unwrap(),
                "master"
            );
        }

        #[test]
        fn default_branch_falls_back_to_the_checked_out_branch_as_a_last_resort() {
            let fake = FakeCommandRunner::scripted(|_, args| match args {
                [.., "symbolic-ref", "refs/remotes/origin/HEAD"] => {
                    Ok(fail_with(128, "fatal: no origin/HEAD"))
                }
                [
                    ..,
                    "rev-parse",
                    "--verify",
                    "refs/heads/main" | "refs/heads/master",
                ] => Ok(fail_with(128, "fatal: needed a single revision")),
                [.., "symbolic-ref", "--short", "HEAD"] => Ok(ok_with("feat/only-branch\n")),
                _ => panic!("unexpected call: {args:?}"),
            });
            assert_eq!(
                super::super::default_branch_with(&fake, Path::new("/repo")).unwrap(),
                "feat/only-branch"
            );
        }

        #[test]
        fn default_branch_fails_when_no_fallback_resolves() {
            // A detached HEAD with no local main/master and no origin/HEAD: the
            // resolver has nothing left to try and reports it rather than
            // returning an empty branch name.
            let no_head = FakeCommandRunner::failing(
                "fatal: ref refs/remotes/origin/HEAD is not a symbolic ref",
            );
            let err = super::super::default_branch_with(&no_head, Path::new("/repo")).unwrap_err();
            assert!(
                matches!(&err, PawError::BranchError(m) if m.contains("cannot resolve default branch")),
                "unexpected error: {err:?}"
            );
        }

        #[test]
        fn current_branch_trims_the_name_and_rejects_a_detached_head() {
            let on_branch = FakeCommandRunner::succeeding("feat/add-auth\n");
            assert_eq!(
                super::super::current_branch_with(&on_branch, Path::new("/repo")).unwrap(),
                "feat/add-auth"
            );

            // `git branch --show-current` succeeds with empty output on a
            // detached HEAD.
            let detached = FakeCommandRunner::succeeding("\n");
            let err = super::super::current_branch_with(&detached, Path::new("/repo")).unwrap_err();
            assert!(
                matches!(&err, PawError::BranchError(m) if m.contains("detached HEAD")),
                "empty output means detached HEAD: {err:?}"
            );
        }

        #[test]
        fn merge_branch_maps_exit_one_to_conflict_and_other_failures_to_an_error() {
            let clean = FakeCommandRunner::succeeding("");
            assert!(
                super::super::merge_branch_with(&clean, Path::new("/repo"), "feat/x").unwrap(),
                "a successful merge reports true"
            );

            let conflicted =
                FakeCommandRunner::scripted(|_, _| Ok(fail_with(1, "CONFLICT in a.txt")));
            assert!(
                !super::super::merge_branch_with(&conflicted, Path::new("/repo"), "feat/x")
                    .unwrap(),
                "exit 1 is a conflict, not an error"
            );

            let broken =
                FakeCommandRunner::scripted(|_, _| Ok(fail_with(128, "fatal: not something")));
            let err =
                super::super::merge_branch_with(&broken, Path::new("/repo"), "feat/x").unwrap_err();
            assert!(
                matches!(&err, PawError::WorktreeError(m)
                    if m.contains("git merge failed") && m.contains("not something")),
                "any exit other than 1 is a real failure: {err:?}"
            );
        }

        #[test]
        fn uncommitted_files_parses_nul_records_and_consumes_a_rename_origin() {
            // Records: modified, untracked, and a rename whose SECOND field is
            // the origin path — which must be consumed, not reported.
            let fake = FakeCommandRunner::succeeding(
                " M src/git.rs\0?? notes.txt\0R  new/name.rs\0old/name.rs\0",
            );
            assert_eq!(
                super::super::uncommitted_files_with(&fake, Path::new("/wt")).unwrap(),
                ["src/git.rs", "notes.txt", "new/name.rs"],
                "a rename reports the new path only"
            );

            let clean = FakeCommandRunner::succeeding("");
            assert!(
                super::super::uncommitted_files_with(&clean, Path::new("/wt"))
                    .unwrap()
                    .is_empty(),
                "no records means a clean worktree"
            );

            let broken = FakeCommandRunner::failing("fatal: not a git repository");
            let err = super::super::uncommitted_files_with(&broken, Path::new("/wt")).unwrap_err();
            assert!(
                matches!(&err, PawError::WorktreeError(m)
                    if m.contains("git status failed in /wt")),
                "the failure must name the worktree: {err:?}"
            );
        }

        #[test]
        fn worktree_and_branch_failures_surface_gits_stderr() {
            let fake = FakeCommandRunner::failing("fatal: refusing to do that");

            let err = super::super::remove_worktree_with(
                &fake,
                Path::new("/repo"),
                Path::new("/wt/feat-x"),
            )
            .unwrap_err();
            assert!(
                matches!(&err, PawError::WorktreeError(m)
                    if m.contains("/wt/feat-x") && m.contains("refusing to do that")),
                "remove must name the worktree and carry stderr: {err:?}"
            );

            let err = super::super::prune_worktrees_with(&fake, Path::new("/repo")).unwrap_err();
            assert!(
                matches!(&err, PawError::WorktreeError(m)
                    if m.contains("git worktree prune failed") && m.contains("refusing to do that")),
                "unexpected error: {err:?}"
            );

            let err =
                super::super::delete_branch_with(&fake, Path::new("/repo"), "feat/x").unwrap_err();
            assert!(
                matches!(&err, PawError::BranchError(m)
                    if m.contains("feat/x") && m.contains("refusing to do that")),
                "delete must name the branch and carry stderr: {err:?}"
            );
        }

        #[test]
        fn a_spawn_failure_surfaces_as_a_paw_error() {
            let broken = unspawnable();

            assert!(
                matches!(
                    super::super::validate_repo_with(&broken, Path::new("/repo")),
                    Err(PawError::BranchError(ref m)) if m.contains("failed to run git")
                ),
                "an unspawnable git is an error, not 'not a repo'"
            );
            assert!(
                matches!(
                    super::super::uncommitted_files_with(&broken, Path::new("/wt")),
                    Err(PawError::WorktreeError(ref m)) if m.contains("failed to run git status")
                ),
                "unexpected result"
            );
        }

        #[test]
        fn the_update_index_helpers_stay_silent_when_git_fails() {
            // Belt-and-suspenders by design: `exclude_from_git` is the primary
            // protection, so a failing `update-index` must not surface.
            let fake = FakeCommandRunner::failing("fatal: Unable to mark file AGENTS.md");
            assert!(
                super::super::assume_unchanged_with(&fake, Path::new("/wt"), "AGENTS.md").is_ok()
            );
            assert!(
                super::super::no_assume_unchanged_with(&fake, Path::new("/wt"), "AGENTS.md")
                    .is_ok()
            );

            let broken = unspawnable();
            assert!(
                super::super::assume_unchanged_with(&broken, Path::new("/wt"), "AGENTS.md").is_ok(),
                "even an unspawnable git must stay silent"
            );
        }

        #[test]
        fn check_uncommitted_specs_probes_each_spec_at_its_location() {
            let sandbox = TempDir::new().expect("tempdir");
            let repo = sandbox.path();
            let change = repo.join("openspec").join("changes").join("alpha");
            let locations: HashMap<String, SpecLocation> = [
                (
                    "alpha".to_string(),
                    SpecLocation::directory(change, "tasks.md", "proposal.md"),
                ),
                (
                    "beta".to_string(),
                    SpecLocation::file(repo.join("docs").join("beta.md")),
                ),
            ]
            .into_iter()
            .collect();

            let specs = [
                spec_entry("alpha"),
                spec_entry("beta"),
                spec_entry("absent"),
            ];
            let fake = FakeCommandRunner::scripted(|_, args| {
                if args.last() == Some(&"openspec/changes/alpha") {
                    Ok(ok_with("?? openspec/changes/alpha/\n"))
                } else {
                    Ok(ok_with(""))
                }
            });

            assert_eq!(
                super::super::check_uncommitted_specs_with(&fake, repo, &specs, &locations)
                    .unwrap(),
                ["alpha"],
                "only the spec with porcelain output is reported dirty"
            );

            let cwd = repo.to_string_lossy().into_owned();
            let expected: Vec<Vec<&str>> = vec![
                vec![
                    "-C",
                    &cwd,
                    "status",
                    "--porcelain",
                    "--",
                    "openspec/changes/alpha",
                ],
                vec!["-C", &cwd, "status", "--porcelain", "--", "docs/beta.md"],
            ];
            assert_eq!(
                argv_sequence(&fake),
                expected,
                "each spec is probed at its backend location relative to the repo root, \
                 and a spec with no location is skipped without a git call"
            );
        }

        #[test]
        fn create_worktree_adds_the_existing_branch_at_the_resolved_path() {
            let sandbox = TempDir::new().expect("tempdir");
            let repo = sandbox.path();

            let fake = FakeCommandRunner::succeeding("");
            let created = super::super::create_worktree_with(
                &fake,
                repo,
                "feat/x",
                false,
                WorktreePlacement::Child,
            )
            .expect("a succeeding worktree add");

            let expected_path = repo.join(".git-paw").join("worktrees").join("feat-x");
            assert_eq!(created.path, expected_path);
            assert!(
                !created.branch_created,
                "the plain `worktree add` path reuses an existing branch"
            );

            let cwd = repo.to_string_lossy().into_owned();
            let target = expected_path.to_string_lossy().into_owned();
            let expected: Vec<&str> = vec!["-C", &cwd, "worktree", "add", &target, "feat/x"];
            assert_eq!(only_call(&fake).1, expected);
        }

        #[test]
        fn create_worktree_retries_with_dash_b_on_an_invalid_reference() {
            let sandbox = TempDir::new().expect("tempdir");
            let repo = sandbox.path();

            let fake = FakeCommandRunner::scripted(|_, args| {
                if args.contains(&"-b") {
                    Ok(ok_with(""))
                } else {
                    Ok(fail_with(128, "fatal: invalid reference: feat/new"))
                }
            });
            let created = super::super::create_worktree_with(
                &fake,
                repo,
                "feat/new",
                false,
                WorktreePlacement::Child,
            )
            .expect("the -b retry succeeds");
            assert!(
                created.branch_created,
                "the -b path created the branch, so it must be reported"
            );

            let cwd = repo.to_string_lossy().into_owned();
            let target = repo
                .join(".git-paw")
                .join("worktrees")
                .join("feat-new")
                .to_string_lossy()
                .into_owned();
            let expected: Vec<Vec<&str>> = vec![
                vec!["-C", &cwd, "worktree", "add", &target, "feat/new"],
                vec!["-C", &cwd, "worktree", "add", "-b", "feat/new", &target],
            ];
            assert_eq!(argv_sequence(&fake), expected);
        }

        #[test]
        fn create_worktree_does_not_retry_a_failure_that_is_not_an_invalid_reference() {
            let sandbox = TempDir::new().expect("tempdir");
            let repo = sandbox.path();

            let fake = FakeCommandRunner::failing("fatal: '/wt/feat-x' already exists");
            let err = super::super::create_worktree_with(
                &fake,
                repo,
                "feat/x",
                false,
                WorktreePlacement::Child,
            )
            .unwrap_err();
            assert!(
                matches!(&err, PawError::WorktreeError(m)
                    if m.contains("git worktree add failed for branch 'feat/x'")
                        && m.contains("already exists")),
                "unexpected error: {err:?}"
            );
            assert_eq!(
                argv_sequence(&fake).len(),
                1,
                "only an 'invalid reference' failure justifies the -b retry"
            );
        }

        #[test]
        fn rebase_onto_default_switches_head_when_the_branch_is_not_checked_out() {
            let fake = FakeCommandRunner::scripted(|_, args| match args {
                [.., "symbolic-ref", "refs/remotes/origin/HEAD"] => {
                    Ok(ok_with("refs/remotes/origin/main\n"))
                }
                // The branch is checked out nowhere.
                [.., "worktree", "list", "--porcelain"] => {
                    Ok(ok_with("worktree /repo\nbranch refs/heads/main\n\n"))
                }
                [.., "symbolic-ref", "--short", "HEAD"] => Ok(ok_with("main\n")),
                _ => Ok(ok_with("")),
            });

            super::super::rebase_branch_onto_default_with(&fake, Path::new("/repo"), "feat/x")
                .expect("a succeeding rebase");

            let expected: Vec<Vec<&str>> = vec![
                vec!["-C", "/repo", "symbolic-ref", "refs/remotes/origin/HEAD"],
                vec!["-C", "/repo", "worktree", "list", "--porcelain"],
                vec!["-C", "/repo", "symbolic-ref", "--short", "HEAD"],
                // Branch operand present because HEAD was switched for us.
                vec!["-C", "/repo", "rebase", "main", "feat/x"],
                // The original HEAD is restored afterwards.
                vec!["-C", "/repo", "checkout", "main"],
            ];
            assert_eq!(argv_sequence(&fake), expected);
        }

        #[test]
        fn rebase_onto_default_runs_inside_the_worktree_holding_the_branch() {
            let fake = FakeCommandRunner::scripted(|_, args| match args {
                [.., "symbolic-ref", "refs/remotes/origin/HEAD"] => {
                    Ok(ok_with("refs/remotes/origin/main\n"))
                }
                [.., "worktree", "list", "--porcelain"] => Ok(ok_with(
                    "worktree /repo\nbranch refs/heads/main\n\nworktree /wt/feat-x\nbranch refs/heads/feat/x\n\n",
                )),
                _ => Ok(ok_with("")),
            });

            super::super::rebase_branch_onto_default_with(&fake, Path::new("/repo"), "feat/x")
                .expect("a succeeding rebase");

            let expected: Vec<Vec<&str>> = vec![
                vec!["-C", "/repo", "symbolic-ref", "refs/remotes/origin/HEAD"],
                vec!["-C", "/repo", "worktree", "list", "--porcelain"],
                // Runs in the occupied worktree, with no branch operand and no
                // HEAD probe or restore in the main repo.
                vec!["-C", "/wt/feat-x", "rebase", "main"],
            ];
            assert_eq!(argv_sequence(&fake), expected);
        }

        /// The env each recorded `git rebase <base>` ran with.
        fn rebase_envs(fake: &FakeCommandRunner) -> Vec<Vec<(String, String)>> {
            fake.calls()
                .iter()
                .zip(fake.call_envs())
                .filter(|((_, argv), _)| {
                    argv.iter().any(|a| a == "rebase") && !argv.iter().any(|a| a == "--abort")
                })
                .map(|(_, env)| env)
                .collect()
        }

        fn orchestrator_env() -> Vec<(String, String)> {
            vec![("GIT_PAW_ACTOR".to_string(), "orchestrator".to_string())]
        }

        #[test]
        fn a_branch_refresh_rebase_runs_as_the_orchestrator() {
            let fake = FakeCommandRunner::scripted(|_, args| match args {
                [.., "symbolic-ref", "refs/remotes/origin/HEAD"] => {
                    Ok(ok_with("refs/remotes/origin/main\n"))
                }
                [.., "worktree", "list", "--porcelain"] => Ok(ok_with(
                    "worktree /repo\nbranch refs/heads/main\n\nworktree /wt/feat-x\nbranch refs/heads/feat/x\n\n",
                )),
                _ => Ok(ok_with("")),
            });

            super::super::rebase_branch_onto_default_with(&fake, Path::new("/repo"), "feat/x")
                .expect("a succeeding rebase");

            assert_eq!(rebase_envs(&fake), vec![orchestrator_env()]);
        }

        #[test]
        fn a_create_worktree_rebase_runs_as_the_orchestrator() {
            let sandbox = TempDir::new().expect("tempdir");
            let fake = FakeCommandRunner::scripted(|_, args| match args {
                [.., "symbolic-ref", "refs/remotes/origin/HEAD"] => {
                    Ok(ok_with("refs/remotes/origin/main\n"))
                }
                _ => Ok(ok_with("")),
            });

            super::super::create_worktree_with(
                &fake,
                sandbox.path(),
                "feat/x",
                true,
                WorktreePlacement::Child,
            )
            .expect("worktree created and rebased");

            let envs = rebase_envs(&fake);
            assert!(
                !envs.is_empty(),
                "precondition: a rebase ran: {:?}",
                fake.calls()
            );
            assert!(
                envs.iter().all(|env| *env == orchestrator_env()),
                "{envs:?}"
            );
        }

        /// `supervisor-branch-refresh` task 2.2/2.4: a mid-session rebase of a
        /// branch already at or ahead of the default branch is a successful
        /// no-op — `git rebase` exits zero and nothing is rewritten.
        #[test]
        fn rebase_onto_default_mid_session_already_current_is_a_successful_noop() {
            let fake = FakeCommandRunner::scripted(|_, args| match args {
                [.., "symbolic-ref", "refs/remotes/origin/HEAD"] => {
                    Ok(ok_with("refs/remotes/origin/main\n"))
                }
                [.., "worktree", "list", "--porcelain"] => Ok(ok_with(
                    "worktree /repo\nbranch refs/heads/main\n\nworktree /wt/feat-x\nbranch refs/heads/feat/x\n\n",
                )),
                // `git rebase` against an already-current branch reports
                // "Current branch feat/x is up to date." on stdout and exits 0.
                [.., "rebase", "main"] => Ok(ok_with("Current branch feat/x is up to date.\n")),
                _ => Ok(ok_with("")),
            });

            super::super::rebase_branch_onto_default_with(&fake, Path::new("/repo"), "feat/x")
                .expect("an already-current rebase must succeed as a no-op");
        }

        /// Task 2.1: the mid-session public entry point
        /// ([`rebase_branch_onto_default`]) delegates to the same mechanics as
        /// the creation-time path against a real repo, via [`RealCommandRunner`].
        #[test]
        fn rebase_branch_onto_default_delegates_to_the_with_variant() {
            let r = super::setup_rebase_repo();
            let before = super::head_sha(r.path(), "feat/example");
            super::super::rebase_branch_onto_default(r.path(), "feat/example")
                .expect("already-current mid-session rebase succeeds");
            let after = super::head_sha(r.path(), "feat/example");
            assert_eq!(
                before, after,
                "feat/example already contains main; the public entry point must be a no-op"
            );
        }

        // === Conflict prediction (task 3) ===================================

        #[test]
        fn predict_rebase_conflict_runs_merge_tree_without_touching_the_worktree() {
            let fake = FakeCommandRunner::scripted(|_, _| Ok(ok_with("deadbeef\n")));
            let predicted = super::super::predict_rebase_conflict_with(
                &fake,
                Path::new("/repo"),
                "feat/x",
                "main",
            )
            .expect("merge-tree runs");
            assert!(
                !predicted,
                "a clean merge-tree exit must predict no conflict"
            );
            assert_eq!(
                argv_sequence(&fake),
                vec![vec![
                    "-C",
                    "/repo",
                    "merge-tree",
                    "--write-tree",
                    "main",
                    "feat/x",
                ]],
                "must invoke merge-tree by ref name only — no checkout, no rebase"
            );
        }

        #[test]
        fn predict_rebase_conflict_reports_true_on_a_nonzero_exit() {
            let fake = FakeCommandRunner::scripted(|_, _| {
                Ok(fail_with(1, "CONFLICT (content): Merge conflict in a.txt"))
            });
            let predicted = super::super::predict_rebase_conflict_with(
                &fake,
                Path::new("/repo"),
                "feat/x",
                "main",
            )
            .expect("merge-tree runs");
            assert!(
                predicted,
                "a conflicting merge-tree exit must predict a conflict"
            );
        }

        /// Task 3.2 (real repo): a branch predicted to conflict is skipped by
        /// the prediction alone — [`predict_rebase_conflict`] never starts a
        /// rebase, so the worktree never enters an in-progress rebase state.
        #[test]
        fn predict_rebase_conflict_true_for_a_real_diverging_pair() {
            let r = super::setup_rebase_repo();
            super::run_git(r.path(), &["checkout", "feat/example"]);
            std::fs::write(r.path().join("a.txt"), "feat-version\n").unwrap();
            super::run_git(r.path(), &["add", "."]);
            super::run_git(r.path(), &["commit", "-m", "feat edit"]);
            super::run_git(r.path(), &["checkout", "main"]);
            std::fs::write(r.path().join("a.txt"), "main-version\n").unwrap();
            super::run_git(r.path(), &["add", "."]);
            super::run_git(r.path(), &["commit", "-m", "main edit"]);

            let predicted = super::super::predict_rebase_conflict(r.path(), "feat/example", "main")
                .expect("merge-tree runs against a real repo");
            assert!(
                predicted,
                "diverging edits to the same line must predict a conflict"
            );

            // The worktree the branch would rebase in was never touched: no
            // rebase state, no working-tree changes.
            let status = super::capture_git(r.path(), &["status", "--porcelain"]);
            assert!(
                status.is_empty(),
                "prediction alone must leave the worktree clean: {status}"
            );
        }

        #[test]
        fn predict_rebase_conflict_false_for_a_real_clean_pair() {
            let r = super::setup_rebase_repo();
            super::advance_main(r.path(), 2);
            let predicted = super::super::predict_rebase_conflict(r.path(), "feat/example", "main")
                .expect("merge-tree runs against a real repo");
            assert!(
                !predicted,
                "feat/example behind main with no overlapping edits must predict clean"
            );
        }

        // === Behind-default gate (task 4.4 data source) =====================

        #[test]
        fn branch_is_behind_default_true_when_default_is_not_an_ancestor() {
            let fake = FakeCommandRunner::scripted(|_, _| Ok(fail_with(1, "")));
            let behind = super::super::branch_is_behind_default_with(
                &fake,
                Path::new("/repo"),
                "feat/x",
                "main",
            )
            .expect("is-ancestor runs");
            assert!(behind, "exit 1 (not an ancestor) means behind or diverged");
        }

        #[test]
        fn branch_is_behind_default_false_when_default_is_an_ancestor() {
            let fake = FakeCommandRunner::scripted(|_, _| Ok(ok_with("")));
            let behind = super::super::branch_is_behind_default_with(
                &fake,
                Path::new("/repo"),
                "feat/x",
                "main",
            )
            .expect("is-ancestor runs");
            assert!(
                !behind,
                "exit 0 (default IS an ancestor) means already current"
            );
        }

        #[test]
        fn branch_is_behind_default_errors_on_an_unresolvable_comparison() {
            let fake = FakeCommandRunner::scripted(|_, _| {
                Ok(fail_with(128, "fatal: not a valid object name main"))
            });
            let err = super::super::branch_is_behind_default_with(
                &fake,
                Path::new("/repo"),
                "feat/x",
                "main",
            )
            .unwrap_err();
            assert!(matches!(err, PawError::WorktreeError(_)));
        }

        #[test]
        fn branch_is_behind_default_true_for_a_real_repo_behind_main() {
            let r = super::setup_rebase_repo();
            super::advance_main(r.path(), 1);
            let behind = super::super::branch_is_behind_default(r.path(), "feat/example", "main")
                .expect("is-ancestor runs against a real repo");
            assert!(behind, "feat/example is missing main's newest commit");
        }

        #[test]
        fn branch_is_behind_default_false_for_a_real_repo_already_current() {
            let r = super::setup_rebase_repo();
            let behind = super::super::branch_is_behind_default(r.path(), "feat/example", "main")
                .expect("is-ancestor runs against a real repo");
            assert!(
                !behind,
                "feat/example already contains all of main's commits"
            );
        }

        // === Merge-truth gate (drive-loop-exit-summary-truth) ================

        #[test]
        fn branch_is_merged_into_true_when_branch_is_an_ancestor() {
            let fake = FakeCommandRunner::scripted(|_, _| Ok(ok_with("")));
            let merged = super::super::branch_is_merged_into_with(
                &fake,
                Path::new("/repo"),
                "feat/x",
                "main",
            )
            .expect("is-ancestor runs");
            assert!(merged, "exit 0 (branch IS an ancestor) means merged");
        }

        #[test]
        fn branch_is_merged_into_false_when_branch_is_not_an_ancestor() {
            let fake = FakeCommandRunner::scripted(|_, _| Ok(fail_with(1, "")));
            let merged = super::super::branch_is_merged_into_with(
                &fake,
                Path::new("/repo"),
                "feat/x",
                "main",
            )
            .expect("is-ancestor runs");
            assert!(!merged, "exit 1 (not an ancestor) means unmerged");
        }

        #[test]
        fn branch_is_merged_into_errors_on_an_unresolvable_comparison() {
            let fake = FakeCommandRunner::scripted(|_, _| {
                Ok(fail_with(128, "fatal: not a valid object name feat/x"))
            });
            let err = super::super::branch_is_merged_into_with(
                &fake,
                Path::new("/repo"),
                "feat/x",
                "main",
            )
            .unwrap_err();
            assert!(matches!(err, PawError::WorktreeError(_)));
        }

        #[test]
        fn branch_is_merged_into_true_for_a_real_repo_after_fast_forward() {
            let r = super::setup_rebase_repo();
            let merged = super::super::branch_is_merged_into(r.path(), "feat/example", "main")
                .expect("is-ancestor runs against a real repo");
            assert!(merged, "feat/example starts equal to main — merged");
        }

        #[test]
        fn branch_is_merged_into_false_for_a_real_repo_one_commit_ahead() {
            let r = super::setup_rebase_repo();
            super::advance_main(r.path(), 1);
            std::fs::write(r.path().join("feature.txt"), "work\n").unwrap();
            super::run_git(r.path(), &["checkout", "feat/example"]);
            super::run_git(r.path(), &["add", "."]);
            super::run_git(r.path(), &["commit", "-m", "feature work"]);
            super::run_git(r.path(), &["checkout", "main"]);
            let merged = super::super::branch_is_merged_into(r.path(), "feat/example", "main")
                .expect("is-ancestor runs against a real repo");
            assert!(!merged, "feat/example has a commit not in main");
        }

        #[test]
        fn unmerged_commit_count_reports_zero_when_nothing_pending() {
            let fake = FakeCommandRunner::scripted(|_, _| Ok(ok_with("0\n")));
            let count = super::super::unmerged_commit_count_with(
                &fake,
                Path::new("/repo"),
                "feat/x",
                "main",
            )
            .expect("rev-list runs");
            assert_eq!(count, 0);
        }

        #[test]
        fn unmerged_commit_count_parses_a_positive_count() {
            let fake = FakeCommandRunner::scripted(|_, _| Ok(ok_with("3\n")));
            let count = super::super::unmerged_commit_count_with(
                &fake,
                Path::new("/repo"),
                "feat/x",
                "main",
            )
            .expect("rev-list runs");
            assert_eq!(count, 3);
        }

        #[test]
        fn unmerged_commit_count_errors_on_non_numeric_output() {
            let fake = FakeCommandRunner::scripted(|_, _| Ok(ok_with("not-a-number\n")));
            let err = super::super::unmerged_commit_count_with(
                &fake,
                Path::new("/repo"),
                "feat/x",
                "main",
            )
            .unwrap_err();
            assert!(matches!(err, PawError::WorktreeError(_)));
        }

        #[test]
        fn unmerged_commit_count_matches_a_real_repo() {
            let r = super::setup_rebase_repo();
            std::fs::write(r.path().join("feature.txt"), "work\n").unwrap();
            super::run_git(r.path(), &["checkout", "feat/example"]);
            super::run_git(r.path(), &["add", "."]);
            super::run_git(r.path(), &["commit", "-m", "feature work"]);
            super::run_git(r.path(), &["checkout", "main"]);
            let count = super::super::unmerged_commit_count(r.path(), "feat/example", "main")
                .expect("rev-list runs against a real repo");
            assert_eq!(count, 1);
        }

        #[test]
        fn branch_tip_short_returns_a_short_sha_for_a_real_repo() {
            let r = super::setup_rebase_repo();
            let tip = super::super::branch_tip_short(r.path(), "feat/example")
                .expect("rev-parse runs against a real repo");
            let full = super::head_sha(r.path(), "feat/example");
            assert!(
                full.starts_with(&tip) && !tip.is_empty(),
                "short tip {tip} must prefix the full sha {full}"
            );
        }

        #[test]
        fn branch_tip_short_errors_when_branch_is_gone() {
            let fake = FakeCommandRunner::scripted(|_, _| {
                Ok(fail_with(128, "fatal: ambiguous argument 'feat/gone'"))
            });
            let err = super::super::branch_tip_short_with(&fake, Path::new("/repo"), "feat/gone")
                .unwrap_err();
            assert!(matches!(err, PawError::WorktreeError(_)));
        }

        #[test]
        fn branch_tip_returns_the_full_sha_for_a_real_repo() {
            let r = super::setup_rebase_repo();
            let tip = super::super::branch_tip(r.path(), "feat/example")
                .expect("rev-parse runs against a real repo");
            assert_eq!(tip, super::head_sha(r.path(), "feat/example"));
        }

        #[test]
        fn branch_tip_errors_when_branch_is_gone() {
            let fake = FakeCommandRunner::scripted(|_, _| {
                Ok(fail_with(128, "fatal: Needed a single revision"))
            });
            let err =
                super::super::branch_tip_with(&fake, Path::new("/repo"), "feat/gone").unwrap_err();
            assert!(matches!(err, PawError::WorktreeError(_)));
        }

        #[test]
        fn rev_parse_resolves_a_revision_in_the_given_worktree() {
            let fake = FakeCommandRunner::scripted(|_, args| match args {
                ["-C", "/wt", "rev-parse", "--verify", "HEAD"] => Ok(ok_with("abc123\n")),
                _ => Ok(fail_with(128, "fatal: Needed a single revision")),
            });
            assert_eq!(
                super::super::rev_parse_with(&fake, Path::new("/wt"), "HEAD").unwrap(),
                "abc123"
            );
            let err =
                super::super::rev_parse_with(&fake, Path::new("/elsewhere"), "HEAD").unwrap_err();
            assert!(matches!(err, PawError::WorktreeError(_)));
        }

        #[test]
        fn rebase_onto_default_aborts_and_restores_head_on_conflict() {
            let fake = FakeCommandRunner::scripted(|_, args| match args {
                [.., "symbolic-ref", "refs/remotes/origin/HEAD"] => {
                    Ok(ok_with("refs/remotes/origin/main\n"))
                }
                [.., "worktree", "list", "--porcelain"] => {
                    Ok(ok_with("worktree /repo\nbranch refs/heads/main\n\n"))
                }
                [.., "symbolic-ref", "--short", "HEAD"] => Ok(ok_with("main\n")),
                [.., "rebase", "main", "feat/x"] => {
                    Ok(fail_with(1, "CONFLICT (content): Merge conflict in a.txt"))
                }
                _ => Ok(ok_with("")),
            });

            let err =
                super::super::rebase_branch_onto_default_with(&fake, Path::new("/repo"), "feat/x")
                    .unwrap_err();
            assert!(
                matches!(&err, PawError::WorktreeError(m)
                    if m.contains("rebase onto main failed") && m.contains("CONFLICT")),
                "the error must carry git's stderr: {err:?}"
            );

            let expected: Vec<Vec<&str>> = vec![
                vec!["-C", "/repo", "symbolic-ref", "refs/remotes/origin/HEAD"],
                vec!["-C", "/repo", "worktree", "list", "--porcelain"],
                vec!["-C", "/repo", "symbolic-ref", "--short", "HEAD"],
                vec!["-C", "/repo", "rebase", "main", "feat/x"],
                // The abort and the HEAD restore both run after the failure.
                vec!["-C", "/repo", "rebase", "--abort"],
                vec!["-C", "/repo", "checkout", "main"],
            ];
            assert_eq!(argv_sequence(&fake), expected);
        }

        #[test]
        fn create_worktree_skips_the_rebase_when_the_branch_does_not_exist_locally() {
            let sandbox = TempDir::new().expect("tempdir");
            let repo = sandbox.path();

            let fake = FakeCommandRunner::scripted(|_, args| {
                if args.contains(&"--verify") {
                    Ok(fail_with(128, "fatal: Needed a single revision"))
                } else {
                    Ok(ok_with(""))
                }
            });
            super::super::create_worktree_with(
                &fake,
                repo,
                "feat/new",
                true,
                WorktreePlacement::Child,
            )
            .expect("worktree add succeeds");

            let cwd = repo.to_string_lossy().into_owned();
            let target = repo
                .join(".git-paw")
                .join("worktrees")
                .join("feat-new")
                .to_string_lossy()
                .into_owned();
            let expected: Vec<Vec<&str>> = vec![
                vec!["-C", &cwd, "rev-parse", "--verify", "refs/heads/feat/new"],
                // No rebase calls: the existence probe failed, so the whole
                // rebase step is skipped even with rebase_onto_main = true.
                vec!["-C", &cwd, "worktree", "add", &target, "feat/new"],
            ];
            assert_eq!(argv_sequence(&fake), expected);
        }

        /// A fake repo where `feat/x` exists, is held by `holder` (or by no
        /// worktree until `git worktree add` creates one), and whose
        /// `git status` answers `status`. `rebase_ok` decides whether a
        /// `git rebase` succeeds.
        fn dirty_check_fake(
            repo: &Path,
            holder: Option<&'static str>,
            status: Result<&'static str, &'static str>,
            rebase_ok: bool,
        ) -> FakeCommandRunner {
            let main = repo.to_string_lossy().into_owned();
            let created = std::rc::Rc::new(std::cell::Cell::new(false));
            FakeCommandRunner::scripted(move |_, args| match args {
                [.., "symbolic-ref", "refs/remotes/origin/HEAD"] => {
                    Ok(ok_with("refs/remotes/origin/main\n"))
                }
                [.., "worktree", "list", "--porcelain"] => {
                    let held = match holder {
                        Some(wt) => format!("worktree {wt}\nbranch refs/heads/feat/x\n\n"),
                        None if created.get() => format!(
                            "worktree {main}/.git-paw/worktrees/feat-x\nbranch refs/heads/feat/x\n\n"
                        ),
                        None => String::new(),
                    };
                    Ok(ok_with(&format!(
                        "worktree {main}\nbranch refs/heads/main\n\n{held}"
                    )))
                }
                [.., "worktree", "add", _, "feat/x"] => {
                    created.set(true);
                    Ok(ok_with(""))
                }
                [.., "status", "--porcelain", "-z"] => match status {
                    Ok(out) => Ok(ok_with(out)),
                    Err(err) => Ok(fail_with(128, err)),
                },
                [.., "symbolic-ref", "--short", "HEAD"] => Ok(ok_with("main\n")),
                [.., "rebase", "main"] | [.., "rebase", "main", "feat/x"] if !rebase_ok => {
                    Ok(fail_with(1, "CONFLICT (content): Merge conflict in a.txt"))
                }
                _ => Ok(ok_with("")),
            })
        }

        fn ran_rebase(fake: &FakeCommandRunner) -> bool {
            argv_sequence(fake)
                .iter()
                .any(|argv| argv.iter().any(|a| a == "rebase"))
        }

        fn status_cwds(fake: &FakeCommandRunner) -> Vec<String> {
            argv_sequence(fake)
                .into_iter()
                .filter(|argv| argv.iter().any(|a| a == "status"))
                .filter_map(|argv| {
                    let at = argv.iter().position(|a| a == "-C")?;
                    argv.get(at + 1).cloned()
                })
                .collect()
        }

        fn create_feat_x(
            fake: &FakeCommandRunner,
            repo: &Path,
        ) -> Result<super::super::WorktreeCreation, PawError> {
            super::super::create_worktree_with(fake, repo, "feat/x", true, WorktreePlacement::Child)
        }

        #[test]
        fn create_worktree_skips_the_rebase_over_a_dirty_worktree() {
            let sandbox = TempDir::new().expect("tempdir");
            let fake = dirty_check_fake(
                sandbox.path(),
                Some("/wt/feat-x"),
                Ok(" M src/a.rs\0?? notes.txt\0"),
                true,
            );
            let created = create_feat_x(&fake, sandbox.path()).expect("creation proceeds");

            assert!(!ran_rebase(&fake), "no rebase over uncommitted work");
            assert_eq!(
                status_cwds(&fake),
                ["/wt/feat-x"],
                "the holding worktree is checked"
            );
            let reason = created.rebase_skipped.expect("the skip is reported");
            assert!(reason.contains("uncommitted changes"), "reason: {reason}");
        }

        /// The rebase commands the fake saw, each as its `-C` directory.
        fn rebase_cwds(fake: &FakeCommandRunner) -> Vec<String> {
            argv_sequence(fake)
                .into_iter()
                .filter(|argv| argv.get(2).is_some_and(|a| a == "rebase"))
                .map(|argv| argv[1].clone())
                .collect()
        }

        #[test]
        fn create_worktree_rebases_a_branch_without_a_worktree_in_its_new_worktree() {
            let sandbox = TempDir::new().expect("tempdir");
            // A dirty main checkout must not matter: it is never checked.
            let fake = dirty_check_fake(sandbox.path(), None, Ok(" M a.txt\0"), true);
            let created = create_feat_x(&fake, sandbox.path()).expect("creation proceeds");

            let new_worktree = format!("{}/.git-paw/worktrees/feat-x", sandbox.path().display());
            assert_eq!(
                rebase_cwds(&fake),
                [new_worktree],
                "rebased in the new worktree"
            );
            assert!(
                status_cwds(&fake).is_empty(),
                "the main checkout is never checked"
            );
            assert!(
                !argv_sequence(&fake)
                    .iter()
                    .any(|argv| argv.iter().any(|a| a == "checkout"
                        || a == "symbolic-ref" && argv.contains(&"--short".to_string()))),
                "the main checkout's branch is never switched"
            );
            assert_eq!(created.rebase_skipped, None);
        }

        #[test]
        fn create_worktree_removes_a_fresh_worktree_whose_rebase_fails() {
            let sandbox = TempDir::new().expect("tempdir");
            let fake = dirty_check_fake(sandbox.path(), None, Ok(""), false);
            let err = create_feat_x(&fake, sandbox.path()).expect_err("a conflict still fails");

            assert!(
                matches!(&err, PawError::WorktreeError(m) if m.starts_with(super::super::REBASE_FAILED)),
                "unexpected error: {err:?}"
            );
            let new_worktree = format!("{}/.git-paw/worktrees/feat-x", sandbox.path().display());
            let cwd = sandbox.path().to_string_lossy().into_owned();
            assert!(
                argv_sequence(&fake).contains(&vec![
                    "-C".to_string(),
                    cwd,
                    "worktree".to_string(),
                    "remove".to_string(),
                    "--force".to_string(),
                    new_worktree,
                ]),
                "the worktree created for the rebase is removed again"
            );
        }

        #[test]
        fn create_worktree_rebases_when_only_managed_entries_are_dirty() {
            let sandbox = TempDir::new().expect("tempdir");
            let fake = dirty_check_fake(
                sandbox.path(),
                Some("/wt/feat-x"),
                Ok("?? .git-paw/AGENTS.local.md\0"),
                true,
            );
            let created = create_feat_x(&fake, sandbox.path()).expect("creation proceeds");

            assert!(
                ran_rebase(&fake),
                "git-paw-managed entries alone count as clean"
            );
            assert_eq!(created.rebase_skipped, None);
        }

        #[test]
        fn create_worktree_skips_the_rebase_when_status_fails() {
            let sandbox = TempDir::new().expect("tempdir");
            let fake = dirty_check_fake(
                sandbox.path(),
                Some("/wt/feat-x"),
                Err("fatal: not a git repository"),
                true,
            );
            let created =
                create_feat_x(&fake, sandbox.path()).expect("an unreadable tree is not an error");

            assert!(
                !ran_rebase(&fake),
                "no rebase over a tree we could not check"
            );
            let reason = created.rebase_skipped.expect("the skip is reported");
            assert!(reason.contains("could not check"), "reason: {reason}");
        }

        #[test]
        fn create_worktree_still_rebases_a_clean_worktree() {
            let sandbox = TempDir::new().expect("tempdir");
            let fake = dirty_check_fake(sandbox.path(), Some("/wt/feat-x"), Ok(""), true);
            let created = create_feat_x(&fake, sandbox.path()).expect("creation proceeds");

            assert!(
                argv_sequence(&fake).contains(&vec![
                    "-C".to_string(),
                    "/wt/feat-x".to_string(),
                    "rebase".to_string(),
                    "main".to_string(),
                ]),
                "a clean tree is rebased in its worktree"
            );
            assert_eq!(
                created.rebase_skipped, None,
                "no skip notice for a clean tree"
            );
        }

        #[test]
        fn create_worktree_conflict_on_a_clean_tree_still_fails() {
            let sandbox = TempDir::new().expect("tempdir");
            let fake = dirty_check_fake(sandbox.path(), Some("/wt/feat-x"), Ok(""), false);
            let err = create_feat_x(&fake, sandbox.path()).expect_err("a conflict still fails");

            assert!(
                matches!(&err, PawError::WorktreeError(m) if m.starts_with(super::super::REBASE_FAILED)),
                "unexpected error: {err:?}"
            );
        }

        #[test]
        fn create_worktree_errors_when_the_worktree_list_cannot_run() {
            let sandbox = TempDir::new().expect("tempdir");
            let fake = FakeCommandRunner::scripted(|_, args| match args {
                [.., "worktree", "list", "--porcelain"] => Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "git missing",
                )),
                _ => Ok(ok_with("")),
            });
            let err = create_feat_x(&fake, sandbox.path()).expect_err("no tree to check");

            assert!(
                matches!(&err, PawError::WorktreeError(m) if m.contains("git worktree list")),
                "unexpected error: {err:?}"
            );
            assert!(!ran_rebase(&fake), "no rebase without a dirty-tree check");
        }

        /// Scenario "A detached worktree of another branch is not taken".
        #[test]
        fn a_detached_worktree_rebasing_another_branch_is_not_found() {
            let sandbox = TempDir::new().expect("tempdir");
            let git_dir = sandbox.path().join("wt-git-dir");
            std::fs::create_dir_all(git_dir.join("rebase-merge")).unwrap();
            std::fs::write(
                git_dir.join("rebase-merge").join("head-name"),
                "refs/heads/feat/y\n",
            )
            .unwrap();
            let git_dir_out = format!("{}\n", git_dir.display());
            let fake = FakeCommandRunner::scripted(move |_, args| match args {
                [.., "worktree", "list", "--porcelain"] => Ok(ok_with(
                    "worktree /repo\nbranch refs/heads/main\n\n\
                     worktree /elsewhere/feat-y\nHEAD 0123abcd\ndetached\n\n",
                )),
                [.., "rev-parse", "--git-dir"] => Ok(ok_with(&git_dir_out)),
                _ => Ok(ok_with("")),
            });

            assert_eq!(
                super::super::find_rebasing_worktree_with(&fake, Path::new("/repo"), "feat/x"),
                None,
                "a stopped rebase of feat/y is not returned for feat/x"
            );
            assert_eq!(
                super::super::find_rebasing_worktree_with(&fake, Path::new("/repo"), "feat/y"),
                Some(std::path::PathBuf::from("/elsewhere/feat-y")),
                "the same worktree is found for the branch it is rebasing"
            );
        }

        #[test]
        fn create_worktree_rebases_a_new_worktree_even_when_listing_later_fails() {
            let sandbox = TempDir::new().expect("tempdir");
            let main = sandbox.path().to_string_lossy().into_owned();
            let listed = std::rc::Rc::new(std::cell::Cell::new(false));
            let fake = FakeCommandRunner::scripted(move |_, args| match args {
                [.., "symbolic-ref", "refs/remotes/origin/HEAD"] => {
                    Ok(ok_with("refs/remotes/origin/main\n"))
                }
                // The first listing says no worktree holds the branch; any
                // later listing fails.
                [.., "worktree", "list", "--porcelain"] if listed.replace(true) => {
                    Err(std::io::Error::other("listing failed"))
                }
                [.., "worktree", "list", "--porcelain"] => Ok(ok_with(&format!(
                    "worktree {main}\nbranch refs/heads/main\n\n"
                ))),
                _ => Ok(ok_with("")),
            });
            create_feat_x(&fake, sandbox.path()).expect("creation and rebase succeed");

            let new_worktree = format!("{}/.git-paw/worktrees/feat-x", sandbox.path().display());
            assert_eq!(
                rebase_cwds(&fake),
                [new_worktree],
                "rebased in the new worktree"
            );
            assert!(
                !argv_sequence(&fake)
                    .iter()
                    .any(|argv| argv.iter().any(|a| a == "checkout" || a == "--short")),
                "the main checkout is never switched"
            );
        }

        #[test]
        fn create_worktree_skips_a_worktree_whose_status_is_clean_but_a_rebase_is_stopped() {
            let sandbox = TempDir::new().expect("tempdir");
            let git_dir = sandbox.path().join("wt-git-dir");
            std::fs::create_dir_all(git_dir.join("rebase-merge")).unwrap();
            let git_dir_out = format!("{}\n", git_dir.display());
            let main = sandbox.path().to_string_lossy().into_owned();
            let fake = FakeCommandRunner::scripted(move |_, args| match args {
                [.., "worktree", "list", "--porcelain"] => Ok(ok_with(&format!(
                    "worktree {main}\nbranch refs/heads/main\n\n\
                     worktree /wt/feat-x\nbranch refs/heads/feat/x\n\n"
                ))),
                [.., "rev-parse", "--git-dir"] => Ok(ok_with(&git_dir_out)),
                _ => Ok(ok_with("")),
            });
            let created = create_feat_x(&fake, sandbox.path()).expect("creation proceeds");

            assert!(!ran_rebase(&fake), "neither a new rebase nor an abort runs");
            let reason = created.rebase_skipped.expect("the skip is reported");
            assert!(
                reason.contains("rebase is already in progress"),
                "reason: {reason}"
            );
        }
    }
}

#[cfg(test)]
mod finish_helper_tests {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use tempfile::TempDir;

    use super::{
        MergeTree, WorktreeMerge, changed_paths_since_with, check_ref_format_branch_with,
        fast_forward_in_worktree_with, is_ancestor_with, is_published_with, merge_base_with,
        merge_commit_without_checkout_with, merge_in_worktree_with, merge_tree_with,
        rebase_branch_onto_with, rebase_worktree_onto_with, restore_branch_tip_with,
        update_ref_cas_with, worktree_for_branch_with,
    };
    use crate::command_runner::RealCommandRunner;
    use crate::error::PawError;

    const R: RealCommandRunner = RealCommandRunner;

    /// A resolver that declines every conflict.
    const NO_RESOLVE: fn(&str, &str, &str, &str) -> Option<String> = |_, _, _, _| None;

    fn git(dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .expect("run git");
        assert!(
            output.status.success(),
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    fn commit_file(dir: &Path, name: &str, content: &str) -> String {
        std::fs::write(dir.join(name), content).expect("write file");
        git(dir, &["add", name]);
        git(dir, &["commit", "-q", "-m", name]);
        git(dir, &["rev-parse", "HEAD"])
    }

    /// A repo on `main` with one commit and `feat/x` one commit ahead of it,
    /// checked out nowhere.
    fn repo() -> (TempDir, PathBuf) {
        let sandbox = TempDir::new().expect("tempdir");
        let repo = sandbox.path().join("repo");
        std::fs::create_dir_all(&repo).expect("mkdir");
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["config", "user.email", "t@example.com"]);
        git(&repo, &["config", "user.name", "t"]);
        git(&repo, &["config", "commit.gpgsign", "false"]);
        commit_file(&repo, "base.txt", "base\n");
        git(&repo, &["branch", "feat/x"]);
        git(&repo, &["checkout", "-q", "feat/x"]);
        commit_file(&repo, "x.txt", "x\n");
        git(&repo, &["checkout", "-q", "main"]);
        (sandbox, repo)
    }

    fn tip(repo: &Path, branch: &str) -> String {
        git(repo, &["rev-parse", &format!("refs/heads/{branch}")])
    }

    #[test]
    fn is_ancestor_answers_both_directions_and_errors_on_a_bad_revision() {
        let (_s, repo) = repo();
        assert!(is_ancestor_with(&R, &repo, "refs/heads/main", "refs/heads/feat/x").unwrap());
        assert!(!is_ancestor_with(&R, &repo, "refs/heads/feat/x", "refs/heads/main").unwrap());
        assert!(is_ancestor_with(&R, &repo, "refs/heads/nope", "refs/heads/main").is_err());
    }

    #[test]
    fn update_ref_cas_moves_the_ref_only_from_the_observed_tip() {
        let (_s, repo) = repo();
        let old = tip(&repo, "main");
        let new = tip(&repo, "feat/x");

        let stale = update_ref_cas_with(&R, &repo, "main", &new, &new);
        assert!(matches!(stale, Err(PawError::BranchError(_))));
        assert_eq!(
            tip(&repo, "main"),
            old,
            "a lost compare-and-swap moves nothing"
        );

        update_ref_cas_with(&R, &repo, "main", &new, &old).unwrap();
        assert_eq!(tip(&repo, "main"), new);
    }

    #[test]
    fn check_ref_format_accepts_branch_names_and_rejects_invalid_ones() {
        let (_s, repo) = repo();
        let cases = [
            ("pr/export", true),
            ("release", true),
            ("bad..name", false),
            ("ends.lock", false),
            ("has space", false),
        ];
        for (name, valid) in cases {
            assert_eq!(
                check_ref_format_branch_with(&R, &repo, name).unwrap(),
                valid,
                "for {name}"
            );
        }
    }

    #[test]
    fn worktree_for_branch_finds_the_checkout_holding_the_branch() {
        let (s, repo) = repo();
        let wt = s.path().join("wt-x");
        git(
            &repo,
            &["worktree", "add", "-q", wt.to_str().unwrap(), "feat/x"],
        );

        let found = worktree_for_branch_with(&R, &repo, "feat/x")
            .unwrap()
            .unwrap();
        assert_eq!(found.canonicalize().unwrap(), wt.canonicalize().unwrap());
        let main = worktree_for_branch_with(&R, &repo, "main")
            .unwrap()
            .unwrap();
        assert_eq!(main.canonicalize().unwrap(), repo.canonicalize().unwrap());
        git(&repo, &["branch", "other", "main"]);
        assert_eq!(worktree_for_branch_with(&R, &repo, "other").unwrap(), None);
    }

    #[test]
    fn merge_tree_reports_a_clean_tree_or_the_conflicting_paths() {
        let (_s, repo) = repo();
        assert!(matches!(
            merge_tree_with(&R, &repo, "main", "feat/x").unwrap(),
            MergeTree::Clean(_)
        ));

        commit_file(&repo, "x.txt", "main's x\n");
        assert_eq!(
            merge_tree_with(&R, &repo, "main", "feat/x").unwrap(),
            MergeTree::Conflict(vec!["x.txt".to_string()])
        );
    }

    #[test]
    fn merge_in_worktree_fast_forwards_the_checkout() {
        let (_s, repo) = repo();
        let tipx = tip(&repo, "feat/x");
        fast_forward_in_worktree_with(&R, &repo, &tipx).unwrap();
        assert_eq!(tip(&repo, "main"), tip(&repo, "feat/x"));
        assert!(repo.join("x.txt").exists(), "the checkout follows the ref");
        assert_eq!(git(&repo, &["status", "--porcelain"]), "");
    }

    #[test]
    fn merge_in_worktree_creates_a_merge_commit_with_both_parents() {
        let (_s, repo) = repo();
        let main_before = commit_file(&repo, "m.txt", "m\n");
        merge_in_worktree_with(
            &R,
            &repo,
            "feat/x",
            WorktreeMerge::MergeCommit,
            "Merge branch 'feat/x' into main",
        )
        .unwrap();
        let parents = git(&repo, &["rev-list", "--parents", "-n", "1", "main"]);
        let parents: Vec<&str> = parents.split_whitespace().skip(1).collect();
        assert_eq!(parents, vec![main_before.as_str(), &tip(&repo, "feat/x")]);
    }

    #[test]
    fn a_failed_merge_in_worktree_leaves_no_merge_state() {
        let (_s, repo) = repo();
        let before = commit_file(&repo, "x.txt", "main's x\n");
        let result = merge_in_worktree_with(
            &R,
            &repo,
            "feat/x",
            WorktreeMerge::MergeCommit,
            "Merge branch 'feat/x' into main",
        );
        assert!(result.is_err());
        assert_eq!(tip(&repo, "main"), before);
        assert_eq!(git(&repo, &["status", "--porcelain"]), "");
        let git_dir = git(&repo, &["rev-parse", "--absolute-git-dir"]);
        assert!(!Path::new(&git_dir).join("MERGE_HEAD").exists());
    }

    #[test]
    fn merge_commit_without_checkout_moves_only_the_target_ref() {
        let (_s, repo) = repo();
        git(&repo, &["branch", "release", "main"]);
        git(&repo, &["checkout", "-q", "release"]);
        let release_before = commit_file(&repo, "r.txt", "r\n");
        git(&repo, &["checkout", "-q", "main"]);
        let main_before = tip(&repo, "main");

        let commit = merge_commit_without_checkout_with(
            &R,
            &repo,
            "release",
            &release_before,
            "feat/x",
            "Merge branch 'feat/x' into release",
        )
        .unwrap();

        assert_eq!(tip(&repo, "release"), commit);
        let parents = git(&repo, &["rev-list", "--parents", "-n", "1", &commit]);
        let parents: Vec<&str> = parents.split_whitespace().skip(1).collect();
        assert_eq!(
            parents,
            vec![release_before.as_str(), &tip(&repo, "feat/x")]
        );
        assert_eq!(git(&repo, &["branch", "--show-current"]), "main");
        assert_eq!(tip(&repo, "main"), main_before);
        assert_eq!(git(&repo, &["status", "--porcelain"]), "");
    }

    #[test]
    fn a_conflicting_merge_without_checkout_is_refused_and_writes_nothing() {
        let (_s, repo) = repo();
        git(&repo, &["branch", "release", "main"]);
        git(&repo, &["checkout", "-q", "release"]);
        let release_before = commit_file(&repo, "x.txt", "release's x\n");
        git(&repo, &["checkout", "-q", "main"]);

        let err = merge_commit_without_checkout_with(
            &R,
            &repo,
            "release",
            &release_before,
            "feat/x",
            "Merge branch 'feat/x' into release",
        )
        .unwrap_err();

        assert!(matches!(&err, PawError::IntegrationRefused(m) if m.contains("x.txt")));
        assert_eq!(tip(&repo, "release"), release_before);
    }

    /// `feat/x` checked out in a linked worktree, and `release` cut from
    /// `main` with one commit of `r.txt`.
    fn repo_with_worktree() -> (TempDir, PathBuf, PathBuf) {
        let (sandbox, repo) = repo();
        let wt = sandbox.path().join("wt-x");
        git(
            &repo,
            &["worktree", "add", "-q", &wt.to_string_lossy(), "feat/x"],
        );
        git(&repo, &["branch", "release", "main"]);
        git(&repo, &["checkout", "-q", "release"]);
        commit_file(&repo, "r.txt", "r\n");
        git(&repo, &["checkout", "-q", "main"]);
        (sandbox, repo, wt)
    }

    #[test]
    fn changed_paths_since_lists_each_side_from_the_merge_base() {
        let (_s, repo, _wt) = repo_with_worktree();
        let base = merge_base_with(&R, &repo, "release", "feat/x").unwrap();
        assert_eq!(base, tip(&repo, "main"));

        assert_eq!(
            changed_paths_since_with(&R, &repo, &base, "feat/x").unwrap(),
            vec!["x.txt".to_string()]
        );
        assert_eq!(
            changed_paths_since_with(&R, &repo, &base, "release").unwrap(),
            vec!["r.txt".to_string()]
        );
        assert!(
            changed_paths_since_with(&R, &repo, &base, "main")
                .unwrap()
                .is_empty()
        );
        assert!(changed_paths_since_with(&R, &repo, &base, "ghost").is_err());
    }

    #[test]
    fn rebase_onto_a_target_runs_in_the_worktree_and_leaves_main_alone() {
        let (_s, repo, wt) = repo_with_worktree();
        let main_before = tip(&repo, "main");

        rebase_branch_onto_with(&R, &repo, "feat/x", "release").unwrap();

        assert!(is_ancestor_with(&R, &repo, "refs/heads/release", "refs/heads/feat/x").unwrap());
        assert_eq!(git(&wt, &["branch", "--show-current"]), "feat/x");
        assert_eq!(tip(&repo, "main"), main_before);
        assert_eq!(git(&repo, &["branch", "--show-current"]), "main");
    }

    #[test]
    fn a_failed_rebase_onto_a_target_is_aborted_at_the_old_tip() {
        let (_s, repo, wt) = repo_with_worktree();
        git(&repo, &["checkout", "-q", "release"]);
        commit_file(&repo, "x.txt", "release's x\n");
        git(&repo, &["checkout", "-q", "main"]);
        let before = tip(&repo, "feat/x");

        let err = rebase_branch_onto_with(&R, &repo, "feat/x", "release").unwrap_err();

        assert!(matches!(&err, PawError::WorktreeError(m) if m.starts_with(super::REBASE_FAILED)));
        assert_eq!(tip(&repo, "feat/x"), before);
        assert_eq!(git(&wt, &["status", "--porcelain"]), "");
    }

    #[test]
    fn restore_branch_tip_undoes_a_rebase_and_one_left_in_progress() {
        let (_s, repo, wt) = repo_with_worktree();
        let before = tip(&repo, "feat/x");
        rebase_worktree_onto_with(&R, &wt, "release", &NO_RESOLVE).unwrap();
        let after = tip(&repo, "feat/x");
        assert_ne!(after, before);

        restore_branch_tip_with(&R, &wt, "feat/x", &before, &after).unwrap();
        assert_eq!(tip(&repo, "feat/x"), before);
        assert_eq!(git(&wt, &["status", "--porcelain"]), "");

        // A conflicting rebase left stopped in the worktree.
        git(&repo, &["checkout", "-q", "release"]);
        commit_file(&repo, "x.txt", "release's x\n");
        git(&repo, &["checkout", "-q", "main"]);
        let stopped = Command::new("git")
            .current_dir(&wt)
            .args(["rebase", "release"])
            .output()
            .expect("git rebase");
        assert!(!stopped.status.success());

        restore_branch_tip_with(&R, &wt, "feat/x", &before, "unused").unwrap();
        assert_eq!(tip(&repo, "feat/x"), before);
        assert_eq!(git(&wt, &["branch", "--show-current"]), "feat/x");
        assert_eq!(git(&wt, &["status", "--porcelain"]), "");
    }

    #[test]
    fn restore_refuses_to_reset_over_uncommitted_tracked_work() {
        let (_s, repo, wt) = repo_with_worktree();
        let before = tip(&repo, "feat/x");
        rebase_worktree_onto_with(&R, &wt, "release", &NO_RESOLVE).unwrap();
        let after = tip(&repo, "feat/x");
        std::fs::write(wt.join("x.txt"), "work in progress\n").unwrap();

        let err = restore_branch_tip_with(&R, &wt, "feat/x", &before, &after).unwrap_err();

        assert!(err.to_string().contains(&before), "{err}");
        assert_eq!(tip(&repo, "feat/x"), after, "nothing was reset");
        assert_eq!(
            std::fs::read_to_string(wt.join("x.txt")).unwrap(),
            "work in progress\n"
        );
    }

    #[test]
    fn restore_refuses_a_worktree_moved_past_the_rebased_tip() {
        let (_s, repo, wt) = repo_with_worktree();
        let before = tip(&repo, "feat/x");
        rebase_worktree_onto_with(&R, &wt, "release", &NO_RESOLVE).unwrap();
        let after = tip(&repo, "feat/x");
        commit_file(&wt, "later.txt", "later\n");

        assert!(restore_branch_tip_with(&R, &wt, "feat/x", &before, &after).is_err());
        assert_ne!(tip(&repo, "feat/x"), before);
    }

    #[test]
    fn queue_rebase_ignores_autostash_and_update_refs_config() {
        let (_s, repo, wt) = repo_with_worktree();
        git(&repo, &["config", "rebase.autoStash", "true"]);
        git(&repo, &["config", "rebase.updateRefs", "true"]);
        // A stacked local branch at feat/x's tip that updateRefs would move.
        git(&repo, &["branch", "stacked", "feat/x"]);
        let stacked = tip(&repo, "stacked");
        let before = tip(&repo, "feat/x");
        std::fs::write(wt.join("x.txt"), "uncommitted\n").unwrap();

        assert!(
            rebase_worktree_onto_with(&R, &wt, "release", &NO_RESOLVE).is_err(),
            "autoStash is off: unstaged changes refuse the rebase"
        );
        assert_eq!(tip(&repo, "feat/x"), before);
        assert_eq!(
            std::fs::read_to_string(wt.join("x.txt")).unwrap(),
            "uncommitted\n"
        );

        git(&wt, &["checkout", "--", "x.txt"]);
        rebase_worktree_onto_with(&R, &wt, "release", &NO_RESOLVE).unwrap();
        assert_eq!(tip(&repo, "stacked"), stacked, "updateRefs is off");
    }

    #[test]
    fn queue_rebase_targets_the_branch_not_a_same_named_tag() {
        let (_s, repo, wt) = repo_with_worktree();
        git(&repo, &["tag", "release", "main"]);
        rebase_worktree_onto_with(&R, &wt, "release", &NO_RESOLVE).unwrap();
        assert!(is_ancestor_with(&R, &repo, "refs/heads/release", "refs/heads/feat/x").unwrap());
    }

    const TASKS: &str = "- [ ] T019\n- [ ] T020\n";

    /// `release` ticks T019 and `feat/x` ticks T020 of a shared `tasks.md`,
    /// on adjacent lines, so a rebase of `feat/x` onto `release` stops.
    fn adjacent_ticks() -> (TempDir, PathBuf, PathBuf) {
        let (sandbox, repo, wt) = repo_with_worktree();
        commit_file(&repo, "tasks.md", TASKS);
        git(&repo, &["branch", "-f", "release", "main"]);
        git(&wt, &["reset", "-q", "--hard", "main"]);
        commit_file(&wt, "x.txt", "x\n");
        commit_file(&wt, "tasks.md", "- [ ] T019\n- [x] T020\n");
        git(&repo, &["checkout", "-q", "release"]);
        commit_file(&repo, "tasks.md", "- [x] T019\n- [ ] T020\n");
        git(&repo, &["checkout", "-q", "main"]);
        (sandbox, repo, wt)
    }

    fn resolve_ticks(path: &str, base: &str, ours: &str, theirs: &str) -> Option<String> {
        crate::commands::finish::plan::resolve_checkbox_conflict(path, base, ours, theirs)
    }

    #[test]
    fn a_rebase_stopped_on_checkbox_ticks_continues_with_their_union() {
        let (_s, repo, wt) = adjacent_ticks();

        rebase_worktree_onto_with(&R, &wt, "release", &resolve_ticks).unwrap();

        assert!(is_ancestor_with(&R, &repo, "refs/heads/release", "refs/heads/feat/x").unwrap());
        assert_eq!(
            std::fs::read_to_string(wt.join("tasks.md")).unwrap(),
            "- [x] T019\n- [x] T020\n"
        );
        assert_eq!(git(&wt, &["status", "--porcelain"]), "");
        assert_eq!(git(&wt, &["rev-list", "--count", "release..feat/x"]), "2");
    }

    #[test]
    fn a_rebase_stopped_on_ticks_and_a_source_conflict_aborts_at_the_old_tip() {
        let (_s, repo, wt) = adjacent_ticks();
        commit_file(&wt, "base.txt", "feat's base\n");
        git(&repo, &["checkout", "-q", "release"]);
        commit_file(&repo, "base.txt", "release's base\n");
        git(&repo, &["checkout", "-q", "main"]);
        let before = tip(&repo, "feat/x");

        assert!(rebase_worktree_onto_with(&R, &wt, "release", &resolve_ticks).is_err());

        assert_eq!(tip(&repo, "feat/x"), before);
        assert_eq!(git(&wt, &["branch", "--show-current"]), "feat/x");
        assert_eq!(git(&wt, &["status", "--porcelain"]), "");
    }

    #[test]
    fn a_rebase_stopped_on_a_reworded_task_line_aborts_at_the_old_tip() {
        let (_s, repo, wt) = adjacent_ticks();
        commit_file(&wt, "tasks.md", "- [ ] T019\n- [x] T020, reworded\n");
        let before = tip(&repo, "feat/x");

        assert!(rebase_worktree_onto_with(&R, &wt, "release", &resolve_ticks).is_err());

        assert_eq!(tip(&repo, "feat/x"), before);
        assert_eq!(git(&wt, &["status", "--porcelain"]), "");
    }

    /// Two replayed commits each stop on `tasks.md`: the resolver is asked
    /// once per stop, with the base, the rebased side and the replayed
    /// commit's version, and the rebase finishes with every tick kept.
    #[test]
    fn each_stopped_commit_is_resolved_with_its_three_versions() {
        let (_s, repo, wt) = repo_with_worktree();
        commit_file(
            &repo,
            "tasks.md",
            "- [ ] T1\n- [ ] T2\n- [ ] T3\n- [ ] T4\n- [ ] T5\n- [ ] T6\n",
        );
        git(&repo, &["branch", "-f", "release", "main"]);
        git(&wt, &["reset", "-q", "--hard", "main"]);
        // Each feat/x commit ticks a line next to one release ticks.
        commit_file(
            &wt,
            "tasks.md",
            "- [ ] T1\n- [x] T2\n- [ ] T3\n- [ ] T4\n- [ ] T5\n- [ ] T6\n",
        );
        commit_file(
            &wt,
            "tasks.md",
            "- [ ] T1\n- [x] T2\n- [ ] T3\n- [ ] T4\n- [x] T5\n- [ ] T6\n",
        );
        git(&repo, &["checkout", "-q", "release"]);
        commit_file(
            &repo,
            "tasks.md",
            "- [x] T1\n- [ ] T2\n- [ ] T3\n- [ ] T4\n- [ ] T5\n- [x] T6\n",
        );
        git(&repo, &["checkout", "-q", "main"]);
        let calls = std::cell::RefCell::new(Vec::new());
        let recording = |path: &str, base: &str, ours: &str, theirs: &str| {
            calls.borrow_mut().push((
                path.to_string(),
                base.to_string(),
                ours.to_string(),
                theirs.to_string(),
            ));
            resolve_ticks(path, base, ours, theirs)
        };

        rebase_worktree_onto_with(&R, &wt, "release", &recording).unwrap();

        let calls = calls.into_inner();
        assert_eq!(calls.len(), 2, "one stop per replayed commit");
        // Each stop: the replayed commit's parent, the branch rebuilt so
        // far on release, and the replayed commit itself.
        let stop = |base: &str, ours: &str, theirs: &str| {
            (
                "tasks.md".to_string(),
                base.to_string(),
                ours.to_string(),
                theirs.to_string(),
            )
        };
        assert_eq!(
            calls,
            [
                stop(
                    "- [ ] T1\n- [ ] T2\n- [ ] T3\n- [ ] T4\n- [ ] T5\n- [ ] T6\n",
                    "- [x] T1\n- [ ] T2\n- [ ] T3\n- [ ] T4\n- [ ] T5\n- [x] T6\n",
                    "- [ ] T1\n- [x] T2\n- [ ] T3\n- [ ] T4\n- [ ] T5\n- [ ] T6\n",
                ),
                stop(
                    "- [ ] T1\n- [x] T2\n- [ ] T3\n- [ ] T4\n- [ ] T5\n- [ ] T6\n",
                    "- [x] T1\n- [x] T2\n- [ ] T3\n- [ ] T4\n- [ ] T5\n- [x] T6\n",
                    "- [ ] T1\n- [x] T2\n- [ ] T3\n- [ ] T4\n- [x] T5\n- [ ] T6\n",
                ),
            ]
        );
        assert_eq!(
            std::fs::read_to_string(wt.join("tasks.md")).unwrap(),
            "- [x] T1\n- [x] T2\n- [ ] T3\n- [ ] T4\n- [x] T5\n- [x] T6\n"
        );
        assert_eq!(git(&wt, &["status", "--porcelain"]), "");
    }

    #[test]
    fn a_branch_with_an_upstream_or_any_commit_on_a_remote_is_published() {
        let (_s, repo, wt) = repo_with_worktree();
        let base = tip(&repo, "main");
        assert!(!is_published_with(&R, &repo, "feat/x", &base).unwrap());

        // Only the older of two commits was pushed.
        let pushed = tip(&repo, "feat/x");
        commit_file(&wt, "y.txt", "y\n");
        git(
            &repo,
            &["update-ref", "refs/remotes/origin/feat/x", &pushed],
        );
        assert!(is_published_with(&R, &repo, "feat/x", &base).unwrap());

        // A remote holding only the base does not count.
        git(&repo, &["update-ref", "refs/remotes/origin/feat/x", &base]);
        assert!(!is_published_with(&R, &repo, "feat/x", &base).unwrap());

        git(&repo, &["update-ref", "-d", "refs/remotes/origin/feat/x"]);
        git(
            &repo,
            &[
                "remote",
                "add",
                "origin",
                "https://example.invalid/repo.git",
            ],
        );
        git(&repo, &["config", "branch.feat/x.remote", "origin"]);
        git(
            &repo,
            &["config", "branch.feat/x.merge", "refs/heads/feat/x"],
        );
        assert!(is_published_with(&R, &repo, "feat/x", &base).unwrap());
    }

    #[test]
    fn fast_forward_to_a_sha_lands_that_commit_not_the_branch_tip() {
        let (_s, repo, wt) = repo_with_worktree();
        let tested = tip(&repo, "feat/x");
        commit_file(&wt, "later.txt", "later\n");

        fast_forward_in_worktree_with(&R, &repo, &tested).unwrap();

        assert_eq!(tip(&repo, "main"), tested);
        assert_ne!(tip(&repo, "main"), tip(&repo, "feat/x"));
    }

    fn exiting(code: i32, stdout: &str) -> crate::command_runner::test_support::FakeCommandRunner {
        let stdout = stdout.to_owned();
        crate::command_runner::test_support::FakeCommandRunner::scripted(move |_, _| {
            Ok(crate::command_runner::CommandOutput {
                success: code == 0,
                code: Some(code),
                stdout: stdout.clone().into_bytes(),
                ..Default::default()
            })
        })
    }

    #[test]
    fn check_ignore_passes_the_path_with_or_without_a_slash_and_maps_exit_codes() {
        for (as_directory, expected) in [(true, "cache/pkgs/"), (false, "cache/pkgs")] {
            let runner = exiting(0, "");
            assert!(
                super::check_ignore_with(
                    &runner,
                    Path::new("/repo"),
                    Path::new("cache/pkgs"),
                    as_directory
                )
                .unwrap()
            );
            assert_eq!(
                runner.calls()[0].1,
                [
                    "-C",
                    "/repo",
                    "check-ignore",
                    "-q",
                    "--no-index",
                    "--",
                    expected
                ]
            );
        }
        assert!(
            !super::check_ignore_with(&exiting(1, ""), Path::new("/r"), Path::new("c"), false)
                .unwrap()
        );
        assert!(
            super::check_ignore_with(&exiting(128, ""), Path::new("/r"), Path::new("c"), true)
                .is_err()
        );
    }

    #[test]
    fn tracked_files_under_lists_ls_files_output_and_fails_on_error() {
        let runner = exiting(0, "vendor/a.rb\nvendor/b/c.rb\n");
        assert_eq!(
            super::tracked_files_under_with(&runner, Path::new("/repo"), Path::new("vendor"))
                .unwrap(),
            vec!["vendor/a.rb".to_string(), "vendor/b/c.rb".to_string()]
        );
        assert_eq!(
            runner.calls()[0].1,
            ["-C", "/repo", "ls-files", "--", "vendor"]
        );
        assert!(
            super::tracked_files_under_with(&exiting(0, ""), Path::new("/r"), Path::new("v"))
                .unwrap()
                .is_empty()
        );
        assert!(
            super::tracked_files_under_with(&exiting(128, ""), Path::new("/r"), Path::new("v"))
                .is_err()
        );
    }
}

#[cfg(test)]
mod commit_is_merged_into_tests {
    use super::*;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn repo() -> tempfile::TempDir {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path();
        git(dir, &["init", "-q", "-b", "main"]);
        git(dir, &["config", "user.email", "t@e.st"]);
        git(dir, &["config", "user.name", "T"]);
        git(dir, &["commit", "-q", "--allow-empty", "-m", "base"]);
        tmp
    }

    /// A fast-forwarded tip and a tip merged by a merge commit are both on
    /// the default branch; a commit made after the merge is not, and an
    /// unknown commit is an error, never "merged".
    #[test]
    fn merged_tips_after_ff_and_merge_commit_and_a_later_commit() {
        for ff in [true, false] {
            let tmp = repo();
            let dir = tmp.path();
            git(dir, &["checkout", "-q", "-b", "feat/x"]);
            git(dir, &["commit", "-q", "--allow-empty", "-m", "work"]);
            let tip = git(dir, &["rev-parse", "HEAD"]);
            git(dir, &["checkout", "-q", "main"]);
            if ff {
                git(dir, &["merge", "-q", "--ff-only", "feat/x"]);
            } else {
                git(dir, &["commit", "-q", "--allow-empty", "-m", "main moves"]);
                git(dir, &["merge", "-q", "--no-ff", "-m", "merge", "feat/x"]);
            }
            git(dir, &["checkout", "-q", "feat/x"]);
            git(dir, &["commit", "-q", "--allow-empty", "-m", "after merge"]);
            let after = git(dir, &["rev-parse", "HEAD"]);

            assert!(commit_is_merged_into(dir, &tip, "main").unwrap(), "ff={ff}");
            assert!(
                !commit_is_merged_into(dir, &after, "main").unwrap(),
                "ff={ff}"
            );
            assert!(commit_is_merged_into(dir, "0123456789abcdef", "main").is_err());
        }
    }

    /// Why `add` skips the rebase of a branch a worktree already holds, by
    /// that worktree's status.
    #[test]
    fn a_held_branch_skips_its_rebase_only_over_user_work() {
        use crate::command_runner::CommandOutput;
        use crate::command_runner::test_support::FakeCommandRunner;

        let reason = |listing: &'static str, status: Option<&'static str>| {
            let runner = FakeCommandRunner::scripted(move |_, args| {
                let (success, stdout, stderr) = if args.contains(&"worktree") {
                    (true, listing, "")
                } else if args.contains(&"status") {
                    match status {
                        Some(out) => (true, out, ""),
                        None => (false, "", "fatal: not a git repository"),
                    }
                } else {
                    // `rev-parse --git-dir`: a git dir with no rebase in progress.
                    (true, "/nonexistent-git-dir", "")
                };
                Ok(CommandOutput {
                    success,
                    code: Some(i32::from(!success)),
                    stdout: stdout.as_bytes().to_vec(),
                    stderr: stderr.as_bytes().to_vec(),
                    ..CommandOutput::default()
                })
            });
            rebase_skip_reason_with(&runner, Path::new("/repo"), "feat/a").expect("reason")
        };
        let held = "worktree /repo\nbranch refs/heads/main\n\nworktree /repo-a\nbranch refs/heads/feat/a\n";

        let dirty = reason(held, Some(" M src/lib.rs\0")).expect("a modified file skips");
        assert!(dirty.contains("uncommitted changes"), "{dirty}");
        let unreadable = reason(held, None).expect("an unreadable status skips");
        assert!(unreadable.contains("could not check"), "{unreadable}");
        assert_eq!(
            reason(held, Some("?? .git-paw/\0")),
            None,
            "managed files only"
        );
        assert_eq!(reason(held, Some("")), None, "a clean worktree rebases");
        assert_eq!(
            reason("worktree /repo\nbranch refs/heads/main\n", Some(" M x\0")),
            None,
            "a branch no worktree holds rebases in its new worktree"
        );
        assert_eq!(
            reason("worktree /repo\nbranch refs/heads/feat/a\n", Some(" M x\0")),
            None,
            "the main checkout's branch is refused elsewhere"
        );
    }
}

#[cfg(test)]
mod commit_range_tests {
    use std::path::Path;

    use super::{CommitSummary, commits_in_range};
    use crate::command_runner::test_support::FakeCommandRunner;

    #[test]
    fn commit_log_lines_are_parsed_and_the_range_is_never_an_option() {
        let runner = FakeCommandRunner::succeeding(
            "aaaa\u{1f}aa\u{1f}2026-10-18T10:00:00+02:00\u{1f}first\n\
             bbbb\u{1f}bb\u{1f}2026-10-18T11:00:00Z\u{1f}sub\u{1f}ject: with separators\n",
        );
        let commits = commits_in_range(&runner, Path::new("/repo"), "s", "feat/a").unwrap();
        assert_eq!(
            commits,
            [
                CommitSummary {
                    sha: "aaaa".into(),
                    short_sha: "aa".into(),
                    author_date: "2026-10-18T10:00:00+02:00".into(),
                    subject: "first".into(),
                },
                CommitSummary {
                    sha: "bbbb".into(),
                    short_sha: "bb".into(),
                    author_date: "2026-10-18T11:00:00Z".into(),
                    subject: "sub\u{1f}ject: with separators".into(),
                },
            ]
        );
        let (_, args) = &runner.calls()[0];
        let range_at = args.iter().position(|a| a == "s..feat/a").unwrap();
        assert_eq!(args[range_at - 1], "--end-of-options");
    }

    #[test]
    fn an_unresolvable_ref_is_an_error() {
        let runner = FakeCommandRunner::failing("fatal: ambiguous argument 'gone'");
        let err = commits_in_range(&runner, Path::new("/repo"), "s", "gone").unwrap_err();
        assert!(err.to_string().contains("ambiguous argument"), "{err}");
    }
}
