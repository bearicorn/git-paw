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
}
