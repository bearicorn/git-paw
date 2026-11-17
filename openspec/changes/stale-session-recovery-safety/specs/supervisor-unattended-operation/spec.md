## ADDED Requirements

### Requirement: A stale supervised session is recovered, then driven

When `git paw start --unattended` finds a supervised session whose receipt says `active` but whose terminal session is gone, it SHALL treat the session as stopped: recover it, take its drive-loop binding in supersede mode, and run a new loop. It SHALL NOT remove any worktree or branch. A loop still bound to the dead instance SHALL exit with outcome `session-torn-down` on its next tick without acting.

#### Scenario: Unattended start recovers and drives a stale session

- **GIVEN** a supervised session `paw-x` launched with `git paw start --unattended --specs a,b`, whose tmux server was then killed while agent `a`'s worktree had uncommitted changes
- **WHEN** `git paw start --unattended --specs a,b,c` runs in its repository
- **THEN** `paw-x` SHALL be recovered with one agent surface per recorded worktree, and no worktree for `c` SHALL be created
- **AND** agent `a`'s uncommitted files SHALL be byte-identical to before
- **AND** a drive loop SHALL run against `paw-x`

Test: `tests/unattended_drive_e2e.rs::unattended_recovers_a_stale_session_then_drives`

#### Scenario: The dead instance's loop yields to the recovered one

- **GIVEN** a drive loop L1 bound to `paw-x` that is still running after `paw-x`'s tmux server died
- **WHEN** `git paw start --unattended` recovers `paw-x` and binds a new loop L2
- **THEN** L1 SHALL exit with outcome `session-torn-down` on its next tick
- **AND** L1 SHALL send no keystroke to the recovered session
- **AND** L2 SHALL drive `paw-x`

Test: `tests/unattended_drive_e2e.rs::a_stale_rebind_supersedes_the_dead_loop`

## MODIFIED Requirements

### Requirement: The drive loop is bound to a specific session instance

The drive loop SHALL bind to the session instance it began driving, identified by a stable instance token, not only the session name. It SHALL exit, without acting, once that instance is purged, stopped, replaced by a newer session of the same name, or its terminal session is observed gone on two consecutive ticks. An indeterminate liveness probe SHALL NOT end the loop. The exit summary SHALL state why the loop exited.

#### Scenario: A purged session's drive loop does not drive the next same-named session

- **GIVEN** a running unattended drive loop bound to session `paw-x`
- **WHEN** `paw-x` is purged (or stopped) and a new `paw-x` session is later started
- **THEN** the original drive loop SHALL NOT send approvals or nudges to the new session's panes
- **AND** the original drive loop SHALL exit once its bound session instance is gone

#### Scenario: The loop keeps driving its own live session

- **GIVEN** a running drive loop bound to session `paw-x` that is still alive
- **WHEN** the loop ticks
- **THEN** it SHALL continue driving `paw-x` normally

#### Scenario: A loop whose terminal session died exits with the reason

- **GIVEN** a running drive loop bound to `paw-x` whose receipt still says `active`
- **WHEN** the tmux server hosting `paw-x` dies and the loop ticks twice
- **THEN** the loop SHALL exit with outcome `session-torn-down`
- **AND** the summary SHALL state that the tmux session `paw-x` no longer exists and name `git paw start --unattended` as the remedy
- **AND** the loop SHALL release its drive-loop binding
- **AND** the session receipt SHALL be unchanged

Test: `supervisor::drive::tests::a_gone_terminal_session_ends_the_loop_with_its_reason`; `tests/unattended_drive_e2e.rs::killing_the_tmux_server_ends_the_drive_loop`

#### Scenario: One gone reading does not end the loop

- **GIVEN** a running drive loop whose terminal probe reports the session gone on one tick and alive on the next
- **WHEN** the loop ticks
- **THEN** it SHALL keep driving the session

Test: `supervisor::drive::tests::a_single_gone_reading_does_not_end_the_loop`

#### Scenario: An indeterminate probe does not end the loop

- **GIVEN** a running drive loop whose terminal probe cannot run on several consecutive ticks
- **WHEN** the loop ticks
- **THEN** it SHALL NOT exit for that reason

Test: `supervisor::drive::tests::an_indeterminate_terminal_probe_does_not_end_the_loop`
