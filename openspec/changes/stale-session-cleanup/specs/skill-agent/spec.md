## ADDED Requirements

### Requirement: The orchestrator ends a session without purge

The orchestrator skill and the session-lifecycle guide SHALL say how to end a finished session without `git paw purge`: `git paw stop`, then `git paw remove <branch>` for each agent, then `git paw forget`. The skill SHALL tell the orchestrator not to run `purge` or add `--force` to `remove`, and to report to the operator when `remove` refuses a worktree with uncommitted changes.

#### Scenario: The skill ends a session with stop, remove and forget

- **WHEN** the orchestrator skill is inspected
- **THEN** it SHALL name `git paw stop`, `git paw remove <branch>` and `git paw forget`, in that order, as the way to end a finished session
- **AND** it SHALL NOT tell the orchestrator to run `git paw purge` for that

#### Scenario: The skill hands a refused remove to the operator

- **WHEN** the orchestrator skill's session-ending step is inspected
- **THEN** it SHALL say that when `git paw remove` refuses because of uncommitted changes, the orchestrator reports the branch to the operator and does not use `--force` or `purge`

#### Scenario: The guide names forget for an emptied stopped session

- **WHEN** the "Refilling an emptied session" section of `docs/src/user-guide/session-lifecycle.md` is inspected
- **THEN** it SHALL state that `git paw forget` drops a stopped session that records no agents when no new wave follows, and that it keeps every worktree and branch
