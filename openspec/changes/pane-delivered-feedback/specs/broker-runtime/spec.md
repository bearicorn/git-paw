## ADDED Requirements

### Requirement: The orchestrator records feedback typed into an agent's pane

The broker SHALL serve `POST /pane-delivered` with a JSON body `{"agent_id": "<id>", "seq": <N>}` and SHALL refuse a request without a valid `X-Paw-Authority` credential with `403`. When `seq` names an orchestrator `agent.feedback` or `orchestrator.freeze` in that agent's inbox, it SHALL record `seq` as pane-delivered for that agent and answer `204`. Otherwise it SHALL answer `404` and record nothing.

#### Scenario: A credentialed record of orchestrator feedback is accepted

- **GIVEN** orchestrator feedback `seq` 42 in the inbox of `feat-x`
- **WHEN** a client POSTs `{"agent_id": "feat-x", "seq": 42}` to `/pane-delivered` with the session credential
- **THEN** the response SHALL be `204`
- **AND** `seq` 42 SHALL be recorded as pane-delivered for `feat-x`

#### Scenario: A record without the credential is refused

- **GIVEN** orchestrator feedback `seq` 42 in the inbox of `feat-x`
- **WHEN** a client POSTs `{"agent_id": "feat-x", "seq": 42}` to `/pane-delivered` without `X-Paw-Authority`
- **THEN** the response SHALL be `403`
- **AND** nothing SHALL be recorded

#### Scenario: A seq that is not an orchestrator instruction for that agent is refused

- **GIVEN** `seq` 43 is an `agent.status` from `feat-y`
- **WHEN** a client POSTs `{"agent_id": "feat-x", "seq": 43}` to `/pane-delivered` with the session credential
- **THEN** the response SHALL be `404`
- **AND** nothing SHALL be recorded

### Requirement: Pane-delivered records live only in broker memory

A pane-delivered record SHALL NOT be logged as a broker message. A broker restart SHALL lose it, as it loses read cursors.

#### Scenario: A record is not logged

- **GIVEN** a running broker whose last logged sequence number is 42, holding orchestrator feedback `seq` 42 for `feat-x`
- **WHEN** `seq` 42 is recorded as pane-delivered for `feat-x`
- **THEN** `GET /log?since=42` SHALL return no entry

#### Scenario: A restart loses the record

- **GIVEN** orchestrator feedback for `feat-x` recorded as pane-delivered
- **WHEN** the broker restarts
- **THEN** `GET /status` SHALL show no `pane_delivered` seq for `feat-x`

## MODIFIED Requirements

### Requirement: The broker records how far each agent has read its inbox

When `GET /messages/<agent_id>?since=N` is served, the broker SHALL record `N` as that agent's read cursor if it exceeds the recorded one. `GET /status` SHALL report, per agent, the cursor and the count, oldest `seq` and oldest age of messages in its inbox above the cursor sent by the orchestrator, leaving out messages recorded as pane-delivered. `GET /status` SHALL list, per agent, the pane-delivered `seq`s above the cursor as `pane_delivered`.

#### Scenario: An unpolled message is unread

- **GIVEN** orchestrator feedback for `feat-x` logged as `seq` 42 and `feat-x` last polled with `since=40`
- **WHEN** `GET /status` is requested
- **THEN** `feat-x` SHALL show one unread orchestrator message with oldest `seq` 42

#### Scenario: Polling past a message marks it read

- **GIVEN** the state above
- **WHEN** `feat-x` polls with `since=42`
- **THEN** `GET /status` SHALL show no unread orchestrator message for `feat-x`

#### Scenario: A pane-delivered message is listed apart from unread ones

- **GIVEN** orchestrator feedback for `feat-x` logged as `seq` 42 and `seq` 43, `feat-x` last polled with `since=40`, and `seq` 42 recorded as pane-delivered
- **WHEN** `GET /status` is requested
- **THEN** `feat-x` SHALL show one unread orchestrator message with oldest `seq` 43
- **AND** its `pane_delivered` SHALL be `[42]`

### Requirement: A commit made over unread orchestrator messages is escalated

When a `committed` artifact arrives from an agent that has unread orchestrator `agent.feedback` or `orchestrator.freeze`, the broker SHALL put one `agent.question` tagged `[delivery]` into the orchestrator inbox, naming the agent, the artifact's `sha` when present, and each unread `seq`. An instruction recorded as pane-delivered before the artifact arrived SHALL NOT count as unread for this check. When no unread instruction remains, the broker SHALL NOT raise the question. It SHALL NOT repeat for the same unread set.

#### Scenario: Unread rebase feedback followed by a commit is flagged

- **GIVEN** orchestrator feedback `seq` 42 telling `feat-x` to rebase, unread by `feat-x`
- **WHEN** `feat-x` publishes a `committed` artifact with `sha = ccc333`
- **THEN** the orchestrator inbox SHALL receive one `[delivery]` question naming `feat-x`, `ccc333` and `42`

#### Scenario: A second commit over the same unread set is not re-flagged

- **GIVEN** the `[delivery]` question above was emitted
- **WHEN** `feat-x` commits again without polling
- **THEN** no further `[delivery]` question SHALL be emitted for `seq` 42

#### Scenario: A commit after pane-delivered feedback is not flagged

- **GIVEN** orchestrator feedback `seq` 42 for `feat-x`, unpolled, and recorded as pane-delivered
- **WHEN** `feat-x` publishes a `committed` artifact
- **THEN** no `[delivery]` question SHALL be emitted

#### Scenario: Only the instructions not pane-delivered are named

- **GIVEN** orchestrator feedback `seq` 42 and `seq` 43 for `feat-x`, both unpolled, with only `seq` 42 recorded as pane-delivered
- **WHEN** `feat-x` publishes a `committed` artifact with `sha = ccc333`
- **THEN** the orchestrator inbox SHALL receive one `[delivery]` question naming `43`
- **AND** the question SHALL NOT name `42`

#### Scenario: A pane-delivered record made after the commit does not clear it

- **GIVEN** orchestrator feedback `seq` 42 for `feat-x`, unpolled and not pane-delivered
- **WHEN** `feat-x` publishes a `committed` artifact, and `seq` 42 is recorded as pane-delivered afterwards
- **THEN** the `[delivery]` question naming `42` SHALL have been emitted
