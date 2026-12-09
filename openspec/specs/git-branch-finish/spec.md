# git-branch-finish Specification

## Purpose
`git paw finish` is the last step of the manual loop: it integrates an agent branch into its target branch (fast-forward only by default, a merge commit only when asked), refuses branches with uncommitted or detached work, and then tears the agent's worktree and pane down safely.

## Requirements

### Requirement: git paw finish subcommand

The system SHALL provide `git paw finish <branch>` with an optional `--into <target>` and the mutually exclusive flags `--merge-commit` and `--ff-only`. It SHALL integrate `<branch>` into the target branch and then tear down the branch's agent. It SHALL run only from the repository's main working tree: invoked from inside a linked worktree it SHALL exit non-zero with a message naming the main working tree, and SHALL change nothing. `<branch>` SHALL exist as a local branch, otherwise the command SHALL exit non-zero and change nothing. The subcommand SHALL carry `about`, `long_about` with examples, and a `help` string on every flag.

#### Scenario: Finish from the main working tree integrates and tears down

- **GIVEN** an agent `feat/x` in the session whose worktree is clean and whose branch is ahead of the default branch by fast-forwardable commits
- **WHEN** the operator runs `git paw finish feat/x` from the main working tree
- **THEN** the default branch SHALL point at `feat/x`'s tip
- **AND** the agent's surface SHALL be closed, its worktree removed, and its entry dropped from the session

#### Scenario: Finish refuses to run inside a linked worktree

- **GIVEN** the current directory is inside the agent worktree of `feat/x`
- **WHEN** `git paw finish feat/x` runs
- **THEN** it SHALL exit non-zero naming the main working tree
- **AND** no ref, worktree or session entry SHALL change

#### Scenario: Unknown branch is refused

- **WHEN** the operator runs `git paw finish feat/ghost` and no local branch `feat/ghost` exists
- **THEN** the command SHALL exit non-zero and change nothing

#### Scenario: Conflicting policy flags are rejected

- **WHEN** the operator runs `git paw finish feat/x --merge-commit --ff-only`
- **THEN** argument parsing SHALL fail with a usage error

### Requirement: Finish refuses uncommitted or detached work

Before integrating, finish SHALL check the worktree in which `<branch>` is checked out, when there is one. It SHALL refuse, exiting non-zero without changing anything, when that worktree has uncommitted changes other than git-paw-managed files (the same managed-file rule as `git paw remove`'s uncommitted-work check), listing the offending files. It SHALL also refuse when that worktree's `HEAD` is not `<branch>`, for example while a rebase is in progress. Finish SHALL offer no option that discards uncommitted work.

#### Scenario: Dirty worktree is refused with the file list

- **GIVEN** `feat/x`'s worktree has an uncommitted change to `src/foo.rs`
- **WHEN** `git paw finish feat/x` runs
- **THEN** it SHALL exit non-zero listing `src/foo.rs`
- **AND** the target branch, the worktree and the session SHALL be unchanged

#### Scenario: Only git-paw-managed files is clean

- **GIVEN** `feat/x`'s worktree whose only uncommitted entry is `.git-paw/AGENTS.local.md`
- **WHEN** `git paw finish feat/x` runs
- **THEN** finish SHALL treat the worktree as clean and proceed

#### Scenario: Detached worktree is refused

- **GIVEN** `feat/x`'s worktree is in the middle of a rebase (its `HEAD` is detached)
- **WHEN** `git paw finish feat/x` runs
- **THEN** it SHALL exit non-zero stating the worktree is not on `feat/x`, and change nothing

### Requirement: Integration target resolution

The integration target SHALL be the `--into` branch when given, otherwise the repository's default branch resolved through the single default-branch resolver. A `--into` value that is not a valid branch name (per `git check-ref-format --branch`) or that equals `<branch>` SHALL be refused with a non-zero exit and no change. When the target branch does not exist, finish SHALL create it at `<branch>`'s tip, so the work is moved onto a fresh branch, and then tear down as for any successful integration.

#### Scenario: Default target is the default branch

- **GIVEN** a repository whose default branch is `master` and no `--into`
- **WHEN** `git paw finish feat/x` succeeds
- **THEN** `master` SHALL contain `feat/x`'s tip

#### Scenario: Missing target is created at the branch tip

- **GIVEN** no branch `pr/export` exists
- **WHEN** `git paw finish feat/x --into pr/export` runs on a clean worktree
- **THEN** `pr/export` SHALL exist pointing at `feat/x`'s tip
- **AND** the agent of `feat/x` SHALL be torn down

#### Scenario: Invalid or self target is refused

- **WHEN** `git paw finish feat/x --into feat/x` or `git paw finish feat/x --into "bad..name"` runs
- **THEN** finish SHALL exit non-zero and change nothing

### Requirement: Fast-forward-only integration by default

Unless the merge-commit policy is selected, finish SHALL integrate only by fast-forward: when the target is an ancestor of `<branch>` the target SHALL move to `<branch>`'s tip. When the target has commits that `<branch>` does not contain, finish SHALL refuse with exit code 3, a message naming the number of target commits missing from `<branch>` and suggesting to rebase `<branch>` onto the target or to pass `--merge-commit`, and SHALL change nothing. When `<branch>` is already contained in the target, finish SHALL report it as already integrated and proceed to teardown.

#### Scenario: Fast-forward succeeds

- **GIVEN** the target is an ancestor of `feat/x`
- **WHEN** `git paw finish feat/x` runs
- **THEN** the target SHALL point at `feat/x`'s tip and no merge commit SHALL be created

#### Scenario: Diverged branch is refused with exit 3

- **GIVEN** the target gained a commit after `feat/x` was cut
- **WHEN** `git paw finish feat/x` runs without `--merge-commit`
- **THEN** the process SHALL exit with code 3
- **AND** the message SHALL say the target has 1 commit not in `feat/x` and suggest rebasing or `--merge-commit`
- **AND** the target ref, the worktree and the session SHALL be unchanged

#### Scenario: Already-integrated branch only tears down

- **GIVEN** `feat/x`'s tip is already an ancestor of the target
- **WHEN** `git paw finish feat/x` runs
- **THEN** the target SHALL NOT move
- **AND** the output SHALL say the branch was already integrated, and the agent SHALL be torn down

### Requirement: Merge-commit integration is opt-in

The merge policy SHALL be read from `[finish] strategy` in `.git-paw/config.toml`, accepting `"ff-only"` (the default when the table or field is absent) and `"merge-commit"`. `--merge-commit` and `--ff-only` SHALL override the configured policy for that invocation. Under the merge-commit policy finish SHALL fast-forward when possible and otherwise create a merge commit whose parents are the target tip and `<branch>`'s tip. When the merge would conflict, finish SHALL refuse with exit code 3, name the conflicting paths, and leave the target, every checkout and the session unchanged. An existing config without `[finish]` SHALL load unchanged.

#### Scenario: Config selects merge commits

- **GIVEN** `[finish] strategy = "merge-commit"` and a target that diverged from `feat/x` without conflicts
- **WHEN** `git paw finish feat/x` runs
- **THEN** the target SHALL point at a new merge commit whose parents are the previous target tip and `feat/x`'s tip

#### Scenario: Flag overrides config

- **GIVEN** `[finish] strategy = "merge-commit"` and a diverged target
- **WHEN** `git paw finish feat/x --ff-only` runs
- **THEN** the process SHALL exit with code 3 and change nothing

#### Scenario: Conflicting merge is refused

- **GIVEN** the merge-commit policy and a target whose changes conflict with `feat/x` in `src/lib.rs`
- **WHEN** `git paw finish feat/x` runs
- **THEN** the process SHALL exit with code 3 naming `src/lib.rs`
- **AND** no merge commit, conflict marker or in-progress merge state SHALL remain anywhere

#### Scenario: Config without the finish table loads

- **GIVEN** a config file written before this change, with no `[finish]` table
- **WHEN** it is loaded
- **THEN** loading SHALL succeed and the policy SHALL resolve to `ff-only`

### Requirement: Integration leaves other checkouts consistent

When the target branch is checked out in some worktree (typically the main working tree), finish SHALL perform the integration in that worktree so its files follow the ref, and SHALL refuse with a non-zero exit, naming that worktree and its uncommitted files, when that worktree has uncommitted changes to tracked files. When the target is checked out nowhere, finish SHALL move the target ref with a compare-and-swap update against the tip it observed; if the ref moved in between, finish SHALL abort with a non-zero exit and change nothing. Finish SHALL never switch the branch checked out in any worktree, never force-update a ref, and never push.

#### Scenario: Target checked out at the root with a dirty checkout

- **GIVEN** the default branch is checked out in the main working tree, which has an uncommitted edit to `README.md`
- **WHEN** `git paw finish feat/x` runs
- **THEN** it SHALL exit non-zero naming the main working tree and `README.md`, and change nothing

#### Scenario: Target checked out at the root and clean

- **GIVEN** the default branch is checked out and clean in the main working tree
- **WHEN** `git paw finish feat/x` fast-forwards it
- **THEN** the main working tree's files SHALL match `feat/x`'s tip and its status SHALL be clean

#### Scenario: Target not checked out moves by compare-and-swap

- **GIVEN** `--into release` where `release` exists but is checked out in no worktree
- **WHEN** `git paw finish feat/x --into release` fast-forwards it
- **THEN** `release` SHALL point at `feat/x`'s tip and every worktree's checked-out branch SHALL be unchanged

### Requirement: Finished agent is torn down

After a successful integration (or an already-integrated branch), finish SHALL tear the agent down through the same per-worktree teardown `git paw remove` uses: close the agent's terminal surface when it belongs to the live session, drop its session entry under the session lock and rewrite the discovery file, run the configured `on_remove` hook, and remove the worktree. Finish SHALL delete `<branch>` only when git-paw created it and its tip is contained in the integration target; otherwise the branch SHALL be kept. Finish SHALL remove only worktrees recorded in the repository's git-paw session; a branch checked out in any other worktree SHALL be integrated and its worktree left in place with a note. Finish SHALL never remove the main working tree. When integration is refused or fails, no teardown step SHALL run.

#### Scenario: Created branch is deleted after integration

- **GIVEN** `feat/x` was created by git-paw
- **WHEN** `git paw finish feat/x --into pr/x` succeeds
- **THEN** `feat/x` SHALL be deleted, because its tip is contained in `pr/x`

#### Scenario: Pre-existing branch is kept

- **GIVEN** `feat/x` existed before the session started
- **WHEN** `git paw finish feat/x` succeeds
- **THEN** the worktree SHALL be removed and the branch `feat/x` SHALL remain

#### Scenario: Unmanaged worktree is left in place

- **GIVEN** `feat/y` is checked out in a worktree the operator created by hand, not recorded in the session
- **WHEN** `git paw finish feat/y` succeeds
- **THEN** the target SHALL contain `feat/y` and the hand-made worktree SHALL still exist
- **AND** the output SHALL say the worktree was left in place

#### Scenario: Refused integration tears nothing down

- **GIVEN** a diverged `feat/x` under the ff-only policy
- **WHEN** `git paw finish feat/x` exits with code 3
- **THEN** the agent's surface, worktree, session entry and branch SHALL all remain

### Requirement: Finish accepts an agent of a stopped session

Finish SHALL accept an agent recorded in a stopped session: the session file is present and no terminal session runs. It SHALL integrate the branch and tear the agent down as for a live session, with no surface to close. A missing terminal session SHALL NOT be an error or a warning.

#### Scenario: Finishing an agent after the session was stopped

- **GIVEN** a session with agent `feat/x` whose worktree is clean and fast-forwardable
- **AND** the session was stopped, so its session file remains and no terminal session runs
- **WHEN** the operator runs `git paw finish feat/x` from the main working tree
- **THEN** the default branch SHALL point at `feat/x`'s tip
- **AND** the worktree SHALL be removed and the entry dropped from the session file
- **AND** the command SHALL exit 0

### Requirement: Finish announces an advanced default branch

When finish moves the default branch and the session's broker is reachable, it SHALL publish one `agent.advanced-main` message from the root identity carrying the merged branch, the new tip (12-character abbreviated SHA), the default branch name as `base`, the merge time, and a one-line summary. An unreachable or absent broker SHALL produce a single warning line and SHALL NOT change the exit status. Integrating into any other target SHALL publish nothing.

#### Scenario: Live broker receives advanced-main

- **GIVEN** a session with a live broker
- **WHEN** `git paw finish feat/x` fast-forwards the default branch
- **THEN** the broker log SHALL contain one `agent.advanced-main` with `merged_branch = "feat/x"` and `base` equal to the default branch

#### Scenario: No broker does not fail finish

- **GIVEN** no reachable broker
- **WHEN** `git paw finish feat/x` succeeds
- **THEN** it SHALL print one warning that the broker could not be notified and exit 0

### Requirement: git paw finish reports its result as JSON

`git paw finish` SHALL accept `--json`. With it, the command SHALL follow the `cli-machine-output` contract and print one document containing `schema_version`, `target` (the integration target), `target_created` (whether finish created it), `strategy` (`"ff-only"` or `"merge-commit"`), `broker_notified` (whether an `agent.advanced-main` was published), and `branches`, an array with one entry per finished branch carrying `branch`, `outcome` (`"integrated"`, `"already_integrated"` or `"refused"`), `reason` (a string for `refused`, otherwise `null`), `target_tip` (the target's tip after the branch was processed), `worktree_removed`, and `branch_deleted`. An integration refused by the merge policy is a result, not a command failure: the document SHALL be printed with that branch's `outcome` `"refused"` and the process SHALL exit 3. Any other failure (exit 1) SHALL leave stdout empty with the error on stderr. Warnings that the human mode prints (an unreachable broker, an unmanaged worktree left in place) SHALL go to stderr. `--json` SHALL NOT add a prompt or change what finish does.

#### Scenario: finish --json reports an integration

- **GIVEN** a clean, fast-forwardable `feat/x` git-paw created
- **WHEN** `git paw finish feat/x --json` succeeds
- **THEN** stdout SHALL be one object with `schema_version` 1, the default branch as `target`, `target_created` false, `strategy` `"ff-only"`, and one `branches` entry with `branch` `"feat/x"`, `outcome` `"integrated"`, `reason` null, `target_tip` equal to `feat/x`'s tip, `worktree_removed` true and `branch_deleted` true

#### Scenario: A refused integration prints the document and exits 3

- **GIVEN** a diverged `feat/x` under the ff-only policy
- **WHEN** `git paw finish feat/x --json` runs
- **THEN** stdout SHALL be one object whose `branches` entry has `outcome` `"refused"` and a non-null `reason`
- **AND** the process SHALL exit 3

#### Scenario: A failed finish prints nothing on stdout

- **GIVEN** `feat/x`'s worktree has uncommitted changes
- **WHEN** `git paw finish feat/x --json` runs
- **THEN** stdout SHALL be empty, the error SHALL be on stderr, and the exit code SHALL be 1

### Requirement: Finish integrates an ordered queue of branches

`git paw finish` SHALL accept one or more branch names and SHALL process them strictly in the order given, each through the same preconditions, integration policy and teardown as a single-branch finish, against the target as advanced by the branches before it.

#### Scenario: Branches integrate in the given order

- **GIVEN** `feat/a` and `feat/b` both fast-forwardable onto the default branch in sequence (`feat/b` built on `feat/a`)
- **WHEN** the operator runs `git paw finish feat/a feat/b`
- **THEN** the default branch SHALL end at `feat/b`'s tip and both agents SHALL be torn down

Test: `tests/finish_queue_e2e.rs::a_queue_integrates_branches_in_the_given_order`

### Requirement: Verified selection builds the queue from broker status

With `--verified` and no branch names, the queue SHALL be every agent of the live session whose broker status resolves to the verified phase, in session order. `--verified` without a reachable broker SHALL exit non-zero and change nothing, and `--verified` combined with explicit branch names SHALL be a usage error.

#### Scenario: Verified selection

- **GIVEN** a live session with agents `feat/a` (verified), `feat/b` (working) and `feat/c` (verified)
- **WHEN** the operator runs `git paw finish --verified`
- **THEN** only `feat/a` then `feat/c` SHALL be processed

Test: `src/commands/finish/run_tests.rs::verified_selects_only_verified_agents_in_session_order`

#### Scenario: Verified selection needs a broker

- **GIVEN** no reachable broker
- **WHEN** the operator runs `git paw finish --verified`
- **THEN** the command SHALL exit non-zero and change nothing

Test: `src/commands/finish/run_tests.rs::verified_without_a_broker_exits_non_zero_and_changes_nothing`

### Requirement: A dirty worktree in a queue is skipped

In a queue (several branches, or `--verified`), a branch whose worktree has uncommitted changes SHALL be skipped untouched with that reason instead of stopping the queue. A single-branch finish SHALL keep refusing it as an error.

#### Scenario: A dirty worktree in a queue is skipped

- **GIVEN** a queue of `feat/a`, `feat/b`, `feat/c` where `feat/b`'s worktree has uncommitted changes
- **WHEN** the queue runs
- **THEN** `feat/b` SHALL be skipped untouched with its uncommitted changes kept
- **AND** `feat/c` SHALL still be processed and the process SHALL exit 3

Test: `src/commands/finish/run_tests.rs::a_dirty_worktree_in_a_queue_is_skipped_and_the_queue_continues`

### Requirement: Mechanical rebase only of provably disjoint branches

With `--rebase`, a branch the target cannot fast-forward to SHALL be rebased only when:

- No path changed on both sides since the merge base, and `git merge-tree` reports no conflict, except a checkbox-only `tasks.md`.
- Its worktree has no uncommitted tracked change.
- It is not published.
- A test command is configured.

Otherwise it SHALL be skipped untouched. A checkbox-only `tasks.md` differs from the merge base on both sides only by `- [ ]` becoming `- [x]` or `- [X]`.

#### Scenario: Disjoint branch is rebased and integrated

- **GIVEN** `feat/a` and `feat/b` cut from the same base, touching different files, and a configured test command that passes
- **WHEN** the operator runs `git paw finish --rebase feat/a feat/b`
- **THEN** `feat/a` SHALL fast-forward the target
- **AND** `feat/b` SHALL be rebased onto the new target, re-tested, and fast-forwarded
- **AND** the report SHALL mark `feat/b` as integrated after rebase

Test: `src/commands/finish/run_tests.rs::a_disjoint_branch_is_rebased_retested_and_integrated`

#### Scenario: Overlapping paths are skipped even when merge-tree is clean

- **GIVEN** `feat/a` and `feat/b` both edit `CHANGELOG.md` in non-conflicting hunks
- **WHEN** `git paw finish --rebase feat/a feat/b` runs
- **THEN** `feat/b` SHALL be skipped with the overlapping path named and SHALL NOT be rebased

Test: `src/commands/finish/run_tests.rs::the_queue_document_lists_every_branch_and_directive`

#### Scenario: No test command means no mechanical rebase

- **GIVEN** no `[orchestrator.gates] test_command` is configured
- **WHEN** `git paw finish --rebase feat/a feat/b` reaches a disjoint but non-fast-forwardable `feat/b`
- **THEN** `feat/b` SHALL be skipped with a reason stating no test command is configured to re-verify it

Test: `src/commands/finish/run_tests.rs::each_skipped_live_agent_gets_one_directive_naming_the_final_tip`, `src/commands/finish/plan.rs::skip_reasons_name_the_paths_and_the_missing_test_command`

#### Scenario: Uncommitted tracked managed files block the rebase

- **GIVEN** `feat/b` needs a rebase and its worktree has an uncommitted edit to a tracked file under `.git-paw/`
- **WHEN** the queue reaches `feat/b`
- **THEN** `feat/b` SHALL be skipped for uncommitted changes and the edit SHALL be kept

Test: `src/commands/finish/run_tests.rs::uncommitted_tracked_managed_files_block_the_rebase_and_survive`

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

Test: `src/commands/finish/run_tests.rs::adjacent_ticks_in_a_shared_tasks_md_are_rebased_as_their_union`

#### Scenario: A task file with a change other than ticks still skips

- **GIVEN** `feat/a` ticks a box in `tasks.md`, and `feat/b` ticks a box and also rewords a task line in the same file
- **WHEN** `git paw finish --rebase feat/a feat/b` reaches `feat/b`
- **THEN** `feat/b` SHALL be skipped with `tasks.md` named as an overlapping path and SHALL NOT be rebased

Test: `src/commands/finish/plan.rs::is_checkbox_only_accepts_only_ticks`, `src/commands/finish/plan.rs::the_prediction_filter_drops_only_checkbox_only_task_files`

#### Scenario: Unticking is not a checkbox-only change

- **GIVEN** a `tasks.md` whose branch side turns a `- [x]` back into `- [ ]`, while the target ticks another box
- **WHEN** the queue reaches the branch
- **THEN** the branch SHALL be skipped with `tasks.md` named and SHALL NOT be rebased

Test: `src/commands/finish/plan.rs::is_checkbox_only_accepts_only_ticks`

### Requirement: A live agent's surface is held through a mechanical rebase

When the branch belongs to a live agent, the rebase SHALL additionally require the agent's surface to be readable by a profile that detects a mid-response surface and not mid-response, and git-paw SHALL hold that surface's claim from before the rebase until the branch is integrated or restored. A running session that records the agent but whose surface cannot be found or read SHALL count as busy.

#### Scenario: Busy agent is skipped

- **GIVEN** `feat/b` needs a rebase and its agent's surface is mid-response
- **WHEN** the queue reaches `feat/b`
- **THEN** `feat/b` SHALL be skipped with reason "agent busy" and its worktree SHALL be untouched

Test: `src/commands/finish/run_tests.rs::a_busy_agent_is_skipped_with_its_worktree_untouched`

### Requirement: A mechanical rebase touches only its own branch

The rebase SHALL run in the branch's worktree with the user's `rebase.autoStash` and `rebase.updateRefs` settings turned off, and SHALL name the target as `refs/heads/<target>`, so it can neither carry uncommitted work into the rebase, move another local branch, nor rebase onto a same-named tag.

#### Scenario: User rebase settings and tags do not leak into the rebase

- **GIVEN** `rebase.autoStash` and `rebase.updateRefs` enabled, a stacked local branch at the rebased branch's tip, and a tag named like the target
- **WHEN** the queue rebases the branch
- **THEN** uncommitted changes SHALL refuse the rebase instead of being stashed, the stacked branch SHALL NOT move, and the branch SHALL be rebased onto the target branch

Test: `src/git.rs::queue_rebase_ignores_autostash_and_update_refs_config`, `src/git.rs::queue_rebase_targets_the_branch_not_a_same_named_tag`

### Requirement: A rebased branch is re-tested before the target moves

After a mechanical rebase the queue SHALL run the configured test command in the branch's worktree, SHALL kill it after 30 minutes as a failure, and SHALL integrate the branch only when it exits 0, and only as a fast-forward of the target to exactly the tested tip. The target SHALL NOT move for a branch whose re-test did not pass.

#### Scenario: Failing re-test restores the branch

- **GIVEN** a disjoint `feat/b` whose tests fail after rebasing onto the advanced target
- **WHEN** the queue processes `feat/b`
- **THEN** `feat/b` SHALL point at its pre-rebase tip with a clean worktree and no rebase in progress
- **AND** the target SHALL NOT include `feat/b`
- **AND** the report SHALL give the test failure as the skip reason

Test: `src/commands/finish/run_tests.rs::a_failing_retest_restores_the_branch_and_leaves_the_target`

#### Scenario: A target that moves during the re-test restores the branch

- **GIVEN** a disjoint `feat/b` whose test run commits to the target
- **WHEN** the queue processes `feat/b`
- **THEN** `feat/b` SHALL be back at its pre-rebase tip and skipped with the target having moved as its reason

Test: `src/commands/finish/run_tests.rs::a_target_that_moves_during_the_retest_restores_and_skips_the_branch`

### Requirement: A rebased branch is restored on every failure

Before rewriting a branch the queue SHALL print its pre-rebase tip. Every path after the rebase starts that does not end in the fast-forward SHALL return the branch and worktree to that tip with no rebase in progress; a restored failure is a skip, but an integration error stops the queue. The queue SHALL never reset a worktree with uncommitted tracked changes or past the rebased tip, and SHALL stop naming the tip instead.

#### Scenario: Failed rebase restores the branch

- **GIVEN** a rebase predicted clean that fails when run
- **WHEN** the queue processes the branch
- **THEN** the rebase SHALL be aborted, the branch SHALL be at its pre-rebase tip, and the branch SHALL be skipped

Test: `src/commands/finish/run_tests.rs::a_failed_rebase_restores_the_branch`

#### Scenario: An integration error after the re-test restores the branch

- **GIVEN** a disjoint `feat/b` whose test run dirties the target's checkout
- **WHEN** the queue tries to fast-forward the target to `feat/b`
- **THEN** the queue SHALL exit 1 with `feat/b` back at its pre-rebase tip, a clean worktree and no rebase in progress

Test: `src/commands/finish/run_tests.rs::an_integration_error_after_the_retest_restores_the_branch`

#### Scenario: Restore never resets over uncommitted tracked work

- **GIVEN** a rebased branch whose worktree gained uncommitted tracked changes, or moved past the rebased tip
- **WHEN** the queue restores it
- **THEN** nothing SHALL be reset and the error SHALL name the pre-rebase tip

Test: `src/git.rs::restore_refuses_to_reset_over_uncommitted_tracked_work`, `src/git.rs::restore_refuses_a_worktree_moved_past_the_rebased_tip`

### Requirement: Skipped agents receive one batched rebase directive

After a queue has processed every branch, each skipped branch belonging to a live agent SHALL get exactly one `agent.feedback` from the root identity naming the target, its final tip and the skip reason; all are published after the last branch, so each names the final tip. Without a reachable broker they SHALL be printed instead, without failing. A single-branch finish SHALL send no directive.

#### Scenario: One directive per skipped agent after the pass

- **GIVEN** a queue of `feat/a`, `feat/b`, `feat/c` where `feat/b` and `feat/c` are skipped
- **WHEN** the queue finishes
- **THEN** `feat/b` and `feat/c` SHALL each receive exactly one `agent.feedback`
- **AND** both SHALL name the same final target tip
- **AND** `feat/a` SHALL receive none

Test: `src/commands/finish/run_tests.rs::each_skipped_live_agent_gets_one_directive_naming_the_final_tip`

#### Scenario: Without a broker the directives are printed

- **GIVEN** a queue with a skipped live agent and no reachable broker
- **WHEN** the queue finishes
- **THEN** the directive SHALL be printed and listed in the `--json` document, and the exit status SHALL be unaffected

Test: `src/commands/finish/run_tests.rs::without_a_broker_the_directives_are_printed_and_reported`

#### Scenario: A single-branch refusal sends no directive

- **GIVEN** a live agent whose branch the target cannot fast-forward to
- **WHEN** the operator runs `git paw finish <branch>`
- **THEN** the command SHALL exit 3 and publish no `agent.feedback`

Test: `src/commands/finish/run_tests.rs::a_single_branch_refusal_sends_no_directive`

### Requirement: Queue report and exit status

The queue SHALL print one line per processed branch stating `integrated`, `integrated after rebase`, `already integrated`, or `skipped` with its reason. It SHALL exit 0 when every branch was integrated or already integrated, 3 when at least one branch was skipped and no error occurred, and 1 on an error. On an error the queue SHALL stop at that branch, keep every integration already made, and still print the lines for the branches it processed.

#### Scenario: Partial success exits 3

- **GIVEN** a queue where one branch integrates and one is skipped for overlapping paths
- **WHEN** the queue finishes
- **THEN** the process SHALL exit with code 3 and the report SHALL list both outcomes

Test: `src/commands/finish/run_tests.rs::the_queue_document_lists_every_branch_and_directive`

#### Scenario: An error stops the queue

- **GIVEN** a queue of three branches where the target's checkout becomes dirty before the second
- **WHEN** the queue reaches the second branch
- **THEN** it SHALL exit 1 naming the dirty checkout
- **AND** the first branch SHALL remain integrated and the third SHALL be untouched

Test: `src/commands/finish/run_tests.rs::an_error_stops_the_queue_keeps_earlier_integrations_and_reports_them`

### Requirement: The drive loop never integrates branches itself

The unattended drive loop SHALL NOT invoke the finish queue or otherwise move an integration target. Integrating branches SHALL remain a decision made outside the loop by the operator or the orchestrator.

#### Scenario: All workers verified does not trigger integration

- **GIVEN** an unattended session in which every worker reaches the verified phase
- **WHEN** the drive loop runs its sweep
- **THEN** no target branch SHALL move and no worktree SHALL be rebased by the loop

Test: `src/supervisor/drive.rs::all_workers_verified_does_not_trigger_integration`

### Requirement: Queue results extend the finish JSON document

With `--json`, a queue SHALL print the `cli-machine-output` finish document extended additively: `branches` holds one entry per processed branch in order; `outcome` may also be `"integrated_after_rebase"`, a skipped branch being `"refused"` with its reason; `directives` lists each published or printed directive with `branch` and `message`; and `error` is `null` or the message of the error that stopped the queue.

#### Scenario: Queue document lists every branch and directive

- **GIVEN** a queue of `feat/a` (fast-forward), `feat/b` (disjoint, rebased) and `feat/c` (overlapping, skipped) with a live broker
- **WHEN** `git paw finish --rebase --json feat/a feat/b feat/c` finishes
- **THEN** `branches` SHALL list `feat/a` `"integrated"`, `feat/b` `"integrated_after_rebase"`, `feat/c` `"refused"` with its overlap reason
- **AND** `directives` SHALL contain one entry for `feat/c`
- **AND** `error` SHALL be null and the process SHALL exit 3

Test: `src/commands/finish/run_tests.rs::the_queue_document_lists_every_branch_and_directive`

### Requirement: A queue stopped by an error still prints its document

With `--json`, a queue that exits 1 after processing at least one branch SHALL still print its document, listing a branch it changed and could not restore as `"refused"` with that reason. An error before any branch was processed SHALL leave stdout empty.

#### Scenario: A queue stopped mid-way still reports what it did

- **GIVEN** a queue whose second branch hits a dirty target checkout after the first integrated
- **WHEN** it runs with `--json`
- **THEN** stdout SHALL be the document with the first branch `"integrated"` and a non-null `error`
- **AND** the process SHALL exit 1

Test: `src/commands/finish/run_tests.rs::an_error_stops_the_queue_keeps_earlier_integrations_and_reports_them`

### Requirement: An interrupted rebase is restored

While a branch is being rebased and re-tested, SIGINT, SIGTERM or SIGHUP SHALL kill the test command's process group, return the branch to its pre-rebase tip and exit `128 +` the signal number. The fast-forward and every restore SHALL finish before the interrupt acts on them. A run killed outright SHALL be recoverable from the pre-rebase tip printed before the rebase.

#### Scenario: Ctrl-C during the re-test restores the branch

- **GIVEN** a disjoint `feat/b` whose test command is still running after its rebase
- **WHEN** the operator presses Ctrl-C
- **THEN** the test command SHALL be killed, `feat/b` SHALL be back at its pre-rebase tip with no rebase in progress, the target SHALL NOT include it, and the process SHALL exit 130

Test: `tests/finish_queue_e2e.rs::an_interrupt_during_the_retest_kills_the_test_and_restores_the_branch`

### Requirement: The integrated commit is the tested commit

A fast-forward SHALL move the target to the commit the integration plan named — for a rebased branch, the tested tip — and never to wherever the branch points when the move runs, also when the target is checked out. A branch moved by anything during its re-test SHALL NOT be integrated; when it moved past the rebased tip it SHALL NOT be reset either, but recorded as rebased and not restored, and SHALL get no rebase directive.

#### Scenario: A fast-forward lands the planned commit

- **GIVEN** a plan to fast-forward the checked-out target to a commit the branch has since moved past
- **WHEN** finish applies the plan
- **THEN** the target SHALL end at the planned commit

Test: `src/commands/finish/mod.rs::a_fast_forward_lands_the_planned_commit_even_if_the_branch_moved`, `src/git.rs::fast_forward_to_a_sha_lands_that_commit_not_the_branch_tip`

#### Scenario: A branch moved during the re-test is not integrated

- **GIVEN** a disjoint `feat/b` whose test command commits to it
- **WHEN** the queue processes `feat/b`
- **THEN** the target SHALL NOT move, the queue SHALL exit 1 reporting `feat/b` as rebased and not restored, and `feat/b` SHALL get no rebase directive

Test: `src/commands/finish/run_tests.rs::a_branch_moved_during_the_retest_is_reported_unrestored_without_a_directive`

### Requirement: Checkbox-only task-file conflicts are resolved as the union of ticks

When a mechanical rebase stops, git-paw SHALL continue only if every conflicted path is a `tasks.md` whose two sides each differ from their common version only by ticked boxes, writing the common version with every line ticked that either side ticked. Any other conflict SHALL abort and restore the branch, as for any failed rebase. Before the re-test, each such file SHALL equal the union of the branch's and the target's ticks, or the branch SHALL be restored and skipped.

#### Scenario: The rebased task file carries both sides' ticks

- **GIVEN** the target already integrated a branch that ticked `T019`, and `task/T020` ticked `T020` on the next line
- **WHEN** `git paw finish --rebase` rebases `task/T020`
- **THEN** the target's `tasks.md` after the fast-forward SHALL show both `T019` and `T020` as `- [x]`
- **AND** every other line of that file SHALL equal the merge base's line

Test: `src/commands/finish/run_tests.rs::adjacent_ticks_in_a_shared_tasks_md_are_rebased_as_their_union`, `src/git.rs::a_rebase_stopped_on_checkbox_ticks_continues_with_their_union`

#### Scenario: A conflict in another file during the rebase aborts and restores

- **GIVEN** a branch predicted clean whose rebase stops on a `tasks.md` checkbox conflict and on a conflict in a source file
- **WHEN** the queue rebases it
- **THEN** the rebase SHALL be aborted, the branch SHALL be at its pre-rebase tip with no rebase in progress, and the branch SHALL be skipped

Test: `src/git.rs::a_rebase_stopped_on_ticks_and_a_source_conflict_aborts_at_the_old_tip`

#### Scenario: A failing re-test after a union restores the branch

- **GIVEN** a branch whose only conflict is a checkbox-only `tasks.md` and a test command that fails on the rebased tip
- **WHEN** the queue rebases and re-tests it
- **THEN** the branch SHALL be returned to its pre-rebase tip and skipped
- **AND** the target SHALL NOT move

Test: `src/commands/finish/run_tests.rs::a_failing_retest_restores_the_branch_and_leaves_the_target`

#### Scenario: Classifier and union are exact

- **GIVEN** a base `tasks.md` and two versions of it
- **WHEN** each version is classified against the base
- **THEN** a version whose only changes turn `[ ]` into `[x]` or `[X]` SHALL be checkbox-only
- **AND** a version that unticks, rewords, adds, removes or reorders a line SHALL NOT be checkbox-only
- **AND** the union of two checkbox-only versions SHALL be the base with every line ticked that either version ticked

Test: `src/commands/finish/plan.rs::is_checkbox_only_accepts_only_ticks`, `src/commands/finish/plan.rs::union_ticks_keeps_every_tick_and_the_base_layout`
