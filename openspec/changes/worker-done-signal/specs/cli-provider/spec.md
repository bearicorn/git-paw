## MODIFIED Requirements

### Requirement: The boot-block form follows the record's MCP capability

The system SHALL render the MCP form of the boot block for a worker only when both hold: the worker's CLI record is MCP-capable, and the worker's launch attaches git-paw's MCP server to that CLI. Otherwise it SHALL render the helper-script form. The CLI record SHALL NOT decide on its own whether the server is attached: the launch builder records that as a separate fact. A launch that does not itself configure the server SHALL record it as not attached. An explicit `mcp` on the CLI's
`[clis.<id>]` entry SHALL win for capability; only when `mcp` is unset SHALL the family supply the default (the
`claude`, `codex`, `agy` and `cursor-agent` families are MCP-capable, `generic` and `qwen` are
not). Capability SHALL never come from matching the CLI id against a list of names.

#### Scenario: A declared Claude variant receives the MCP form

- **GIVEN** `[clis.claude-oss] family = "claude"`
- **AND** a worker launch that attaches git-paw's MCP server
- **WHEN** a worker using `claude-oss` is booted
- **THEN** its boot block SHALL use the MCP publish-tool form

Test: `agent_cli::tests::boot_form_needs_capability_and_attached_server`

#### Scenario: An MCP-capable worker without an attached server receives the helper form

- **GIVEN** `[clis.claude-oss] family = "claude"`
- **AND** a worker launch that does not attach git-paw's MCP server
- **WHEN** a worker using `claude-oss` is booted
- **THEN** its boot block SHALL use the `broker.sh` helper form

Test: `agent_cli::tests::boot_form_needs_capability_and_attached_server`

#### Scenario: An undeclared custom CLI receives the helper form

- **GIVEN** `[clis.claude-oss]` with no `family` and no `mcp`
- **WHEN** a worker using `claude-oss` is booted
- **THEN** its boot block SHALL use the `broker.sh` helper form

#### Scenario: An explicit mcp key overrides the family default

- **GIVEN** `[clis.claude-oss] family = "claude"` with `mcp = false`, and `[clis.my-agent]` with no `family` and `mcp = true`
- **WHEN** the CLI record for each is resolved
- **THEN** `claude-oss` SHALL NOT be MCP-capable
- **AND** `my-agent` SHALL be MCP-capable

#### Scenario: A declared family reaches the worker's boot prompt end to end

- **GIVEN** a broker-enabled config with `[clis.paw-stub] family = "claude"` and no `mcp` key, selected for a worker
- **AND** a launch path that does not attach git-paw's MCP server
- **WHEN** the session is launched with `git paw start`
- **THEN** the boot prompt delivered to that worker's pane SHALL contain the `broker.sh` helper invocations, not the MCP publish-tool form
