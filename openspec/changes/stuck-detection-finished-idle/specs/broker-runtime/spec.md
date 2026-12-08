## MODIFIED Requirements

### Requirement: GET /status reports wave staleness

The broker SHALL record the time the wave last made progress and SHALL include in every `GET /status` response a `wave` object with `last_progress_unix_secs`, `idle_seconds`, `stall_threshold_seconds`, and `stalled` (true when the threshold is non-zero and `idle_seconds` exceeds it). Progress SHALL be a wave phase advancing or a branch tip moving, and nothing else. A wave phase advances when the broker accepts an `agent.status` whose status or phase differs from that agent's previously recorded values, an `agent.artifact`, an `agent.verified`, an `agent.feedback`, or an `agent.advanced-main`. The bundled stuck-detection helper's synthetic phases are the exception: a status whose `phase` begins `stuck` (`stuck-on-prompt`, `stuck-stream-timeout`) or is `context-bloat`, `no-progress`, `finished-idle` or `blocked-on-supervisor` is a report *about* a wave that is not moving, not a wave that is. Treating any of them as a phase advance would let the very detection of a stall reset the stall clock — plainest for `no-progress`, which says in its own name that nothing is progressing. A status that moves an agent *out* of one of those phases is an ordinary phase advance and does count. A branch tip moves when the watcher observes that an agent's worktree `HEAD` commit differs from the one it last observed. Every other accepted message or observation SHALL NOT be progress — in particular an `agent.status` that repeats the agent's recorded status and phase (whatever its modified-file set), an `agent.question` (including the drive loop's escalation of a live permission prompt and its re-escalation of a prompt it already escalated), an `agent.learning` (including the learnings the drive loop records for its own escalations), and a change to an agent's uncommitted modified-file set. A broker that has accepted no message SHALL report its start time as the last progress. Every other field of the `/status` response SHALL be unchanged.

#### Scenario: Repeated identical heartbeats are not progress

- **GIVEN** an agent whose last recorded status is `working` with no modified files, and a stall threshold of 60 seconds
- **WHEN** the agent re-publishes the identical `working` status every 10 seconds for 2 minutes and nothing else happens
- **THEN** `/status` SHALL report `stalled = true` and `idle_seconds` of at least 120

#### Scenario: A real event resets staleness

- **GIVEN** a wave reported `stalled = true`
- **WHEN** an agent publishes an `agent.artifact`
- **THEN** the next `/status` SHALL report `stalled = false` and an `idle_seconds` near 0

#### Scenario: A moved branch tip is progress

- **GIVEN** an agent whose worktree `HEAD` the watcher last observed at commit `A`
- **WHEN** the agent commits and the watcher observes `HEAD` at commit `B`
- **THEN** `last_progress_unix_secs` SHALL advance

#### Scenario: Uncommitted file churn is not progress

- **GIVEN** an agent whose recorded status is `working` and a stall threshold of 60 seconds
- **WHEN** the watcher observes the agent's modified-file set change several times over 2 minutes, with no commit and no status or phase change
- **THEN** `/status` SHALL report `stalled = true`

#### Scenario: The drive loop's own escalations and learnings are not progress

- **GIVEN** an `--unattended` session whose only agent sits on an unanswered live permission prompt, and a stall threshold of 60 seconds
- **WHEN** over 2 minutes the drive loop publishes the prompt's escalation as an `agent.question`, re-escalates it after its dedup window, and records `agent.learning` entries for it, while no agent's phase advances and no branch tip moves
- **THEN** `/status` SHALL report `stalled = true` and an `idle_seconds` of at least 120

#### Scenario: A stuck-detection alert is not progress

- **GIVEN** an agent recorded as `working` with no phase, and a stall threshold of 60 seconds
- **WHEN** over 2 minutes the stuck-detection helper publishes synthetic `agent.status` messages for it carrying each of its alert phases — `stuck-on-prompt`, `stuck-stream-timeout`, `context-bloat`, `no-progress`, `finished-idle` and `blocked-on-supervisor` — and nothing else happens
- **THEN** `/status` SHALL report `stalled = true` and an `idle_seconds` of at least 120

#### Scenario: An ordinary phase is still progress

- **GIVEN** an agent recorded as `working` with no phase
- **WHEN** it publishes an `agent.status` with a lifecycle phase such as `sweep` or `merge`
- **THEN** that SHALL count as a wave phase advancing

#### Scenario: Recovering from an alert phase is progress

- **GIVEN** an agent whose recorded phase is `stuck-on-prompt`
- **WHEN** it publishes an `agent.status` with no phase
- **THEN** that SHALL count as a wave phase advancing

#### Scenario: A zero threshold disables the flag

- **GIVEN** `[broker] wave_stall_minutes = 0`
- **WHEN** the wave has been idle for an hour
- **THEN** `/status` SHALL report `stalled = false` and SHALL still report `idle_seconds`

#### Scenario: A finished-idle alert is not progress

- **GIVEN** an agent recorded as `committed` with no phase, and a stall threshold of 60 seconds
- **WHEN** the stuck-detection helper publishes an `agent.status` for it with status `committed` and phase `finished-idle`, and nothing else happens for 2 minutes
- **THEN** `/status` SHALL report `stalled = true` and an `idle_seconds` of at least 120
- **AND** the agent's recorded status SHALL stay `committed`

Test: `broker::delivery::tests::a_finished_idle_alert_is_not_progress`
