## ADDED Requirements

### Requirement: A failed start always names its cause

Whenever `git paw start` exits non-zero, in bare or coordinated mode, it SHALL print at least one `error:` line on stderr that names the cause. Deprecation and configuration warnings SHALL NOT count as that line.

#### Scenario: A coordinated start that fails names why

- **GIVEN** a coordinated start that fails at any step after the configuration loads (broker start-up, provisioning, pane attach, receipt write)
- **WHEN** `git paw start` exits non-zero
- **THEN** stderr SHALL contain an `error:` line naming the failed step

#### Scenario: Repeated launches never fail silently

- **GIVEN** the launch used by `e2e_supervisor_launch::launch_does_not_require_an_orchestrator_cli`
- **WHEN** it is run ten times in a row
- **THEN** every run SHALL succeed, or each failing run SHALL print an `error:` line naming its cause
