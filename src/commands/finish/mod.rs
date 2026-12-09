//! `git paw finish <branch>…` — integrate one or more branches into a target
//! branch in order, tearing each agent down (capability `git-branch-finish`).
//!
//! The use case observes facts through git, decides with the pure
//! [`plan`] core, applies the plan, and tears down through the same
//! per-worktree steps `git paw remove` uses. Several branches form a queue:
//! each goes through the same pipeline against the target as the branches
//! before it advanced it, and with `--rebase` a provably disjoint branch is
//! rebased, re-tested and integrated (see [`try_rebase`]).

pub mod plan;
mod rebase;
#[cfg(test)]
mod run_tests;

use std::path::{Path, PathBuf};

use crate::agents;
use crate::broker::client::BrokerClient;
use crate::broker::messages::{AdvancedMainPayload, BrokerMessage, FeedbackPayload};
use crate::command_runner::RealCommandRunner;
use crate::config::FinishStrategy;
use crate::error::PawError;
use crate::git::{self, MergeTree, WorktreeMerge};
use crate::output::{self, FinishBranchReport, FinishDirectiveReport, FinishReport};
use crate::session::{self, Session, WorktreeEntry};
use crate::surface::SessionLayout;
use crate::terminal::TerminalBackend;

use super::helpers::legacy_tiled_layout_unsupported;
use super::purge::{BranchFate, detach_worktree};
use super::remove::{close_agent_surface, drop_session_entry};
use super::{CommandContext, Output};

pub use plan::BranchOutcome;
use plan::{
    BranchCheckout, IntegrationFacts, IntegrationPlan, PreconditionFacts, Refusal,
    check_preconditions, decide_integration, queue_exit_status, queue_line, refusal_message,
};
pub use rebase::guard_interrupts;

const RUNNER: RealCommandRunner = RealCommandRunner;

/// Finds the git-paw session recorded for a repository root.
type FindSession = dyn Fn(&Path) -> Result<Option<Session>, PawError>;

/// Options for [`finish`]: the `git paw finish` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)] // one per flag
pub struct FinishOptions {
    /// The branches to integrate, in order.
    pub branches: Vec<String>,
    /// `--verified`: queue every verified agent of the live session instead.
    pub verified: bool,
    /// `--rebase`: rebase provably disjoint branches the target cannot
    /// fast-forward to.
    pub rebase: bool,
    /// `--into`: the target branch; the default branch when `None`.
    pub into: Option<String>,
    /// `--merge-commit` / `--ff-only`: overrides `[finish] strategy`.
    pub strategy: Option<FinishStrategy>,
    /// `--json`: print a [`FinishReport`] instead of the human lines.
    pub json: bool,
}

impl FinishOptions {
    /// Whether this run is a queue (several branches or `--verified`) rather
    /// than a single-branch finish.
    fn is_queue(&self) -> bool {
        self.verified || self.branches.len() > 1
    }
}

/// What happened to one branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchResult {
    /// The branch.
    pub branch: String,
    /// What happened to it.
    pub outcome: BranchOutcome,
    /// Why it was refused (skipped), for [`BranchOutcome::Refused`].
    pub reason: Option<String>,
    /// The target's tip after the branch was processed.
    pub target_tip: String,
    /// Whether the branch's worktree was removed.
    pub worktree_removed: bool,
    /// Whether the branch was deleted.
    pub branch_deleted: bool,
    /// A worktree holding the branch that finish left in place because it is
    /// not recorded in the session.
    pub worktree_left: Option<PathBuf>,
}

/// A rebase directive for a skipped live agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Directive {
    /// The skipped branch.
    pub branch: String,
    /// The directive text.
    pub message: String,
    /// Whether it was published to the broker (printed otherwise).
    pub published: bool,
}

/// What [`finish`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinishOutcome {
    /// The integration target.
    pub target: String,
    /// Whether finish created the target.
    pub target_created: bool,
    /// The merge policy in effect.
    pub strategy: FinishStrategy,
    /// Whether an `agent.advanced-main` was published.
    pub broker_notified: bool,
    /// One entry per processed branch, in processing order.
    pub branches: Vec<BranchResult>,
    /// The rebase directives sent (or printed) after the pass.
    pub directives: Vec<Directive>,
    /// The error that stopped the queue, if one did.
    pub error: Option<String>,
}

impl FinishOutcome {
    fn report(&self) -> FinishReport {
        FinishReport {
            schema_version: output::SCHEMA_VERSION,
            target: self.target.clone(),
            target_created: self.target_created,
            strategy: self.strategy.as_str().to_string(),
            broker_notified: self.broker_notified,
            branches: self
                .branches
                .iter()
                .map(|b| FinishBranchReport {
                    branch: b.branch.clone(),
                    outcome: b.outcome.as_str().to_string(),
                    reason: b.reason.clone(),
                    target_tip: b.target_tip.clone(),
                    worktree_removed: b.worktree_removed,
                    branch_deleted: b.branch_deleted,
                })
                .collect(),
            directives: self
                .directives
                .iter()
                .map(|d| FinishDirectiveReport {
                    branch: d.branch.clone(),
                    message: d.message.clone(),
                })
                .collect(),
            error: self.error.clone(),
        }
    }
}

/// `git paw finish <branch>…` against the session's tmux surfaces.
///
/// # Errors
/// As [`finish_with`].
pub fn finish(
    ctx: &CommandContext,
    opts: FinishOptions,
    out: &mut dyn Output,
) -> Result<FinishOutcome, PawError> {
    finish_with(ctx, opts, &crate::terminal::tmux::TmuxBackend::new(), out)
}

/// `git paw finish <branch>…`, reading live agents' surfaces through
/// `backend`.
///
/// A queue prints one line per processed branch. With `--json` the human
/// lines go to stderr and a [`FinishReport`] is printed — also when a branch
/// is refused, and when the queue stops on an error after processing a
/// branch.
///
/// # Errors
///
/// [`PawError::IntegrationRefused`] (exit 3) when a branch was refused or
/// skipped and no error occurred; the error that stopped the queue
/// otherwise. An error before any branch was processed prints nothing on
/// stdout.
pub fn finish_with<B: TerminalBackend>(
    ctx: &CommandContext,
    opts: FinishOptions,
    backend: &B,
    out: &mut dyn Output,
) -> Result<FinishOutcome, PawError> {
    finish_for(ctx, opts, backend, &session::find_session_for_repo, out)
}

/// [`finish_with`], with the repository's session found by `find_session`.
fn finish_for<B: TerminalBackend>(
    ctx: &CommandContext,
    opts: FinishOptions,
    backend: &B,
    find_session: &FindSession,
    out: &mut dyn Output,
) -> Result<FinishOutcome, PawError> {
    let json = opts.json;
    let queue = opts.is_queue();
    let (outcome, error) = if json {
        run(
            ctx,
            opts,
            backend,
            find_session,
            &mut output::ProgressToStderr(out),
        )?
    } else {
        run(ctx, opts, backend, find_session, out)?
    };
    if let Some(e) = error {
        if !outcome.branches.is_empty() {
            report(&outcome, queue, json, out)?;
        }
        return Err(e);
    }
    report(&outcome, queue, json, out)?;
    let outcomes: Vec<BranchOutcome> = outcome.branches.iter().map(|b| b.outcome).collect();
    if queue_exit_status(&outcomes, false) == 3 {
        let message = if queue {
            let skipped = outcomes
                .iter()
                .filter(|o| **o == BranchOutcome::Refused)
                .count();
            format!(
                "{skipped} of {} branches skipped; see the report above",
                outcomes.len()
            )
        } else {
            outcome.branches[0].reason.clone().unwrap_or_default()
        };
        return Err(PawError::IntegrationRefused(message));
    }
    Ok(outcome)
}

/// Prints the queue lines (human) or the document (`--json`).
fn report(
    outcome: &FinishOutcome,
    queue: bool,
    json: bool,
    out: &mut dyn Output,
) -> Result<(), PawError> {
    if json {
        return output::print_json(out, &outcome.report(), true);
    }
    if queue {
        for b in &outcome.branches {
            out.line(&queue_line(&b.branch, b.outcome, b.reason.as_deref()));
        }
    }
    Ok(())
}

/// Where `<branch>` is checked out, and whether git-paw manages it.
struct Checkout {
    facts: BranchCheckout,
    entry: Option<WorktreeEntry>,
}

/// What every branch of a run shares.
struct Env<'a, B: TerminalBackend> {
    ctx: &'a CommandContext,
    backend: &'a B,
    repo_root: PathBuf,
    existing: Option<Session>,
    target: String,
    into: Option<(String, bool)>,
    main_worktree: PathBuf,
    default_branch: Option<String>,
    strategy: FinishStrategy,
    rebase: bool,
    queue: bool,
    test_command: Option<String>,
}

impl<B: TerminalBackend> Env<'_, B> {
    /// The report entry for a branch the queue changed and could not put
    /// back before it stopped.
    fn unrestored(&self, branch: &str, reason: String) -> BranchResult {
        BranchResult {
            branch: branch.to_string(),
            outcome: BranchOutcome::Refused,
            reason: Some(reason),
            target_tip: git::branch_tip(&self.repo_root, &self.target).unwrap_or_default(),
            worktree_removed: false,
            branch_deleted: false,
            worktree_left: None,
        }
    }
}

/// Runs the queue. The outer error is one raised before any branch was
/// processed; an error while processing a branch stops the queue and comes
/// back beside the outcome of the branches before it.
fn run<B: TerminalBackend>(
    ctx: &CommandContext,
    opts: FinishOptions,
    backend: &B,
    find_session: &FindSession,
    out: &mut dyn Output,
) -> Result<(FinishOutcome, Option<PawError>), PawError> {
    let queue = opts.is_queue();
    let FinishOptions {
        branches,
        verified,
        rebase,
        into: into_flag,
        strategy: strategy_flag,
        ..
    } = opts;
    let repo_root = ctx.repo_root().to_path_buf();
    let first = branches.first().cloned().unwrap_or_default();

    // Fail closed: without the main working tree, finish cannot tell whether
    // it runs inside an agent worktree.
    let main_worktree = git::main_worktree_root(&repo_root).ok_or_else(|| {
        PawError::BranchError(format!(
            "cannot determine the main working tree of {}; `git paw finish` runs only from it.",
            repo_root.display()
        ))
    })?;
    let in_linked_worktree = canonical(&main_worktree) != canonical(&repo_root);
    // A linked worktree's session lookup would find nothing; refuse before
    // observing anything else.
    if in_linked_worktree {
        check_preconditions(&PreconditionFacts {
            branch: first,
            main_worktree: main_worktree.clone(),
            in_linked_worktree,
            branch_exists: true,
            into: None,
            checkout: None,
        })?;
    }

    let existing = find_session(&repo_root)?;
    let branches = if verified {
        verified_branches(existing.as_ref())?
    } else {
        branches
    };
    let into = match &into_flag {
        Some(name) => Some((
            name.clone(),
            git::check_ref_format_branch_with(&RUNNER, &repo_root, name)?,
        )),
        None => None,
    };
    let default_branch = git::default_branch(&repo_root).ok();
    let config = ctx.config_or_default(out);
    let env = Env {
        ctx,
        backend,
        target: match &into_flag {
            Some(t) => t.clone(),
            None => default_branch.clone().ok_or_else(|| {
                PawError::BranchError(
                    "cannot resolve the default branch; pass --into <target>.".to_string(),
                )
            })?,
        },
        strategy: strategy_flag.unwrap_or_else(|| config.finish_strategy()),
        test_command: config
            .supervisor
            .as_ref()
            .and_then(|s| s.test_command.clone())
            .filter(|c| !c.trim().is_empty()),
        repo_root,
        existing,
        into,
        main_worktree,
        default_branch,
        rebase,
        queue,
    };

    let mut outcome = FinishOutcome {
        target: env.target.clone(),
        target_created: false,
        strategy: env.strategy,
        broker_notified: false,
        branches: Vec::new(),
        directives: Vec::new(),
        error: None,
    };
    if verified && branches.is_empty() {
        out.line("No verified agents to finish.");
    }
    let mut error = None;
    for branch in &branches {
        match finish_branch(&env, branch, &mut outcome, out) {
            Ok(result) => outcome.branches.push(result),
            Err(Stopped { error: e, partial }) => {
                if let Some(reason) = partial {
                    outcome.branches.push(env.unrestored(branch, reason));
                }
                outcome.error = Some(e.to_string());
                error = Some(e);
                break;
            }
        }
    }
    if env.queue {
        outcome.directives = send_directives(&env, &outcome, out);
    }
    Ok((outcome, error))
}

/// The live session's agents whose broker status is verified, in session
/// order.
fn verified_branches(existing: Option<&Session>) -> Result<Vec<String>, PawError> {
    let Some(existing) = existing else {
        return Err(PawError::SessionError(
            "--verified needs a git-paw session for this repository.".to_string(),
        ));
    };
    let url = crate::mcp::broker_url_from_session(existing).ok_or_else(|| {
        PawError::SessionError(
            "--verified needs a reachable broker; the session records none. Name the \
             branches instead."
                .to_string(),
        )
    })?;
    let status = BrokerClient::new(url).status().map_err(|e| {
        PawError::SessionError(format!(
            "--verified needs a reachable broker: {e}. Name the branches instead."
        ))
    })?;
    Ok(existing
        .worktrees
        .iter()
        .filter(|w| {
            let id = crate::domain::BranchName::new(&w.branch).agent_id();
            status.agents.iter().any(|a| {
                a.agent_id == id.as_str()
                    && crate::supervisor::drive::WorkerPhase::from_status(&a.status)
                        == crate::supervisor::drive::WorkerPhase::Verified
            })
        })
        .map(|w| w.branch.clone())
        .collect())
}

/// An error that stopped the queue at a branch. `partial` is the skip reason
/// to record for that branch when it was changed and could not be put back,
/// so the report still shows it.
struct Stopped {
    error: PawError,
    partial: Option<String>,
}

impl From<PawError> for Stopped {
    fn from(error: PawError) -> Self {
        Self {
            error,
            partial: None,
        }
    }
}

/// One branch through the `finish-command` pipeline, plus the queue's
/// mechanical rebase when `--rebase` is set.
fn finish_branch<B: TerminalBackend>(
    env: &Env<'_, B>,
    branch: &str,
    run: &mut FinishOutcome,
    out: &mut dyn Output,
) -> Result<BranchResult, Stopped> {
    let repo_root = env.repo_root.as_path();
    let target = env.target.as_str();
    let checkout = observe_checkout(repo_root, env.existing.as_ref(), branch)?;
    let mut result = BranchResult {
        branch: branch.to_string(),
        outcome: BranchOutcome::Refused,
        reason: None,
        target_tip: git::branch_tip(repo_root, target).unwrap_or_default(),
        worktree_removed: false,
        branch_deleted: false,
        worktree_left: None,
    };
    // In a queue, uncommitted work skips its branch untouched instead of
    // stopping every branch behind it.
    if env.queue
        && let Some(c) = &checkout
        && !c.facts.dirty.is_empty()
        && c.facts.head.as_deref() == Some(branch)
    {
        let reason = format!(
            "its worktree has uncommitted changes ({}); skipped untouched",
            c.facts.dirty.join(", ")
        );
        out.line(&format!("Skipped '{branch}': {reason}."));
        result.reason = Some(reason);
        return Ok(result);
    }
    check_preconditions(&PreconditionFacts {
        branch: branch.to_string(),
        main_worktree: env.main_worktree.clone(),
        in_linked_worktree: false,
        branch_exists: git::branch_tip(repo_root, branch).is_ok(),
        into: env.into.clone(),
        checkout: checkout.as_ref().map(|c| c.facts.clone()),
    })?;

    if let Some(existing) = &env.existing
        && checkout.as_ref().is_some_and(|c| c.entry.is_some())
        && SessionLayout::of(existing).is_legacy_tiled()
    {
        return Err(legacy_tiled_layout_unsupported(&existing.session_name, "finish").into());
    }
    // A dirty target checkout stops a queue before this branch is touched.
    if env.queue {
        target_checkout(repo_root, target)?;
    }

    let facts = observe_integration(repo_root, branch, target, env.strategy)?;
    let plan = decide_integration(&facts, env.strategy);
    result.outcome = BranchOutcome::Integrated;

    let rebasing = env.rebase
        && matches!(
            plan,
            IntegrationPlan::Refuse(Refusal::NotFastForward { .. })
        );
    if rebasing {
        let rebased = rebase::rebase_and_integrate(env, branch, checkout.as_ref(), out)?;
        if let rebase::Rebased::Skipped(reason) = rebased {
            out.line(&format!("Skipped '{branch}': {reason}."));
            result.outcome = BranchOutcome::Refused;
            result.reason = Some(reason);
            return Ok(result);
        }
        result.outcome = BranchOutcome::IntegratedAfterRebase;
    } else {
        match integrate(repo_root, &plan, branch, target, out)? {
            Integration::Refused(reason) => {
                result.outcome = BranchOutcome::Refused;
                result.reason = Some(reason);
                return Ok(result);
            }
            Integration::AlreadyIntegrated => result.outcome = BranchOutcome::AlreadyIntegrated,
            Integration::Created => run.target_created = true,
            Integration::Moved => {}
        }
    }
    result.target_tip = git::branch_tip(repo_root, target)?;

    let moved = rebasing || !matches!(plan, IntegrationPlan::AlreadyIntegrated);
    if moved && env.default_branch.as_deref() == Some(target) {
        run.broker_notified |= announce(env.existing.as_ref(), branch, target, &result, out);
    }

    teardown(
        env.ctx,
        env.backend,
        env.existing.as_ref(),
        checkout,
        target,
        &mut result,
        out,
    )?;
    Ok(result)
}

/// Sends one `agent.feedback` rebase directive to each skipped branch's live
/// agent, after the whole pass so every directive names the final target
/// tip. Without a broker the directives are printed instead.
fn send_directives<B: TerminalBackend>(
    env: &Env<'_, B>,
    outcome: &FinishOutcome,
    out: &mut dyn Output,
) -> Vec<Directive> {
    let skipped: Vec<&BranchResult> = outcome
        .branches
        .iter()
        .filter(|b| b.outcome == BranchOutcome::Refused)
        .collect();
    if skipped.is_empty() {
        return Vec::new();
    }
    let tip = git::branch_tip(&env.repo_root, &env.target).unwrap_or_default();
    let existing = env.existing.as_ref();
    let url = existing.and_then(crate::mcp::broker_url_from_session);
    let authority = existing.and_then(|s| s.broker_authority.as_deref());
    let mut directives = Vec::new();
    for b in skipped {
        // A branch left rebased is the operator's to sort out first.
        if b.reason
            .as_deref()
            .is_some_and(|r| r.starts_with(rebase::UNRESTORED))
        {
            continue;
        }
        let entry = existing.and_then(|s| s.worktrees.iter().find(|w| w.branch == b.branch));
        if matches!(
            rebase::surface_state(env, entry, out),
            rebase::SurfaceState::NotLive
        ) {
            continue;
        }
        let message = format!(
            "rebase {} onto {} @ {}: {}",
            b.branch,
            env.target,
            short(&tip),
            b.reason.as_deref().unwrap_or("refused by the merge policy")
        );
        let agent_id = crate::domain::BranchName::new(&b.branch)
            .agent_id()
            .into_string();
        let published = url.as_ref().is_some_and(|url| {
            let msg = BrokerMessage::Feedback {
                agent_id,
                payload: FeedbackPayload {
                    from: crate::surface::ROOT_AGENT_ID.to_string(),
                    errors: vec![message.clone()],
                },
            };
            match BrokerClient::new(url.clone()).publish_with_authority(&msg, authority) {
                Ok(()) => true,
                Err(e) => {
                    out.warn(&format!(
                        "warning: could not send the rebase directive for '{}': {e}",
                        b.branch
                    ));
                    false
                }
            }
        });
        if !published {
            out.line(&format!("Rebase directive for '{}': {message}", b.branch));
        }
        directives.push(Directive {
            branch: b.branch.clone(),
            message,
            published,
        });
    }
    directives
}

/// What applying an [`IntegrationPlan`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Integration {
    /// Refused under the merge policy, with the reason; nothing changed.
    Refused(String),
    /// The branch was already contained in the target.
    AlreadyIntegrated,
    /// The target was created at the branch tip.
    Created,
    /// The target moved (fast-forward or merge commit).
    Moved,
}

/// Applies `plan`. A refusal — decided up front, or a merge found to
/// conflict while applying it — is an [`Integration::Refused`] result, not an
/// error, so `--json` still prints its document.
fn integrate(
    repo_root: &Path,
    plan: &IntegrationPlan,
    branch: &str,
    target: &str,
    out: &mut dyn Output,
) -> Result<Integration, PawError> {
    let message = format!("Merge branch '{branch}' into {target}");
    match plan {
        IntegrationPlan::Refuse(refusal) => Ok(Integration::Refused(refusal_message(
            refusal, branch, target,
        ))),
        IntegrationPlan::AlreadyIntegrated => {
            out.line(&format!(
                "'{branch}' is already integrated into '{target}'."
            ));
            Ok(Integration::AlreadyIntegrated)
        }
        IntegrationPlan::CreateTarget { at } => {
            git::update_ref_cas_with(&RUNNER, repo_root, target, at, "")?;
            out.line(&format!(
                "Created '{target}' at '{branch}' ({}).",
                short(at)
            ));
            Ok(Integration::Created)
        }
        IntegrationPlan::FastForward { from, to } => {
            fast_forward(repo_root, target, from, to)?;
            out.line(&format!(
                "Fast-forwarded '{target}' to '{branch}' ({}).",
                short(to)
            ));
            Ok(Integration::Moved)
        }
        IntegrationPlan::MergeCommit { onto } => {
            let applied = match target_checkout(repo_root, target)? {
                Some(w) => git::merge_in_worktree_with(
                    &RUNNER,
                    &w,
                    branch,
                    WorktreeMerge::MergeCommit,
                    &message,
                ),
                None => git::merge_commit_without_checkout_with(
                    &RUNNER, repo_root, target, onto, branch, &message,
                )
                .map(|_| ()),
            };
            match applied {
                Ok(()) => {
                    out.line(&format!("Merged '{branch}' into '{target}'."));
                    Ok(Integration::Moved)
                }
                Err(PawError::IntegrationRefused(reason)) => Ok(Integration::Refused(reason)),
                Err(e) => Err(e),
            }
        }
    }
}

/// Finds the worktree holding `branch`: the session's record first (it
/// still names the worktree while a rebase has detached its `HEAD`), then
/// git's worktree list.
fn observe_checkout(
    repo_root: &Path,
    existing: Option<&Session>,
    branch: &str,
) -> Result<Option<Checkout>, PawError> {
    let entry = existing.and_then(|s| s.worktrees.iter().find(|w| w.branch == branch).cloned());
    let path = match &entry {
        Some(e) => e.worktree_path.as_path().to_path_buf(),
        None => match git::worktree_for_branch_with(&RUNNER, repo_root, branch)? {
            Some(p) => p,
            None => return Ok(None),
        },
    };
    let dirty = residual_dirty(&path, branch)?;
    Ok(Some(Checkout {
        facts: BranchCheckout {
            head: git::current_branch(&path).ok(),
            path,
            dirty,
        },
        entry,
    }))
}

/// Uncommitted files in `worktree`, git-paw's managed files filtered out. A
/// status that cannot be read is an error: callers treat it as dirty, the
/// direction that cannot lose work.
fn residual_dirty(worktree: &Path, branch: &str) -> Result<Vec<String>, PawError> {
    Ok(git::uncommitted_files(worktree)
        .map_err(|e| {
            PawError::WorktreeError(format!(
                "could not check the worktree for '{branch}' for uncommitted changes: {}",
                e.to_string().trim_end()
            ))
        })?
        .into_iter()
        .filter(|f| !agents::is_managed_path(worktree, f))
        .collect())
}

fn observe_integration(
    repo_root: &Path,
    branch: &str,
    target: &str,
    strategy: FinishStrategy,
) -> Result<IntegrationFacts, PawError> {
    let branch_tip = git::branch_tip(repo_root, branch)?;
    let mut facts = IntegrationFacts {
        branch_tip,
        target_tip: git::branch_tip(repo_root, target).ok(),
        branch_in_target: false,
        target_in_branch: false,
        missing: 0,
        conflicts: Vec::new(),
    };
    if facts.target_tip.is_none() {
        return Ok(facts);
    }
    let (branch_ref, target_ref) = (
        format!("refs/heads/{branch}"),
        format!("refs/heads/{target}"),
    );
    facts.branch_in_target = git::is_ancestor_with(&RUNNER, repo_root, &branch_ref, &target_ref)?;
    facts.target_in_branch = git::is_ancestor_with(&RUNNER, repo_root, &target_ref, &branch_ref)?;
    if facts.branch_in_target || facts.target_in_branch {
        return Ok(facts);
    }
    facts.missing = git::unmerged_commit_count(repo_root, target, branch)?;
    if strategy == FinishStrategy::MergeCommit
        && let MergeTree::Conflict(paths) =
            git::merge_tree_with(&RUNNER, repo_root, target, branch)?
    {
        facts.conflicts = paths;
    }
    Ok(facts)
}

/// Moves `target` from `from` to exactly `to`: in its checkout when it has
/// one, otherwise by compare-and-swap.
fn fast_forward(repo_root: &Path, target: &str, from: &str, to: &str) -> Result<(), PawError> {
    match target_checkout(repo_root, target)? {
        Some(w) => git::fast_forward_in_worktree_with(&RUNNER, &w, to),
        None => git::update_ref_cas_with(&RUNNER, repo_root, target, to, from),
    }
}

/// The worktree `target` is checked out in, refusing when it has
/// uncommitted changes to tracked files.
fn target_checkout(repo_root: &Path, target: &str) -> Result<Option<PathBuf>, PawError> {
    let Some(w) = git::worktree_for_branch_with(&RUNNER, repo_root, target)? else {
        return Ok(None);
    };
    let dirty = git::tracked_changes_with(&RUNNER, &w)?;
    if !dirty.is_empty() {
        let list = dirty
            .iter()
            .map(|f| format!("  {f}"))
            .collect::<Vec<_>>()
            .join("\n");
        return Err(PawError::WorktreeError(format!(
            "'{target}' is checked out in {}, which has uncommitted changes:\n{list}\n\n\
             Commit or stash them there first; finish never merges into a dirty checkout.",
            w.display()
        )));
    }
    Ok(Some(w))
}

/// Publishes `agent.advanced-main` to the session's broker. Returns whether
/// it was delivered; a failure is one warning line.
fn announce(
    existing: Option<&Session>,
    branch: &str,
    target: &str,
    outcome: &BranchResult,
    out: &mut dyn Output,
) -> bool {
    let Some(url) = existing.and_then(crate::mcp::broker_url_from_session) else {
        out.warn("warning: no running broker to notify that the default branch advanced");
        return false;
    };
    let msg = BrokerMessage::AdvancedMain {
        payload: AdvancedMainPayload {
            from: crate::surface::ROOT_AGENT_ID.to_string(),
            merged_branch: branch.to_string(),
            new_main_sha: outcome.target_tip.chars().take(12).collect(),
            base: target.to_string(),
            merged_at: chrono::Utc::now(),
            summary: Some(format!(
                "git paw finish integrated '{branch}' into '{target}'"
            )),
            merged_sha: None,
        },
    };
    match BrokerClient::new(url).publish(&msg) {
        Ok(()) => true,
        Err(e) => {
            out.warn(&format!(
                "warning: could not notify the broker that '{target}' advanced: {e}"
            ));
            false
        }
    }
}

/// Tears the agent down: a session-recorded worktree goes through the same
/// steps as `git paw remove`; any other worktree is left in place.
fn teardown(
    ctx: &CommandContext,
    backend: &dyn TerminalBackend,
    existing: Option<&Session>,
    checkout: Option<Checkout>,
    target: &str,
    outcome: &mut BranchResult,
    out: &mut dyn Output,
) -> Result<(), PawError> {
    let repo_root = ctx.repo_root();
    let Some(checkout) = checkout else {
        return Ok(());
    };
    let (Some(existing), Some(entry)) = (existing, checkout.entry) else {
        out.warn(&format!(
            "note: '{}' is checked out in {}, which git-paw does not manage; left in place.",
            outcome.branch,
            checkout.facts.path.display()
        ));
        outcome.worktree_left = Some(checkout.facts.path);
        return Ok(());
    };

    let _lock = crate::lock::SessionLock::acquire(repo_root)?;
    close_agent_surface(backend, existing, &entry, out)?;

    // The agent kept running until its surface closed, so it may have written
    // since the precondition check. Re-check now that nothing else writes, and
    // keep the worktree and its session entry rather than lose that work.
    let late = match residual_dirty(entry.worktree_path.as_path(), &entry.branch) {
        Ok(dirty) if dirty.is_empty() => None,
        Ok(dirty) => Some(dirty.iter().map(|f| format!("  {f}")).collect::<Vec<_>>()),
        Err(e) => Some(vec![format!("  ({})", e.to_string().trim_end())]),
    };
    if let Some(lines) = late {
        out.warn(&format!(
            "warning: the worktree for '{}' changed after the integration; kept it and its \
             session entry:\n{}\nCommit or discard the changes there, then run \
             `git paw remove {}`.",
            entry.branch,
            lines.join("\n"),
            entry.branch
        ));
        outcome.worktree_left = Some(entry.worktree_path.into_path_buf());
        return Ok(());
    }

    crate::commands::helpers::record_agent_detached(repo_root, existing, &entry.branch, out);
    let worktree_runtime = ctx.config_or_default(out).worktree_runtime();
    let fate = detach_worktree(repo_root, &entry, &worktree_runtime, Some(target), out);
    outcome.worktree_removed = !entry.worktree_path.as_path().exists();
    outcome.branch_deleted = matches!(fate, Some(BranchFate::Deleted { .. }));
    drop_session_entry(repo_root, existing, &entry.branch, out)?;
    out.line(&format!(
        "Removed '{}' from session '{}'.",
        entry.branch, existing.session_name
    ));
    Ok(())
}

fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

fn short(sha: &str) -> &str {
    sha.get(..12).unwrap_or(sha)
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::Command;

    use tempfile::TempDir;

    use super::*;
    use crate::commands::CaptureOutput;
    use crate::config::PawConfig;

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn commit(dir: &Path, file: &str, content: &str) -> String {
        std::fs::write(dir.join(file), content).expect("write");
        git(dir, &["add", file]);
        git(dir, &["commit", "-q", "-m", file]);
        git(dir, &["rev-parse", "HEAD"])
    }

    /// A repo on `main` with `release` and `feat/x` both changing `x.txt`
    /// differently, `release` checked out nowhere.
    fn conflicting_repo() -> TempDir {
        let dir = TempDir::new().expect("tempdir");
        let repo = dir.path();
        git(repo, &["init", "-q", "-b", "main"]);
        git(repo, &["config", "user.email", "t@example.com"]);
        git(repo, &["config", "user.name", "t"]);
        git(repo, &["config", "commit.gpgsign", "false"]);
        commit(repo, "base.txt", "base\n");
        for (branch, content) in [("release", "release\n"), ("feat/x", "feat\n")] {
            git(repo, &["checkout", "-q", "-b", branch, "main"]);
            commit(repo, "x.txt", content);
        }
        git(repo, &["checkout", "-q", "main"]);
        dir
    }

    /// A merge found to conflict while it is applied is a refusal result —
    /// so `--json` prints the document — not an error, and moves nothing.
    #[test]
    fn a_merge_that_conflicts_while_applied_is_a_refusal_not_an_error() {
        let dir = conflicting_repo();
        let repo = dir.path();
        let release = git(repo, &["rev-parse", "refs/heads/release"]);

        let applied = integrate(
            repo,
            &IntegrationPlan::MergeCommit {
                onto: release.clone(),
            },
            "feat/x",
            "release",
            &mut CaptureOutput::default(),
        )
        .expect("a conflict is a result");

        match applied {
            Integration::Refused(reason) => assert!(reason.contains("x.txt"), "{reason}"),
            other => panic!("expected a refusal, got {other:?}"),
        }
        assert_eq!(git(repo, &["rev-parse", "refs/heads/release"]), release);
    }

    #[test]
    fn a_planned_refusal_is_a_refusal_result() {
        let dir = conflicting_repo();
        let applied = integrate(
            dir.path(),
            &IntegrationPlan::Refuse(Refusal::NotFastForward { missing: 1 }),
            "feat/x",
            "release",
            &mut CaptureOutput::default(),
        )
        .expect("a refusal is a result");
        assert!(matches!(applied, Integration::Refused(r) if r.contains("1 commit")));
    }

    /// A fast-forward lands the commit the plan names, not whatever the
    /// branch points at by the time it runs — also in a checkout of the
    /// target.
    #[test]
    fn a_fast_forward_lands_the_planned_commit_even_if_the_branch_moved() {
        let dir = conflicting_repo();
        let repo = dir.path();
        let main = git(repo, &["rev-parse", "refs/heads/main"]);
        git(repo, &["checkout", "-q", "-b", "feat/y", "main"]);
        let planned = commit(repo, "y.txt", "y\n");
        commit(repo, "later.txt", "later\n");
        git(repo, &["checkout", "-q", "main"]);

        let applied = integrate(
            repo,
            &IntegrationPlan::FastForward {
                from: main,
                to: planned.clone(),
            },
            "feat/y",
            "main",
            &mut CaptureOutput::default(),
        )
        .expect("fast-forward");

        assert_eq!(applied, Integration::Moved);
        assert_eq!(git(repo, &["rev-parse", "refs/heads/main"]), planned);
    }

    /// Without a main working tree finish cannot tell whether it runs in an
    /// agent worktree, so it refuses instead of assuming it does not.
    #[test]
    fn finish_fails_closed_when_the_main_working_tree_cannot_be_found() {
        let not_a_repo = TempDir::new().expect("tempdir");
        let ctx =
            CommandContext::with_config(not_a_repo.path().to_path_buf(), PawConfig::default());

        let err = finish(
            &ctx,
            FinishOptions {
                branches: vec!["feat/x".into()],
                ..FinishOptions::default()
            },
            &mut CaptureOutput::default(),
        )
        .expect_err("refused");

        assert_eq!(err.exit_code(), 1);
        assert!(err.to_string().contains("main working tree"), "{err}");
    }
}
