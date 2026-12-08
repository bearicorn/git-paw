## MODIFIED Requirements

### Requirement: Standard boot block format

The system SHALL provide a standardized boot instruction block that contains exactly four essential runtime events: register, done, blocked, and question. The boot block SHALL use a consistent format with clear section headers and a pre-expanded invocation for each event.

Each of the four events SHALL be expressed either as an invocation of the bundled broker helper script or as an invocation of the corresponding MCP publish tool. The MCP form SHALL be rendered only when both hold: the target CLI is MCP-capable (*Per-CLI MCP capability override*), and the worker's launch attaches git-paw's MCP server to that CLI. In every other case the helper-script form SHALL be used. An MCP-capable CLI whose launch does not attach the server, and a CLI whose MCP support is unknown or absent, both get the helper-script form. The set of events, their names, and their meanings SHALL be identical in both forms; only the invocation mechanism differs.

#### Scenario: Boot block contains all four essential events

- **WHEN** the boot block is generated
- **THEN** it SHALL contain sections for:
  1. REGISTER - Initial status publication
  2. DONE - Task completion reporting
  3. BLOCKED - Dependency waiting notification
  4. QUESTION - Uncertainty escalation

#### Scenario: Boot block uses consistent formatting

- **WHEN** the boot block is generated
- **THEN** it SHALL use the format:
  ```
  ## BOOT INSTRUCTIONS - DO NOT REMOVE

  1. REGISTER: <instructions>
     <pre-expanded invocation>

  2. DONE: <instructions>
     <pre-expanded invocation>

  3. BLOCKED: <instructions>
     <pre-expanded invocation>

  4. QUESTION: <instructions>
     <pre-expanded invocation>
  ```
- **AND** each `<pre-expanded invocation>` SHALL be either a bundled broker helper invocation or an MCP publish tool invocation, per the rule above

#### Scenario: MCP-capable CLI receives the tool form

- **GIVEN** a target CLI that is MCP-capable
- **AND** a worker launch that attaches git-paw's MCP server to that CLI
- **WHEN** the boot block is rendered for that worker
- **THEN** the four events SHALL be expressed as MCP publish tool invocations

#### Scenario: MCP-capable CLI without the server attached receives the helper form

- **GIVEN** a target CLI that is MCP-capable, such as `claude`
- **AND** a worker launch that does not attach git-paw's MCP server
- **WHEN** the boot block is rendered for that worker
- **THEN** the four events SHALL be expressed as bundled broker helper invocations
- **AND** the block SHALL NOT name any MCP publish tool

Test: `skills::tests::boot_block_mcp_capable_without_attached_server_uses_helper_form`

#### Scenario: Non-MCP CLI receives the helper form

- **GIVEN** a target CLI that does not speak MCP
- **WHEN** the boot block is rendered for that CLI
- **THEN** the four events SHALL be expressed as bundled broker helper invocations

#### Scenario: Unknown MCP support falls back to the helper form

- **GIVEN** a target CLI whose MCP support is not known
- **WHEN** the boot block is rendered for that CLI
- **THEN** the helper-script form SHALL be used

#### Scenario: Both forms carry the same four events

- **WHEN** the MCP form and the helper form of the boot block are compared
- **THEN** both SHALL cover exactly register, done, blocked, and question
- **AND** neither SHALL add or omit an event relative to the other

### Requirement: Per-CLI MCP capability override

The system SHALL decide whether a target CLI "speaks MCP" from the CLI identity. Being MCP-capable is one of the two conditions for the MCP tool form of the boot block (*Standard boot block format*). The other is that the worker's launch attaches git-paw's MCP server. Resolution SHALL consult, in order: (1) an explicit `mcp = true` or `mcp = false` on the matching `[clis.<name>]` entry; (2) when `mcp` is unset, the MCP capability of the CLI's provider family (per `cli-provider`): the `claude`, `codex`, `cursor-agent` and `agy` families are MCP-capable and a known CLI resolves its own family, so with no `[clis]` entries the MCP-capable CLIs SHALL be exactly `claude`, `codex`, `cursor-agent`, and `agy`; (3) otherwise not MCP-capable, so the helper-script form is used. The lookup SHALL use the leading whitespace-delimited token of the CLI identity (the `[clis.<name>]` key or built-in / pass-through name), never the resolved launch command, so a custom variant whose `command` is a built-in binary does not inherit that binary's MCP capability without opting in, either with `mcp = true` or by declaring its `family`.

The `mcp` field SHALL be optional: when unset it SHALL NOT be serialized, and a config without it SHALL load and behave exactly as before this requirement. Every launch path that renders a boot block (bare start, spec-driven start, and `git paw add`) SHALL apply the same resolution.

#### Scenario: A custom CLI opts in to the MCP form

- **GIVEN** `[clis.claude-oss] command = "claude"` with `mcp = true`
- **AND** a worker launch that attaches git-paw's MCP server
- **WHEN** the boot block is rendered for CLI `claude-oss`
- **THEN** the four events SHALL be expressed as MCP publish tool invocations

Test: `skills::tests::cli_speaks_mcp_honours_config_opt_in`

#### Scenario: A built-in MCP CLI can be opted out

- **GIVEN** `[clis.claude] command = "claude"` with `mcp = false`
- **WHEN** MCP capability is resolved for CLI `claude`
- **THEN** it SHALL resolve to not MCP-capable and the helper-script form SHALL be used

Test: `skills::tests::cli_speaks_mcp_honours_config_opt_out`

#### Scenario: A custom CLI without the field keeps the helper form

- **GIVEN** `[clis.claude-oss] command = "claude"` with no `mcp` field
- **WHEN** MCP capability is resolved for CLI `claude-oss`
- **THEN** it SHALL resolve to not MCP-capable

Test: `skills::tests::cli_speaks_mcp_unset_custom_cli_falls_back_to_helper`

#### Scenario: A declared family supplies the default

- **GIVEN** `[clis.claude-oss] command = "claude"` with `family = "claude"` and no `mcp` field
- **WHEN** MCP capability is resolved for CLI `claude-oss`
- **THEN** it SHALL resolve MCP-capable

#### Scenario: An explicit `mcp` wins over a declared family

- **GIVEN** `[clis.claude-oss] command = "claude"` with `family = "claude"` and `mcp = false`
- **WHEN** MCP capability is resolved for CLI `claude-oss`
- **THEN** it SHALL resolve to not MCP-capable

#### Scenario: Built-in MCP-capable set names Cursor's agent CLI

- **GIVEN** no `[clis]` entries
- **WHEN** MCP capability is resolved for `claude`, `codex`, `cursor-agent`, `agy`, `cursor`, and `aider`
- **THEN** the first four SHALL resolve MCP-capable
- **AND** `cursor` and `aider` SHALL resolve not MCP-capable

Test: `skills::tests::cli_speaks_mcp_known_clis_true_unknown_clis_false`

#### Scenario: Unset `mcp` is omitted on serialization

- **GIVEN** a `CustomCli` with `mcp` unset
- **WHEN** the config is serialized to TOML and loaded back
- **THEN** the serialized text SHALL NOT contain an `mcp` key
- **AND** the round-tripped value SHALL equal the original

Test: `config::tests::custom_cli_mcp_field_round_trips_and_is_skipped_when_unset`

#### Scenario: Launch path renders the opted-in form

- **GIVEN** a config with `[clis.paw-stub]` (`mcp = true`) selected for a worker
- **AND** a worker launch that attaches git-paw's MCP server
- **WHEN** the worker's boot prompt is built
- **THEN** it SHALL contain the MCP publish tool form, not the `broker.sh` helper invocations

Test: `commands::launch::tests::mcp_opt_in_with_attached_server_renders_tool_form`

#### Scenario: An opted-in CLI without an attached server reaches the worker in the helper form

- **GIVEN** a broker-enabled config with `[clis.paw-stub]` (`mcp = true`) selected for a worker
- **AND** a launch path that does not attach git-paw's MCP server
- **WHEN** the session is launched
- **THEN** the boot prompt delivered to that worker's pane SHALL contain the `broker.sh` helper invocations, not the MCP publish tool form

Test: `tests/cli_launch_identity_e2e.rs::mcp_opt_in_without_attached_server_reaches_worker_as_helper_form`

## ADDED Requirements

### Requirement: Boot block event content

The boot block SHALL give one instruction per event: REGISTER publishes a working status with the message "booting" immediately; DONE reports task completion (*Boot block DONE section asks for done after the final commit*); BLOCKED publishes `agent.blocked` with the dependency; QUESTION publishes `agent.question` and tells the agent to WAIT for the answer.

#### Scenario: QUESTION event emphasizes waiting

- **WHEN** the QUESTION section is examined
- **THEN** it SHALL contain the phrase "DO NOT continue until you receive an answer!"
- **AND** the instruction SHALL be in bold or uppercase for emphasis

Test: `skills::tests::boot_block_question_section_emphasizes_waiting`

### Requirement: Boot block DONE section asks for done after the final commit

The DONE section SHALL tell the agent to commit with `git commit`, and SHALL say the post-commit hook publishes `agent.artifact { status: "committed" }` per commit, which is not the change-complete signal. It SHALL tell the agent to publish `agent.artifact { status: "done" }` exactly once after its final commit, code changes included, and SHALL warn against publishing `done` while the worktree has uncommitted changes.

#### Scenario: DONE section leads with commit-first instruction

- **GIVEN** the rendered boot block produced by the boot-block builder for any branch, in either form
- **WHEN** the DONE section body is examined
- **THEN** it SHALL contain an instruction directing the agent to commit its work via `git commit`
- **AND** the commit instruction SHALL appear before the `agent.artifact { status: "done" }` invocation in the section body
- **AND** the section SHALL state that the post-commit hook auto-publishes `agent.artifact { status: "committed" }` on each commit and that this event is not the change-complete signal

Test: `skills::tests::boot_block_done_section_leads_with_commit_instruction`, `skills::tests::boot_block_done_section_names_committed_status_published_by_hook`

#### Scenario: DONE section requires done after the final commit, code changes included

- **GIVEN** the rendered boot block produced by the boot-block builder for any branch, in either form
- **WHEN** the DONE section body is examined
- **THEN** it SHALL tell the agent to publish `agent.artifact { status: "done" }` exactly once after its final commit
- **AND** it SHALL state that this applies to tasks that produce code changes as well as to code-less tasks
- **AND** it SHALL NOT tell the agent to skip publishing for tasks that produce code changes
- **AND** it SHALL contain an emphasised (bold or uppercase) warning that the agent SHALL NOT publish `done` while the worktree has uncommitted changes, and SHALL commit first

Test: `skills::tests::boot_block_done_section_requires_done_after_final_commit`, `skills::tests::boot_block_done_section_warns_against_manual_done_with_uncommitted_changes`

#### Scenario: DONE section carries a copy-pasteable done invocation

- **GIVEN** the helper form of the rendered boot block for any branch
- **WHEN** the DONE section body is examined
- **THEN** it SHALL include a complete, copy-pasteable `.git-paw/skills/coordination/scripts/broker.sh artifact` invocation publishing `agent.artifact` with `status: "done"`
- **AND** the published message SHALL use the same JSON shape as in prior boot-block versions (type `agent.artifact`, payload fields `status`, `exports`, `modified_files`)

Test: `skills::tests::boot_block_done_section_retains_manual_done_helper`

### Requirement: Boot block events use the helper or an MCP tool, never raw curl

In the helper form, each event SHALL be an invocation of the coordination package's `broker.sh` helper at its package path, rendered from the package registry. In the MCP form, each event SHALL be the matching MCP publish tool invocation. Neither form SHALL inline a raw `curl` to the broker URL; the URL and JSON shaping live in the helper or the MCP server.

#### Scenario: Each event invokes the broker helper

- **GIVEN** the helper form of the boot block
- **WHEN** the boot block is examined
- **THEN** each of the four events SHALL have:
  - Clear one-line description of when to use it
  - A `.git-paw/skills/coordination/scripts/broker.sh` invocation with the
    arguments appropriate to the event
  - Appropriate message content for the event type

Test: `skills::tests::boot_block_all_four_events_call_helper_no_raw_curl`, `skills::tests::boot_block_contains_pre_expanded_helper_invocations`

#### Scenario: Boot block contains no raw broker curl

- **WHEN** the rendered boot block is examined in either form
- **THEN** it SHALL NOT contain a raw `curl` command targeting the
  broker URL for the REGISTER, DONE, BLOCKED, or QUESTION
  events
- **AND** in the helper form those events SHALL be expressed as
  `.git-paw/skills/coordination/scripts/broker.sh` invocations instead

Test: `skills::tests::boot_block_uses_helper_not_raw_broker_url`, `skills::tests::boot_block_mcp_form_calls_publish_tools_no_helper_script`

#### Scenario: The boot-block template carries no literal helper path

- **WHEN** the bundled boot-block templates are inspected before rendering
- **THEN** they SHALL name the broker helper only through its registry placeholder

Test: `skills::tests::no_bundled_template_carries_a_literal_helper_path`

### Requirement: The MCP boot-block form names the helper fallback for each event

When the MCP form of the boot block is rendered, the REGISTER, DONE, BLOCKED and QUESTION sections SHALL each name the equivalent pre-expanded `.git-paw/skills/coordination/scripts/broker.sh` invocation. The section SHALL tell the agent to use that invocation when the MCP publish tool is not available in its session, or when the tool returns an error. The helper path SHALL be rendered from the package registry, like every other helper reference.

#### Scenario: Each MCP event names its broker.sh fallback

- **GIVEN** the MCP form of the boot block rendered for agent `feat-test`
- **WHEN** each of the four event sections is examined
- **THEN** each SHALL contain its MCP publish tool invocation
- **AND** each SHALL contain the matching `.git-paw/skills/coordination/scripts/broker.sh --agent feat-test` invocation, with a sentence saying to use it when the tool is unavailable or fails

Test: `skills::tests::boot_block_mcp_form_names_helper_fallback_per_event`

#### Scenario: The DONE fallback publishes done

- **GIVEN** the MCP form of the boot block
- **WHEN** the DONE section is examined
- **THEN** its fallback SHALL be the `broker.sh --agent <id> artifact` invocation that publishes `agent.artifact { status: "done" }`

## REMOVED Requirements

### Requirement: Boot block content requirements

**Reason**: Its DONE item told agents not to publish anything manually for tasks that produce code changes, and kept `done` for code-less tasks. That contradicts `skill-agent`'s *Coordination skill — stand-by after final commit*, and workers that followed it went idle at `committed`.

**Migration**: Split into *Boot block event content* (REGISTER, BLOCKED and QUESTION), *Boot block DONE section asks for done after the final commit* and *Boot block events use the helper or an MCP tool, never raw curl*. Every scenario carries over except the code-less scoping. Scenario *DONE section scopes manual done to code-less tasks* becomes *DONE section requires done after the final commit, code changes included* (test `boot_block_done_section_scopes_manual_done_to_code_less_tasks` becomes `boot_block_done_section_requires_done_after_final_commit`). Scenario *DONE section retains the manual done fallback for code-less tasks* becomes *DONE section carries a copy-pasteable done invocation*, with the same test.
