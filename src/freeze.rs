//! The verification marker files in an agent worktree's linked gitdir.
//!
//! - `paw-frozen` holds the tip the orchestrator is verifying. While it
//!   exists the worktree's pre-commit hook refuses every commit. It is
//!   written by `sweep.sh freeze` and lifted by a verdict (`sweep.sh
//!   verified` / `feedback-gate` / `unfreeze`, or the MCP verdict tools).
//! - `paw-verified` holds the tip of the last `agent.verified` that carried
//!   one, so a restarted broker can seed its merge check.
//!
//! Both live in the *linked* gitdir (`.git/worktrees/<name>`), which the root
//! checkout can write and which is per worktree.

use std::path::{Path, PathBuf};

use crate::command_runner::{CommandRunner, RealCommandRunner};

/// File name of the freeze marker.
pub const FROZEN_MARKER: &str = "paw-frozen";

/// File name of the last-verified-tip record.
pub const VERIFIED_MARKER: &str = "paw-verified";

/// The linked gitdir of the worktree at `worktree`, read from its `.git`
/// file (`gitdir: <path>`, relative paths resolved against the worktree).
/// `None` for the main checkout (whose `.git` is a directory) or when the
/// file cannot be read.
#[must_use]
pub fn linked_gitdir(worktree: &Path) -> Option<PathBuf> {
    let dot_git = worktree.join(".git");
    if !dot_git.is_file() {
        return None;
    }
    let text = std::fs::read_to_string(&dot_git).ok()?;
    let target = text
        .lines()
        .find_map(|l| l.strip_prefix("gitdir: "))?
        .trim();
    let path = PathBuf::from(target);
    Some(if path.is_absolute() {
        path
    } else {
        worktree.join(path)
    })
}

/// The worktree whose branch derives the broker id `agent_id`, found in
/// `git worktree list --porcelain` run at `repo_root`.
pub(crate) fn agent_worktree_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    agent_id: &str,
) -> Option<PathBuf> {
    let cwd = repo_root.to_string_lossy();
    let out = runner
        .run("git", &["-C", &cwd, "worktree", "list", "--porcelain"])
        .ok()
        .filter(|o| o.success)?;
    let listing = String::from_utf8_lossy(&out.stdout);
    let mut current: Option<PathBuf> = None;
    for line in listing.lines() {
        if let Some(rest) = line.strip_prefix("worktree ") {
            current = Some(PathBuf::from(rest));
        } else if let Some(branch) = line.strip_prefix("branch ")
            && let Some(path) = &current
        {
            let name = branch.strip_prefix("refs/heads/").unwrap_or(branch);
            if crate::broker::messages::slugify_branch(name) == agent_id {
                return Some(path.clone());
            }
        }
    }
    None
}

/// The linked gitdir of the worktree for `agent_id` in `repo_root`.
#[must_use]
pub fn agent_gitdir(repo_root: &Path, agent_id: &str) -> Option<PathBuf> {
    agent_worktree_with(&RealCommandRunner, repo_root, agent_id)
        .as_deref()
        .and_then(linked_gitdir)
}

/// The first line of `gitdir/name`, trimmed, when the file exists and is
/// not blank.
fn read_marker(gitdir: &Path, name: &str) -> Option<String> {
    let text = std::fs::read_to_string(gitdir.join(name)).ok()?;
    let first = text.lines().next()?.trim();
    (!first.is_empty()).then(|| first.to_string())
}

/// The SHA `agent_id`'s branch is frozen at, if it is frozen.
#[must_use]
pub fn frozen_sha(repo_root: &Path, agent_id: &str) -> Option<String> {
    agent_gitdir(repo_root, agent_id).and_then(|gd| read_marker(&gd, FROZEN_MARKER))
}

/// The current `HEAD` of `agent_id`'s worktree.
#[must_use]
pub fn agent_head(repo_root: &Path, agent_id: &str) -> Option<String> {
    let wt = agent_worktree_with(&RealCommandRunner, repo_root, agent_id)?;
    let cwd = wt.to_string_lossy();
    let out = RealCommandRunner
        .run("git", &["-C", &cwd, "rev-parse", "--verify", "HEAD"])
        .ok()
        .filter(|o| o.success)?;
    let sha = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!sha.is_empty()).then_some(sha)
}

/// Removes `agent_id`'s freeze marker, but only while it still holds
/// `expected` — the tip the verdict was given for. A marker rewritten by a
/// newer freeze in the meantime is left in place. With `expected = None` any
/// marker is removed. Returns whether one was removed; an agent with no
/// worktree or no marker is a no-op.
pub fn lift_freeze(repo_root: &Path, agent_id: &str, expected: Option<&str>) -> bool {
    let Some(gd) = agent_gitdir(repo_root, agent_id) else {
        return false;
    };
    if let Some(expected) = expected
        && read_marker(&gd, FROZEN_MARKER).as_deref() != Some(expected)
    {
        return false;
    }
    std::fs::remove_file(gd.join(FROZEN_MARKER)).is_ok()
}

/// Removes a stale freeze marker from the worktree at `worktree`: no
/// verification survives the orchestrator that started it, so a session
/// that is started, recovered or restarted carries none forward. Returns
/// whether one was removed.
pub fn clear_stale_freeze(worktree: &Path) -> bool {
    linked_gitdir(worktree).is_some_and(|gd| std::fs::remove_file(gd.join(FROZEN_MARKER)).is_ok())
}

/// Clears stale freeze markers from every worktree in `worktrees`, as a
/// recovered or restarted session does. Returns how many were removed.
pub fn clear_stale_freezes<'a>(worktrees: impl IntoIterator<Item = &'a Path>) -> usize {
    worktrees
        .into_iter()
        .filter(|wt| clear_stale_freeze(wt))
        .count()
}

/// Clears both markers from the worktree at `worktree`, as a fresh launch
/// does: nothing about the branch has been verified in this session yet.
pub fn clear_for_fresh_launch(worktree: &Path) {
    if let Some(gd) = linked_gitdir(worktree) {
        let _ = std::fs::remove_file(gd.join(FROZEN_MARKER));
        let _ = std::fs::remove_file(gd.join(VERIFIED_MARKER));
    }
}

/// Whether the worktree at `worktree` still holds a freeze marker. `None`
/// when it is not a linked worktree, so the caller cannot tell.
#[must_use]
pub fn marker_present(worktree: &Path) -> Option<bool> {
    linked_gitdir(worktree).map(|gd| gd.join(FROZEN_MARKER).exists())
}

/// The frozen and last-verified tips recorded in the worktree at `worktree`,
/// for seeding a broker that starts with that worktree as a watch target.
#[must_use]
pub fn recorded_tips(worktree: &Path) -> (Option<String>, Option<String>) {
    linked_gitdir(worktree).map_or((None, None), |gd| {
        (
            read_marker(&gd, FROZEN_MARKER),
            read_marker(&gd, VERIFIED_MARKER),
        )
    })
}

/// Records `sha` as the last verified tip in the worktree at `worktree`.
/// Best-effort: a failed write only costs a restarted broker the tip.
pub fn record_verified_tip(worktree: &Path, sha: &str) {
    if let Some(gd) = linked_gitdir(worktree) {
        let _ = std::fs::write(gd.join(VERIFIED_MARKER), format!("{sha}\n"));
    }
}

#[cfg(test)]
mod tests {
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

    /// A repo with a linked worktree on `feat/x` (agent `feat-x`).
    fn repo_with_worktree() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = tmp.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["config", "user.email", "t@e.st"]);
        git(&repo, &["config", "user.name", "T"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "base"]);
        let wt = tmp.path().join("wt");
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "feat/x",
                wt.to_str().unwrap(),
            ],
        );
        (tmp, repo, wt)
    }

    #[test]
    fn a_marker_is_found_read_and_lifted_by_agent_id() {
        let (_tmp, repo, wt) = repo_with_worktree();
        let gd = agent_gitdir(&repo, "feat-x").expect("linked gitdir");
        assert_eq!(gd, linked_gitdir(&wt).unwrap());
        std::fs::write(gd.join(FROZEN_MARKER), "abc123\n").unwrap();

        assert_eq!(frozen_sha(&repo, "feat-x").as_deref(), Some("abc123"));
        assert!(
            !lift_freeze(&repo, "feat-x", Some("def456")),
            "a marker re-frozen at another tip is left in place"
        );
        assert_eq!(
            agent_head(&repo, "feat-x"),
            Some(git(&wt, &["rev-parse", "HEAD"]))
        );
        assert!(lift_freeze(&repo, "feat-x", Some("abc123")));
        assert!(frozen_sha(&repo, "feat-x").is_none());
        assert!(!lift_freeze(&repo, "feat-x", None), "nothing left to lift");
        assert!(!lift_freeze(&repo, "feat-nobody", None));
    }

    #[test]
    fn a_fresh_start_clears_a_stale_marker_and_tips_round_trip() {
        let (_tmp, _repo, wt) = repo_with_worktree();
        let gd = linked_gitdir(&wt).unwrap();
        std::fs::write(gd.join(FROZEN_MARKER), "abc123\n").unwrap();
        record_verified_tip(&wt, "def456");

        assert_eq!(
            recorded_tips(&wt),
            (Some("abc123".to_string()), Some("def456".to_string()))
        );
        assert_eq!(
            clear_stale_freezes([wt.as_path()]),
            1,
            "recover/restart clears it"
        );
        assert_eq!(recorded_tips(&wt), (None, Some("def456".to_string())));
        assert_eq!(marker_present(&wt), Some(false));

        std::fs::write(gd.join(FROZEN_MARKER), "abc123\n").unwrap();
        clear_for_fresh_launch(&wt);
        assert_eq!(
            recorded_tips(&wt),
            (None, None),
            "a fresh launch clears both"
        );
    }

    #[test]
    fn the_main_checkout_has_no_linked_gitdir() {
        let (_tmp, repo, _wt) = repo_with_worktree();
        assert!(linked_gitdir(&repo).is_none());
    }
}
