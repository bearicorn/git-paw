//! `git paw remove <branch>` — detach a single agent from a running
//! grid session (bare or supervised), tearing its worktree down through the
//! same `detach_worktree` purge uses.

use crate::agents;
use crate::error::PawError;
use crate::git;
use crate::output::{self, RemoveOutput};
use std::path::Path;

use crate::session::store::SessionStore;
use crate::session::{self, Session, WorktreeEntry};
use crate::surface::SessionLayout;
use crate::terminal::tmux::TmuxBackend;
use crate::terminal::{GridGeometry, TerminalBackend};
use crate::tmux;

use super::helpers::{agent_pane_offset, legacy_tiled_layout_unsupported};
use super::launch::write_repo_discovery_file;
use super::purge::BranchFate;
use super::purge::detach_worktree;
use super::{CommandContext, Output};

/// Options for [`remove`]: the `git paw remove` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoveOptions {
    /// The agent's branch.
    pub branch: String,
    /// `--keep-worktree`: detach the pane, leave the worktree on disk.
    pub keep_worktree: bool,
    /// `--force`: remove despite uncommitted changes.
    pub force: bool,
    /// `--json`: print the result as a JSON document instead of the
    /// confirmation lines.
    pub json: bool,
}

/// What [`remove`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoveOutcome {
    /// The session the agent left.
    pub session_name: String,
    /// The branch removed.
    pub branch: String,
    /// The fate of the branch when git-paw created it and the worktree was
    /// removed; `None` with `--keep-worktree` or for a pre-existing branch.
    pub branch_fate: Option<BranchFate>,
    /// The agent's worktree directory.
    pub worktree_path: std::path::PathBuf,
    /// Whether `--keep-worktree` left the worktree on disk.
    pub worktree_kept: bool,
}

/// `git paw remove <branch>` — detach a single agent from a running session
/// (capability `remove-branch`).
///
/// # Errors
///
/// Returns an error when the branch is the supervisor or not an agent, the
/// worktree has uncommitted changes (without `force` / `keep_worktree`), or a
/// tmux or session-state operation fails.
///
/// With `--json` the progress lines go to stderr, the "Keeping worktree on
/// disk" and confirmation lines are suppressed, and the result is printed as
/// a [`RemoveOutput`] document.
pub fn remove(
    ctx: &CommandContext,
    opts: RemoveOptions,
    out: &mut dyn Output,
) -> Result<RemoveOutcome, PawError> {
    if !opts.json {
        return detach_agent(ctx, opts, out);
    }
    let outcome = detach_agent(ctx, opts, &mut output::ProgressToStderr(out))?;
    let doc = RemoveOutput {
        schema_version: output::SCHEMA_VERSION,
        session: outcome.session_name.clone(),
        branch: outcome.branch.clone(),
        worktree_path: outcome
            .worktree_path
            .as_path()
            .to_string_lossy()
            .into_owned(),
        worktree_kept: outcome.worktree_kept,
    };
    output::print_json(out, &doc, true)?;
    Ok(outcome)
}

#[allow(clippy::too_many_lines)]
fn detach_agent(
    ctx: &CommandContext,
    opts: RemoveOptions,
    out: &mut dyn Output,
) -> Result<RemoveOutcome, PawError> {
    let RemoveOptions {
        branch,
        keep_worktree,
        force,
        json,
    } = opts;
    let branch = branch.as_str();
    let repo_root = ctx.repo_root().to_path_buf();

    refuse_root_identity(branch)?;

    // 5.4 Take the advisory lock BEFORE reading the session, and hold it for
    // the mutate-the-session section, so a session change made by another
    // process before this point is the one this remove builds on.
    let _lock = crate::lock::SessionLock::acquire(&repo_root)?;

    // 5.1 Resolve the active session and locate the target branch.
    let Some(existing) = session::find_session_for_repo(&repo_root)? else {
        return Err(PawError::SessionError(
            "no active session for this repository.".to_string(),
        ));
    };

    // As in `add`: every grid session is hot-attachable, and only a live
    // session built with the earlier tiled layout is refused — before the
    // pane is killed, the worktree detached or the session JSON rewritten.
    let session_layout = SessionLayout::of(&existing);
    if session_layout.is_legacy_tiled() {
        return Err(legacy_tiled_layout_unsupported(
            &existing.session_name,
            "remove",
        ));
    }

    let target = existing.worktrees[locate_agent(&existing, branch)?].clone();

    refuse_closing_the_last_pane(&TmuxBackend::new(), &existing, &target)?;

    // 5.3 Uncommitted-work safety check (D7) — unless --force or --keep-worktree.
    if !force && !keep_worktree {
        refuse_uncommitted_work(
            &target,
            git::uncommitted_files(target.worktree_path.as_path()),
        )?;
    }

    tmux::ensure_tmux_installed()?;
    close_agent_surface(&TmuxBackend::new(), &existing, &target, out)?;

    // Before the worktree is touched, so its teardown is never published as
    // the departed agent's edits and its last files raise no conflict.
    if existing.broker_port.is_some() {
        let broker_url = session::effective_broker_of(
            &ctx.config_or_default(out).broker,
            &repo_root,
            Some(&existing),
        )
        .url();
        if let Err(e) = crate::broker::client::BrokerClient::new(broker_url).unwatch(
            target.worktree_path.as_path(),
            existing.broker_authority.as_deref(),
        ) {
            out.warn(&format!(
                "warning: could not withdraw '{branch}' from the broker: {e}"
            ));
        }
    }

    // The agent's end in its session record: the branch tip before any
    // teardown can delete the branch.
    super::helpers::record_agent_detached(&repo_root, &existing, branch, out);

    // 5.7 Delegate to detach_worktree for removal, unless --keep-worktree. The
    // helper runs the consumer's `on_remove` hook before deleting the directory;
    // `--keep-worktree` skips both, since the worktree — and so whatever the
    // hook would tear down — is deliberately being left in place.
    let branch_fate = if keep_worktree {
        if !json {
            out.line(&format!(
                "Keeping worktree on disk: {}",
                target.worktree_path.display()
            ));
        }
        None
    } else {
        let worktree_runtime = ctx.config_or_default(out).worktree_runtime();
        let default_branch = git::default_branch(&repo_root).ok();
        detach_worktree(
            &repo_root,
            &target,
            &worktree_runtime,
            default_branch.as_deref(),
            out,
        )
    };

    drop_session_entry(&repo_root, &existing, branch, out)?;

    if !json {
        out.line(&format!(
            "Removed '{branch}' from session '{}'.",
            existing.session_name
        ));
    }
    Ok(RemoveOutcome {
        session_name: existing.session_name.into_string(),
        branch: branch.to_string(),
        branch_fate,
        worktree_path: target.worktree_path.into_path_buf(),
        worktree_kept: keep_worktree,
    })
}

/// Refuses `git paw remove supervisor` with a pointer to `git paw stop`.
/// `branch` is the CLI argument the user typed, not the role of a surface.
fn refuse_root_identity(branch: &str) -> Result<(), PawError> {
    if !crate::surface::is_root_identity(branch) {
        return Ok(());
    }
    Err(PawError::SessionError(
        "refusing to remove the orchestrator (the repository-root session). To end the whole \
         session, run `git paw stop` \
         (or `git paw purge` to also remove worktrees)."
            .to_string(),
    ))
}

/// The position of `branch` among `existing`'s agents, or an error that lists
/// the live agents.
fn locate_agent(existing: &Session, branch: &str) -> Result<usize, PawError> {
    if let Some(pos) = existing.worktrees.iter().position(|w| w.branch == branch) {
        return Ok(pos);
    }
    let live: Vec<&str> = existing
        .worktrees
        .iter()
        .map(|w| w.branch.as_str())
        .collect();
    Err(PawError::SessionError(format!(
        "branch '{branch}' is not an agent in session '{}'. Live agents: {}.",
        existing.session_name,
        if live.is_empty() {
            "(none)".to_string()
        } else {
            live.join(", ")
        }
    )))
}

/// Refuses to remove `target` while its worktree holds user work, given the
/// worktree's `status` (its uncommitted paths).
///
/// A status that cannot be read counts as dirty: refusing is the direction
/// that cannot lose work. git-paw's own managed files (the sidecar, a managed
/// `AGENTS.md` block, see [`agents::is_managed_path`]) are not user work, so a
/// just-started worktree whose only dirt is git-paw's injection is clean, and
/// the refusal lists only the user's files.
fn refuse_uncommitted_work(
    target: &WorktreeEntry,
    status: Result<Vec<String>, PawError>,
) -> Result<(), PawError> {
    let branch = &target.branch;
    let dirty = status.map_err(|e| {
        PawError::SessionError(format!(
            "could not check the worktree for '{branch}' for uncommitted changes: {}\n\n\
             Pass --force to remove it anyway (any changes will be lost), or \
             --keep-worktree to detach the pane and leave the worktree on disk.",
            e.to_string().trim_end()
        ))
    })?;
    let residual: Vec<String> = dirty
        .into_iter()
        .filter(|f| !agents::is_managed_path(target.worktree_path.as_path(), f))
        .collect();
    if residual.is_empty() {
        return Ok(());
    }
    let list = residual
        .iter()
        .map(|f| format!("  {f}"))
        .collect::<Vec<_>>()
        .join("\n");
    Err(PawError::SessionError(format!(
        "worktree for '{branch}' has uncommitted changes:\n{list}\n\n\
         Commit them first, or pass --force to remove anyway (the changes will be lost), \
         or --keep-worktree to detach the pane and leave the worktree on disk."
    )))
}

/// Refuses, before anything changes, to remove `target` when its pane is the
/// last one in `existing`'s live grid window. Closing it would close that
/// window: tmux ends a session left with no window, and a session kept by
/// its broker window alone has no grid for `git paw add` to split. A
/// dashboard pane keeps the grid open.
fn refuse_closing_the_last_pane(
    backend: &dyn TerminalBackend,
    existing: &Session,
    target: &WorktreeEntry,
) -> Result<(), PawError> {
    let session_name = &existing.session_name;
    if !backend.session_alive(session_name).unwrap_or(false) {
        return Ok(());
    }
    let panes = backend.list_surfaces(session_name)?.len();
    let target_pane = backend
        .surface_owned_by(session_name, target.worktree_path.as_path())?
        .is_some();
    if panes > usize::from(target_pane) {
        return Ok(());
    }
    Err(PawError::SessionError(format!(
        "refusing to remove '{}': it has the last pane of session '{session_name}', and \
         closing it would leave the session without its agent grid. To end the session, \
         run `git paw stop` (keeps worktrees) or `git paw purge` (also removes worktrees).",
        target.branch
    )))
}

/// Closes `target`'s terminal surface when `existing`'s terminal session is
/// running, and re-flows the remaining agents. A session with no running
/// terminal (stopped) has no surface to close: nothing happens.
pub(crate) fn close_agent_surface(
    backend: &dyn TerminalBackend,
    existing: &Session,
    target: &WorktreeEntry,
    out: &mut dyn Output,
) -> Result<(), PawError> {
    let offset = agent_pane_offset(existing);
    let session_alive = backend
        .session_alive(&existing.session_name)
        .unwrap_or(false);

    // 5.5 Kill the target tmux pane by RESOLVED pane id, not a JSON-position
    // index (design D2, G2a): map the removed branch's worktree to its live
    // pane via `pane_current_path` and kill that pane id, regardless of the
    // process running in it (a bare shell from a failed launch, a CLI, or
    // anything else). This never targets a different agent's pane even when a
    // stale orphan pane has shifted the grid (the v0.8.0 G2 failure), and is
    // an idempotent no-op when no pane maps (the pane is already gone).
    if session_alive
        && let Some(surface) =
            backend.surface_owned_by(&existing.session_name, target.worktree_path.as_path())?
    {
        backend.kill(&surface)?;
    }

    // 5.6 Recompute layout_for(N-1) and re-apply so the grid re-flows.
    let remaining = existing.worktrees.len().saturating_sub(1);
    if session_alive && remaining > 0 {
        let grid = GridGeometry {
            first_agent: offset,
            agent_count: remaining,
            has_top_row: SessionLayout::of(existing).has_top_row(),
            agents_per_row: existing.grid_settings().agents_per_row,
            ..Default::default()
        };
        backend.reflow_rows(&existing.session_name, &grid)?;
        // Rebalance the re-flowed agent rows to equal width on the live window
        // (design D4, G3): tmux renumbered the survivors after the kill, so the
        // contiguous rows are resized to even columns for the new count.
        if let Err(e) = backend.layout(&existing.session_name, &grid) {
            out.warn(&format!(
                "warning: could not rebalance agent-row widths: {e}"
            ));
        }
    }
    Ok(())
}

/// Drops `branch`'s entry from `existing`'s session file under the session
/// lock and rewrites the repository's discovery file.
pub(crate) fn drop_session_entry(
    repo_root: &Path,
    existing: &Session,
    branch: &str,
    out: &mut dyn Output,
) -> Result<(), PawError> {
    let offset = agent_pane_offset(existing);
    // 5.8 Drop the branch/pane entry from the session JSON. This also releases
    // the agent's runtime port block: the slot lives on the entry, and
    // `worktree_provision::allocate_slot` reads the live roster, so the next
    // `git paw add` reuses the freed slot instead of climbing past it. Nothing
    // else has to be cleaned up — do not start caching slots elsewhere, or the
    // free list silently stops working.
    //
    // Re-read under the session lock and drop the entry by branch, so a status
    // change another process recorded meanwhile (a pause, say) is kept. The
    // session lock is held only for this write and the discovery file, never
    // across the tmux calls above.
    SessionStore::open()?.update_then(
        &existing.session_name,
        |s| {
            s.worktrees.retain(|w| w.branch != branch);
            Ok(())
        },
        |saved| {
            write_repo_discovery_file(
                repo_root,
                &saved.session_name,
                &saved.worktrees,
                offset,
                out,
            );
        },
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::test_support::{session, worktree_entry};
    use crate::terminal::SessionLiveness;
    use crate::terminal::fake::{FakeBackend, Operation};
    use std::path::PathBuf;

    /// A live `paw-test` whose only agent is `feat/test`, with the panes
    /// `extra` names ahead of the agent's own.
    fn live_session(extra: &[&str]) -> (FakeBackend, Session, WorktreeEntry) {
        let target = worktree_entry();
        let backend = FakeBackend::new();
        backend.script_session("paw-test", true, SessionLiveness::Alive);
        for (position, owner) in extra.iter().enumerate() {
            backend.add_surface("paw-test", position, Some(&PathBuf::from(owner)));
        }
        backend.add_surface(
            "paw-test",
            extra.len(),
            Some(target.worktree_path.as_path()),
        );
        let existing = Session {
            worktrees: vec![target.clone()],
            ..session()
        };
        (backend, existing, target)
    }

    #[test]
    fn the_last_pane_of_a_live_session_is_refused_naming_stop_and_purge() {
        let (backend, existing, target) = live_session(&[]);
        let err = refuse_closing_the_last_pane(&backend, &existing, &target)
            .expect_err("removing the last pane must be refused");
        let message = err.to_string();
        assert!(message.contains("git paw stop"), "{message}");
        assert!(message.contains("git paw purge"), "{message}");
        assert!(backend.operations().iter().all(|op| !op.is_keystroke()));
    }

    #[test]
    fn a_dashboard_pane_keeps_the_session_open() {
        let (backend, existing, target) = live_session(&["/repo"]);
        assert!(refuse_closing_the_last_pane(&backend, &existing, &target).is_ok());
    }

    #[test]
    fn the_broker_window_does_not_keep_the_grid_open() {
        let (backend, mut existing, target) = live_session(&[]);
        existing.broker_port = Some(9300);
        backend.script_service("paw-test", crate::commands::helpers::BROKER_SERVICE, true);
        assert!(refuse_closing_the_last_pane(&backend, &existing, &target).is_err());
    }

    #[test]
    fn removing_the_root_identity_is_refused_with_a_stop_hint() {
        for name in ["orchestrator", "supervisor"] {
            let err = refuse_root_identity(name).expect_err("the root identity is refused");
            assert!(err.to_string().contains("git paw stop"), "{name}: {err}");
        }
        assert!(refuse_root_identity("feat/test").is_ok());
    }

    #[test]
    fn an_unknown_branch_is_refused_listing_the_live_agents() {
        let existing = Session {
            worktrees: vec![worktree_entry()],
            ..session()
        };
        assert_eq!(locate_agent(&existing, "feat/test").ok(), Some(0));

        let message = locate_agent(&existing, "ghost")
            .expect_err("a branch that is not an agent is refused")
            .to_string();
        assert!(message.contains("'ghost' is not an agent"), "{message}");
        assert!(message.contains("Live agents: feat/test."), "{message}");

        let empty = locate_agent(&session(), "ghost").expect_err("no agents");
        assert!(
            empty.to_string().contains("Live agents: (none)."),
            "{empty}"
        );
    }

    #[test]
    fn uncommitted_work_is_refused_by_what_the_status_reports() {
        let target = worktree_entry();
        let files = |names: &[&str]| Ok(names.iter().map(ToString::to_string).collect());

        assert!(refuse_uncommitted_work(&target, files(&[])).is_ok());
        assert!(
            refuse_uncommitted_work(
                &target,
                files(&[".git-paw/AGENTS.local.md", ".git-paw/tmp/x"])
            )
            .is_ok(),
            "git-paw's own files are not user work"
        );

        let edit =
            refuse_uncommitted_work(&target, files(&["src/foo.rs", ".git-paw/AGENTS.local.md"]))
                .expect_err("a genuine edit is refused")
                .to_string();
        assert!(edit.contains("  src/foo.rs"), "{edit}");
        assert!(!edit.contains("AGENTS.local.md"), "{edit}");
        assert!(edit.contains("--keep-worktree"), "{edit}");

        let unreadable = refuse_uncommitted_work(
            &target,
            Err(PawError::BranchError("not a gitfile".to_string())),
        )
        .expect_err("an unreadable status counts as dirty")
        .to_string();
        assert!(
            unreadable.contains("could not check the worktree for 'feat/test'"),
            "{unreadable}"
        );
        assert!(unreadable.contains("--force"), "{unreadable}");
    }

    #[test]
    fn closing_an_agent_kills_its_surface_and_reflows_the_rest() {
        let (backend, mut existing, target) = live_session(&[]);
        let peer = WorktreeEntry {
            branch: "feat/peer".to_string(),
            worktree_path: crate::domain::WorktreePath::new(PathBuf::from("/repo-feat-peer")),
            ..worktree_entry()
        };
        backend.add_surface("paw-test", 1, Some(peer.worktree_path.as_path()));
        existing.worktrees.push(peer);
        let surface = backend
            .surface_owned_by(&existing.session_name, target.worktree_path.as_path())
            .unwrap()
            .expect("the target has a surface");

        close_agent_surface(
            &backend,
            &existing,
            &target,
            &mut crate::commands::CaptureOutput::default(),
        )
        .expect("close");

        let ops = backend.operations();
        assert!(ops.contains(&Operation::Kill(surface)), "{ops:?}");
        let reflowed = ops.iter().find_map(|op| match op {
            Operation::ReflowRows { grid, .. } => Some(grid.agent_count),
            _ => None,
        });
        assert_eq!(reflowed, Some(1), "{ops:?}");
        assert!(ops.iter().all(|op| !op.is_keystroke()), "{ops:?}");
    }

    #[test]
    fn closing_an_agent_of_a_stopped_session_touches_no_surface() {
        let (backend, existing, target) = live_session(&[]);
        backend.script_session("paw-test", false, SessionLiveness::Stale);
        close_agent_surface(
            &backend,
            &existing,
            &target,
            &mut crate::commands::CaptureOutput::default(),
        )
        .expect("close");
        assert!(
            backend
                .operations()
                .iter()
                .all(|op| !matches!(op, Operation::Kill(_) | Operation::ReflowRows { .. })),
            "{:?}",
            backend.operations()
        );
    }

    #[test]
    fn a_stopped_session_has_no_pane_to_close() {
        let (backend, existing, target) = live_session(&[]);
        backend.script_session("paw-test", false, SessionLiveness::Stale);
        assert!(refuse_closing_the_last_pane(&backend, &existing, &target).is_ok());
    }
}
