## ADDED Requirements

### Requirement: start recovers a session whose terminal session is gone

When a session's receipt says `active` and the liveness probe shows its terminal session is gone, every `git paw start` path SHALL recover the session as it recovers a stopped one: rebuild its surfaces on the recorded worktrees and relaunch its agents. It SHALL NOT remove a worktree, delete a branch, or delete the receipt. Before recovering, it SHALL print a notice naming the session and saying it is being recovered.

#### Scenario: A stale session is recovered on its existing worktrees

- **GIVEN** a session `paw-x` whose receipt says `active`, whose tmux server was killed, and which records `feat/a` (a worktree with uncommitted changes) and `feat/b` (a branch with no commits)
- **WHEN** the user runs `git paw start`
- **THEN** `paw-x` SHALL be running with one agent surface per recorded worktree
- **AND** the uncommitted files in `feat/a`'s worktree SHALL be byte-identical to before
- **AND** branches `feat/a` and `feat/b` SHALL both still exist
- **AND** the receipt SHALL say `active`

Test: `tests/session_stale_hygiene.rs::start_recovers_a_stale_session_on_its_worktrees`

#### Scenario: The recovery notice names the session

- **GIVEN** a stale session `paw-x`
- **WHEN** the user runs `git paw start`
- **THEN** stderr SHALL contain a notice naming `paw-x`, its last-seen time when recorded, that its tmux session no longer exists, and that it is being recovered
- **AND** stderr SHALL NOT contain "removed stale session receipt"

Test: `tests/session_stale_hygiene.rs::start_on_a_stale_session_prints_the_recovery_notice`

#### Scenario: A launch selection is not applied to a recovered stale session

- **GIVEN** a stale session `paw-x` recording only `feat/a`
- **WHEN** the user runs `git paw start --branches feat/c`
- **THEN** `paw-x` SHALL be recovered with `feat/a` only
- **AND** stderr SHALL say the launch selection was not applied
- **AND** no worktree for `feat/c` SHALL be created

Test: `tests/session_stale_hygiene.rs::stale_recovery_ignores_the_launch_selection`

### Requirement: Only a confirmed purge removes a worktree with uncommitted changes

A git-paw command SHALL remove a worktree that has uncommitted changes (judged as `git paw remove` judges them, an unreadable worktree counting as dirty) only when the user confirmed it: `git paw purge` answered yes, `purge --force`, `purge --stale --force`, or `remove --force`. Any other teardown SHALL leave every worktree, branch and session file in place when one worktree is dirty, and SHALL report the dirty worktrees.

#### Scenario: An automatic teardown leaves a dirty session untouched

- **GIVEN** a session with two worktrees, one of which has an untracked file
- **WHEN** a teardown runs with the keep-dirty policy
- **THEN** both worktree directories, both branches and the session file SHALL still exist
- **AND** the result SHALL name the dirty worktree with its count of changed files

Test: `commands::purge::tests::keep_policy_leaves_a_dirty_session_untouched`

#### Scenario: An unreadable worktree counts as dirty

- **GIVEN** a session whose worktree status cannot be read
- **WHEN** a teardown runs with the keep-dirty policy
- **THEN** nothing SHALL be removed and the worktree SHALL be reported

Test: `commands::purge::tests::keep_policy_treats_an_unreadable_worktree_as_dirty`

#### Scenario: A clean session is torn down as before

- **GIVEN** a session whose worktrees have no uncommitted changes
- **WHEN** a teardown runs with the keep-dirty policy
- **THEN** its worktrees and receipt SHALL be removed, and its branches SHALL be kept or deleted by the unmerged-branch rules

Test: `commands::purge::tests::keep_policy_tears_down_a_clean_session`

### Requirement: The purge preview lists worktrees with uncommitted changes

Before `git paw purge` asks for confirmation, and before `purge --force` acts, it SHALL print every worktree that has uncommitted changes, with its branch, path and count of changed files, and say those changes will be lost. The confirmation SHALL default to no.

#### Scenario: The preview names a dirty worktree before the prompt

- **GIVEN** a session whose `feat/a` worktree has three modified files
- **WHEN** the user runs `git paw purge` and answers no
- **THEN** the output before the prompt SHALL name `feat/a`, its path and `3`
- **AND** the worktree, its files and the session SHALL be unchanged

Test: `tests/session_stale_hygiene.rs::purge_preview_lists_dirty_worktrees`

## MODIFIED Requirements

### Requirement: purge --stale flag

`git paw purge` SHALL accept a `--stale` flag that purges only sessions whose receipt is stale per the liveness probe. It SHALL scope the sweep to the current repository unless `--all-repos` is given. A session that is live, or whose liveness cannot be positively confirmed, SHALL never be purged. A stale session with a worktree that has uncommitted changes SHALL be skipped and listed unless `--force` is given.

#### Scenario: --stale is scoped to the current repository by default

- **GIVEN** a stale session belonging to the current repository AND a stale session belonging to a different repository
- **WHEN** the user runs `git paw purge --stale` (without `--all-repos`)
- **THEN** only the current repository's stale session's worktrees + branches + receipt SHALL be purged
- **AND** the other repository's session SHALL NOT be touched

#### Scenario: --stale never purges a live or liveness-indeterminate session

- **GIVEN** a live session (in the current or another repository), or a session whose liveness cannot be positively confirmed
- **WHEN** the user runs `git paw purge --stale` (with or without `--all-repos`)
- **THEN** that session SHALL NOT be purged

#### Scenario: --all-repos sweeps stale receipts across repositories

- **GIVEN** stale sessions belonging to multiple repositories
- **WHEN** the user runs `git paw purge --stale --all-repos`
- **THEN** every repository's stale session SHALL be purged
- **AND** every live session SHALL remain intact

#### Scenario: --stale with nothing stale exits cleanly

- **GIVEN** no stale receipts in scope
- **WHEN** the user runs `git paw purge --stale`
- **THEN** the command SHALL exit 0 with a "nothing to purge" message, and SHALL NOT touch any active session

#### Scenario: --stale + --force is well-defined

- **GIVEN** a stale receipt in the current repository whose worktree has uncommitted changes
- **WHEN** the user runs `git paw purge --stale --force`
- **THEN** the system SHALL purge it as `--stale` purges a clean stale session, uncommitted changes included
- **AND** a live or liveness-indeterminate session SHALL still not be purged

Test: `tests/session_stale_hygiene.rs::purge_stale_with_force_is_well_defined`

#### Scenario: --stale skips a stale session with uncommitted work

- **GIVEN** a stale session `paw-x` in the current repository whose `feat/a` worktree has an uncommitted file
- **WHEN** the user runs `git paw purge --stale`
- **THEN** `paw-x`'s worktrees, branches and receipt SHALL be unchanged
- **AND** the output SHALL name `paw-x`, `feat/a` and its changed-file count, and name `git paw start` and `git paw purge --stale --force`
- **AND** the command SHALL exit 0

Test: `tests/session_stale_hygiene.rs::purge_stale_skips_a_session_with_uncommitted_work`

## REMOVED Requirements

### Requirement: start invalidates stale receipts automatically

**Reason**: It made `git paw start` purge a stale session's worktrees and branches with no confirmation. In the v0.21 wave-1 dogfood (W1-07, 2026-11-17) that removed about 20 uncommitted files across two agents after a tmux server crash. Its scenario "Stale receipt is invalidated before launch" is the defect, so the requirement cannot be MODIFIED in place.

**Migration**: Replaced by *start recovers a session whose terminal session is gone*. "Active receipt is NOT invalidated" still holds through the reattach rules. "Notice text identifies the purged entry" becomes "The recovery notice names the session". To discard a stale session, run `git paw purge` (prompted) or `git paw purge --stale`.
