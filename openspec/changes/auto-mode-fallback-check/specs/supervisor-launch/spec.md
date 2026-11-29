## ADDED Requirements

### Requirement: A worker launched at auto must start in auto mode

When a worker's resolved approval level is `auto` and its CLI's prompt profile declares an auto-mode status marker, `git paw start` and `git paw add` SHALL read the worker's ready screen within the launch deadline, and SHALL fail with an `error:` line when it shows another mode. The line SHALL name the worker, the mode it got, and the `[workers] approval` setting to change.

#### Scenario: A worker that falls back to manual fails the start

- **GIVEN** a Claude worker resolved to approval `auto`
- **WHEN** `git paw start` launches it and its ready screen shows `manual mode on`
- **THEN** start SHALL exit non-zero and stop the session it created
- **AND** stderr SHALL contain an `error:` line naming the worker, the mode `manual`, and the `[workers] approval` setting to change

Test: `commands::launch::tests::a_worker_that_falls_back_to_manual_fails_the_start`

#### Scenario: A worker in auto mode passes

- **GIVEN** a Claude worker resolved to approval `auto`
- **WHEN** its ready screen shows `auto mode on`
- **THEN** start SHALL succeed with no auto-mode warning

Test: `commands::launch::tests::a_worker_in_auto_mode_passes_the_check`

### Requirement: A failed auto-mode check undoes only what the command launched

When the auto-mode check fails, `git paw start` SHALL stop the session it created, and `git paw add` SHALL remove only the agent it added, leaving the session and its other agents running.

#### Scenario: Add removes only the agent it added

- **GIVEN** a live session and a Claude worker added at approval `auto`
- **WHEN** the added worker's ready screen shows `manual mode on`
- **THEN** `git paw add` SHALL exit non-zero, remove only that agent and leave the session and its other agents running

Test: `commands::add::tests::add_removes_only_an_agent_that_fell_back_to_manual`

### Requirement: An auto-mode check that cannot read the mode warns and continues

If no mode marker appears on a checked worker's screen before the launch deadline, the command SHALL continue and print one `warning:` line saying the auto-mode check could not run for that worker. A worker at another approval level, or of a family whose profile declares no marker, SHALL NOT be checked.

#### Scenario: An unreadable screen warns and continues

- **GIVEN** a Claude worker resolved to approval `auto`
- **WHEN** no mode marker appears on its screen before the launch deadline
- **THEN** start SHALL succeed
- **AND** stderr SHALL contain one `warning:` line saying the auto-mode check could not run for that worker

Test: `commands::launch::tests::an_unreadable_mode_warns_and_continues`
