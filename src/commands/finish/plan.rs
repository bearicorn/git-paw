//! The functional core of `git paw finish`: pure decisions over facts the
//! use case observed first. No I/O happens here, so every branch of the
//! decision is unit-testable fixture-in, plan-out — and the merge queue
//! reuses [`decide_integration`] per branch.

use std::path::PathBuf;

use crate::config::FinishStrategy;
use crate::error::PawError;

/// What the use case observed about `<branch>` and its target before
/// deciding how to integrate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntegrationFacts {
    /// `<branch>`'s tip.
    pub branch_tip: String,
    /// The target's tip, `None` when the target branch does not exist.
    pub target_tip: Option<String>,
    /// Whether `<branch>`'s tip is contained in the target.
    pub branch_in_target: bool,
    /// Whether the target's tip is contained in `<branch>` (fast-forwardable).
    pub target_in_branch: bool,
    /// Number of target commits `<branch>` does not contain.
    pub missing: usize,
    /// Paths an in-memory merge of `<branch>` into the target conflicts in;
    /// empty when it is clean or was not needed.
    pub conflicts: Vec<String>,
}

/// Why an integration was refused under the merge policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// Fast-forward only, and the target has `missing` commits not in
    /// `<branch>`.
    NotFastForward {
        /// Target commits missing from `<branch>`.
        missing: usize,
    },
    /// The merge commit would conflict in these paths.
    Conflict {
        /// The conflicting paths.
        paths: Vec<String>,
    },
}

/// How to integrate `<branch>` into the target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IntegrationPlan {
    /// `<branch>` is already contained in the target: tear down only.
    AlreadyIntegrated,
    /// The target does not exist: create it at `<branch>`'s tip.
    CreateTarget {
        /// The commit to create the target at.
        at: String,
    },
    /// Move the target from `from` to `to`.
    FastForward {
        /// The target's tip as observed.
        from: String,
        /// `<branch>`'s tip.
        to: String,
    },
    /// Create a merge commit of `<branch>` onto the target's tip `onto`.
    MergeCommit {
        /// The target's tip as observed.
        onto: String,
    },
    /// Refused by the merge policy; nothing changes.
    Refuse(Refusal),
}

/// Decides how to integrate a branch into its target under `strategy`.
#[must_use]
pub fn decide_integration(facts: &IntegrationFacts, strategy: FinishStrategy) -> IntegrationPlan {
    let Some(target_tip) = &facts.target_tip else {
        return IntegrationPlan::CreateTarget {
            at: facts.branch_tip.clone(),
        };
    };
    if facts.branch_in_target {
        return IntegrationPlan::AlreadyIntegrated;
    }
    if facts.target_in_branch {
        return IntegrationPlan::FastForward {
            from: target_tip.clone(),
            to: facts.branch_tip.clone(),
        };
    }
    match strategy {
        FinishStrategy::FfOnly => IntegrationPlan::Refuse(Refusal::NotFastForward {
            missing: facts.missing,
        }),
        FinishStrategy::MergeCommit if !facts.conflicts.is_empty() => {
            IntegrationPlan::Refuse(Refusal::Conflict {
                paths: facts.conflicts.clone(),
            })
        }
        FinishStrategy::MergeCommit => IntegrationPlan::MergeCommit {
            onto: target_tip.clone(),
        },
    }
}

/// The message a [`Refusal`] is reported with.
#[must_use]
pub fn refusal_message(refusal: &Refusal, branch: &str, target: &str) -> String {
    match refusal {
        Refusal::NotFastForward { missing } => {
            let commits = if *missing == 1 { "commit" } else { "commits" };
            format!(
                "'{target}' has {missing} {commits} not in '{branch}', so it cannot be \
                 fast-forwarded. Rebase '{branch}' onto '{target}' and retry, or pass \
                 --merge-commit to create a merge commit."
            )
        }
        Refusal::Conflict { paths } => format!(
            "merging '{branch}' into '{target}' conflicts in: {}. Rebase '{branch}' onto \
             '{target}', resolve the conflicts and retry.",
            paths.join(", ")
        ),
    }
}

/// The worktree `<branch>` is checked out in, as observed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchCheckout {
    /// The worktree directory.
    pub path: PathBuf,
    /// The branch the worktree's `HEAD` is on; `None` when detached.
    pub head: Option<String>,
    /// Uncommitted files, git-paw-managed files already filtered out.
    pub dirty: Vec<String>,
}

/// What the use case observed before integrating anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreconditionFacts {
    /// `<branch>`.
    pub branch: String,
    /// The repository's main working tree.
    pub main_worktree: PathBuf,
    /// Whether finish was invoked from a linked worktree.
    pub in_linked_worktree: bool,
    /// Whether `<branch>` exists as a local branch.
    pub branch_exists: bool,
    /// `--into`, with whether it is a valid branch name.
    pub into: Option<(String, bool)>,
    /// The worktree `<branch>` is checked out in, when there is one.
    pub checkout: Option<BranchCheckout>,
}

/// Checks the preconditions in the order an operator fixes them: where
/// finish runs, which branch, which target, then the branch's worktree.
///
/// # Errors
/// Returns [`PawError::BranchError`] for an invocation or argument problem
/// and [`PawError::WorktreeError`] for a worktree that is dirty or not on
/// `<branch>`.
pub fn check_preconditions(facts: &PreconditionFacts) -> Result<(), PawError> {
    let branch = facts.branch.as_str();
    if facts.in_linked_worktree {
        return Err(PawError::BranchError(format!(
            "`git paw finish` runs only from the main working tree, {}; it is never run \
             from an agent worktree.",
            facts.main_worktree.display()
        )));
    }
    if !facts.branch_exists {
        return Err(PawError::BranchError(format!(
            "no local branch '{branch}'."
        )));
    }
    if let Some((into, valid)) = &facts.into {
        if into == branch {
            return Err(PawError::BranchError(format!(
                "--into '{into}' is the branch being finished; name a different target."
            )));
        }
        if !valid {
            return Err(PawError::BranchError(format!(
                "--into '{into}' is not a valid branch name."
            )));
        }
    }
    let Some(checkout) = &facts.checkout else {
        return Ok(());
    };
    if checkout.head.as_deref() != Some(branch) {
        return Err(PawError::WorktreeError(format!(
            "the worktree {} is not on '{branch}' (a rebase or detached HEAD is in progress); \
             finish it there first.",
            checkout.path.display()
        )));
    }
    if !checkout.dirty.is_empty() {
        let list = checkout
            .dirty
            .iter()
            .map(|f| format!("  {f}"))
            .collect::<Vec<_>>()
            .join("\n");
        return Err(PawError::WorktreeError(format!(
            "worktree for '{branch}' has uncommitted changes:\n{list}\n\n\
             Commit them first; finish never discards work."
        )));
    }
    Ok(())
}

/// What happened to one branch of a finish (or of a queue).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BranchOutcome {
    /// The target moved (fast-forward, merge commit, or created).
    Integrated,
    /// The branch was rebased onto the target, re-tested, then integrated.
    IntegratedAfterRebase,
    /// The branch was already contained in the target.
    AlreadyIntegrated,
    /// The merge policy refused it (skipped in a queue); nothing changed.
    Refused,
}

impl BranchOutcome {
    /// The `outcome` value of the `--json` document.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Integrated => "integrated",
            Self::IntegratedAfterRebase => "integrated_after_rebase",
            Self::AlreadyIntegrated => "already_integrated",
            Self::Refused => "refused",
        }
    }
}

/// What the use case observed about a queued branch the target cannot
/// fast-forward to, before deciding whether to rebase it.
#[allow(clippy::struct_excessive_bools)] // independent yes/no preconditions
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RebaseFacts {
    /// Paths changed on the branch AND on the target since their merge base.
    pub overlap: Vec<String>,
    /// Paths `git merge-tree` reports conflicting between target and branch.
    pub conflicts: Vec<String>,
    /// Whether the branch is checked out in a worktree to rebase in.
    pub has_worktree: bool,
    /// Whether that worktree has uncommitted changes.
    pub dirty: bool,
    /// Whether the branch's live agent is mid-response or its surface claim
    /// could not be taken.
    pub agent_busy: bool,
    /// Whether a test command is configured to re-verify the rebased branch.
    pub test_command: bool,
    /// Whether the branch has an upstream or a remote-tracking ref holds any
    /// of its commits since the merge base.
    pub published: bool,
}

/// Why a queued branch is not rebased mechanically.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RebaseSkip {
    /// Paths changed on both sides since the merge base.
    Overlap {
        /// The overlapping paths.
        paths: Vec<String>,
    },
    /// `git merge-tree` reports these paths conflicting.
    Conflict {
        /// The conflicting paths.
        paths: Vec<String>,
    },
    /// The branch is checked out in no worktree.
    NoWorktree,
    /// The branch's worktree has uncommitted changes.
    Dirty,
    /// The branch is published, so a rebase would rewrite shared history.
    Published,
    /// The branch's live agent is busy.
    AgentBusy,
    /// No test command can re-verify a rebased branch.
    NoTestCommand,
}

impl RebaseSkip {
    /// The skip reason as the report and the rebase directive state it.
    #[must_use]
    pub fn reason(&self) -> String {
        match self {
            Self::Overlap { paths } => {
                format!(
                    "overlapping paths changed on both sides: {}",
                    paths.join(", ")
                )
            }
            Self::Conflict { paths } => format!("conflicting paths: {}", paths.join(", ")),
            Self::NoWorktree => "not checked out in a worktree to rebase in".to_string(),
            Self::Dirty => "its worktree has uncommitted changes".to_string(),
            Self::Published => {
                "it is published (it has an upstream or a remote holds some of its commits); rebasing would \
                 rewrite shared history"
                    .to_string()
            }
            Self::AgentBusy => "agent busy".to_string(),
            Self::NoTestCommand => {
                "no test command is configured to re-verify a rebased branch".to_string()
            }
        }
    }
}

/// Whether to rebase a queued branch mechanically.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RebasePlan {
    /// Every precondition holds: rebase, re-test, integrate.
    Rebase,
    /// Leave the branch untouched.
    Skip(RebaseSkip),
}

/// Decides whether a branch is provably disjoint from the target and safe to
/// rebase: a test command to re-verify it, a clean worktree, unpublished
/// history, no path changed on both sides, no `merge-tree` conflict, and an
/// idle, claimed agent.
#[must_use]
pub fn decide_rebase(facts: &RebaseFacts) -> RebasePlan {
    let skip = if !facts.test_command {
        RebaseSkip::NoTestCommand
    } else if !facts.has_worktree {
        RebaseSkip::NoWorktree
    } else if facts.dirty {
        RebaseSkip::Dirty
    } else if facts.published {
        RebaseSkip::Published
    } else if !facts.overlap.is_empty() {
        RebaseSkip::Overlap {
            paths: facts.overlap.clone(),
        }
    } else if !facts.conflicts.is_empty() {
        RebaseSkip::Conflict {
            paths: facts.conflicts.clone(),
        }
    } else if facts.agent_busy {
        RebaseSkip::AgentBusy
    } else {
        return RebasePlan::Rebase;
    };
    RebasePlan::Skip(skip)
}

/// The exit status of a queue: `1` on an error, `3` when a branch was
/// skipped, `0` when every branch was integrated or already integrated.
#[must_use]
pub fn queue_exit_status(outcomes: &[BranchOutcome], error: bool) -> i32 {
    if error {
        1
    } else if outcomes.contains(&BranchOutcome::Refused) {
        3
    } else {
        0
    }
}

/// The report line for one processed branch.
#[must_use]
pub fn queue_line(branch: &str, outcome: BranchOutcome, reason: Option<&str>) -> String {
    match outcome {
        BranchOutcome::Integrated => format!("{branch}: integrated"),
        BranchOutcome::IntegratedAfterRebase => format!("{branch}: integrated after rebase"),
        BranchOutcome::AlreadyIntegrated => format!("{branch}: already integrated"),
        BranchOutcome::Refused => format!("{branch}: skipped: {}", reason.unwrap_or("refused")),
    }
}

/// The paths in both lists, in `branch_paths` order.
#[must_use]
pub fn overlapping_paths(branch_paths: &[String], target_paths: &[String]) -> Vec<String> {
    let target: std::collections::HashSet<&str> = target_paths.iter().map(String::as_str).collect();
    branch_paths
        .iter()
        .filter(|p| target.contains(p.as_str()))
        .cloned()
        .collect()
}

/// Whether `path` names a shared task file: its file name is `tasks.md`,
/// the same test the broker uses to leave the file out of overlap
/// detection, since every worker ticks its own box in it.
#[must_use]
pub fn is_task_file(path: &str) -> bool {
    std::path::Path::new(path)
        .file_name()
        .and_then(|f| f.to_str())
        == Some("tasks.md")
}

/// Lines with their line endings, so a line-ending change is a change.
fn lines_of(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

/// Whether `new` is `old` with a `- [ ]` (or `* [ ]`) checklist box ticked
/// as `[x]` or `[X]`, and nothing else changed.
fn is_tick(old: &str, new: &str) -> bool {
    let indent = old.len() - old.trim_start_matches([' ', '\t']).len();
    let (lead, body) = old.split_at(indent);
    let Some(bullet) = body.get(..2).filter(|b| *b == "- " || *b == "* ") else {
        return false;
    };
    let Some(rest) = body[2..].strip_prefix("[ ]") else {
        return false;
    };
    ["[x]", "[X]"]
        .iter()
        .any(|tick| new == format!("{lead}{bullet}{tick}{rest}"))
}

/// Whether `side` differs from `base` only by ticked checklist boxes: the
/// same number of lines, and every line that differs turns `[ ]` into `[x]`
/// or `[X]` on a `- ` or `* ` checklist line. Unticking, rewording, adding,
/// removing or reordering a line, or changing a line ending, is not.
#[must_use]
pub fn is_checkbox_only(base: &str, side: &str) -> bool {
    let (base, side) = (lines_of(base), lines_of(side));
    base.len() == side.len() && base.iter().zip(&side).all(|(b, s)| b == s || is_tick(b, s))
}

/// The union of two checkbox-only versions of `base`: the base with every
/// line ticked that either side ticked. Line endings and the final newline
/// are the base's. Both sides must be [`is_checkbox_only`] against `base`.
#[must_use]
pub fn union_ticks(base: &str, ours: &str, theirs: &str) -> String {
    let (ours, theirs) = (lines_of(ours), lines_of(theirs));
    lines_of(base)
        .iter()
        .enumerate()
        .map(|(i, line)| {
            [ours.get(i), theirs.get(i)]
                .into_iter()
                .flatten()
                .find(|side| *side != line)
                .unwrap_or(line)
        })
        .copied()
        .collect()
}

/// The merged content for a path a rebase stopped on, when it is a task
/// file whose two sides each differ from their common version `base` only
/// by ticked boxes; `None` for any other conflict.
#[must_use]
pub fn resolve_checkbox_conflict(
    path: &str,
    base: &str,
    ours: &str,
    theirs: &str,
) -> Option<String> {
    (is_task_file(path) && is_checkbox_only(base, ours) && is_checkbox_only(base, theirs))
        .then(|| union_ticks(base, ours, theirs))
}

/// A task file's content at the merge base, the branch tip and the target
/// tip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskFileVersions {
    /// At the merge base.
    pub base: String,
    /// At the branch tip.
    pub branch: String,
    /// At the target tip.
    pub target: String,
}

/// The shared paths that still block a mechanical rebase, and the
/// checkbox-only task files that no longer do.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SharedPaths {
    /// Overlapping paths other than checkbox-only task files.
    pub overlap: Vec<String>,
    /// Conflicting paths other than checkbox-only task files.
    pub conflicts: Vec<String>,
    /// Each exempted task file with the content the rebased branch must
    /// carry: the union of the branch's and the target's ticks.
    pub exempt: Vec<(String, String)>,
}

/// Drops from `overlap` and `conflicts` every task file that is
/// checkbox-only from the merge base to both the branch tip and the target
/// tip; `versions` reads a path's three versions, `None` when one is
/// missing or unreadable. Every other path, `CHANGELOG.md` and lockfiles
/// included, is kept.
#[must_use]
pub fn without_checkbox_only_task_files(
    overlap: &[String],
    conflicts: &[String],
    versions: &dyn Fn(&str) -> Option<TaskFileVersions>,
) -> SharedPaths {
    let mut exempt: Vec<(String, String)> = Vec::new();
    for path in overlap.iter().chain(conflicts) {
        if !is_task_file(path) || exempt.iter().any(|(p, _)| p == path) {
            continue;
        }
        if let Some(v) = versions(path)
            && is_checkbox_only(&v.base, &v.branch)
            && is_checkbox_only(&v.base, &v.target)
        {
            exempt.push((path.clone(), union_ticks(&v.base, &v.branch, &v.target)));
        }
    }
    let keep = |paths: &[String]| -> Vec<String> {
        paths
            .iter()
            .filter(|p| !exempt.iter().any(|(e, _)| e == *p))
            .cloned()
            .collect()
    };
    SharedPaths {
        overlap: keep(overlap),
        conflicts: keep(conflicts),
        exempt,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn facts() -> IntegrationFacts {
        IntegrationFacts {
            branch_tip: "b".into(),
            target_tip: Some("t".into()),
            branch_in_target: false,
            target_in_branch: false,
            missing: 1,
            conflicts: Vec::new(),
        }
    }

    #[test]
    fn decide_integration_covers_every_plan() {
        use FinishStrategy::{FfOnly, MergeCommit};
        let cases: Vec<(&str, IntegrationFacts, FinishStrategy, IntegrationPlan)> = vec![
            (
                "missing target is created at the branch tip",
                IntegrationFacts {
                    target_tip: None,
                    ..facts()
                },
                FfOnly,
                IntegrationPlan::CreateTarget { at: "b".into() },
            ),
            (
                "contained branch is already integrated",
                IntegrationFacts {
                    branch_in_target: true,
                    target_in_branch: true,
                    ..facts()
                },
                FfOnly,
                IntegrationPlan::AlreadyIntegrated,
            ),
            (
                "ancestor target fast-forwards under ff-only",
                IntegrationFacts {
                    target_in_branch: true,
                    ..facts()
                },
                FfOnly,
                IntegrationPlan::FastForward {
                    from: "t".into(),
                    to: "b".into(),
                },
            ),
            (
                "ancestor target still fast-forwards under merge-commit",
                IntegrationFacts {
                    target_in_branch: true,
                    ..facts()
                },
                MergeCommit,
                IntegrationPlan::FastForward {
                    from: "t".into(),
                    to: "b".into(),
                },
            ),
            (
                "diverged branch is refused under ff-only with the count",
                IntegrationFacts {
                    missing: 2,
                    ..facts()
                },
                FfOnly,
                IntegrationPlan::Refuse(Refusal::NotFastForward { missing: 2 }),
            ),
            (
                "diverged clean branch gets a merge commit",
                facts(),
                MergeCommit,
                IntegrationPlan::MergeCommit { onto: "t".into() },
            ),
            (
                "diverged conflicting branch is refused with the paths",
                IntegrationFacts {
                    conflicts: vec!["src/lib.rs".into()],
                    ..facts()
                },
                MergeCommit,
                IntegrationPlan::Refuse(Refusal::Conflict {
                    paths: vec!["src/lib.rs".into()],
                }),
            ),
        ];
        for (name, facts, strategy, expected) in cases {
            assert_eq!(decide_integration(&facts, strategy), expected, "{name}");
        }
    }

    #[test]
    fn the_not_fast_forward_message_counts_commits_and_suggests_both_ways_out() {
        let msg = refusal_message(&Refusal::NotFastForward { missing: 1 }, "feat/x", "main");
        assert!(msg.contains("has 1 commit not in 'feat/x'"), "{msg}");
        assert!(msg.contains("Rebase 'feat/x' onto 'main'"), "{msg}");
        assert!(msg.contains("--merge-commit"), "{msg}");
    }

    #[test]
    fn the_conflict_message_names_the_paths() {
        let msg = refusal_message(
            &Refusal::Conflict {
                paths: vec!["src/lib.rs".into(), "README.md".into()],
            },
            "feat/x",
            "main",
        );
        assert!(msg.contains("src/lib.rs, README.md"), "{msg}");
    }

    fn pre() -> PreconditionFacts {
        PreconditionFacts {
            branch: "feat/x".into(),
            main_worktree: PathBuf::from("/repo"),
            in_linked_worktree: false,
            branch_exists: true,
            into: None,
            checkout: Some(BranchCheckout {
                path: PathBuf::from("/repo/.git-paw/worktrees/feat-x"),
                head: Some("feat/x".into()),
                dirty: Vec::new(),
            }),
        }
    }

    #[test]
    fn preconditions_pass_for_a_clean_worktree_on_the_branch_or_no_worktree() {
        assert!(check_preconditions(&pre()).is_ok());
        assert!(
            check_preconditions(&PreconditionFacts {
                checkout: None,
                into: Some(("pr/x".into(), true)),
                ..pre()
            })
            .is_ok()
        );
    }

    #[test]
    fn each_failed_precondition_is_refused_with_what_to_fix() {
        let checkout = pre().checkout.unwrap();
        let cases: Vec<(&str, PreconditionFacts, &str)> = vec![
            (
                "linked worktree names the main working tree",
                PreconditionFacts {
                    in_linked_worktree: true,
                    ..pre()
                },
                "/repo",
            ),
            (
                "unknown branch",
                PreconditionFacts {
                    branch_exists: false,
                    ..pre()
                },
                "no local branch 'feat/x'",
            ),
            (
                "self target",
                PreconditionFacts {
                    into: Some(("feat/x".into(), true)),
                    ..pre()
                },
                "is the branch being finished",
            ),
            (
                "invalid target",
                PreconditionFacts {
                    into: Some(("bad..name".into(), false)),
                    ..pre()
                },
                "not a valid branch name",
            ),
            (
                "detached worktree",
                PreconditionFacts {
                    checkout: Some(BranchCheckout {
                        head: None,
                        ..checkout.clone()
                    }),
                    ..pre()
                },
                "is not on 'feat/x'",
            ),
            (
                "dirty worktree lists the files",
                PreconditionFacts {
                    checkout: Some(BranchCheckout {
                        dirty: vec!["src/foo.rs".into()],
                        ..checkout.clone()
                    }),
                    ..pre()
                },
                "  src/foo.rs",
            ),
        ];
        for (name, facts, needle) in cases {
            let err = check_preconditions(&facts).expect_err(name);
            assert_eq!(err.exit_code(), 1, "{name}");
            assert!(err.to_string().contains(needle), "{name}: {err}");
        }
    }

    fn ready() -> RebaseFacts {
        RebaseFacts {
            has_worktree: true,
            test_command: true,
            ..RebaseFacts::default()
        }
    }

    #[test]
    fn decide_rebase_rebases_only_when_every_precondition_holds() {
        let paths = vec!["CHANGELOG.md".to_string()];
        let cases: Vec<(&str, RebaseFacts, RebasePlan)> = vec![
            ("disjoint, clean, idle, tested", ready(), RebasePlan::Rebase),
            (
                "overlapping paths even when merge-tree is clean",
                RebaseFacts {
                    overlap: paths.clone(),
                    ..ready()
                },
                RebasePlan::Skip(RebaseSkip::Overlap {
                    paths: paths.clone(),
                }),
            ),
            (
                "merge-tree conflict",
                RebaseFacts {
                    conflicts: paths.clone(),
                    ..ready()
                },
                RebasePlan::Skip(RebaseSkip::Conflict {
                    paths: paths.clone(),
                }),
            ),
            (
                "dirty worktree",
                RebaseFacts {
                    dirty: true,
                    ..ready()
                },
                RebasePlan::Skip(RebaseSkip::Dirty),
            ),
            (
                "no worktree",
                RebaseFacts {
                    has_worktree: false,
                    ..ready()
                },
                RebasePlan::Skip(RebaseSkip::NoWorktree),
            ),
            (
                "published branch",
                RebaseFacts {
                    published: true,
                    ..ready()
                },
                RebasePlan::Skip(RebaseSkip::Published),
            ),
            (
                "busy agent",
                RebaseFacts {
                    agent_busy: true,
                    ..ready()
                },
                RebasePlan::Skip(RebaseSkip::AgentBusy),
            ),
            (
                "no test command wins over everything",
                RebaseFacts {
                    test_command: false,
                    agent_busy: true,
                    overlap: paths.clone(),
                    ..ready()
                },
                RebasePlan::Skip(RebaseSkip::NoTestCommand),
            ),
        ];
        for (name, facts, expected) in cases {
            assert_eq!(decide_rebase(&facts), expected, "{name}");
        }
    }

    #[test]
    fn skip_reasons_name_the_paths_and_the_missing_test_command() {
        let overlap = RebaseSkip::Overlap {
            paths: vec!["CHANGELOG.md".into(), "Cargo.lock".into()],
        };
        assert!(overlap.reason().contains("CHANGELOG.md, Cargo.lock"));
        assert_eq!(RebaseSkip::AgentBusy.reason(), "agent busy");
        assert!(
            RebaseSkip::NoTestCommand
                .reason()
                .contains("no test command")
        );
    }

    #[test]
    fn queue_exit_status_is_0_3_or_1() {
        use BranchOutcome::{AlreadyIntegrated, Integrated, IntegratedAfterRebase, Refused};
        let cases: Vec<(&str, Vec<BranchOutcome>, bool, i32)> = vec![
            (
                "all integrated",
                vec![Integrated, IntegratedAfterRebase, AlreadyIntegrated],
                false,
                0,
            ),
            ("one skipped", vec![Integrated, Refused], false, 3),
            (
                "an error wins over a skip",
                vec![Integrated, Refused],
                true,
                1,
            ),
            ("an error before any branch", vec![], true, 1),
        ];
        for (name, outcomes, error, expected) in cases {
            assert_eq!(queue_exit_status(&outcomes, error), expected, "{name}");
        }
    }

    #[test]
    fn queue_lines_state_each_outcome() {
        assert_eq!(
            queue_line("feat/a", BranchOutcome::Integrated, None),
            "feat/a: integrated"
        );
        assert_eq!(
            queue_line("feat/b", BranchOutcome::IntegratedAfterRebase, None),
            "feat/b: integrated after rebase"
        );
        assert_eq!(
            queue_line("feat/c", BranchOutcome::AlreadyIntegrated, None),
            "feat/c: already integrated"
        );
        assert_eq!(
            queue_line("feat/d", BranchOutcome::Refused, Some("agent busy")),
            "feat/d: skipped: agent busy"
        );
    }

    #[test]
    fn overlapping_paths_keeps_only_paths_on_both_sides() {
        let branch = vec!["a.rs".to_string(), "CHANGELOG.md".to_string()];
        let target = vec!["CHANGELOG.md".to_string(), "b.rs".to_string()];
        assert_eq!(overlapping_paths(&branch, &target), vec!["CHANGELOG.md"]);
        assert!(overlapping_paths(&branch, &[]).is_empty());
    }

    const BASE: &str = "# Tasks\n\n- [ ] 1.1 first\n- [ ] 1.2 second\n  * [ ] 1.3 nested\n";

    #[test]
    fn is_checkbox_only_accepts_only_ticks() {
        let cases: &[(&str, &str, bool)] = &[
            ("unchanged", BASE, true),
            (
                "tick",
                "# Tasks\n\n- [x] 1.1 first\n- [ ] 1.2 second\n  * [ ] 1.3 nested\n",
                true,
            ),
            (
                "[X] tick on a nested * line",
                "# Tasks\n\n- [ ] 1.1 first\n- [ ] 1.2 second\n  * [X] 1.3 nested\n",
                true,
            ),
            (
                "reword",
                "# Tasks\n\n- [x] 1.1 first, reworded\n- [ ] 1.2 second\n  * [ ] 1.3 nested\n",
                false,
            ),
            (
                "added line",
                "# Tasks\n\n- [ ] 1.1 first\n- [ ] 1.2 second\n  * [ ] 1.3 nested\n- [ ] 1.4\n",
                false,
            ),
            (
                "removed line",
                "# Tasks\n\n- [ ] 1.1 first\n- [ ] 1.2 second\n",
                false,
            ),
            (
                "reordered lines",
                "# Tasks\n\n- [ ] 1.2 second\n- [ ] 1.1 first\n  * [ ] 1.3 nested\n",
                false,
            ),
            (
                "line-ending change",
                "# Tasks\n\n- [x] 1.1 first\r\n- [ ] 1.2 second\n  * [ ] 1.3 nested\n",
                false,
            ),
            (
                "final newline dropped",
                "# Tasks\n\n- [ ] 1.1 first\n- [ ] 1.2 second\n  * [ ] 1.3 nested",
                false,
            ),
        ];
        for (name, side, expected) in cases {
            assert_eq!(is_checkbox_only(BASE, side), *expected, "{name}");
        }
        // Unticking: the base holds the tick, the side clears it.
        let ticked = "- [x] 1.1 first\n- [ ] 1.2 second\n";
        assert!(!is_checkbox_only(
            ticked,
            "- [ ] 1.1 first\n- [ ] 1.2 second\n"
        ));
        // A `[ ]` that does not follow a `- ` or `* ` bullet is not a box.
        assert!(!is_checkbox_only("text [ ] here\n", "text [x] here\n"));
        assert!(!is_checkbox_only("1. [ ] numbered\n", "1. [x] numbered\n"));
    }

    #[test]
    fn union_ticks_keeps_every_tick_and_the_base_layout() {
        let base = "- [ ] T019\n- [ ] T020\n- [ ] T021\n";
        assert_eq!(
            union_ticks(
                base,
                "- [x] T019\n- [ ] T020\n- [ ] T021\n",
                "- [ ] T019\n- [x] T020\n- [ ] T021\n"
            ),
            "- [x] T019\n- [x] T020\n- [ ] T021\n",
            "adjacent ticks"
        );
        assert_eq!(
            union_ticks(
                base,
                "- [x] T019\n- [ ] T020\n- [ ] T021\n",
                "- [X] T019\n- [ ] T020\n- [ ] T021\n"
            ),
            "- [x] T019\n- [ ] T020\n- [ ] T021\n",
            "the same line ticked on both sides"
        );
        assert_eq!(
            union_ticks(
                "- [ ] a\r\n- [ ] b",
                "- [x] a\r\n- [ ] b",
                "- [ ] a\r\n- [x] b"
            ),
            "- [x] a\r\n- [x] b",
            "no final newline, CRLF endings kept"
        );
    }

    #[test]
    fn a_conflict_is_resolved_only_for_a_checkbox_only_task_file() {
        let (base, ours, theirs) = (
            "- [ ] a\n- [ ] b\n",
            "- [x] a\n- [ ] b\n",
            "- [ ] a\n- [x] b\n",
        );
        assert_eq!(
            resolve_checkbox_conflict("specs/002/tasks.md", base, ours, theirs).as_deref(),
            Some("- [x] a\n- [x] b\n")
        );
        assert_eq!(
            resolve_checkbox_conflict("notes.md", base, ours, theirs),
            None
        );
        assert_eq!(
            resolve_checkbox_conflict("tasks.md", base, "- [x] a, reworded\n- [ ] b\n", theirs),
            None
        );
    }

    #[test]
    fn the_prediction_filter_drops_only_checkbox_only_task_files() {
        let paths = |ps: &[&str]| ps.iter().map(|p| (*p).to_string()).collect::<Vec<_>>();
        let versions = |path: &str| -> Option<TaskFileVersions> {
            let base = "- [ ] a\n- [ ] b\n".to_string();
            let target = "- [ ] a\n- [x] b\n".to_string();
            let branch = match path {
                "specs/ok/tasks.md" => "- [x] a\n- [ ] b\n",
                "specs/reworded/tasks.md" => "- [x] a, reworded\n- [ ] b\n",
                _ => return None,
            };
            Some(TaskFileVersions {
                base,
                branch: branch.to_string(),
                target,
            })
        };
        let shared = without_checkbox_only_task_files(
            &paths(&[
                "CHANGELOG.md",
                "specs/ok/tasks.md",
                "specs/reworded/tasks.md",
                "specs/gone/tasks.md",
            ]),
            &paths(&["specs/ok/tasks.md", "Cargo.lock"]),
            &versions,
        );
        assert_eq!(
            shared.overlap,
            paths(&[
                "CHANGELOG.md",
                "specs/reworded/tasks.md",
                "specs/gone/tasks.md"
            ])
        );
        assert_eq!(shared.conflicts, paths(&["Cargo.lock"]));
        assert_eq!(
            shared.exempt,
            vec![(
                "specs/ok/tasks.md".to_string(),
                "- [x] a\n- [x] b\n".to_string()
            )]
        );
    }

    #[test]
    fn task_files_are_named_tasks_md_at_any_depth() {
        assert!(is_task_file("tasks.md"));
        assert!(is_task_file("specs/002-feature/tasks.md"));
        assert!(!is_task_file("tasks.md.bak"));
        assert!(!is_task_file("docs/my-tasks.md"));
    }
}
