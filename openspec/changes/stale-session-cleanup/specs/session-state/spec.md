## ADDED Requirements

### Requirement: git paw forget drops a stopped session that records no agents

`git paw forget` SHALL drop the current repository's session record when the session records no agents and the liveness probe confirms its terminal session is gone, whatever its receipt says. It SHALL remove the session file, the discovery file, the broker log, the AGENTS.md boot block and the post-rewrite hook, as purge does. It SHALL NOT delete a worktree or branch, nor signal a process.

#### Scenario: A stopped empty session is forgotten

- **GIVEN** a stopped session `paw-x` in the current repository whose roster lists no agents
- **WHEN** the user runs `git paw forget`
- **THEN** `paw-x`'s session file and per-repo discovery file SHALL no longer exist
- **AND** the output SHALL name `paw-x`
- **AND** the command SHALL exit 0

#### Scenario: Forget leaves branches and worktrees alone

- **GIVEN** a stopped session that records no agents, and a branch and a worktree that an earlier `git paw remove` kept
- **WHEN** the user runs `git paw forget`
- **THEN** that branch and that worktree SHALL be unchanged

#### Scenario: Forget with no session exits cleanly

- **GIVEN** the current repository has no session
- **WHEN** the user runs `git paw forget`
- **THEN** the command SHALL exit 0 with a message that there is no session to forget

#### Scenario: Forget touches only the current repository

- **GIVEN** a stopped empty session in the current repository and one in another repository
- **WHEN** the user runs `git paw forget`
- **THEN** only the current repository's session SHALL be dropped

### Requirement: git paw forget refuses a running session or one that records agents

`git paw forget` SHALL change nothing and exit non-zero when its terminal session is alive, when its liveness cannot be confirmed, or when it still records an agent. A refusal of a running session SHALL name `git paw stop`. A refusal over agents SHALL list each recorded branch with `git paw remove <branch>`.

#### Scenario: A running session is refused

- **GIVEN** an active session in the current repository that records no agents
- **WHEN** the user runs `git paw forget`
- **THEN** the session file SHALL be unchanged
- **AND** the command SHALL exit non-zero with a message naming `git paw stop`

#### Scenario: A stopped session with agents is refused

- **GIVEN** a stopped session whose roster lists `feat/a` and `feat/b`
- **WHEN** the user runs `git paw forget`
- **THEN** the session file and both worktrees SHALL be unchanged
- **AND** the command SHALL exit non-zero with a message naming `git paw remove feat/a` and `git paw remove feat/b`

#### Scenario: Unknown liveness is refused

- **GIVEN** a session whose terminal liveness cannot be confirmed, for example because the `tmux` binary is unavailable
- **WHEN** the user runs `git paw forget`
- **THEN** the session file SHALL be unchanged
- **AND** the command SHALL exit non-zero
