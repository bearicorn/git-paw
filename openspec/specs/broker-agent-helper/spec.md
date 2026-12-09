# broker-agent-helper Specification

## Purpose
Provides bundled shell helpers (`broker.sh` for agents, `sweep.sh` for the supervisor) that wrap every agent→broker interaction — status, artifact, blocked, question, intent, poll, and the supervisor status/verified/feedback-gate verbs — so no participant hand-rolls a raw `curl …/publish`. The helpers discover the broker URL from config, shape all JSON internally, and are provisioned into each agent worktree at start/add time. The bundled `sweep.sh` helper additionally detects stuck-agent shapes from live pane capture plus broker heartbeats — stuck-on-prompt (including paste-buffer), no-progress, and blocked-on-supervisor — and publishes deduplicated synthetic `agent.status` messages, while gating its `approve <pane>` subcommand to re-confirm a live prompt before sending keys and to refuse pane 0; the supervisor skill names the helper as the canonical mechanism and forbids inline-bash reinvention.

## Requirements

### Requirement: Bundled agent-broker helper script

The system SHALL provide a bundled agent-side broker helper,
`assets/scripts/broker.sh`, that wraps every agent→broker `curl`
interaction the agent is allowed to make. The helper SHALL discover the
broker URL at runtime, in this order: a loopback `GIT_PAW_BROKER_URL`; a
`<repo>/.git-paw/config.toml` `[broker] port` (with `bind`, an unspecified
bind mapped to loopback) when it is a loopback URL; the loopback output of
`git paw __broker-url` run against the main working tree; then
`http://127.0.0.1:9119`, and SHALL shape all JSON payloads internally,
so callers pass only simple positional arguments. The helper SHALL be a
shell script — NOT a `git paw` subcommand.

#### Scenario: Helper discovers the broker URL from config

- **WHEN** `broker.sh` runs in a repo whose `.git-paw/config.toml`
  `[broker]` section sets a `port`
- **THEN** the helper SHALL target the configured `http://<bind>:<port>`
  broker URL rather than a hardcoded one

#### Scenario: Helper defaults the broker URL when config is absent

- **GIVEN** a repo with no `.git-paw/config.toml`, no `GIT_PAW_BROKER_URL`,
  and no `git paw` that answers
- **WHEN** `broker.sh` runs
- **THEN** it SHALL default the broker URL to `http://127.0.0.1:9119`

#### Scenario: A non-loopback address is never used

- **GIVEN** a pinned `[broker] bind = "192.168.1.5"`, or a `git paw __broker-url`
  answer that is not a loopback `http://host:port`
- **WHEN** a helper discovers the broker URL
- **THEN** it SHALL ignore that address with a warning and fall back to the
  next source

#### Scenario: Helper is a script, not a subcommand

- **WHEN** the agent→broker interaction surface is inspected
- **THEN** it SHALL be a script installed under `.git-paw/scripts/`
- **AND** the system SHALL NOT expose a `git paw publish` (or equivalent
  agent-publish) subcommand on the user-facing CLI

### Requirement: Helper publish subcommands

The bundled broker helpers SHALL expose publish subcommands covering the
broker events the boot block, coordination guidance, and supervisor
introspection require, so that NEITHER a coding agent NOR the supervisor
ever needs to hand-roll a raw `curl …/publish` call.

The agent-side `broker.sh` helper SHALL expose `status`, `artifact`,
`blocked`, `question`, and `intent`. The supervisor-side `sweep.sh` helper
SHALL expose `status-publish` (the supervisor `agent.status` verb),
`verified`, and `feedback-gate`. Each subcommand SHALL POST a well-formed
JSON `BrokerMessage` to `<broker-url>/publish` with the publishing agent's
id and the appropriate `payload`, shaping the JSON internally so callers
pass only simple positional/flag arguments. The agent id SHALL be resolved
from an explicit argument (the pre-expanded branch id the boot block passes)
or, absent one, from the current worktree branch; the supervisor verbs
publish as `agent_id = "supervisor"`.

The supervisor-side `sweep.sh status-publish` verb SHALL accept the FULL
`agent.status` payload the introspection taxonomy emits: a free-form
`message` plus an OPTIONAL `phase` label and an OPTIONAL structured `detail`
object. The verb SHALL preserve its plain form `status-publish <message…>`
(no `phase`, no `detail`) byte-for-byte, AND SHALL accept a rich form that
adds a `phase` and/or a `detail` JSON object. When `phase`/`detail` are
supplied the helper SHALL embed them in the published `agent.status` payload;
when they are absent the payload SHALL omit those keys (v0.5.0 wire shape).
A `detail` argument that does not parse to a JSON object SHALL be rejected
(non-zero exit, diagnostic on stderr) rather than published.

Because the bundled helpers cover the full `agent.status` surface (`phase` +
`detail`), the bundled supervisor and coordination skills SHALL route every
broker `agent.status` publish through the helper and SHALL NOT contain a raw
`curl …/publish` example whose body is an `agent.status`.

Each helper SHALL be invocable at a single stable path, so that a permission
rule scoped to that exact path can name it. Publishing through a helper SHALL
NOT require a broad `curl *` permission grant.

`broker.sh status` SHALL accept an optional `--activity <phrase>` before the
message and publish it as `payload.activity`; without it the payload SHALL omit
`activity`. `broker.sh intent` SHALL accept a repeatable
`--region <path>#<kind>=<value>` (`kind` one of `function`, `class`, `block`,
`range`; a `range` value is `<start>-<end>`) and publish that path as a region
object; a malformed region, or one containing a newline, SHALL be rejected
(non-zero exit, stderr) unpublished. The value SHALL be split at the last `#`
that opens a `<kind>=` marker, so a `#` inside the path or a block anchor is kept.

The `broker.sh intent` subcommand SHALL always publish a `valid_for_seconds`
field, because the broker requires it: when the caller supplies no TTL the
helper SHALL send a default of `900` seconds. Every publish subcommand of both
helpers SHALL check the broker's HTTP response: when the broker does not accept
the publish (any non-2xx status, or no response), the helper SHALL print the
broker's error to stderr and exit non-zero, and SHALL NOT report the publish as
done.

#### Scenario: status publishes agent.status

- **WHEN** `broker.sh status booting` is invoked
- **THEN** the helper SHALL POST an `agent.status` message to
  `/publish` with `payload.status = "working"`, the given message, and
  `modified_files = []`

#### Scenario: artifact publishes the code-less done fallback

- **WHEN** `broker.sh artifact` is invoked
- **THEN** the helper SHALL POST an `agent.artifact` message with
  `payload.status = "done"` and the `exports` and `modified_files`
  fields, using the same JSON shape as the prior raw-curl done fallback

#### Scenario: blocked publishes dependency information

- **WHEN** `broker.sh blocked <needs> <from>` is invoked
- **THEN** the helper SHALL POST an `agent.blocked` message whose
  `payload` carries the supplied `needs` and `from` values

#### Scenario: question publishes agent.question

- **WHEN** `broker.sh question "<text>"` is invoked
- **THEN** the helper SHALL POST an `agent.question` message whose
  `payload.question` is the supplied text

#### Scenario: intent publishes agent.intent

- **WHEN** `broker.sh intent <summary> <files> [valid_for_seconds]` is
  invoked
- **THEN** the helper SHALL POST an `agent.intent` message carrying the
  summary, the files the agent is about to touch, and a
  `valid_for_seconds` field (the supplied value, or the default)

#### Scenario: intent without a TTL is accepted by the broker

- **GIVEN** a running broker
- **WHEN** `broker.sh intent "wire auth" src/auth.rs` is invoked with no TTL
- **THEN** the published `agent.intent` SHALL carry `valid_for_seconds = 900`
- **AND** the broker SHALL accept it with `202`

#### Scenario: A rejected publish is not silent

- **GIVEN** a running broker that answers a publish with `400`
- **WHEN** a `broker.sh` or `sweep.sh` publish subcommand sends that publish
- **THEN** the helper SHALL exit non-zero
- **AND** SHALL print the broker's error to stderr

#### Scenario: status-publish plain form preserves the v0.5.0 shape

- **WHEN** `sweep.sh status-publish "merge orchestration complete"` is
  invoked with no phase or detail
- **THEN** the helper SHALL POST an `agent.status` message with
  `agent_id = "supervisor"`, `payload.status = "working"`,
  `payload.modified_files = []`, and `payload.message` set to the given
  text
- **AND** the published payload SHALL contain no `phase` key and no `detail`
  key

#### Scenario: status-publish carries a phase and a structured detail

- **WHEN** `sweep.sh status-publish --phase audit --detail '{"branch":"feat/auth","audit_step":"tests"}' "auditing feat/auth"` is invoked
- **THEN** the helper SHALL POST an `agent.status` message with
  `agent_id = "supervisor"`, `payload.phase = "audit"`, and a
  `payload.detail` object whose `branch` is `"feat/auth"` and whose
  `audit_step` is `"tests"`
- **AND** `payload.message` SHALL be the supplied text

#### Scenario: status-publish rejects a non-object detail argument

- **WHEN** `sweep.sh status-publish --phase audit --detail 'not-json' "msg"`
  is invoked
- **THEN** the helper SHALL exit non-zero and emit a diagnostic on stderr
- **AND** SHALL NOT POST an `agent.status` carrying a string or null
  `detail`

#### Scenario: supervisor skill contains no raw agent.status curl

- **WHEN** the bundled `supervisor.md` is scanned for `curl …/publish`
  examples
- **THEN** no `/publish` example body SHALL be an `agent.status`
  (`"type":"agent.status"`)
- **AND** every documented supervisor `agent.status` emission — boot
  self-register, each phase-taxonomy example, the audit example, the
  `checkpoint` example, and the final-summary status — SHALL use
  `sweep.sh status-publish`

#### Scenario: rich status-publish needs no broad curl grant

- **GIVEN** a supervisor invoking the bundled helper at its stable path
  `.git-paw/scripts/sweep.sh`
- **WHEN** the supervisor publishes a phase-tagged `agent.status` via
  `sweep.sh status-publish --phase <p> --detail '<obj>' "<msg>"`
- **THEN** the invocation SHALL begin with that stable helper path, so a
  permission rule scoped to the exact path can name it
- **AND** no broad `curl *` grant SHALL be required to publish the status

#### Scenario: status carries an activity phrase

- **WHEN** `broker.sh status --activity "running the test suite" "checking gates"` is invoked
- **THEN** the published `agent.status` SHALL carry `payload.activity = "running the test suite"`
  and `payload.message = "checking gates"`
- **AND** `broker.sh status booting` SHALL publish a payload with no `activity` key

Test: `tests/helper_publish_contract.rs::status_carries_an_activity_phrase_only_when_given`

#### Scenario: intent carries declared regions

- **WHEN** `broker.sh intent "harden token checks" src/a.rs --region 'src/a.rs#function=validate_token' --region 'src/a.rs#range=10-40'` is invoked
- **THEN** the published `payload.files` SHALL contain one object with `path = "src/a.rs"` and two
  regions: `{kind: "function", name: "validate_token"}` and
  `{kind: "range", start_line: 10, end_line: 40}`
- **AND** a file listed without a `--region` SHALL stay a bare path string

Test: `tests/helper_publish_contract.rs::intent_carries_declared_regions`

#### Scenario: a malformed region is refused

- **WHEN** `broker.sh intent "x" src/a.rs --region 'src/a.rs#loop=foo'` is invoked
- **THEN** the helper SHALL exit non-zero with a diagnostic on stderr
- **AND** SHALL NOT publish anything

Test: `tests/helper_publish_contract.rs::a_malformed_region_is_refused_unpublished`

#### Scenario: a region containing a newline is refused

- **WHEN** `broker.sh intent` is given a `--region` value containing a newline
- **THEN** the helper SHALL exit non-zero naming the newline and SHALL NOT publish anything

Test: `tests/helper_publish_contract.rs::malformed_region_newline_and_poll_cursor_are_refused`

#### Scenario: a region whose path contains # splits at the kind marker

- **WHEN** `broker.sh intent docs docs/c#.md --region 'docs/c#.md#block=## Setup'` is invoked
- **THEN** the published file SHALL be `docs/c#.md` with region `{kind: "block", anchor: "## Setup"}`

Test: `tests/helper_publish_contract.rs::a_region_path_containing_a_hash_keeps_it`

### Requirement: Helper poll subcommand

The `broker.sh` helper SHALL expose a `poll` subcommand that performs a
read of the agent's own broker inbox so the agent can observe peer
artifacts and any feedback/inbox messages routed to it. The read SHALL
target `GET <broker-url>/messages/<agent-id>` and SHALL accept an
optional `since` cursor. After the messages it SHALL print a
`last_seq: <n>` line carrying the broker's `last_seq`, so the agent can pass
it as the next `since` without reading the raw response. A `since` cursor that
is not a non-negative integer SHALL be rejected (non-zero exit, stderr) before
any request is made.

#### Scenario: poll reads the agent inbox

- **WHEN** `broker.sh poll` is invoked for an agent
- **THEN** the helper SHALL issue a `GET` against
  `<broker-url>/messages/<agent-id>` and emit the returned messages

#### Scenario: poll honours a since cursor

- **WHEN** `broker.sh poll <n>` is invoked
- **THEN** the request SHALL include `since=<n>` so only messages newer
  than the cursor are returned

#### Scenario: poll prints the next cursor

- **GIVEN** a broker whose `/messages/<agent-id>` response carries `last_seq = 7`
- **WHEN** `broker.sh poll` is invoked
- **THEN** its output SHALL end with the line `last_seq: 7`

Test: `tests/helper_publish_contract.rs::poll_prints_the_next_cursor`

#### Scenario: poll refuses a non-numeric cursor

- **WHEN** `broker.sh poll abc` (or any cursor that is not a non-negative integer) is invoked
- **THEN** the helper SHALL exit non-zero with a diagnostic and SHALL NOT query the broker

Test: `tests/helper_publish_contract.rs::malformed_region_newline_and_poll_cursor_are_refused`

### Requirement: Helper convention discipline

The `broker.sh` helper SHALL avoid the stdin-claiming
`interpreter - <<` heredoc shape (e.g. `python3 - <<'PY'`), passing any
embedded interpreter script via `-c "$(cat <<'EOF' … EOF)"` so an
upstream pipe's stdin is never swallowed. A convention test SHALL fail
if such a shape is reintroduced, identifying the offending line.

#### Scenario: No stdin-claiming heredoc shape in the helper

- **WHEN** the `broker.sh` convention test scans the script body
- **THEN** it SHALL report no `interpreter - <<` (e.g. `python3 - <<`)
  occurrence on a non-comment line

#### Scenario: Reintroduced heredoc shape fails the test

- **GIVEN** a synthetic script body containing a `python3 - <<'PY'`
  block
- **WHEN** the convention scanner runs against it
- **THEN** it SHALL flag the offending shape and identify the line

### Requirement: Helpers provisioned into agent worktrees

`git paw start` and `git paw add` SHALL provision the bundled skill packages an agent uses into that agent's worktree at `.git-paw/skills/<package>/` — each package's rendered `SKILL.md` and its helper scripts — together with the helpers' compatibility copies at `.git-paw/scripts/`, making them present and executable before the agent boots, so the agent never has to hand-copy a helper from the source tree. This SHALL hold on every launch path that creates an agent worktree — the supervisor launch, the bare launch, the spec-driven launch with or without supervisor mode, and `git paw add` — since an agent's need for the helper does not depend on how its session was started. The set of packages SHALL be the worktree package selection (`coordination` whenever the broker is enabled; `docs-fetch` whenever `docs_base_url` is configured, mirroring the docs-fetch skill's injection gate), and the same selection SHALL govern which skills are injected into that agent's managed block. The scripts SHALL be sourced from the binary's embedded package registry (matching the running binary's version), and provisioning SHALL be idempotent — attaching to a fresh or reused worktree (re)writes any package file that is missing or differs rather than failing.

#### Scenario: start provisions the broker helper into each worktree

- **GIVEN** a supervisor session with the broker enabled
- **WHEN** `git paw start` sets up an agent's worktree
- **THEN** `<worktree>/.git-paw/skills/coordination/scripts/broker.sh` exists and is executable before the agent's boot prompt is submitted
- **AND** `<worktree>/.git-paw/scripts/broker.sh` exists as its byte-identical compatibility copy
- **AND** the agent does not need to copy the helper from the source tree

Test: `tests/worktree_helper_provisioning.rs::supervisor_launch_provisions_broker_helper_into_each_worktree`, `init::tests::provision_writes_executable_broker_helper_when_broker_enabled`

#### Scenario: A bare launch provisions the helper

- **GIVEN** a broker-enabled session launched with `git paw start --branches <branch>` (no supervisor mode, no specs)
- **WHEN** the agent worktrees are set up
- **THEN** each worktree's `.git-paw/skills/coordination/scripts/broker.sh` exists and is executable before that agent's pane is launched

Test: `tests/worktree_helper_provisioning.rs::bare_launch_provisions_broker_helper_into_each_worktree`

#### Scenario: A spec-driven launch without supervisor mode provisions the helper

- **GIVEN** a broker-enabled session launched with `--specs` and no supervisor mode
- **WHEN** the agent worktrees are set up
- **THEN** each worktree's `.git-paw/skills/coordination/scripts/broker.sh` exists and is executable before that agent's prompt is submitted
- **AND** no agent needs to copy the helper in order to publish its first status

Test: `tests/worktree_helper_provisioning.rs::spec_driven_launch_provisions_broker_helper_into_each_worktree`

#### Scenario: add provisions the helper into a mid-session worktree

- **WHEN** `git paw add <branch>` attaches a new agent worktree to a broker-enabled session
- **THEN** that worktree's `.git-paw/skills/coordination/` package exists with an executable `scripts/broker.sh`, identical to a start-time agent's

Test: `tests/worktree_helper_provisioning.rs::add_provisions_broker_helper_into_the_new_worktree`

#### Scenario: docs-fetch helper provisioned only when configured

- **WHEN** an agent worktree is set up in a project that has configured `docs_base_url`
- **THEN** `<worktree>/.git-paw/skills/docs-fetch/scripts/docs-fetch.sh` is provisioned alongside the coordination package, with its compatibility copy `<worktree>/.git-paw/scripts/docs-fetch.sh`
- **AND** when `docs_base_url` is unset, neither the docs-fetch package nor `<worktree>/.git-paw/scripts/docs-fetch.sh` is provisioned

Test: `init::tests::provision_writes_docs_fetch_only_when_configured`, `tests/worktree_helper_provisioning.rs::re_attaching_a_surviving_worktree_refreshes_the_helper`

#### Scenario: The docs-fetch skill is injected on every launch path that provisions it

- **GIVEN** a broker-enabled project that has configured `docs_base_url`
- **WHEN** an agent worktree is set up by the bare launch, the spec-driven launch, the supervisor launch or `git paw add`
- **THEN** that agent's managed block carries the docs-fetch skill alongside the coordination skill

Test: `tests/worktree_helper_provisioning.rs::bare_launch_provisions_broker_helper_into_each_worktree`, `tests/worktree_helper_provisioning.rs::spec_driven_launch_provisions_broker_helper_into_each_worktree`, `tests/worktree_helper_provisioning.rs::supervisor_launch_provisions_broker_helper_into_each_worktree`, `tests/worktree_helper_provisioning.rs::add_provisions_broker_helper_into_the_new_worktree`

#### Scenario: provisioning is idempotent and version-matched

- **WHEN** an agent worktree that already contains `.git-paw/skills/` is re-attached (a repeat `start`/`add`)
- **THEN** the packages and compatibility copies are refreshed from the running binary's embedded registry without error, so a worktree's helpers match the binary that launched the session

Test: `init::tests::provision_is_idempotent_and_refreshes_stale_helper`, `tests/worktree_helper_provisioning.rs::re_attaching_a_surviving_worktree_refreshes_the_helper`

### Requirement: sweep.sh detects stuck-on-prompt agents

The bundled `assets/scripts/sweep.sh` helper SHALL detect a
"stuck on prompt" state for each agent pane by inspecting
recent `tmux capture-pane` output. The helper SHALL flag a
pane as stuck when its capture contains documented prompt
markers AND the agent's broker `last_seen_seconds` has not
advanced for more than 30 seconds. Prompt markers SHALL be matched
case-insensitively, as the compiled detectors match them, and the
result SHALL NOT depend on whether the markers were sourced from
the git-paw binary or from the helper's built-in fallback: the
profile stores markers in a normalised case, so a case-sensitive
match against the binary-sourced set silently misses prompts whose
on-screen text is capitalised differently.

#### Scenario: Permission prompt with stale heartbeat is detected

- **GIVEN** an agent whose pane shows `Do you want to
  proceed?` (or equivalent permission-prompt pattern) AND
  whose broker last_seen has not advanced for 45 seconds
- **WHEN** the next sweep iteration runs
- **THEN** the helper SHALL classify the pane as
  stuck-on-prompt

#### Scenario: Permission prompt with fresh heartbeat is not stuck

- **GIVEN** an agent whose pane shows a permission prompt AND
  whose last_seen is 5 seconds old
- **WHEN** the sweep runs
- **THEN** the helper SHALL NOT yet classify the pane as
  stuck (the heartbeat may have caught it pre-stall)

#### Scenario: Paste-buffer stall is detected

- **GIVEN** an agent whose pane shows `Pasted text #N` (the
  Claude paste-buffer indicator) AND whose last_seen is
  stale
- **WHEN** the sweep runs
- **THEN** the helper SHALL classify the pane as
  stuck-on-prompt with a `detail` annotation indicating the
  paste-buffer variant

#### Scenario: Binary-sourced markers detect a capitalised prompt

- **GIVEN** a git-paw binary resolvable on `PATH`, so the helper sources its prompt markers from it
- **AND** an agent whose pane shows `Do you want to proceed?` with a numbered option list and no other approval text, AND whose last_seen is stale
- **WHEN** the sweep runs
- **THEN** the helper SHALL classify the pane as stuck-on-prompt

#### Scenario: Marker source does not change the verdict

- **WHEN** the same capture is evaluated once with the binary-sourced markers and once with the helper's built-in fallback markers
- **THEN** both evaluations SHALL produce the same classification

### Requirement: Synthetic agent.status publish on detection

The bundled `sweep.sh` SHALL publish a synthetic
`agent.status` broker message with `phase: "stuck-on-prompt"`
(per [[broker-watcher-and-state]] phase enum) for each
detected stuck-on-prompt agent. The published message SHALL
carry a `detail.captured_prompt` field containing the first
~200 characters of the pane capture so dashboard + MCP
consumers can surface the specific prompt.

#### Scenario: Synthetic publish reaches the broker

- **GIVEN** a detected stuck-on-prompt agent
- **WHEN** the helper publishes
- **THEN** the broker SHALL accept the `agent.status` message
  with `phase: "stuck-on-prompt"` and the documented detail
  fields, and the dashboard SHALL render the supervisor row
  (or the agent row) accordingly

#### Scenario: Dedup prevents spam on repeated detection

- **GIVEN** an agent that remains stuck across multiple
  sweep iterations
- **WHEN** the helper detects the stuck state on iteration N
  AND iteration N+1
- **THEN** the helper SHALL publish only on the first
  detection in the current stuck window; repeated detections
  SHALL NOT produce duplicate broker messages

### Requirement: Supervisor skill directs LLM to use sweep.sh

The bundled `assets/agent-skills/supervisor.md` SHALL include
a "Detecting stuck agents" section that names
`.git-paw/scripts/sweep.sh` (the bundled helper installed by
`git paw init`) as the canonical detection mechanism and
SHALL forbid LLMs from writing inline-bash signature-dedup
monitors as substitutes. The section SHALL document all
detected stuck shapes — stuck-on-prompt, stuck-stream-timeout,
context-bloat, no-progress, and blocked-on-supervisor — and
SHALL state the read-pane-before-classifying rule so the LLM
does not declare an agent idle from counts alone.

#### Scenario: Skill prose names the bundled helper

- **WHEN** supervisor.md is inspected
- **THEN** the "Detecting stuck agents" section SHALL name
  the bundled helper's path explicitly and document the
  helper's stuck-detection behaviour for all five shapes

#### Scenario: Skill prose forbids inline-bash reinvention

- **WHEN** the same section is read
- **THEN** the prose SHALL include explicit language
  forbidding inline-bash signature-dedup monitors, with the
  rationale that ad-hoc dedup eats repeat-pattern prompts
  (see v0.6.0 dogfood bug 9)

#### Scenario: Skill prose states the read-pane rule

- **WHEN** the "Detecting stuck agents" section is read
- **THEN** the prose SHALL state that an idle-looking agent
  is classified by reading its live pane, and that a
  prompt-blocked agent SHALL be treated as blocked-on-prompt
  rather than no-progress

### Requirement: Stack-agnostic phrasing in the skill section

The new "Detecting stuck agents" section SHALL pass the
no-language-leak audit from [[lang-agnostic-assets]].

#### Scenario: No-leak audit passes against the new section

- **WHEN** the no-leak audit runs against the updated
  `supervisor.md`
- **THEN** the audit SHALL pass on the rendered skill
  across all supported spec backends

### Requirement: Detector reads live pane state before classifying no-progress

The `sweep.sh` detector SHALL read each agent's live pane
capture and evaluate the pane-marker shapes (stuck-on-prompt,
stuck-stream-timeout, context-bloat) BEFORE it evaluates the
no-progress heuristic. An agent whose pane shows a permission
or paste-buffer marker SHALL be classified as stuck-on-prompt
(routing to the approval path) and SHALL NOT be classified as
no-progress, even when its progress counters are unchanged.
The detector SHALL NOT classify an idle-looking agent from
branch-tip or uncommitted-file counts alone.

#### Scenario: Prompt-blocked agent is classified blocked, not no-progress

- **GIVEN** an agent whose pane shows a permission prompt AND
  whose task-checkbox count and commit count are unchanged
  across the no-progress window
- **WHEN** the detector classifies the pane
- **THEN** the agent SHALL be classified as stuck-on-prompt
- **AND** the agent SHALL NOT be classified as no-progress

#### Scenario: Idle-looking agent with no marker falls through to no-progress

- **GIVEN** an agent whose pane shows no permission, paste,
  stream-timeout, or context-bloat marker
- **WHEN** the detector classifies the pane
- **THEN** the detector SHALL proceed to evaluate the
  no-progress heuristic for that agent rather than declaring
  it stuck-on-prompt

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

### Requirement: Blocked-on-supervisor timeout detection

The `sweep.sh` detector SHALL detect a `blocked-on-supervisor`
state for an agent that has an unanswered `agent.blocked`
event whose `payload.from` identifies the supervisor (or whose
pane shows it is awaiting supervisor input), where the
unanswered duration exceeds the configurable
blocked-on-supervisor window (default ~15 minutes). On
detection the helper SHALL publish a synthetic `agent.status`
with `phase: "blocked-on-supervisor"` so the supervisor (or
the unattended drive loop) is forced to answer rather than
leaving the agent waiting indefinitely.

#### Scenario: Long-unanswered supervisor block is detected

- **GIVEN** an agent whose latest `agent.blocked` event names
  the supervisor as the blocker AND has gone unanswered longer
  than the blocked-on-supervisor window
- **WHEN** the next sweep evaluates the agent
- **THEN** the detector SHALL classify the agent as
  `blocked-on-supervisor` and publish the synthetic
  `agent.status` with `phase: "blocked-on-supervisor"`

#### Scenario: Recently-blocked agent is not yet flagged

- **GIVEN** an agent that published an `agent.blocked` naming
  the supervisor only seconds ago
- **WHEN** the sweep evaluates the agent
- **THEN** the detector SHALL NOT yet classify the agent as
  `blocked-on-supervisor` (the window has not elapsed)

### Requirement: sweep.sh approve re-confirms a live prompt before sending keys

The bundled `assets/scripts/sweep.sh` `approve <pane>` subcommand SHALL answer a live permission prompt once, and only when a human or the orchestrator runs it explicitly; no git-paw process SHALL invoke it. It SHALL pass through the approval-send gate: after taking the pane's exclusive claim, and immediately before sending keys, it SHALL run a fresh `tmux capture-pane` of the target pane and SHALL confirm a live permission prompt per the Live-prompt gate (`approval-auto`). It SHALL then always answer with the one-time "Yes" option: the digit `1` followed by a separate `Enter`.

The subcommand SHALL NOT consult a classifier or any other judgement of the pending command, SHALL NOT send a cursor-movement sequence, and SHALL NOT select any option other than `1`. Before sending, it SHALL confirm from the same fresh capture that a numbered option `1` is present and that its line is not a durable grant, meaning it does not contain the resolved prompt profile's broad-grant marker. When option `1` is missing or reads as a durable grant, it SHALL send NO keystrokes and SHALL report why. When the re-confirm capture shows no live prompt (the prompt has cleared), it SHALL send NO keystrokes and SHALL report that the prompt cleared.

#### Scenario: approve sends 1 then Enter when the prompt is still live

- **GIVEN** `sweep.sh approve <pane>` is invoked for a coding-agent pane whose fresh capture shows a live 2-option Yes/No permission prompt
- **WHEN** the subcommand runs
- **THEN** it SHALL send `1` and then a separate `Enter` to the pane via `tmux send-keys`
- **AND** SHALL NOT send `Down`

#### Scenario: approve answers once on a three-option prompt

- **GIVEN** a live prompt whose options are `1. Yes`, `2. Yes, and don't ask again for …` and `3. No`
- **WHEN** `sweep.sh approve <pane>` runs
- **THEN** it SHALL send `1` then `Enter`
- **AND** SHALL NOT send `2`

#### Scenario: approve does not judge the command

- **GIVEN** a live 2-option prompt whose command is `git push --force origin main`
- **WHEN** a human runs `sweep.sh approve <pane>` for it
- **THEN** it SHALL send `1` then `Enter`, exactly as for any other live prompt
- **AND** it SHALL NOT invoke `git paw __classify`

#### Scenario: approve refuses an option 1 that reads as a durable grant

- **GIVEN** a live prompt whose option `1` line contains the resolved broad-grant marker (e.g. `1. Yes, and don't ask again`)
- **WHEN** `sweep.sh approve <pane>` runs
- **THEN** it SHALL send NO keystrokes
- **AND** it SHALL report that option 1 is a durable grant

#### Scenario: approve sends nothing when the prompt has cleared

- **GIVEN** `sweep.sh approve <pane>` is invoked for a pane whose fresh capture no longer shows a live permission prompt
- **WHEN** the subcommand runs
- **THEN** it SHALL send NO keystrokes to the pane
- **AND** it SHALL report that the prompt has cleared so no keys were sent

### Requirement: sweep.sh approve refuses pane 0

`sweep.sh approve <target>` SHALL accept an agent id or a pane index. For a pane index it SHALL send keys only to a pane the discovery roster lists as a coding agent's `pane_index`. For an agent id it SHALL send keys only to the pane the binary resolves as the one that roster agent's worktree owns now, and SHALL NOT consult the roster's recorded `pane_index` for that agent. Any other pane SHALL get no keys and a report that it is not a coding agent; with no readable roster, pane 0 SHALL be refused. The live re-confirm and the option-1 guard SHALL read the prompt with the profile of the CLI the roster records for the agent that owns the pane now, when the binary names one, and otherwise with the CLI recorded for the pane index. A target that is neither digits nor a resolvable roster agent id SHALL be refused with a non-zero exit and no keys, and never matched as a pattern.

#### Scenario: approve of the dashboard pane is rejected

- **GIVEN** a broker-enabled session whose discovery roster lists coding agents at panes 1 and 2
- **WHEN** `sweep.sh approve 0` is invoked
- **THEN** it SHALL send NO keystrokes to pane 0
- **AND** it SHALL report that pane 0 is excluded from blind send-keys because it is not a coding agent

#### Scenario: approve of a pane no roster entry claims is rejected

- **GIVEN** a discovery roster listing coding agents at panes 1 and 2
- **WHEN** `sweep.sh approve 5` is invoked
- **THEN** it SHALL send NO keystrokes

#### Scenario: a non-numeric pane argument is refused

- **GIVEN** a discovery roster listing coding agents at panes 1 and 2
- **WHEN** `sweep.sh approve .` or `sweep.sh approve '[0-2]'` is invoked
- **THEN** it SHALL exit non-zero
- **AND** it SHALL send NO keystrokes to any pane

#### Scenario: approve of a roster agent's pane proceeds

- **GIVEN** a discovery roster listing a coding agent at pane 1 showing a live permission prompt whose option `1` is a one-time "Yes"
- **WHEN** `sweep.sh approve 1` is invoked
- **THEN** it SHALL send `1` and then `Enter` to pane 1

#### Scenario: Without a roster pane 0 is still refused

- **GIVEN** no readable discovery roster for the session
- **WHEN** `sweep.sh approve 0` is invoked
- **THEN** it SHALL send NO keystrokes to pane 0

#### Scenario: approve by agent id reaches that agent's pane

- **GIVEN** roster agent `feat-x` whose worktree owns pane 2, showing a live permission prompt whose option `1` is a one-time "Yes"
- **WHEN** `sweep.sh approve feat-x` is invoked
- **THEN** it SHALL send `1` and then `Enter` to pane 2
- **AND** its result line SHALL name `feat-x` and pane 2

#### Scenario: approve by agent id ignores a stale recorded pane index

- **GIVEN** a roster that records `feat-x` (CLI `mycli`, whose durable-grant marker is `remember this`) at pane 3 and `feat-y` (CLI `claude`) at pane 2, while `feat-x`'s worktree owns pane 2 now
- **AND** pane 2 shows a live permission prompt whose option `1` reads `Yes, remember this`
- **WHEN** `sweep.sh approve feat-x` is invoked
- **THEN** it SHALL read the prompt with `mycli`'s profile
- **AND** it SHALL send NO keystrokes, reporting that option 1 reads as a durable grant

#### Scenario: Without a roster an agent id on pane 0 is refused

- **GIVEN** no readable discovery roster, and agent `feat-zero` whose worktree owns pane 0
- **WHEN** `sweep.sh approve feat-zero` is invoked
- **THEN** it SHALL send NO keystrokes to pane 0

#### Scenario: approve of an unknown agent id sends nothing

- **GIVEN** no roster agent `feat-zzz`
- **WHEN** `sweep.sh approve feat-zzz` is invoked
- **THEN** it SHALL exit non-zero and send NO keystrokes

### Requirement: Conflict-acknowledgement wire form and `sweep.sh conflict-ack`

An orchestrator SHALL be able to record that it has adjudicated an in-flight conflict, and SHALL be able to do so without hand-rolling a raw `curl …/publish` call.

The acknowledgement SHALL ride on the existing `agent.feedback` message rather than a new `BrokerMessage` variant. Its wire form is an `errors` entry of exactly:

```
[conflict-ack] <agent_a> <agent_b> <file>
```

`<agent_a>` and `<agent_b>` are the two agents' slugified ids (which never contain whitespace) and `<file>` is the contested path, which MAY contain whitespace and therefore runs to the END of that `errors` entry. The entry SHALL carry nothing after the path, so any human-readable prose SHALL be a SEPARATE `errors` entry. An `errors` entry that does not begin with the `[conflict-ack]` token, or that is missing any of the three fields, SHALL NOT be treated as an acknowledgement.

The acknowledgement SHALL be honoured only when the carrying `agent.feedback` has `from = "supervisor"`. This filter stops an agent's ordinary feedback from being mistaken for an adjudication. It is NOT an authentication boundary: the broker does not authenticate senders and `from` is self-asserted, so a deliberately forged acknowledgement is possible. A helper-published acknowledgement reaches BOTH named agents; EVERY acknowledgement, however it was published, is retained in the broker message log — the detector honours one whatever its envelope `agent_id` — so a forgery is auditable after the fact. Sender authentication is out of scope for this capability.

The supervisor-side `sweep.sh` helper SHALL expose a `conflict-ack <agent-a> <agent-b> <file> [note…]` subcommand that shapes and publishes this message to BOTH named agents with `from = "supervisor"`. When no `note` is supplied the helper SHALL supply a default human-readable one naming the file and stating that there is nothing for the recipient to fix — agents are taught that `agent.feedback` `errors` are problems to fix, so a bare tag line would read as a cryptic error. A missing `<agent-a>`, `<agent-b>`, or `<file>` SHALL be rejected (non-zero exit, usage diagnostic on stderr) and SHALL publish nothing.

The bundled coordination guidance SHALL tell agents that a `[conflict-ack]` `errors` entry is informational: nothing to fix, no re-published `agent.artifact`, and no pausing of edits on that file.

#### Scenario: The helper publishes a parseable acknowledgement to both agents

- **GIVEN** a running broker
- **WHEN** `sweep.sh conflict-ack feat-x feat-y src/a.rs` runs
- **THEN** exactly two `agent.feedback` messages SHALL be published, one addressed to `feat-x` and one to `feat-y`
- **AND** each SHALL carry `from = "supervisor"` and a first `errors` entry equal to `[conflict-ack] feat-x feat-y src/a.rs`

#### Scenario: A note rides as a separate errors entry

- **WHEN** `sweep.sh conflict-ack feat-x feat-y src/a.rs "feat-x owns this until it merges"` runs
- **THEN** each published message SHALL carry two `errors` entries: the `[conflict-ack]` tag entry, then the note
- **AND** the tag entry SHALL remain parseable as an acknowledgement for `(feat-x, feat-y, src/a.rs)`

#### Scenario: A default note is supplied when none is given

- **WHEN** `sweep.sh conflict-ack feat-x feat-y src/a.rs` runs with no note argument
- **THEN** each published message SHALL still carry a second `errors` entry naming `src/a.rs` and stating there is nothing for the recipient to fix
- **AND** that entry SHALL NOT itself parse as an acknowledgement

#### Scenario: A missing argument is rejected without publishing

- **WHEN** `sweep.sh conflict-ack feat-x feat-y` runs with no file argument
- **THEN** the command SHALL exit non-zero with a usage diagnostic on stderr
- **AND** no message SHALL be published

#### Scenario: The coordination guidance tells agents the tag is informational

- **WHEN** the bundled coordination skill is read
- **THEN** its description of `agent.feedback` SHALL name the `[conflict-ack]` entry as an exception to "errors are problems to fix"
- **AND** SHALL state that the agent is to do nothing in response — no fix, no re-published `agent.artifact`, and no pausing of its edits on that file

### Requirement: Bundled helpers read the per-repo discovery file's agent roster

The bundled helper scripts SHALL resolve agents from the per-repo discovery file (`.git-paw/sessions/<session>.json`) using that file's own shape — the `agents` roster, whose entries carry `branch_id`, `worktree_path`, `cli` and `pane_index` — and SHALL NOT read the global session-state shape (`worktrees` entries carrying `branch`). Mapping a pane's working directory to its agent SHALL therefore succeed against a discovery file written by any launch path. Test fixtures that model the discovery file SHALL use the same shape, so the helper's tests cannot pass against a document git-paw never writes.

A helper MAY additionally infer the session from its own environment when it runs inside the session's multiplexer, as a secondary path. When no session can be resolved, the helper SHALL say so explicitly rather than degrading every subcommand to an empty result.

`sweep.sh status` SHALL decide which broker agents are phantoms from the same roster: an agent id is known when it is `supervisor` or equals a roster entry's `branch_id`, whatever branch prefix the agent's branch uses (for example the configurable spec `branch_prefix`). It SHALL NOT recognise agents by a hard-coded branch-name pattern such as `feat[-/]…`. When no discovery file exists, it SHALL fall back to the broker's own agent-id rule — `supervisor`, or a `<prefix>-<name>` / `<prefix>/<name>` slug with any prefix.

#### Scenario: A pane path resolves to its agent from the discovery file

- **GIVEN** a per-repo discovery file whose `agents` roster contains an agent with `branch_id` `feat-x` and `worktree_path` `/repo/.git-paw/worktrees/feat-x`
- **WHEN** the helper resolves the agent for a pane whose working directory is inside that worktree
- **THEN** it SHALL resolve `feat-x`

#### Scenario: Fixtures use the shape git-paw writes

- **WHEN** the helper's tests construct a discovery file
- **THEN** they SHALL use the `agents` roster shape written by the per-repo discovery writer

#### Scenario: No active session is reported explicitly

- **GIVEN** a repository with no active session
- **WHEN** a bundled helper subcommand that needs the session is invoked
- **THEN** it SHALL report that no session was found
- **AND** SHALL NOT exit as though it had done its work

#### Scenario: An agent on a non-feat branch is not a phantom

- **GIVEN** a discovery file whose `agents` roster contains `spec-add-auth` (a spec-driven branch under the default `spec/` prefix) and a broker `/status` listing `supervisor`, `spec-add-auth` and `a`
- **WHEN** `sweep.sh status` is invoked
- **THEN** it SHALL show rows for `supervisor` and `spec-add-auth`
- **AND** SHALL list only `a` as a phantom

#### Scenario: Without a discovery file the broker's id rule decides phantoms

- **GIVEN** no discovery file and a broker `/status` listing `supervisor`, `fix-db-timeout` and `a`
- **WHEN** `sweep.sh status` is invoked
- **THEN** it SHALL show rows for `supervisor` and `fix-db-timeout`
- **AND** SHALL list only `a` as a phantom

### Requirement: sweep.sh events long-polls the broker log

The bundled `sweep.sh` SHALL provide an `events <since> [wait]` subcommand that calls the session broker's `GET /log?since=<since>&wait=<wait>` (default wait 30 seconds) and the broker's `/status`, and prints one JSON object `{entries, last_seq, epoch, wave}` to stdout, where `epoch` identifies the running broker instance so a caller can tell a restarted broker from the one its cursor came from. It SHALL resolve the session and broker the same way its other subcommands do, SHALL print a JSON object with empty `entries` and `no_session: true` when no broker is reachable, and SHALL send no keystrokes and publish nothing.

#### Scenario: events prints new entries and the cursor

- **GIVEN** a live broker at sequence 3
- **WHEN** `sweep.sh events 3 5` runs and an agent publishes during the wait
- **THEN** stdout SHALL be a JSON object whose `entries` holds the new message and whose `last_seq` is 4

#### Scenario: events reports a stalled wave on timeout

- **GIVEN** a live broker whose wave is stalled and no publisher
- **WHEN** `sweep.sh events 3 1` runs
- **THEN** stdout SHALL contain `"entries": []`, `last_seq` 3 and a `wave` object with `stalled` true

#### Scenario: events without a session degrades

- **GIVEN** no active session for the repository
- **WHEN** `sweep.sh events 0` runs
- **THEN** stdout SHALL be a JSON object with `no_session` true and the exit status SHALL be 0

#### Scenario: events reports the broker epoch

- **GIVEN** a live broker
- **WHEN** `sweep.sh events 0 1` runs
- **THEN** stdout SHALL carry an `epoch` field identifying that broker instance

### Requirement: Root-side helper verbs carry the authority credential

The system SHALL provide a hidden `git paw __authority` subcommand that prints the current repository's session authority credential to stdout and nothing else, exits non-zero with an actionable message when no session with a broker exists, and refuses (non-zero, no output) when invoked from a linked worktree rather than the repository's main working tree — decided as git reports it (the checkout's git directory differs from the common git directory, which also holds under `--separate-git-dir`), the same check `git paw setup-cli` uses. Every `sweep.sh` subcommand that publishes a verdict message — `verified`, `feedback-gate`, and `conflict-ack` (an `agent.feedback` from `supervisor` carrying the `[conflict-ack]` token) — SHALL obtain the credential through `git paw __authority` and send it as the `X-Paw-Authority` header; they SHALL NOT read the user-data session file themselves and SHALL NOT embed the credential in the JSON body. The worker-side `broker.sh` SHALL NOT gain any credential-bearing verb. `__authority` SHALL be hidden from `git paw --help`, like the other internal subcommands (`__broker`, `__dashboard`, `__prompt-profile`).

#### Scenario: __authority prints the credential at the repo root

- **GIVEN** a running session with credential `C` and a shell whose cwd is the repository's main working tree
- **WHEN** `git paw __authority` runs
- **THEN** stdout SHALL be exactly `C` followed by a newline
- **AND** the exit status SHALL be 0

#### Scenario: __authority refuses from a linked worktree

- **GIVEN** a shell whose cwd is a `git worktree add`-created worktree of the repository
- **WHEN** `git paw __authority` runs
- **THEN** it SHALL exit non-zero
- **AND** stdout SHALL be empty

#### Scenario: __authority without a session is actionable

- **GIVEN** no session with a broker exists for the repository
- **WHEN** `git paw __authority` runs
- **THEN** it SHALL exit non-zero with a message naming `git paw start`

#### Scenario: sweep.sh verified sends the header

- **GIVEN** a running broker and `sweep.sh verified feat-x "all gates green"` invoked at the repo root
- **WHEN** the subcommand publishes
- **THEN** the request SHALL carry `X-Paw-Authority` equal to the session credential
- **AND** the broker SHALL respond 202

#### Scenario: sweep.sh conflict-ack sends the header

- **GIVEN** a running broker and `sweep.sh conflict-ack feat-x feat-y src/lib.rs` invoked at the repo root
- **WHEN** the subcommand publishes its two acknowledgements
- **THEN** each request SHALL carry `X-Paw-Authority` equal to the session credential
- **AND** the broker SHALL respond 202 to both

#### Scenario: broker.sh has no credential verb

- **WHEN** `broker.sh --help` is inspected
- **THEN** it SHALL list no `verified` or `feedback` subcommand and SHALL reference no authority credential

#### Scenario: __authority is hidden from help

- **WHEN** `git paw --help` is inspected
- **THEN** `__authority` SHALL NOT appear as a listed subcommand

### Requirement: sweep.sh publishes the orchestrator's answers and main-advance events

The bundled `sweep.sh` helper SHALL provide two root-side publish subcommands, so the orchestrator skill needs no raw HTTP request for them, each reusing the helper's broker-URL discovery and its internal publish path:

- `answer <agent-id> <text> [re]` SHALL publish `agent.answer` with the top-level `agent_id` set to the recipient `<agent-id>` and a payload carrying `from = "supervisor"`, `answer = <text>` and, when given, `re`.
- `advanced-main <merged-branch> <summary>` SHALL publish `agent.advanced-main` with `from = "supervisor"`, `merged_branch = <merged-branch>`, `summary = <summary>`, and the `base`, `new_main_sha` (12-character abbreviation) and `merged_at` (ISO-8601 UTC) values the helper resolves itself from the repository's checked-out branch and `HEAD`, so `base` is the resolved default-branch name, never a hard-coded literal.

Both subcommands publish with supervisor authority, so the `setup-cli` grant table SHALL list them as never granted (like `verified`, `feedback-gate` and `conflict-ack`): the grant target is shared with worker sessions, and neither may be published by a worker without a prompt. Each SHALL exit non-zero with a diagnostic on stderr, publishing nothing, when a required argument is missing or empty.

#### Scenario: answer publishes an agent.answer to the recipient

- **GIVEN** a running broker reachable via the helper's URL discovery
- **WHEN** `.git-paw/scripts/sweep.sh answer feat-a "use RS256" q-auth` is run
- **THEN** the broker SHALL receive an `agent.answer` with `agent_id = "feat-a"`, `payload.from = "supervisor"`, `payload.answer = "use RS256"` and `payload.re = "q-auth"`

#### Scenario: advanced-main resolves base and SHA itself

- **GIVEN** a repository whose checked-out branch is its default branch, just fast-forwarded to a merged branch
- **WHEN** `.git-paw/scripts/sweep.sh advanced-main feat/auth "auth landed"` is run at the repository root
- **THEN** the broker SHALL receive an `agent.advanced-main` whose `merged_branch` is `feat/auth`, whose `base` is the checked-out branch's name and whose `new_main_sha` is the 12-character abbreviation of `HEAD`

#### Scenario: A missing argument publishes nothing

- **WHEN** `.git-paw/scripts/sweep.sh answer feat-a` is run without the answer text
- **THEN** the helper SHALL exit non-zero with a diagnostic on stderr
- **AND** no message SHALL be published

#### Scenario: Neither verb is granted by setup-cli

- **WHEN** the `setup-cli` allowlist item is planned for `claude`
- **THEN** no `permissions.allow` entry SHALL name `sweep.sh answer` or `sweep.sh advanced-main`
- **AND** both SHALL be listed as never granted

### Requirement: sweep.sh tell delivers a message to an agent with verified submission

The bundled `sweep.sh` SHALL provide a `tell <agent> [<message…>]` subcommand that types a message
into the named coding agent's input by delegating to a hidden `git paw __send` subcommand that
receives the message on stdin, never in its arguments. It SHALL print one result line — `delivered`,
`wedged`, or `refused: <reason>` — and exit `0`, `2` or `3` respectively. `__send` SHALL be hidden
from `git paw --help`.

#### Scenario: The message is not in the process arguments

- **WHEN** `sweep.sh tell feat-x "<message>"` invokes `git paw __send`
- **THEN** the message text SHALL NOT appear in `__send`'s argument list

#### Scenario: __send is hidden from help

- **WHEN** `git paw --help` is inspected
- **THEN** `__send` SHALL NOT appear as a listed subcommand

### Requirement: sweep.sh tell reads stdin and reports a failing __send as an error

Given no message arguments, `sweep.sh tell <agent>` SHALL read the message from its own stdin, so the
message is in no process's arguments. It SHALL trust `__send`'s exit status only together with the
matching result line, and SHALL exit `4` when `__send` is missing or fails, so an older git-paw is
never reported as `wedged`.

#### Scenario: The message can stay out of the helper's own arguments

- **WHEN** a message is piped into `sweep.sh tell feat-x` with no message arguments
- **THEN** `__send` SHALL receive it on stdin and no argv SHALL contain it

#### Scenario: A missing or failing __send is an error, not wedged

- **GIVEN** a `git paw` that rejects `__send` as an unknown subcommand, or a `__send` that exits `1`
- **WHEN** `sweep.sh tell` runs
- **THEN** it SHALL exit `4` and print no result line

### Requirement: __send submits with the drive loop's actuator and the agent's profile

`git paw __send` SHALL use the same submit-and-verify actuator as the drive loop's nudges, with the
agent's own CLI profile: send the text, wait the CLI's settle delay, send a separate `Enter`, verify
the input is empty, and otherwise clear, re-type and submit up to the bounded number of attempts.

#### Scenario: A paragraph-length message is submitted

- **GIVEN** an idle coding-agent pane whose CLI renders a long typed message as a paste placeholder
- **WHEN** `sweep.sh tell feat-x "<a 400-character message>"` runs
- **THEN** the message SHALL be submitted without a manual `Enter`
- **AND** the subcommand SHALL print `delivered` and exit `0`

#### Scenario: A message that never submits is reported wedged

- **GIVEN** a pane whose input still shows the message after every bounded attempt
- **WHEN** `sweep.sh tell` runs against it
- **THEN** it SHALL print `wedged` and exit `2`

### Requirement: Delivered means a submitted user turn

`git paw __send` SHALL report `delivered` only when the message, or a new paste-buffer placeholder,
appears in the pane as a submitted user turn. An input box that merely emptied, or that the profile
does not recognise, SHALL be reported `wedged`, with a note on stderr saying why.

#### Scenario: An emptied input without a submitted turn is not delivered

- **GIVEN** a pane whose input box is empty after the `Enter` but which shows no new user turn
- **WHEN** `sweep.sh tell` runs against it
- **THEN** it SHALL print `wedged` and exit `2`

### Requirement: sweep.sh tell sends only to an idle coding agent it holds

`git paw __send` SHALL send keystrokes only to a coding-agent surface named in the session roster
and SHALL hold that surface's exclusive per-pane claim (the claim `sweep.sh approve` and the drive
loop's nudges and submits take) for the whole send-and-verify sequence. It SHALL refuse, sending
nothing, a target that is unknown or not a coding agent, and a claim held by another sender.

#### Scenario: A non-agent surface is refused

- **GIVEN** a target that resolves to the dashboard or to no roster agent
- **WHEN** `sweep.sh tell` targets it
- **THEN** no keystroke SHALL be sent and it SHALL exit `3`

#### Scenario: A held claim is refused, not raced

- **GIVEN** the drive loop holds the target pane's claim while it submits a nudge
- **WHEN** `sweep.sh tell` targets the pane
- **THEN** no keystroke SHALL be sent and it SHALL print `refused: pane busy`

### Requirement: __send refuses an unsafe send without typing

`git paw __send` SHALL refuse, sending nothing, when it is invoked from a linked worktree rather than
the repository's main working tree, when the target pane shows a live permission prompt or a
selection menu, when the message exceeds the injected-text limit the drive loop applies to its own
nudges, or when the message is empty or contains a control character.

#### Scenario: A live permission prompt blocks the send

- **GIVEN** a coding-agent pane showing a live permission prompt
- **WHEN** `sweep.sh tell` targets it
- **THEN** no keystroke SHALL be sent
- **AND** it SHALL print `refused: permission prompt showing` and exit `3`

#### Scenario: A selection menu blocks the send

- **GIVEN** a coding-agent pane showing a numbered menu with a cursor or an `Enter to select` footer
- **WHEN** `sweep.sh tell` targets it
- **THEN** no keystroke SHALL be sent and it SHALL print `refused: selection menu showing`

#### Scenario: A send from a linked worktree is refused

- **GIVEN** a shell whose cwd is a linked worktree of the repository with a running session
- **WHEN** `sweep.sh tell feat-y "<message>"` runs there
- **THEN** no keystroke SHALL be sent to any pane
- **AND** it SHALL print a `refused:` line naming the main working tree and exit `3`

#### Scenario: An over-long message is refused

- **GIVEN** a message longer than the drive loop's injected-text limit
- **WHEN** `sweep.sh tell` is invoked with it
- **THEN** no keystroke SHALL be sent and the refusal SHALL point at the broker feedback delivery mode

#### Scenario: An empty or control-character message is refused

- **GIVEN** a message that is empty after flattening, or that contains a control character
- **WHEN** `sweep.sh tell` is invoked with it
- **THEN** no keystroke SHALL be sent and it SHALL exit `3`

### Requirement: __send re-checks the pane before every key

`git paw __send` SHALL re-read the pane before every `Enter` and every `C-u` it sends, and SHALL
stop — reporting `wedged`, since the text is already typed — when a permission prompt or selection
menu has appeared, so no key it sends can answer one.

#### Scenario: A menu that appears mid-send stops the next key

- **GIVEN** a pane that shows a selection menu after the message text was typed
- **WHEN** `__send` is about to send its `Enter`
- **THEN** no `Enter` or `C-u` SHALL be sent and it SHALL print `wedged`

### Requirement: __send types only into an idle agent with a free input line

`git paw __send` SHALL refuse, sending nothing, when the target agent is mid-response or its input
line holds typed text other than a paste-buffer placeholder, so it never appends to or clears a line
someone else typed. Text the CLI draws dim or grey is a suggestion, not typed text. A multi-line
message SHALL be typed as one line, with a note saying so.

#### Scenario: A mid-response agent is refused

- **GIVEN** a coding-agent pane showing its mid-response marker
- **WHEN** `sweep.sh tell` targets it
- **THEN** no keystroke SHALL be sent and it SHALL print `refused: agent is mid-response`

#### Scenario: Text already in the input line is refused

- **GIVEN** a coding-agent pane whose input line holds text that is not a paste placeholder
- **WHEN** `sweep.sh tell` targets it
- **THEN** no keystroke SHALL be sent and it SHALL print `refused: input line holds unsubmitted text`

#### Scenario: A dim prompt suggestion does not block the send

- **GIVEN** an idle pane whose input line shows a prompt suggestion drawn dim or grey
- **WHEN** `sweep.sh tell` targets it
- **THEN** the message SHALL be typed and verified as for an empty input line

#### Scenario: A stuck paste placeholder does not block a re-send

- **GIVEN** a coding-agent pane whose input line shows a paste-buffer placeholder
- **WHEN** `sweep.sh tell` re-sends the intended text
- **THEN** the text SHALL be typed and verified as for an empty input line

#### Scenario: A multi-line message is typed as one line

- **WHEN** `sweep.sh tell` is given a message containing newlines
- **THEN** the text typed SHALL be the message with each run of whitespace collapsed to one space
- **AND** a note on stderr SHALL say it was typed as one line

### Requirement: Bundled helpers bound every broker HTTP call

Every broker HTTP call the bundled helpers make SHALL carry a connect timeout and a total time bound (2s and 10s), so a port that accepts a connection but never answers fails the call instead of hanging its caller. A long-poll MAY raise the total bound past its wait. A loopback `http://host:port` in `GIT_PAW_BROKER_URL` SHALL take precedence over the `[broker]` address in `.git-paw/config.toml`; any other value SHALL be ignored with a warning.

#### Scenario: A broker that accepts but never answers cannot hang a helper

- **GIVEN** a `[broker] port` held by a listener that accepts connections and never responds
- **WHEN** `sweep.sh learn` runs
- **THEN** it SHALL exit non-zero within 20 seconds

Test: `tests/helper_publish_contract.rs::learn_against_a_broker_that_never_answers_returns_within_the_bound`

#### Scenario: Every broker call in the bundled helpers is bounded

- **WHEN** the bundled `_paw_common.sh`, `broker.sh` and `sweep.sh` are read
- **THEN** every `curl` call SHALL pass the shared broker-call bounds

Test: `tests/helper_publish_contract.rs::every_broker_curl_in_the_helpers_passes_the_bounds`

#### Scenario: GIT_PAW_BROKER_URL overrides the configured port

- **GIVEN** a `[broker] port` nothing listens on and `GIT_PAW_BROKER_URL` naming a live broker
- **WHEN** `sweep.sh learn` runs
- **THEN** the learning SHALL reach the broker named by `GIT_PAW_BROKER_URL`

Test: `tests/helper_publish_contract.rs::learn_publishes_to_the_broker_url_override`

#### Scenario: A non-loopback GIT_PAW_BROKER_URL is ignored

- **GIVEN** a live broker on the configured `[broker] port` and `GIT_PAW_BROKER_URL` set to `http://evil.example:1`, `-K/nonexistent` or a URL with a path
- **WHEN** `sweep.sh learn` runs
- **THEN** it SHALL warn that the value is ignored and publish to the configured broker

Test: `tests/helper_publish_contract.rs::a_non_loopback_broker_url_override_is_ignored`

### Requirement: Helpers resolve session state from the main checkout

The bundled helpers SHALL resolve the session state they keep under `.git-paw/` — the discovery files in `.git-paw/sessions/` and `sweep.sh`'s own progress, dedup and approve-claim files — in the repository's main working tree (the checkout that owns the git common directory), not in the top level of the current directory's checkout. A helper run from inside a linked worktree SHALL therefore find the same session as one run at the repository root, wherever the helper is installed.

#### Scenario: sweep.sh run inside an agent's worktree finds the session

- **GIVEN** a session whose discovery file is `<repo>/.git-paw/sessions/<session>.json` and a linked agent worktree that has no `.git-paw/sessions/`
- **WHEN** `<repo>/.git-paw/skills/orchestrator/scripts/sweep.sh status` is run with that worktree as the current directory
- **THEN** it SHALL resolve that session and its agent roster
- **AND** it SHALL NOT report that no session was found

Test: `tests/sweep_sh_session_discovery.rs::sweep_sh_run_inside_an_agents_worktree_finds_the_session`

#### Scenario: The approve claim is shared between the root and a worktree

- **GIVEN** an approve claim taken for a pane by `sweep.sh approve` run at the repository root
- **WHEN** `sweep.sh approve` for the same pane is run with a linked worktree as the current directory
- **THEN** it SHALL see the existing claim under `<repo>/.git-paw/tmp/`

Test: `tests/sweep_sh_approve_claim.rs::the_approve_claim_is_shared_between_the_root_and_a_worktree`

#### Scenario: broker.sh still identifies its agent by the current worktree

- **GIVEN** a linked worktree on branch `feat/x`
- **WHEN** `.git-paw/skills/coordination/scripts/broker.sh status "x"` is run there without `--agent`
- **THEN** it SHALL publish as agent `feat-x`

Test: `tests/helper_publish_contract.rs::broker_sh_still_identifies_its_agent_by_the_current_worktree`

### Requirement: The authority helper refuses inside a delegate run

`git paw __authority` SHALL refuse — exiting non-zero, printing no credential — when its environment carries `GIT_PAW_DELEGATE`, in addition to its existing refusal from a linked worktree, so a delegate run's own tooling cannot obtain the session authority credential through it. `sweep.sh verified` and `sweep.sh feedback-gate` invoked inside a delegate run SHALL therefore fail without publishing.

#### Scenario: No credential inside a delegate run

- **GIVEN** an active broker-enabled session and `GIT_PAW_DELEGATE=spec-audit` in the environment at the main working tree
- **WHEN** `git paw __authority` runs
- **THEN** it SHALL exit non-zero and print no credential

#### Scenario: A delegate cannot publish a verdict through the helper

- **GIVEN** the same environment
- **WHEN** `sweep.sh verified feat-x` runs
- **THEN** it SHALL exit non-zero
- **AND** the broker SHALL record no `agent.verified` for `feat-x`

### Requirement: The agent helpers refuse inside a delegate run

The bundled `broker.sh` and `sweep.sh` helpers SHALL each refuse every subcommand when their environment carries `GIT_PAW_DELEGATE`: they SHALL exit non-zero with a message naming the delegate run, contact no broker, publish nothing and send no keystroke to any pane. A delegate runs at the main working tree, where the helpers would otherwise reach the session's broker and panes; a delegate's result is its standard output, never a broker message or a keystroke.

#### Scenario: broker.sh publishes nothing inside a delegate run

- **GIVEN** an active broker-enabled session and `GIT_PAW_DELEGATE=explorer` in the environment at the main working tree
- **WHEN** the bundled `broker.sh` runs `--agent feat-x status working`
- **THEN** it SHALL exit non-zero with a message naming the delegate run
- **AND** the broker SHALL record no message for `feat-x`

#### Scenario: sweep.sh publishes nothing inside a delegate run

- **GIVEN** an active broker-enabled session and `GIT_PAW_DELEGATE=spec-auditor` in the environment at the main working tree
- **WHEN** the bundled `sweep.sh` runs `learn` with a learning body
- **THEN** it SHALL exit non-zero with a message naming the delegate run
- **AND** the broker SHALL record no learning

#### Scenario: The helpers are unaffected outside a delegate run

- **GIVEN** the same session and no `GIT_PAW_DELEGATE` in the environment
- **WHEN** the bundled `broker.sh` runs `--agent feat-x status working`
- **THEN** it SHALL publish the status as before

### Requirement: The send helper refuses inside a delegate run

`git paw __send` SHALL refuse with its refused exit status, sending no keystroke to any pane, when its environment carries `GIT_PAW_DELEGATE`, in addition to its existing refusals, so a delegate at the main working tree cannot type into a worker by calling it directly instead of through `sweep.sh tell`.

#### Scenario: A direct send from a delegate run is refused

- **GIVEN** an active session with an idle coding agent `feat-x` and `GIT_PAW_DELEGATE=explorer` in the environment at the main working tree
- **WHEN** `git paw __send --agent=feat-x` runs with a message on stdin
- **THEN** it SHALL exit `3` with a `refused:` line naming the delegate run
- **AND** no keystroke SHALL reach any pane

### Requirement: Helper agent-id slugging has a single shell definition

The bundled helpers SHALL compute a broker agent id from a branch name only through the shared preamble's `slugify` function in `_paw_common.sh`. No helper SHALL carry another copy of the rule, including inside an embedded Python snippet.

#### Scenario: No helper carries a second copy of the rule

- **WHEN** the bundled helper scripts are inspected by the standing asset check
- **THEN** the agent-id slug rule (lowercasing plus the `[^A-Za-z0-9]` replacement) SHALL appear only in `_paw_common.sh`'s `slugify`

### Requirement: The helper's agent-id slugging matches the binary

A standing test SHALL run the shell `slugify` over the same input table used for the binary's agent-id rule and SHALL assert every output equals the binary's. The table SHALL include mixed case, nested slashes, underscores, runs of separators, leading and trailing separators, non-ASCII characters, the empty string, and an all-separator string.

#### Scenario: Shell and binary produce the same agent id

- **GIVEN** the agent-id rule's input table
- **WHEN** each input is passed to `_paw_common.sh`'s `slugify` and to the binary's agent-id derivation
- **THEN** every pair of outputs SHALL be equal

### Requirement: An agent id resolves to the pane its worktree owns

The bundled helper SHALL resolve an agent id to a pane, and a pane to an agent id, through the binary, using the same owner rule `git paw __send` uses: the live coding-agent surface whose working directory lies in the agent's worktree. It SHALL NOT target keys at a pane index taken from the roster's recorded `pane_index` alone. A digits-only argument SHALL be read as a pane index and any other argument as an agent id.

#### Scenario: An id resolves after panes were renumbered

- **GIVEN** a session where `remove` and `add` moved agent `feat-x` from pane 3 to pane 2
- **WHEN** the helper resolves `feat-x`
- **THEN** it SHALL resolve pane 2

#### Scenario: A pane owned by no agent does not resolve

- **GIVEN** the dashboard pane
- **WHEN** the helper resolves that pane index to an agent
- **THEN** it SHALL report that the pane belongs to no coding agent

### Requirement: sweep.sh capture accepts an agent id

`sweep.sh capture <target>` SHALL accept an agent id, captured from the pane that agent's worktree owns, or a pane index, captured as before. A target that is neither digits nor a resolvable agent id SHALL be refused with a non-zero exit and SHALL NOT reach the multiplexer as a target.

#### Scenario: capture by agent id

- **GIVEN** roster agent `feat-x` whose worktree owns pane 2
- **WHEN** `sweep.sh capture feat-x` is invoked
- **THEN** it SHALL print pane 2's recent lines

#### Scenario: capture by pane index is unchanged

- **WHEN** `sweep.sh capture 0` is invoked
- **THEN** it SHALL print pane 0's recent lines

#### Scenario: A pattern target is refused

- **WHEN** `sweep.sh capture .` is invoked
- **THEN** it SHALL exit non-zero and capture no pane

### Requirement: sweep.sh tell accepts a pane index

`sweep.sh tell <target>` SHALL accept a pane index as well as an agent id. A pane index SHALL be resolved to the agent whose worktree owns that pane, and the message SHALL be sent to that agent id. A pane that belongs to no coding agent SHALL be refused with exit `3` and no keystroke.

#### Scenario: tell by pane index reaches the owning agent

- **GIVEN** an idle roster agent `feat-x` whose worktree owns pane 2
- **WHEN** a message is told to `2`
- **THEN** the message SHALL be delivered to `feat-x`, and the result SHALL print `delivered` and exit `0`

#### Scenario: tell to the dashboard pane is refused

- **WHEN** a message is told to the dashboard's pane index
- **THEN** it SHALL print a `refused:` line, exit `3` and send no keystroke

### Requirement: A turn that started counts as delivered

`git paw __send` SHALL report `delivered` when, after the `Enter`, the pane that was idle before the send shows a mid-response marker from the agent's profile, even if the message text does not appear as a new line. Before reporting `wedged` for an emptied input, it SHALL re-read the pane a bounded number of times, one settle delay apart. An emptied input with no turn evidence and no mid-response marker after those reads SHALL still be `wedged`.

#### Scenario: A reflowed echo of a started turn is delivered

- **GIVEN** an idle agent whose CLI echoes a submitted turn without the message's first characters on one line
- **WHEN** a message is told to it and its pane then shows a mid-response marker
- **THEN** it SHALL print `delivered` and exit `0`

#### Scenario: A late echo is delivered

- **GIVEN** an agent whose submitted turn first appears on the second read after the `Enter`
- **WHEN** a message is told to it
- **THEN** it SHALL print `delivered`

#### Scenario: An emptied input with no turn is still wedged

- **GIVEN** a pane whose input empties after the `Enter` but which shows no new turn and no mid-response marker on any read
- **WHEN** a message is told to it
- **THEN** it SHALL print `wedged` and exit `2`

### Requirement: sweep.sh status lists roster agents the broker has not seen

`sweep.sh status` SHALL print a row for every coding agent in the discovery roster. An agent the broker's `/status` does not list yet SHALL be shown with status `not-seen` and no age, after the broker's rows. Agents the broker lists but the roster does not SHALL still be reported as phantoms.

#### Scenario: A booting worker is shown

- **GIVEN** a discovery roster with `feat-a` and `feat-b`, and a broker `/status` listing only `feat-a`
- **WHEN** `sweep.sh status` is invoked
- **THEN** it SHALL show a row for `feat-a` with its broker status
- **AND** a row for `feat-b` with status `not-seen`

#### Scenario: Without a roster nothing is added

- **GIVEN** no discovery file and a broker `/status` listing `feat-a`
- **WHEN** `sweep.sh status` is invoked
- **THEN** it SHALL show only the broker's rows

### Requirement: Loading the helper costs at most one profile lookup

`sweep.sh` SHALL read every prompt-profile field for one CLI with at most one `git paw` call. The broker URL, drive tunables and test command SHALL resolve on first use, at most once per process. The usage text SHALL run no `git paw` call. Each verb SHALL see the same values as with per-field lookups.

#### Scenario: Usage text runs no binary

- **GIVEN** a `git` shim on `PATH` that counts `git paw` invocations
- **WHEN** `sweep.sh --help` is run
- **THEN** the shim SHALL have counted zero `git paw` invocations

#### Scenario: Profile fields come from one call

- **GIVEN** the same counting shim and a session with one coding CLI
- **WHEN** a verb that reads the prompt profile is run, such as `sweep.sh detect-stuck`
- **THEN** the shim SHALL have counted at most one `__prompt-profile` invocation for that CLI
- **AND** each profile-derived regex SHALL equal the value the per-field lookup prints

#### Scenario: Broker URL is resolved once and only on use

- **GIVEN** the counting shim and no `GIT_PAW_BROKER_URL`
- **WHEN** a verb makes two broker calls
- **THEN** the shim SHALL have counted at most one `__broker-url` invocation

### Requirement: sweep.sh verified and advanced-main send the tips they mean

`sweep.sh verified <agent> <message>` SHALL include `sha`, the agent worktree's `HEAD`, unless `--sha <sha>` is given. `sweep.sh advanced-main <branch> <summary>` SHALL include `merged_sha`, the merged branch's tip resolved in the main checkout, unless `--sha <sha>` is given. Without `--sha`, an unresolvable tip SHALL exit non-zero without publishing.

#### Scenario: verified carries the worktree tip

- **GIVEN** agent `feat-x` whose worktree `HEAD` is `aaa111`
- **WHEN** the orchestrator runs `sweep.sh verified feat-x "all gates pass"`
- **THEN** the published `agent.verified` SHALL carry `sha = "aaa111"`

#### Scenario: advanced-main carries the merged tip

- **GIVEN** branch `feat/x` at `bbb222` just merged
- **WHEN** the orchestrator runs `sweep.sh advanced-main feat/x "landed x"`
- **THEN** the published `agent.advanced-main` SHALL carry `merged_sha = "bbb222"`

#### Scenario: advanced-main after finish deleted the branch

- **GIVEN** `git paw finish` merged `feat/x`, reported its `target_tip` `ccc333` and deleted the branch
- **WHEN** the orchestrator runs `sweep.sh advanced-main --sha ccc333 feat/x "archived x"`
- **THEN** the published `agent.advanced-main` SHALL carry `merged_sha = "ccc333"`

### Requirement: broker.sh artifact carries the worktree tip

`broker.sh artifact` SHALL include `sha`, the worktree's `HEAD`, in the `done` artifact it publishes. In a worktree with no commit it SHALL omit `sha` and still publish.

#### Scenario: The change-complete artifact names the tip

- **GIVEN** an agent worktree whose `HEAD` is `def456`
- **WHEN** the agent runs `broker.sh --agent feat-x artifact`
- **THEN** the published `agent.artifact` SHALL carry `status = "done"` and `sha = "def456"`

### Requirement: sweep.sh freeze marks a branch under verification

`sweep.sh freeze <agent>` SHALL write `paw-frozen`, holding the agent worktree's `HEAD`, into that worktree's linked gitdir and publish `orchestrator.freeze` with that SHA and the authority credential. `sweep.sh verified` and `sweep.sh feedback-gate` SHALL remove the marker before publishing.

#### Scenario: Freeze then verify

- **GIVEN** agent `feat-x` at `HEAD` `aaa111`
- **WHEN** the orchestrator runs `sweep.sh freeze feat-x` and later `sweep.sh verified feat-x "ok"`
- **THEN** `paw-frozen` SHALL hold `aaa111` between the two commands and SHALL be gone afterwards

#### Scenario: A failed freeze publish leaves no marker

- **GIVEN** a broker that rejects the publish
- **WHEN** the orchestrator runs `sweep.sh freeze feat-x`
- **THEN** the command SHALL exit non-zero and no `paw-frozen` SHALL remain

### Requirement: Root-side message verbs report the sequence number

`sweep.sh feedback-gate`, `verified`, `freeze`, `answer` and `conflict-ack` SHALL print the sequence number of each message the broker accepted, as `seq <N>`, in their success line. A broker that returns no sequence number SHALL leave the success line without it.

#### Scenario: feedback-gate prints the seq

- **GIVEN** a broker that answers the publish with `{"seq": 42}`
- **WHEN** the orchestrator runs `sweep.sh feedback-gate feat-x testing "rebase onto main"`
- **THEN** the output SHALL contain `seq 42`

### Requirement: sweep.sh delivery reports whether a message was read

`sweep.sh delivery <agent> [<seq>]` SHALL read `GET /status` and print `read`, `delivered (pane)` or `unread` for the given `seq`. Without a `seq` it SHALL list the agent's unread orchestrator messages with their `seq` and age, and each pane-delivered `seq` above the cursor marked `delivered (pane)`. It SHALL exit `0` when everything asked about is read or pane-delivered and `1` otherwise.

#### Scenario: Unread feedback is reported

- **GIVEN** orchestrator feedback `seq` 42 for `feat-x` that `feat-x` has not polled past
- **WHEN** the orchestrator runs `sweep.sh delivery feat-x 42`
- **THEN** the output SHALL be `unread` and the exit status SHALL be `1`

#### Scenario: Read feedback is reported

- **GIVEN** `feat-x` has polled with `since=42`
- **WHEN** the orchestrator runs `sweep.sh delivery feat-x 42`
- **THEN** the output SHALL be `read` and the exit status SHALL be `0`

#### Scenario: Pane-delivered feedback is reported

- **GIVEN** orchestrator feedback `seq` 42 for `feat-x`, unpolled and recorded as pane-delivered
- **WHEN** the orchestrator runs `sweep.sh delivery feat-x 42`
- **THEN** the output SHALL be `delivered (pane)` and the exit status SHALL be `0`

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

### Requirement: sweep.sh feedback-gate --tell types the feedback into the agent's pane

`sweep.sh feedback-gate --tell <agent> <gate> <message…>` SHALL publish the feedback as `feedback-gate` does, then type the same gate-prefixed text into the agent's pane through the `sweep.sh tell` path, and print the published `seq` and the typing result. When the typing reports `delivered`, it SHALL POST that `seq` for the agent to `/pane-delivered` with the credential from `git paw __authority`.

#### Scenario: Delivered feedback is recorded as pane-delivered

- **GIVEN** a broker that answers the publish with `{"seq": 42}` and a typing step that reports `delivered`
- **WHEN** the orchestrator runs `sweep.sh feedback-gate --tell feat-x testing "rebase onto main"`
- **THEN** the output SHALL contain `seq 42` and `delivered`
- **AND** the helper SHALL POST `{"agent_id": "feat-x", "seq": 42}` to `/pane-delivered` with `X-Paw-Authority`
- **AND** the exit status SHALL be `0`

### Requirement: sweep.sh feedback-gate --tell records nothing when a step fails

When the publish fails, `feedback-gate --tell` SHALL type nothing and exit non-zero. When the typing reports `wedged` or `refused`, or `__send` fails, it SHALL record nothing, keep the published feedback, and exit with the status `sweep.sh tell` gives for that result.

#### Scenario: Wedged typing records nothing

- **GIVEN** a broker that answers the publish with `{"seq": 42}` and a typing step that reports `wedged`
- **WHEN** the orchestrator runs `sweep.sh feedback-gate --tell feat-x testing "rebase onto main"`
- **THEN** the helper SHALL NOT POST to `/pane-delivered`
- **AND** the exit status SHALL be `2`

#### Scenario: A failed publish types nothing

- **GIVEN** a broker that refuses the publish
- **WHEN** the orchestrator runs `sweep.sh feedback-gate --tell feat-x testing "rebase onto main"`
- **THEN** the helper SHALL NOT run the typing step
- **AND** the exit status SHALL be non-zero

### Requirement: A plain sweep.sh tell records nothing at the broker

`sweep.sh tell` SHALL NOT POST to `/pane-delivered`, whatever text it types.

#### Scenario: A plain tell records nothing

- **GIVEN** orchestrator feedback `seq` 42 for `feat-x`, unpolled
- **WHEN** the orchestrator runs `sweep.sh tell feat-x "poll your inbox"` and it reports `delivered`
- **THEN** the helper SHALL NOT POST to `/pane-delivered`
- **AND** `sweep.sh delivery feat-x 42` SHALL still print `unread`
