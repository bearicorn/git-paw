## MODIFIED Requirements

### Requirement: No-progress detection over a heartbeat window

The `sweep.sh` detector SHALL flag an agent as `no-progress` when its completed task-checkbox count AND its branch commit count are both unchanged across the no-progress window (default ~25 minutes, `[drive] no_progress_window_seconds`). It SHALL snapshot `(checkbox_count, commit_count, timestamp)` per agent; a first observation only records state. An agent whose broker status is `done` or `verified` SHALL NOT be flagged `no-progress`, and a `committed` agent classified `finished-idle` SHALL be reported as that instead. The flag is advisory and never terminates the agent.

#### Scenario: Both counters unchanged over the window triggers no-progress

- **GIVEN** an agent whose completed-checkbox count AND commit
  count are unchanged from a prior snapshot older than the
  no-progress window AND whose pane shows no stuck marker
- **WHEN** the next sweep evaluates the agent
- **THEN** the detector SHALL classify the agent as
  `no-progress` and publish the synthetic `agent.status` with
  `phase: "no-progress"`

#### Scenario: Movement in either counter is not no-progress

- **GIVEN** an agent whose commit count advanced (or whose
  completed-checkbox count advanced) since the prior snapshot
- **WHEN** the next sweep evaluates the agent
- **THEN** the detector SHALL NOT classify the agent as
  `no-progress`

#### Scenario: First observation only records state

- **GIVEN** an agent with no prior progress snapshot on file
- **WHEN** the sweep evaluates the agent
- **THEN** the detector SHALL record the current
  `(checkbox_count, commit_count, timestamp)` and SHALL NOT
  classify the agent as `no-progress` on this first observation

#### Scenario: A finished agent is never no-progress

- **GIVEN** an agent whose broker status is `done` or `verified`, whose counters are unchanged for longer than the no-progress window, and whose pane shows no stuck marker
- **WHEN** the sweep evaluates the agent
- **THEN** the detector SHALL print `not-stuck: <agent> (finished)`
- **AND** it SHALL publish nothing for the agent

Test: `tests/sweep_sh_stuck_detection.rs::finished_agent_is_not_no_progress`


## ADDED Requirements

### Requirement: sweep.sh classifies a committed, idle agent as finished-idle

The detector SHALL classify an agent as `finished-idle` when its broker status is `committed`, its pane's last non-blank lines show the CLI's idle input box, and its counters are unchanged across the no-progress window. The pane-marker shapes (stuck-on-prompt, stuck-stream-timeout, context-bloat) SHALL be evaluated first and SHALL win. The publish SHALL carry status `committed` and phase `finished-idle`, never `working`.

#### Scenario: Committed and idle past the window is finished-idle

- **GIVEN** an agent with broker status `committed`, an idle input box at the end of its pane, and counters unchanged for longer than the no-progress window
- **WHEN** the sweep evaluates the agent
- **THEN** the detector SHALL publish one `agent.status` with status `committed` and phase `finished-idle`
- **AND** it SHALL NOT classify the agent as `no-progress`

Test: `tests/sweep_sh_stuck_detection.rs::committed_idle_agent_is_finished_idle`

#### Scenario: A pane marker wins over finished-idle

- **GIVEN** an agent with broker status `committed` whose pane shows a permission prompt and whose last_seen is stale
- **WHEN** the sweep evaluates the agent
- **THEN** the detector SHALL classify it as stuck-on-prompt, not `finished-idle`

Test: `tests/sweep_sh_stuck_detection.rs::prompt_marker_wins_over_finished_idle`

#### Scenario: A committed agent still working is not finished-idle

- **GIVEN** an agent with broker status `committed` whose pane shows a turn in progress instead of an idle input box, with counters unchanged for longer than the no-progress window
- **WHEN** the sweep evaluates the agent
- **THEN** the detector SHALL NOT classify it as `finished-idle`
- **AND** it SHALL classify it as `no-progress`, as for any other busy agent

Test: `tests/sweep_sh_stuck_detection.rs::committed_busy_agent_is_not_finished_idle`

### Requirement: finished-idle is reported once per state change

The detector SHALL publish `finished-idle` for an agent once, and SHALL NOT publish it again while the agent stays in that state, whatever the dedup window. A change in either counter, or in the agent's broker status, SHALL end the state and re-arm the publish.

#### Scenario: A finished-idle agent is published once

- **GIVEN** an agent already published as `finished-idle`
- **WHEN** the sweep evaluates it again after more than the dedup window, with nothing changed
- **THEN** the detector SHALL publish nothing for that agent

Test: `tests/sweep_sh_stuck_detection.rs::finished_idle_is_published_once`

#### Scenario: A new commit re-arms finished-idle

- **GIVEN** an agent published as `finished-idle` whose commit count then rises
- **WHEN** the agent is again committed and idle with counters unchanged across the window
- **THEN** the detector SHALL publish `finished-idle` once more

Test: `tests/sweep_sh_stuck_detection.rs::finished_idle_rearms_after_counter_moves`

### Requirement: A deduplicated detection prints nothing

When the detector suppresses a publish because the same (agent, shape) was already published, it SHALL print nothing on stdout. With `--verbose`, it SHALL print one line on stderr naming the agent and shape.

#### Scenario: A repeated detection is silent

- **GIVEN** an agent published as `no-progress` within the current dedup window
- **WHEN** `sweep.sh detect-stuck` evaluates the agent again
- **THEN** its stdout SHALL contain no line for that agent

Test: `tests/sweep_sh_stuck_detection.rs::deduped_detection_prints_nothing`

#### Scenario: Verbose mode reports the suppressed detection on stderr

- **GIVEN** the same agent and dedup state
- **WHEN** `sweep.sh detect-stuck --verbose` evaluates the agent
- **THEN** stdout SHALL contain no line for that agent
- **AND** stderr SHALL contain exactly one line naming the agent and `no-progress`

Test: `tests/sweep_sh_stuck_detection.rs::verbose_reports_deduped_detection_on_stderr`

### Requirement: detect-stuck prunes progress snapshots of agents not in the session

Before it evaluates any pane, `sweep.sh detect-stuck` SHALL drop every `.git-paw/.sweep-progress` entry whose agent is not in the current session's discovery roster. When the roster cannot be read or is empty, it SHALL leave the file unchanged.

#### Scenario: A stale agent's snapshot is removed

- **GIVEN** a `.sweep-progress` file with entries for `feat-a` and `old-agent`, and a roster that lists only `feat-a`
- **WHEN** `sweep.sh detect-stuck` runs
- **THEN** the file SHALL keep the `feat-a` entry unchanged and SHALL NOT contain `old-agent`

Test: `tests/sweep_sh_stuck_detection.rs::detect_stuck_prunes_progress_of_agents_not_in_roster`

#### Scenario: An unreadable roster prunes nothing

- **GIVEN** a `.sweep-progress` file with entries and no readable roster
- **WHEN** `sweep.sh detect-stuck` runs
- **THEN** the file SHALL be unchanged

Test: `tests/sweep_sh_stuck_detection.rs::detect_stuck_keeps_progress_without_roster`

### Requirement: The orchestrator skill explains finished-idle

The bundled orchestrator skill's "Detecting stuck agents" section SHALL describe `finished-idle` as a worker that committed and went idle without publishing `done`, not as a stall. It SHALL tell the orchestrator to read the pane and either verify the committed work or ask the worker whether it is finished.

#### Scenario: Skill prose names finished-idle as not a stall

- **WHEN** the orchestrator skill's "Detecting stuck agents" section is read
- **THEN** it SHALL name `finished-idle`, say it is not a stall, and say what the orchestrator does next

Test: `tests/skill_stuck_shapes_prose.rs::skill_explains_finished_idle`
