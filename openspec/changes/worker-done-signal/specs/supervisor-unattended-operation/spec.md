## ADDED Requirements

### Requirement: The drive loop recognises a committed-idle worker

The drive loop SHALL treat a coding agent as committed-idle when, on one tick, its broker status is `committed`, its broker record lists no modified files, its pane shows an empty idle input box with no live prompt or turn in progress, no correction for it is pending, and its branch tip has not changed for `[drive] committed_idle_seconds`, counted from the later of its last `committed` artifact and its last observed tip change.

#### Scenario: A worker that is not committed-idle gets no nudge

- **GIVEN** each of: an agent at `committed` with modified files; an agent at `committed` whose pane shows a live prompt; an agent at `committed` for 120 seconds with the default window; an agent at `committed` with a pending correction; and an agent at `done`
- **WHEN** the drive loop evaluates them
- **THEN** none SHALL receive a committed-idle nudge or a `committed-idle` escalation

Test: `supervisor::drive::decide::tests::committed_idle_requires_every_condition`

### Requirement: A committed-idle worker is nudged once and escalated once

For each committed-idle agent, once per (agent, branch tip), the drive loop SHALL send one nudge through the usual submit-and-verify path asking it to run `broker.sh --agent <id> artifact` if its work is finished, and SHALL record one `committed-idle` escalation on the broker and in the exit summary. A new commit SHALL re-arm both. The escalation SHALL NOT spawn a headless orchestrator invocation and SHALL NOT count as progress.

#### Scenario: A committed, clean, idle worker is nudged once and escalated once

- **GIVEN** an agent whose broker status is `committed`, whose record lists no modified files, whose pane shows an empty idle input box, and whose tip has not moved for 301 seconds, with the default window
- **WHEN** the drive loop runs three more ticks with nothing changing
- **THEN** it SHALL send exactly one nudge to that agent's pane naming the `broker.sh --agent <id> artifact` invocation
- **AND** it SHALL record exactly one `committed-idle` escalation for that agent and tip

Test: `supervisor::drive::decide::tests::committed_idle_worker_is_nudged_and_escalated_once`

#### Scenario: A new commit re-arms the check

- **GIVEN** a committed-idle agent that was nudged at tip `A`
- **WHEN** it commits tip `B` and is then idle for the window again without publishing `done`
- **THEN** the loop SHALL send one more nudge and record one more escalation, for tip `B`

Test: `supervisor::drive::decide::tests::committed_idle_rearms_on_new_tip`

### Requirement: The drive loop never publishes done for a worker

The drive loop SHALL NOT publish `agent.artifact { status: "done" }`, `agent.verified` or any `agent.status` on a committed-idle agent's behalf. Only the worker itself signals that its change is complete.

#### Scenario: The loop never infers done

- **GIVEN** a committed-idle agent that has been nudged
- **WHEN** the agent stays idle for any number of further ticks
- **THEN** the drive loop SHALL NOT publish `agent.artifact { status: "done" }`, `agent.verified` or any `agent.status` for that agent
- **AND** the agent's broker status SHALL stay `committed`

Test: `supervisor::drive::decide::tests::committed_idle_never_publishes_on_the_workers_behalf`

### Requirement: The committed-idle window is configurable

`[drive] committed_idle_seconds` SHALL be an optional non-negative integer with a default of 300 seconds. `0` SHALL turn the committed-idle check off. A negative or non-integer value SHALL fail config validation with an error naming the key.

#### Scenario: A zero window turns the check off

- **GIVEN** `[drive] committed_idle_seconds = 0`
- **WHEN** an agent has been committed and idle for an hour
- **THEN** the loop SHALL send no committed-idle nudge and record no `committed-idle` escalation

Test: `supervisor::drive::decide::tests::committed_idle_zero_window_disables`

#### Scenario: An invalid window fails validation

- **GIVEN** `[drive] committed_idle_seconds = -5`
- **WHEN** the config is loaded
- **THEN** loading SHALL fail with an error naming `committed_idle_seconds`

Test: `config::tests::committed_idle_seconds_rejects_negative`
