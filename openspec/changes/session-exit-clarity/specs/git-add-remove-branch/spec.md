## ADDED Requirements

### Requirement: Remove refuses to close a session's last pane

`git paw remove` SHALL refuse, before changing anything, when removing the named agent would close the session's last tmux pane. It SHALL exit non-zero and name `git paw stop` and `git paw purge` as the ways to end the session. When the session keeps another pane, such as a dashboard pane, the removal SHALL proceed as before.

#### Scenario: The last agent of a session without a dashboard is kept

- **GIVEN** a live session with one agent `feat/a` and no dashboard pane
- **WHEN** `git paw remove feat/a` is run
- **THEN** it SHALL exit non-zero with a message naming `git paw stop` and `git paw purge`
- **AND** the session, its pane, its worktree and its receipt entry SHALL be unchanged

#### Scenario: The last agent of a session with a dashboard can be removed

- **GIVEN** a live session with a dashboard pane and one agent `feat/a`
- **WHEN** `git paw remove feat/a` is run
- **THEN** the agent SHALL be removed
- **AND** the session SHALL stay live with its dashboard pane
