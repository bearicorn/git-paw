//! `git paw forget` — drop a stopped session's record once it lists no
//! agents, so a session can be ended without `purge`. The safety checks for
//! each agent's worktree stay in `git paw remove`; `forget` only refuses
//! until those removals and `git paw stop` have been done. It never deletes a
//! worktree or branch and never signals a process.

use std::path::Path;

use crate::domain::SessionName;
use crate::error::PawError;
use crate::session::{self, Session};
use crate::terminal::SessionLiveness;
use crate::tmux;

use super::{CommandContext, Output};

/// What [`forget`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForgetOutcome {
    /// The repository has no session.
    NoSession,
    /// The session's record was dropped.
    Forgotten {
        /// The session.
        session_name: String,
    },
}

/// Whether a session may be forgotten.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ForgetDecision {
    Forget,
    /// Its terminal session is alive, or its liveness is unknown.
    RefuseLive,
    /// It still records these agents' branches.
    RefuseAgents(Vec<String>),
}

/// Only a session whose terminal session is confirmed gone, and that lists
/// no agents, is forgotten. Liveness is checked first because `git paw stop`
/// comes before `git paw remove` when ending a session.
fn decide(session: &Session, liveness: SessionLiveness) -> ForgetDecision {
    if liveness != SessionLiveness::Stale {
        return ForgetDecision::RefuseLive;
    }
    if !session.worktrees.is_empty() {
        return ForgetDecision::RefuseAgents(
            session.worktrees.iter().map(|w| w.branch.clone()).collect(),
        );
    }
    ForgetDecision::Forget
}

/// The error a refusal returns; `None` for [`ForgetDecision::Forget`].
fn refusal(session_name: &SessionName, decision: &ForgetDecision) -> Option<PawError> {
    let message = match decision {
        ForgetDecision::Forget => return None,
        ForgetDecision::RefuseLive => format!(
            "session '{session_name}' was not forgotten: its tmux session is running or its \
             state cannot be confirmed. Run `git paw stop` first."
        ),
        ForgetDecision::RefuseAgents(branches) => {
            let steps: Vec<String> = branches
                .iter()
                .map(|b| format!("  git paw remove {b}"))
                .collect();
            format!(
                "session '{session_name}' was not forgotten: it still records agents. \
                 Remove each one first:\n{}",
                steps.join("\n")
            )
        }
    };
    Some(PawError::SessionError(message))
}

/// `git paw forget` — drops the repository's session record when its tmux
/// session is gone and it lists no agents: the session file, the discovery
/// file, the broker log, the AGENTS.md boot block and the post-rewrite hook.
///
/// # Errors
///
/// Returns an error, changing nothing, when the session is running, its
/// liveness cannot be confirmed, or it still records agents; or when the
/// session lock or state cannot be read or deleted.
pub fn forget(ctx: &CommandContext, out: &mut dyn Output) -> Result<ForgetOutcome, PawError> {
    let sessions_dir = session::session_state_dir()?;
    forget_in(ctx.repo_root(), &sessions_dir, tmux::session_liveness, out)
}

fn forget_in(
    repo_root: &Path,
    sessions_dir: &Path,
    liveness: impl Fn(&str) -> SessionLiveness,
    out: &mut dyn Output,
) -> Result<ForgetOutcome, PawError> {
    // As in `remove`: hold the lock across the read and the delete, so an
    // `add` racing this command cannot land an agent in a dropped record.
    let _lock = crate::lock::SessionLock::acquire(repo_root)?;
    let Some(existing) = session::find_session_for_repo_in(repo_root, sessions_dir)? else {
        out.line("No session to forget for this repo.");
        return Ok(ForgetOutcome::NoSession);
    };
    let name = existing.session_name.as_str();
    if let Some(err) = refusal(&existing.session_name, &decide(&existing, liveness(name))) {
        return Err(err);
    }
    // The tmux session is confirmed gone; a no-op kill keeps any process that
    // appeared since untouched.
    let mut kill_nothing = |_: &str| -> Result<(), PawError> { Ok(()) };
    super::purge::discard_session_in(repo_root, sessions_dir, &existing, &mut kill_nothing, out)?;
    out.line(&format!("Forgot session '{name}'."));
    Ok(ForgetOutcome::Forgotten {
        session_name: existing.session_name.into_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::CaptureOutput;
    use crate::domain::WorktreePath;
    use crate::session::{SessionStatus, WorktreeEntry};
    use SessionLiveness::{AgentsExited, Alive, Indeterminate, Stale};
    use std::path::PathBuf;
    use std::process::Command as StdCommand;
    use tempfile::TempDir;

    fn session_with(name: &str, repo: &Path, branches: &[&str]) -> Session {
        Session {
            session_name: SessionName::from_recorded(name.to_string()),
            repo_path: repo.to_path_buf(),
            status: SessionStatus::Stopped,
            worktrees: branches
                .iter()
                .map(|b| WorktreeEntry {
                    branch: (*b).to_string(),
                    worktree_path: WorktreePath::new(repo.join(b.replace('/', "-"))),
                    ..crate::session::test_support::worktree_entry()
                })
                .collect(),
            ..crate::session::test_support::session()
        }
    }

    fn error_text(result: Result<ForgetOutcome, PawError>) -> String {
        match result {
            Err(PawError::SessionError(msg)) => msg,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    /// Every (agents recorded, liveness) pair: only a gone session with no
    /// agents is forgotten; a refusal names the step that must come first.
    #[test]
    fn decision_table() {
        let repo = Path::new("/repos/here");
        for (branches, liveness, expected) in [
            (vec![], Stale, ForgetDecision::Forget),
            (vec![], Alive, ForgetDecision::RefuseLive),
            (vec![], AgentsExited, ForgetDecision::RefuseLive),
            (vec![], Indeterminate, ForgetDecision::RefuseLive),
            (
                vec!["feat/a", "feat/b"],
                Stale,
                ForgetDecision::RefuseAgents(vec!["feat/a".into(), "feat/b".into()]),
            ),
            (vec!["feat/a"], Alive, ForgetDecision::RefuseLive),
        ] {
            let s = session_with("paw-x", repo, &branches);
            let decision = decide(&s, liveness);
            assert_eq!(decision, expected, "{branches:?} / {liveness:?}");
            match refusal(&s.session_name, &decision) {
                None => assert_eq!(decision, ForgetDecision::Forget),
                Some(PawError::SessionError(msg)) => {
                    if let ForgetDecision::RefuseAgents(recorded) = &decision {
                        for b in recorded {
                            assert!(msg.contains(&format!("git paw remove {b}")), "{msg}");
                        }
                    } else {
                        assert!(msg.contains("git paw stop"), "{msg}");
                    }
                }
                Some(other) => panic!("unexpected error {other:?}"),
            }
        }
    }

    fn git(dir: &Path, args: &[&str]) {
        let out = StdCommand::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .expect("git spawn");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn rev_parse(dir: &Path, rev: &str) -> String {
        let out = StdCommand::new("git")
            .current_dir(dir)
            .args(["rev-parse", rev])
            .output()
            .expect("git spawn");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    struct Sandbox {
        _dir: TempDir,
        repo: PathBuf,
        sessions_dir: PathBuf,
    }

    fn sandbox() -> Sandbox {
        let dir = TempDir::new().expect("tempdir");
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["config", "user.email", "test@test.com"]);
        git(&repo, &["config", "user.name", "Test"]);
        std::fs::write(repo.join("README.md"), "# test").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "initial"]);
        let sessions_dir = dir.path().join("sessions");
        Sandbox {
            _dir: dir,
            repo,
            sessions_dir,
        }
    }

    /// Saves `s` and its per-repo discovery file; returns both paths.
    fn persist(s: &Session, sessions_dir: &Path) -> (PathBuf, PathBuf) {
        session::save_session_in(s, sessions_dir).expect("save session");
        session::write_repo_session_file(
            &s.repo_path,
            &session::RepoSessionFile {
                session_name: s.session_name.to_string(),
                ..crate::session::test_support::repo_session_file()
            },
        )
        .expect("write discovery file");
        (
            sessions_dir.join(format!("{}.json", s.session_name)),
            session::repo_session_path(&s.repo_path, &s.session_name),
        )
    }

    /// A gone, empty session loses its session and discovery files; a branch
    /// and worktree an earlier `remove` kept are unchanged.
    #[test]
    fn forgets_a_gone_empty_session_and_keeps_branches_and_worktrees() {
        let sb = sandbox();
        let kept_wt = sb.repo.parent().unwrap().join("kept-wt");
        git(
            &sb.repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "feat/kept",
                kept_wt.to_str().unwrap(),
            ],
        );
        std::fs::write(kept_wt.join("work.txt"), "uncommitted").unwrap();
        let tip = rev_parse(&sb.repo, "feat/kept");

        let s = session_with("paw-x", &sb.repo, &[]);
        let (session_file, discovery_file) = persist(&s, &sb.sessions_dir);
        assert!(session_file.exists() && discovery_file.exists());

        let mut out = CaptureOutput::default();
        let outcome = forget_in(&sb.repo, &sb.sessions_dir, |_| Stale, &mut out).unwrap();

        assert_eq!(
            outcome,
            ForgetOutcome::Forgotten {
                session_name: "paw-x".into()
            }
        );
        assert!(!session_file.exists(), "session file should be gone");
        assert!(!discovery_file.exists(), "discovery file should be gone");
        assert!(
            out.lines.iter().any(|l| l.contains("paw-x")),
            "{:?}",
            out.lines
        );
        assert_eq!(rev_parse(&sb.repo, "feat/kept"), tip);
        assert_eq!(
            std::fs::read_to_string(kept_wt.join("work.txt")).unwrap(),
            "uncommitted"
        );
    }

    /// A refusal changes nothing on disk.
    #[test]
    fn refusals_leave_the_session_file() {
        for (branches, liveness, needle) in [
            (vec![], Alive, "git paw stop"),
            (vec![], Indeterminate, "git paw stop"),
            (vec!["feat/a", "feat/b"], Stale, "git paw remove feat/b"),
        ] {
            let sb = sandbox();
            let s = session_with("paw-x", &sb.repo, &branches);
            let (session_file, discovery_file) = persist(&s, &sb.sessions_dir);
            let before = std::fs::read_to_string(&session_file).unwrap();

            let mut out = CaptureOutput::default();
            let msg = error_text(forget_in(
                &sb.repo,
                &sb.sessions_dir,
                |_| liveness,
                &mut out,
            ));

            assert!(msg.contains(needle), "{msg}");
            assert_eq!(std::fs::read_to_string(&session_file).unwrap(), before);
            assert!(discovery_file.exists());
        }
    }

    /// No session here: exit cleanly, and another repository's session is
    /// left alone.
    #[test]
    fn no_session_here_leaves_other_repositories_alone() {
        let here = sandbox();
        let there = sandbox();
        let other = session_with("paw-there", &there.repo, &[]);
        // Both repositories share one sessions dir, as on a real machine.
        let (other_file, other_discovery) = persist(&other, &here.sessions_dir);

        let mut out = CaptureOutput::default();
        let outcome = forget_in(&here.repo, &here.sessions_dir, |_| Stale, &mut out).unwrap();

        assert_eq!(outcome, ForgetOutcome::NoSession);
        assert_eq!(out.lines, vec!["No session to forget for this repo."]);
        assert!(other_file.exists() && other_discovery.exists());
    }

    /// With sessions in two repositories, only the current one is dropped.
    #[test]
    fn forgets_only_the_current_repository() {
        let here = sandbox();
        let there = sandbox();
        let (mine, _) = persist(
            &session_with("paw-here", &here.repo, &[]),
            &here.sessions_dir,
        );
        let (theirs, _) = persist(
            &session_with("paw-there", &there.repo, &[]),
            &here.sessions_dir,
        );

        let mut out = CaptureOutput::default();
        forget_in(&here.repo, &here.sessions_dir, |_| Stale, &mut out).unwrap();

        assert!(!mine.exists());
        assert!(theirs.exists());
    }
}
