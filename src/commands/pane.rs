//! `git paw __pane` — resolve an agent id to the pane its worktree owns, or a
//! pane index to the agent that owns it.
//!
//! The backend of `sweep.sh`'s target resolution for `approve`, `capture` and
//! `tell`. It uses the same owner rule as `__send` (the live surface whose
//! working directory lies in the agent's worktree), so the shell keeps no copy
//! of the rule and never targets a stale roster `pane_index`.

use std::path::Path;

use crate::command_runner::CommandRunner;
use crate::commands::output::Output;
use crate::commands::send::{EXIT_REFUSED, RosterAgent, agent_at, load_session, surface_of};
use crate::domain::SessionName;
use crate::error::PawError;
use crate::terminal::TerminalBackend;

/// What to resolve.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaneQuery {
    /// An agent id, resolved to its pane.
    Agent(String),
    /// A pane index, resolved to the agent that owns it.
    Pane(usize),
}

/// The result of one `__pane` lookup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaneResult {
    /// The agent and the pane its worktree owns.
    Resolved {
        /// The agent's broker id.
        agent_id: String,
        /// The live pane's index.
        pane_index: usize,
        /// The CLI the session records for the agent (may be empty).
        cli: String,
    },
    /// Nothing resolved, for the stated reason.
    Refused(String),
}

impl PaneResult {
    /// The one line printed for this result: `<agent_id> <pane_index>
    /// <cli>` or `refused: <reason>`.
    #[must_use]
    pub fn line(&self) -> String {
        match self {
            PaneResult::Resolved {
                agent_id,
                pane_index,
                cli,
            } => format!("{agent_id} {pane_index} {cli}")
                .trim_end()
                .to_string(),
            PaneResult::Refused(reason) => format!("refused: {reason}"),
        }
    }

    /// `0` when resolved, `3` when refused.
    #[must_use]
    pub fn exit_code(&self) -> i32 {
        match self {
            PaneResult::Resolved { .. } => 0,
            PaneResult::Refused(_) => EXIT_REFUSED,
        }
    }
}

/// Resolves `query` against the live surfaces of `session`.
pub fn resolve<B: TerminalBackend>(
    backend: &B,
    session: &SessionName,
    roster: &[RosterAgent],
    query: &PaneQuery,
) -> PaneResult {
    match query {
        PaneQuery::Agent(agent_id) => {
            // A branch spelling (`feat/x`) names the agent its slug (`feat-x`) does.
            let slug = crate::domain::BranchName::new(agent_id)
                .agent_id()
                .into_string();
            let Some(agent) = roster
                .iter()
                .find(|a| &a.agent_id == agent_id || a.agent_id == slug)
            else {
                return PaneResult::Refused(format!(
                    "`{agent_id}` is not a coding agent in session {session}"
                ));
            };
            match surface_of(backend, session, agent) {
                Some(pane_index) => PaneResult::Resolved {
                    agent_id: agent.agent_id.clone(),
                    pane_index,
                    cli: agent.cli.clone(),
                },
                None => PaneResult::Refused(format!("no live surface for agent `{agent_id}`")),
            }
        }
        PaneQuery::Pane(pane_index) => match agent_at(backend, session, roster, *pane_index) {
            Some(agent) => PaneResult::Resolved {
                agent_id: agent.agent_id.clone(),
                pane_index: *pane_index,
                cli: agent.cli.clone(),
            },
            None => PaneResult::Refused(format!(
                "pane {pane_index} belongs to no coding agent in session {session}"
            )),
        },
    }
}

/// Runs `git paw __pane` from `cwd`: resolves the session and roster as
/// `__send` does, then [`resolve`]s.
///
/// # Errors
/// Returns an error when `cwd` is not in a repository, or the config or
/// session file cannot be read.
pub fn run<B: TerminalBackend>(
    runner: &dyn CommandRunner,
    cwd: &Path,
    backend: &B,
    query: &PaneQuery,
) -> Result<PaneResult, PawError> {
    let context = match load_session(runner, cwd, "sweep.sh")? {
        Ok(context) => context,
        Err(reason) => return Ok(PaneResult::Refused(reason)),
    };
    Ok(resolve(backend, &context.session, &context.roster, query))
}

/// `git paw __pane`: resolves `query` from `cwd` through tmux, writes the one
/// line to `out`, and returns the exit status (`0` or `3`).
///
/// # Errors
/// Returns an error when [`run`] fails.
pub fn pane(cwd: &Path, query: &PaneQuery, out: &mut dyn Output) -> Result<i32, PawError> {
    let result = run(
        &crate::command_runner::RealCommandRunner,
        cwd,
        &crate::terminal::tmux::TmuxBackend::new(),
        query,
    )?;
    out.line(&result.line());
    Ok(result.exit_code())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::fake::FakeBackend;
    use std::path::PathBuf;

    const SESSION: &str = "paw-x";

    fn session() -> SessionName {
        SessionName::from_recorded(SESSION.to_string())
    }

    struct Fixture {
        _dir: tempfile::TempDir,
        roster: Vec<RosterAgent>,
        backend: FakeBackend,
    }

    fn agent(id: &str, worktree: PathBuf) -> RosterAgent {
        RosterAgent {
            agent_id: id.to_string(),
            worktree,
            cli: "claude".to_string(),
        }
    }

    /// Pane 0 is the dashboard; each `(position, agent)` pair is a surface
    /// started in that agent's worktree.
    fn fixture(ids: &[&str], surfaces: &[(usize, &str)]) -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let roster: Vec<RosterAgent> = ids
            .iter()
            .map(|id| {
                let wt = dir.path().join(format!("wt-{id}"));
                std::fs::create_dir_all(&wt).unwrap();
                agent(id, wt)
            })
            .collect();
        let backend = FakeBackend::new();
        backend.add_surface(SESSION, 0, None);
        for (position, id) in surfaces {
            let wt = &roster.iter().find(|a| a.agent_id == *id).unwrap().worktree;
            backend.add_surface(SESSION, *position, Some(wt));
        }
        Fixture {
            _dir: dir,
            roster,
            backend,
        }
    }

    fn resolved(agent_id: &str, pane_index: usize) -> PaneResult {
        PaneResult::Resolved {
            agent_id: agent_id.to_string(),
            pane_index,
            cli: "claude".to_string(),
        }
    }

    /// Spec scenario "An id resolves after panes were renumbered": the
    /// roster once recorded `feat-x` at pane 3, but after a remove/add its
    /// worktree owns pane 2, and that is what resolves.
    #[test]
    fn an_id_resolves_to_its_live_pane_after_renumbering() {
        let fx = fixture(&["feat-a", "feat-x"], &[(1, "feat-a"), (2, "feat-x")]);
        let by_id = resolve(
            &fx.backend,
            &session(),
            &fx.roster,
            &PaneQuery::Agent("feat-x".to_string()),
        );
        assert_eq!(by_id, resolved("feat-x", 2));
        assert_eq!(by_id.line(), "feat-x 2 claude");
        assert_eq!(by_id.exit_code(), 0);
        let by_pane = resolve(&fx.backend, &session(), &fx.roster, &PaneQuery::Pane(2));
        assert_eq!(by_pane, resolved("feat-x", 2));
    }

    /// Spec scenario "A pane owned by no agent does not resolve".
    #[test]
    fn the_dashboard_pane_resolves_to_no_agent() {
        let fx = fixture(&["feat-x"], &[(2, "feat-x")]);
        for pane in [0, 7] {
            let result = resolve(&fx.backend, &session(), &fx.roster, &PaneQuery::Pane(pane));
            assert_eq!(result.exit_code(), 3, "pane {pane}");
            assert!(
                result.line().starts_with("refused:")
                    && result.line().contains("belongs to no coding agent"),
                "{}",
                result.line()
            );
        }
    }

    /// A branch spelling resolves to the agent whose id is its slug.
    #[test]
    fn a_branch_spelling_resolves_to_its_slugged_agent() {
        let fx = fixture(&["feat-x"], &[(2, "feat-x")]);
        let result = resolve(
            &fx.backend,
            &session(),
            &fx.roster,
            &PaneQuery::Agent("feat/x".to_string()),
        );
        assert_eq!(result, resolved("feat-x", 2));
    }

    #[test]
    fn an_unknown_id_or_an_agent_with_no_surface_is_refused() {
        let fx = fixture(&["feat-x", "feat-gone"], &[(2, "feat-x")]);
        for id in ["feat-zzz", "feat-gone"] {
            let result = resolve(
                &fx.backend,
                &session(),
                &fx.roster,
                &PaneQuery::Agent(id.to_string()),
            );
            assert_eq!(result.exit_code(), 3, "{id}");
            assert!(result.line().starts_with("refused: "), "{}", result.line());
        }
    }
}
