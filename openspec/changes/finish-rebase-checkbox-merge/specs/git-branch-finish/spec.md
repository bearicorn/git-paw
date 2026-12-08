## MODIFIED Requirements

### Requirement: Mechanical rebase only of provably disjoint branches

With `--rebase`, a queued branch the target cannot fast-forward to SHALL be rebased by git-paw only when all of these hold:

- No path changed on both sides since their merge base, other than a checkbox-only task file.
- `git merge-tree --write-tree` reports no conflict, other than in a checkbox-only task file.
- Its worktree has no uncommitted change to any tracked file, managed files included.
- It is not published: it has no upstream, and no remote-tracking ref holds any of its commits since the merge base.
- A test command is configured.

Otherwise it SHALL be skipped untouched.

A checkbox-only task file is a path whose file name is `tasks.md` and which, on both the branch and the target, differs from the merge base only by lines whose `- [ ]` became `- [x]` (or `- [X]`), all other text equal. Any other path changed on both sides, including `CHANGELOG.md` and lockfiles, SHALL still cause a skip.

#### Scenario: Disjoint branch is rebased and integrated

- **GIVEN** `feat/a` and `feat/b` cut from the same base, touching different files, and a configured test command that passes
- **WHEN** the operator runs `git paw finish --rebase feat/a feat/b`
- **THEN** `feat/a` SHALL fast-forward the target
- **AND** `feat/b` SHALL be rebased onto the new target, re-tested, and fast-forwarded
- **AND** the report SHALL mark `feat/b` as integrated after rebase

Test: `tests/finish_queue_e2e.rs::a_disjoint_branch_is_rebased_retested_and_integrated`

#### Scenario: Overlapping paths are skipped even when merge-tree is clean

- **GIVEN** `feat/a` and `feat/b` both edit `CHANGELOG.md` in non-conflicting hunks
- **WHEN** `git paw finish --rebase feat/a feat/b` runs
- **THEN** `feat/b` SHALL be skipped with the overlapping path named and SHALL NOT be rebased

Test: `tests/finish_queue_e2e.rs::overlapping_paths_are_skipped_even_when_merge_tree_is_clean`

#### Scenario: No test command means no mechanical rebase

- **GIVEN** no `[orchestrator.gates] test_command` is configured
- **WHEN** `git paw finish --rebase feat/a feat/b` reaches a disjoint but non-fast-forwardable `feat/b`
- **THEN** `feat/b` SHALL be skipped with a reason stating no test command is configured to re-verify it

Test: `tests/finish_queue_e2e.rs::no_test_command_means_no_mechanical_rebase`

#### Scenario: Uncommitted tracked managed files block the rebase

- **GIVEN** `feat/b` needs a rebase and its worktree has an uncommitted edit to a tracked file under `.git-paw/`
- **WHEN** the queue reaches `feat/b`
- **THEN** `feat/b` SHALL be skipped for uncommitted changes and the edit SHALL be kept

Test: `tests/finish_queue_e2e.rs::uncommitted_tracked_managed_files_block_the_rebase_and_survive`

#### Scenario: A published branch is not rebased

- **GIVEN** `feat/b` needs a rebase and has an upstream, or a remote-tracking ref holds one of its commits
- **WHEN** the queue reaches `feat/b`
- **THEN** `feat/b` SHALL be skipped as published and SHALL NOT be rebased

Test: `src/commands/finish/plan.rs::decide_rebase_rebases_only_when_every_precondition_holds`, `src/git.rs::a_branch_with_an_upstream_or_any_commit_on_a_remote_is_published`

#### Scenario: Ticks on adjacent lines of a shared tasks.md do not block the rebase

- **GIVEN** `task/T019` and `task/T020` cut from the same base, touching different source files, each ticking only its own adjacent line in `specs/002-feature/tasks.md`, and a configured test command that passes
- **WHEN** the operator runs `git paw finish --rebase task/T019 task/T020`
- **THEN** `task/T020` SHALL NOT be skipped for an overlapping or conflicting `tasks.md`
- **AND** the report SHALL mark `task/T020` as integrated after rebase

#### Scenario: A task file with a change other than ticks still skips

- **GIVEN** `feat/a` ticks a box in `tasks.md`, and `feat/b` ticks a box and also rewords a task line in the same file
- **WHEN** `git paw finish --rebase feat/a feat/b` reaches `feat/b`
- **THEN** `feat/b` SHALL be skipped with `tasks.md` named as an overlapping path and SHALL NOT be rebased

#### Scenario: Unticking is not a checkbox-only change

- **GIVEN** a `tasks.md` whose branch side turns a `- [x]` back into `- [ ]`, while the target ticks another box
- **WHEN** the queue reaches the branch
- **THEN** the branch SHALL be skipped with `tasks.md` named and SHALL NOT be rebased

## ADDED Requirements

### Requirement: Checkbox-only task-file conflicts are resolved as the union of ticks

When a mechanical rebase stops, git-paw SHALL continue only if every conflicted path is a `tasks.md` whose two sides each differ from their common version only by ticked boxes, writing the common version with every line ticked that either side ticked. Any other conflict SHALL abort and restore the branch, as for any failed rebase. Before the re-test, each such file SHALL equal the union of the branch's and the target's ticks, or the branch SHALL be restored and skipped.

#### Scenario: The rebased task file carries both sides' ticks

- **GIVEN** the target already integrated a branch that ticked `T019`, and `task/T020` ticked `T020` on the next line
- **WHEN** `git paw finish --rebase` rebases `task/T020`
- **THEN** the target's `tasks.md` after the fast-forward SHALL show both `T019` and `T020` as `- [x]`
- **AND** every other line of that file SHALL equal the merge base's line

#### Scenario: A conflict in another file during the rebase aborts and restores

- **GIVEN** a branch predicted clean whose rebase stops on a `tasks.md` checkbox conflict and on a conflict in a source file
- **WHEN** the queue rebases it
- **THEN** the rebase SHALL be aborted, the branch SHALL be at its pre-rebase tip with no rebase in progress, and the branch SHALL be skipped

#### Scenario: A failing re-test after a union restores the branch

- **GIVEN** a branch whose only conflict is a checkbox-only `tasks.md` and a test command that fails on the rebased tip
- **WHEN** the queue rebases and re-tests it
- **THEN** the branch SHALL be returned to its pre-rebase tip and skipped
- **AND** the target SHALL NOT move

#### Scenario: Classifier and union are exact

- **GIVEN** a base `tasks.md` and two versions of it
- **WHEN** each version is classified against the base
- **THEN** a version whose only changes turn `[ ]` into `[x]` or `[X]` SHALL be checkbox-only
- **AND** a version that unticks, rewords, adds, removes or reorders a line SHALL NOT be checkbox-only
- **AND** the union of two checkbox-only versions SHALL be the base with every line ticked that either version ticked
