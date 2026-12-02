//! Reads an agent's commits for the timeline: the commits between its start
//! commit and its end commit, or its branch while it has none.

use std::path::Path;

use chrono::{DateTime, Utc};

use super::timeline::TimelineCommit;
use crate::command_runner::CommandRunner;
use crate::git;
use crate::logging::manifest::ManifestAgent;

/// The agent's commits in `start_commit..end_commit` (or
/// `start_commit..<branch>` without an end commit), oldest first, timed by
/// author date.
///
/// # Errors
/// Returns the note to show when the range cannot be resolved: no start
/// commit was recorded, or an end of the range no longer exists.
pub fn agent_commits(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    agent: &ManifestAgent,
) -> Result<Vec<TimelineCommit>, String> {
    let unavailable = |why: &str| format!("{}: commit history unavailable ({why})", agent.branch);
    if agent.start_commit.is_empty() {
        return Err(unavailable("no start commit was recorded"));
    }
    let to = match agent.end_commit.as_deref() {
        Some(end) if !end.is_empty() => end,
        _ => agent.branch.as_str(),
    };
    let commits = git::commits_in_range(runner, repo_root, &agent.start_commit, to)
        .map_err(|_| unavailable(&format!("{}..{to} does not resolve", agent.start_commit)))?;
    Ok(commits
        .into_iter()
        .filter_map(|c| {
            Some(TimelineCommit {
                at: DateTime::parse_from_rfc3339(&c.author_date)
                    .ok()?
                    .with_timezone(&Utc),
                short_sha: c.short_sha,
                subject: c.subject,
            })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command_runner::RealCommandRunner;
    use std::path::PathBuf;
    use std::process::Command;
    use tempfile::TempDir;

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

    fn commit(dir: &Path, name: &str) -> String {
        std::fs::write(dir.join(name), name).unwrap();
        git(dir, &["add", name]);
        git(dir, &["commit", "-q", "-m", &format!("add {name}")]);
        git(dir, &["rev-parse", "HEAD"])
    }

    /// A repo whose `feat/a` holds one commit before `S` (returned) and two
    /// after it, and whose `main` stays at the first commit.
    fn repo() -> (TempDir, PathBuf, String) {
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path().to_path_buf();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["config", "user.email", "t@example.com"]);
        git(&repo, &["config", "user.name", "t"]);
        git(&repo, &["config", "commit.gpgsign", "false"]);
        commit(&repo, "base");
        git(&repo, &["checkout", "-q", "-b", "feat/a"]);
        let start = commit(&repo, "before");
        commit(&repo, "one");
        commit(&repo, "two");
        git(&repo, &["checkout", "-q", "main"]);
        (tmp, repo, start)
    }

    fn agent(start: &str, end: Option<&str>) -> ManifestAgent {
        ManifestAgent {
            agent_id: "feat-a".into(),
            branch: "feat/a".into(),
            cli: "claude".into(),
            cli_session_id: None,
            worktree_path: PathBuf::from("/wt"),
            start_commit: start.into(),
            attached_at: DateTime::<Utc>::default(),
            detached_at: None,
            end_commit: end.map(str::to_owned),
        }
    }

    fn subjects(commits: &[TimelineCommit]) -> Vec<&str> {
        commits.iter().map(|c| c.subject.as_str()).collect()
    }

    #[test]
    fn commits_are_bounded_by_the_agents_start_commit() {
        let (_tmp, repo, start) = repo();
        let commits = agent_commits(&RealCommandRunner, &repo, &agent(&start, None)).unwrap();
        assert_eq!(subjects(&commits), ["add one", "add two"]);
        assert!(commits.iter().all(|c| c.short_sha.len() >= 7));
    }

    #[test]
    fn merged_and_deleted_branch_keeps_its_commits() {
        let (_tmp, repo, start) = repo();
        let end = git(&repo, &["rev-parse", "feat/a"]);
        git(&repo, &["merge", "-q", "--ff-only", "feat/a"]);
        git(&repo, &["branch", "-q", "-d", "feat/a"]);
        let commits = agent_commits(&RealCommandRunner, &repo, &agent(&start, Some(&end))).unwrap();
        assert_eq!(subjects(&commits), ["add one", "add two"]);
    }

    #[test]
    fn unresolvable_commit_range() {
        let (_tmp, repo, start) = repo();
        git(&repo, &["branch", "-q", "-D", "feat/a"]);
        let note = agent_commits(&RealCommandRunner, &repo, &agent(&start, None)).unwrap_err();
        assert!(
            note.contains("feat/a") && note.contains("unavailable"),
            "{note}"
        );
    }

    #[test]
    fn a_missing_start_commit_is_a_note() {
        let (_tmp, repo, _) = repo();
        let note = agent_commits(&RealCommandRunner, &repo, &agent("", None)).unwrap_err();
        assert!(note.contains("no start commit"), "{note}");
    }
}
