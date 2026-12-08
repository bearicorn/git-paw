## ADDED Requirements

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

## MODIFIED Requirements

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
