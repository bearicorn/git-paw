//! The resume summary `git paw start` prints when it brings an existing
//! session back: one line per coding agent naming its branch, its CLI, how it
//! resumes, and the work sitting in its worktree.
//!
//! The facts are gathered by [`probe_resume_facts`] and rendered by the pure
//! [`render_resume_summary`]. A git probe that fails leaves its field unknown
//! and never fails the start.

use std::fmt::Write as _;
use std::path::Path;

use crate::command_runner::{CommandRunner, RealCommandRunner};
use crate::git::{self, ShortStat};
use crate::session::WorktreeEntry;

/// How an agent comes back when `git paw start` resumes its session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resume {
    /// Recovery relaunches the agent with this recorded CLI session id.
    Session(String),
    /// Recovery relaunches the agent without a session id.
    Fresh,
    /// The agent is still running; the session is reattached or restarted
    /// around it.
    Running,
}

/// What the resume summary reports for one coding agent.
///
/// `None` in a count field means the git probe for it failed: the field is
/// unknown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeFacts {
    /// The agent's branch.
    pub branch: String,
    /// The agent's CLI.
    pub cli: String,
    /// How the agent resumes.
    pub resume: Resume,
    /// Whether the agent's worktree directory exists.
    pub worktree_present: bool,
    /// Uncommitted files in the worktree, git-paw's own managed files left
    /// out.
    pub uncommitted: Option<usize>,
    /// Commits on the branch that are not on the default branch.
    pub ahead: Option<usize>,
    /// The branch's changes against its merge base with the default branch.
    pub shortstat: Option<ShortStat>,
}

/// Gathers the [`ResumeFacts`] for each of `entries`, pairing entry `i` with
/// `resumes[i]` (an entry without one counts as [`Resume::Fresh`]).
#[must_use]
pub fn probe_resume_facts(
    repo_root: &Path,
    entries: &[WorktreeEntry],
    resumes: &[Resume],
) -> Vec<ResumeFacts> {
    probe_resume_facts_with(&RealCommandRunner, repo_root, entries, resumes)
}

/// [`probe_resume_facts`] for agents that are all still running.
#[must_use]
pub fn probe_running_facts(repo_root: &Path, entries: &[WorktreeEntry]) -> Vec<ResumeFacts> {
    probe_resume_facts(repo_root, entries, &vec![Resume::Running; entries.len()])
}

/// [`probe_resume_facts`] against an injected runner.
pub(crate) fn probe_resume_facts_with(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    entries: &[WorktreeEntry],
    resumes: &[Resume],
) -> Vec<ResumeFacts> {
    if entries.is_empty() {
        return Vec::new();
    }
    let default_branch = git::default_branch_with(runner, repo_root).ok();
    entries
        .iter()
        .enumerate()
        .map(|(i, entry)| {
            let resume = resumes.get(i).cloned().unwrap_or(Resume::Fresh);
            probe_one(runner, repo_root, entry, resume, default_branch.as_deref())
        })
        .collect()
}

/// The facts for one agent.
fn probe_one(
    runner: &dyn CommandRunner,
    repo_root: &Path,
    entry: &WorktreeEntry,
    resume: Resume,
    default_branch: Option<&str>,
) -> ResumeFacts {
    let worktree = entry.worktree_path.as_path();
    let worktree_present = worktree.is_dir();
    let uncommitted = worktree_present
        .then(|| git::uncommitted_files_with(runner, worktree).ok())
        .flatten()
        .map(|files| {
            files
                .iter()
                .filter(|f| !crate::agents::is_managed_path(worktree, f))
                .count()
        });
    let ahead = default_branch.and_then(|default| {
        git::unmerged_commit_count_with(runner, repo_root, &entry.branch, default).ok()
    });
    let shortstat = default_branch.and_then(|default| {
        let base = git::merge_base_with(runner, repo_root, default, &entry.branch).ok()?;
        git::diff_shortstat_with(runner, repo_root, &base, &entry.branch).ok()
    });
    ResumeFacts {
        branch: entry.branch.clone(),
        cli: entry.cli.clone(),
        resume,
        worktree_present,
        uncommitted,
        ahead,
        shortstat,
    }
}

/// Renders the resume summary: a header, then one line per agent. No agents
/// renders nothing.
#[must_use]
pub fn render_resume_summary(facts: &[ResumeFacts]) -> String {
    if facts.is_empty() {
        return String::new();
    }
    let branch_width = facts.iter().map(|f| f.branch.len()).max().unwrap_or(0);
    let cli_width = facts
        .iter()
        .map(|f| printable(&f.cli).chars().count())
        .max()
        .unwrap_or(0);
    let mut text = String::from("Resume summary:");
    for f in facts {
        let resume = match &f.resume {
            Resume::Session(id) => format!("resumes session {}", printable(id)),
            Resume::Fresh => "starts fresh".to_string(),
            Resume::Running => "running".to_string(),
        };
        let work = if f.worktree_present {
            format!(
                "{} uncommitted, {} ahead, {}",
                count(f.uncommitted),
                count(f.ahead),
                f.shortstat.map_or_else(
                    || "? files changed".to_string(),
                    |s| format!(
                        "{} files changed +{} -{}",
                        s.files_changed, s.insertions, s.deletions
                    )
                )
            )
        } else {
            "worktree missing — run `git paw doctor`".to_string()
        };
        let _ = write!(
            text,
            "\n  {:<branch_width$}  {:<cli_width$}  {resume}  {work}",
            f.branch,
            printable(&f.cli)
        );
    }
    text
}

/// Writes the rendered summary for `facts` to `out` as stdout lines. No
/// facts write nothing.
pub fn print_resume_summary(facts: &[ResumeFacts], out: &mut dyn crate::commands::Output) {
    for line in render_resume_summary(facts).lines() {
        out.line(line);
    }
}

/// `value` with its control characters replaced: the CLI and the session id
/// come from the session file, which an agent can write, so raw they could
/// repaint or forge terminal output around the summary.
fn printable(value: &str) -> String {
    crate::broker::sanitize_reported_repo_root(value)
}

/// A count, or `?` when its probe failed.
fn count(value: Option<usize>) -> String {
    value.map_or_else(|| "?".to_string(), |n| n.to_string())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn facts(branch: &str, resume: Resume) -> ResumeFacts {
        ResumeFacts {
            branch: branch.to_string(),
            cli: "claude".to_string(),
            resume,
            worktree_present: true,
            uncommitted: Some(2),
            ahead: Some(3),
            shortstat: Some(ShortStat {
                files_changed: 4,
                insertions: 10,
                deletions: 1,
            }),
        }
    }

    #[test]
    fn each_resume_mode_renders_its_own_wording() {
        for (resume, wording) in [
            (Resume::Session("abc".to_string()), "resumes session abc"),
            (Resume::Fresh, "starts fresh"),
            (Resume::Running, "running"),
        ] {
            let text = render_resume_summary(&[facts("feat/a", resume)]);
            let line = text.lines().nth(1).expect("one agent line");
            assert!(line.contains("feat/a"), "{line}");
            assert!(line.contains("claude"), "{line}");
            assert!(line.contains(wording), "{line}");
            assert!(line.contains("2 uncommitted"), "{line}");
            assert!(line.contains("3 ahead"), "{line}");
            assert!(line.contains("4 files changed +10 -1"), "{line}");
        }
    }

    #[test]
    fn every_agent_gets_one_line_under_a_header() {
        let text = render_resume_summary(&[
            facts("feat/a", Resume::Fresh),
            facts("feat/longer-name", Resume::Running),
        ]);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "{text}");
        assert_eq!(lines[0], "Resume summary:");
        assert!(lines[1].contains("feat/a") && lines[2].contains("feat/longer-name"));
    }

    #[test]
    fn a_missing_worktree_points_at_doctor() {
        let mut gone = facts("feat/c", Resume::Fresh);
        gone.worktree_present = false;
        gone.uncommitted = None;
        let text = render_resume_summary(&[gone]);
        assert!(text.contains("feat/c"), "{text}");
        assert!(text.contains("worktree missing"), "{text}");
        assert!(text.contains("git paw doctor"), "{text}");
        assert!(!text.contains("uncommitted"), "{text}");
    }

    #[test]
    fn a_failed_probe_renders_as_unknown() {
        let mut unknown = facts("feat/a", Resume::Fresh);
        unknown.uncommitted = None;
        unknown.ahead = None;
        unknown.shortstat = None;
        let text = render_resume_summary(&[unknown]);
        assert!(text.contains("? uncommitted"), "{text}");
        assert!(text.contains("? ahead"), "{text}");
        assert!(text.contains("? files changed"), "{text}");
    }

    #[test]
    fn control_characters_in_the_cli_and_session_id_are_not_printed() {
        let mut f = facts("feat/a", Resume::Session("abc\x1b[2J\n".to_string()));
        f.cli = "claude\x1b]0;owned\x07".to_string();
        let text = render_resume_summary(&[f]);
        assert!(
            !text.chars().any(|c| c.is_control() && c != '\n'),
            "{text:?}"
        );
        assert_eq!(text.lines().count(), 2, "one header, one agent: {text:?}");
        assert!(text.contains("resumes session abc?[2J?"), "{text:?}");
        assert!(text.contains("claude?]0;owned?"), "{text:?}");
    }

    #[test]
    fn no_agents_render_nothing() {
        assert_eq!(render_resume_summary(&[]), "");
    }

    fn entry(branch: &str, worktree_path: PathBuf) -> WorktreeEntry {
        WorktreeEntry {
            branch: branch.to_string(),
            worktree_path: crate::domain::WorktreePath::new(worktree_path),
            cli: "claude".to_string(),
            profile: None,
            branch_created: false,
            base_branch: None,
            pending_boot_prompt: None,
            pending_entry_point: None,
            runtime_slot: None,
            cli_session_id: None,
            conversation_started: None,
            spec_id: None,
            ..crate::session::test_support::worktree_entry()
        }
    }

    /// Every git probe fails: the agent's line keeps its identity and resume
    /// mode, and each count is unknown rather than an error.
    #[test]
    fn probing_tolerates_every_git_call_failing() {
        let tmp = tempfile::TempDir::new().unwrap();
        let fake = crate::command_runner::test_support::FakeCommandRunner::failing("fatal: boom");
        let facts = probe_resume_facts_with(
            &fake,
            tmp.path(),
            &[
                entry("feat/a", tmp.path().to_path_buf()),
                entry("feat/gone", tmp.path().join("gone")),
            ],
            &[Resume::Session("abc".to_string())],
        );
        assert_eq!(
            facts,
            vec![
                ResumeFacts {
                    branch: "feat/a".to_string(),
                    cli: "claude".to_string(),
                    resume: Resume::Session("abc".to_string()),
                    worktree_present: true,
                    uncommitted: None,
                    ahead: None,
                    shortstat: None,
                },
                ResumeFacts {
                    branch: "feat/gone".to_string(),
                    cli: "claude".to_string(),
                    resume: Resume::Fresh,
                    worktree_present: false,
                    uncommitted: None,
                    ahead: None,
                    shortstat: None,
                },
            ]
        );
    }
}
