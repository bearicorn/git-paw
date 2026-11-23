//! `git paw finish <branch>` — integrate a branch into a target branch, then
//! tear its agent down (capability `git-branch-finish`).
//!
//! The use case observes facts through git, decides with the pure
//! [`plan`] core, applies the plan, and tears down through the same
//! per-worktree steps `git paw remove` uses.

pub mod plan;

use std::path::{Path, PathBuf};

use crate::agents;
use crate::broker::client::BrokerClient;
use crate::broker::messages::{AdvancedMainPayload, BrokerMessage};
use crate::command_runner::RealCommandRunner;
use crate::config::FinishStrategy;
use crate::error::PawError;
use crate::git::{self, MergeTree, WorktreeMerge};
use crate::output::{self, FinishBranchReport, FinishReport};
use crate::session::{self, Session, WorktreeEntry};
use crate::surface::SessionLayout;

use super::helpers::legacy_tiled_layout_unsupported;
use super::purge::{BranchFate, detach_worktree};
use super::remove::{close_agent_surface, drop_session_entry};
use super::{CommandContext, Output};

use plan::{
    BranchCheckout, IntegrationFacts, IntegrationPlan, PreconditionFacts, check_preconditions,
    decide_integration, refusal_message,
};

const RUNNER: RealCommandRunner = RealCommandRunner;

/// Options for [`finish`]: the `git paw finish` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FinishOptions {
    /// The branch to integrate.
    pub branch: String,
    /// `--into`: the target branch; the default branch when `None`.
    pub into: Option<String>,
    /// `--merge-commit` / `--ff-only`: overrides `[finish] strategy`.
    pub strategy: Option<FinishStrategy>,
    /// `--json`: print a [`FinishReport`] instead of the human lines.
    pub json: bool,
}

/// What happened to the finished branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BranchOutcome {
    /// The target moved (fast-forward, merge commit, or created).
    Integrated,
    /// The branch was already contained in the target.
    AlreadyIntegrated,
    /// The merge policy refused it; nothing changed.
    Refused,
}

impl BranchOutcome {
    fn as_str(self) -> &'static str {
        match self {
            Self::Integrated => "integrated",
            Self::AlreadyIntegrated => "already_integrated",
            Self::Refused => "refused",
        }
    }
}

/// What [`finish`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)] // the flags the --json document reports
pub struct FinishOutcome {
    /// The integration target.
    pub target: String,
    /// Whether finish created the target.
    pub target_created: bool,
    /// The merge policy in effect.
    pub strategy: FinishStrategy,
    /// Whether an `agent.advanced-main` was published.
    pub broker_notified: bool,
    /// The branch.
    pub branch: String,
    /// What happened to it.
    pub outcome: BranchOutcome,
    /// Why it was refused, for [`BranchOutcome::Refused`].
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

impl FinishOutcome {
    fn report(&self) -> FinishReport {
        FinishReport {
            schema_version: output::SCHEMA_VERSION,
            target: self.target.clone(),
            target_created: self.target_created,
            strategy: self.strategy.as_str().to_string(),
            broker_notified: self.broker_notified,
            branches: vec![FinishBranchReport {
                branch: self.branch.clone(),
                outcome: self.outcome.as_str().to_string(),
                reason: self.reason.clone(),
                target_tip: self.target_tip.clone(),
                worktree_removed: self.worktree_removed,
                branch_deleted: self.branch_deleted,
            }],
        }
    }
}

/// `git paw finish <branch>`.
///
/// With `--json` the human lines go to stderr and a [`FinishReport`] is
/// printed — also when the integration is refused.
///
/// # Errors
///
/// [`PawError::IntegrationRefused`] (exit 3) when the merge policy refuses the
/// integration; any other error when a precondition fails or git fails, with
/// nothing printed on stdout.
pub fn finish(
    ctx: &CommandContext,
    opts: FinishOptions,
    out: &mut dyn Output,
) -> Result<FinishOutcome, PawError> {
    let json = opts.json;
    let outcome = if json {
        let outcome = run(ctx, opts, &mut output::ProgressToStderr(out))?;
        output::print_json(out, &outcome.report(), true)?;
        outcome
    } else {
        run(ctx, opts, out)?
    };
    if outcome.outcome == BranchOutcome::Refused {
        return Err(PawError::IntegrationRefused(
            outcome.reason.clone().unwrap_or_default(),
        ));
    }
    Ok(outcome)
}

/// Where `<branch>` is checked out, and whether git-paw manages it.
struct Checkout {
    facts: BranchCheckout,
    entry: Option<WorktreeEntry>,
}

#[allow(clippy::too_many_lines)]
fn run(
    ctx: &CommandContext,
    opts: FinishOptions,
    out: &mut dyn Output,
) -> Result<FinishOutcome, PawError> {
    let FinishOptions {
        branch,
        into: into_flag,
        strategy: strategy_flag,
        ..
    } = opts;
    let repo_root = ctx.repo_root().to_path_buf();
    let branch = branch.as_str();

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
            branch: branch.to_string(),
            main_worktree: main_worktree.clone(),
            in_linked_worktree,
            branch_exists: true,
            into: None,
            checkout: None,
        })?;
    }

    let existing = session::find_session_for_repo(&repo_root)?;
    let checkout = observe_checkout(&repo_root, existing.as_ref(), branch)?;
    let into = match &into_flag {
        Some(name) => Some((
            name.clone(),
            git::check_ref_format_branch_with(&RUNNER, &repo_root, name)?,
        )),
        None => None,
    };
    check_preconditions(&PreconditionFacts {
        branch: branch.to_string(),
        main_worktree,
        in_linked_worktree,
        branch_exists: git::branch_tip(&repo_root, branch).is_ok(),
        into,
        checkout: checkout.as_ref().map(|c| c.facts.clone()),
    })?;

    if let Some(existing) = &existing
        && checkout.as_ref().is_some_and(|c| c.entry.is_some())
        && SessionLayout::of(existing).is_legacy_tiled()
    {
        return Err(legacy_tiled_layout_unsupported(
            &existing.session_name,
            "finish",
        ));
    }

    let default_branch = git::default_branch(&repo_root).ok();
    let target = match &into_flag {
        Some(t) => t.clone(),
        None => default_branch.clone().ok_or_else(|| {
            PawError::BranchError(
                "cannot resolve the default branch; pass --into <target>.".to_string(),
            )
        })?,
    };
    let strategy = strategy_flag.unwrap_or_else(|| ctx.config_or_default().finish_strategy());

    let facts = observe_integration(&repo_root, branch, &target, strategy)?;
    let plan = decide_integration(&facts, strategy);

    let mut outcome = FinishOutcome {
        target: target.clone(),
        target_created: false,
        strategy,
        broker_notified: false,
        branch: branch.to_string(),
        outcome: BranchOutcome::Integrated,
        reason: None,
        target_tip: facts.target_tip.clone().unwrap_or_default(),
        worktree_removed: false,
        branch_deleted: false,
        worktree_left: None,
    };

    match integrate(&repo_root, &plan, branch, &target, out)? {
        Integration::Refused(reason) => {
            outcome.outcome = BranchOutcome::Refused;
            outcome.reason = Some(reason);
            return Ok(outcome);
        }
        Integration::AlreadyIntegrated => outcome.outcome = BranchOutcome::AlreadyIntegrated,
        Integration::Created => outcome.target_created = true,
        Integration::Moved => {}
    }
    outcome.target_tip = git::branch_tip(&repo_root, &target)?;

    let moved = !matches!(plan, IntegrationPlan::AlreadyIntegrated);
    if moved && default_branch.as_deref() == Some(target.as_str()) {
        outcome.broker_notified = announce(existing.as_ref(), branch, &target, &outcome, out);
    }

    teardown(ctx, existing.as_ref(), checkout, &target, &mut outcome, out)?;
    Ok(outcome)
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
            match target_checkout(repo_root, target)? {
                Some(w) => git::merge_in_worktree_with(
                    &RUNNER,
                    &w,
                    branch,
                    WorktreeMerge::FastForward,
                    &message,
                )?,
                None => git::update_ref_cas_with(&RUNNER, repo_root, target, to, from)?,
            }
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
    outcome: &FinishOutcome,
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
    existing: Option<&Session>,
    checkout: Option<Checkout>,
    target: &str,
    outcome: &mut FinishOutcome,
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
    close_agent_surface(existing, &entry, out)?;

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

    let on_remove = ctx.config_or_default().worktree_runtime();
    let fate = detach_worktree(
        repo_root,
        &entry,
        on_remove.on_remove_hook(),
        Some(target),
        out,
    );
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
    use plan::Refusal;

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
                branch: "feat/x".into(),
                ..FinishOptions::default()
            },
            &mut CaptureOutput::default(),
        )
        .expect_err("refused");

        assert_eq!(err.exit_code(), 1);
        assert!(err.to_string().contains("main working tree"), "{err}");
    }
}
