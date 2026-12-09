# boot-block Specification

## Purpose

This capability defines the standardized boot-instruction block injected into each agent and the shared machinery that renders it. It covers the block's format and content (exactly four runtime events — register, done, blocked, question — expressed as `broker.sh` helper invocations, commit-first task completion with a code-less manual-done fallback, and paste-handling guidance), `{{VARIABLE_NAME}}` template substitution with branch-ID slugification and full pre-expansion at render time, and the shared pure `build_boot_block(branch_id, broker_url, &CliProfile) -> String` helper in `src/skills.rs` that every launch path uses to assemble the identical block. It also covers every injection path by which the rendered boot block reaches an agent pane: supervisor-mode prepending of the boot block (and, when configured, governance-documents and drive-loop coordination sections) to each pane-bound agent's prompt, manual (non-supervisor) mode pre-fill of the boot block into each pane's input line without sending Enter, and boot-block parity for the bare `git paw start --from-specs` launch path (`--from-all-specs` is the canonical flag and `--from-specs` a deprecated alias retained for backward compatibility, scheduled for removal at v1.0.0).

## Requirements

### Requirement: Standard boot block format

The system SHALL provide a boot block with exactly four events (register, done, blocked, question), each under a clear section header with a pre-expanded invocation. Each event SHALL be a broker helper invocation, or an MCP publish tool invocation only when the CLI is MCP-capable and the worker's launch attaches git-paw's MCP server; otherwise the helper form. Both forms SHALL carry the same events with the same meanings.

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

### Requirement: Paste handling instructions

The boot block SHALL include specific instructions for handling paste operations, particularly the requirement to send a second Enter key after pasted content, in both the helper and MCP forms. The explanation of how the agent's CLI displays pasted text SHALL come from the agent's CLI-family boot fragment: the `claude` fragment SHALL explain that the CLI collapses pasted text into `[Pasted text #N]`, and the `generic` fragment SHALL explain the behavior without naming a vendor.

#### Scenario: Paste handling instruction included

- **WHEN** the boot block is examined, for any CLI family
- **THEN** it SHALL contain instructions about paste detection
- **AND** it SHALL mention the need for a second Enter key

Test: `skills::tests::paste_handling_instruction_included_for_every_family`

#### Scenario: Paste instruction format

- **GIVEN** an agent whose resolved CLI profile has family `claude`
- **WHEN** the paste handling section of its boot block is examined
- **THEN** it SHALL explain that pasted text is collapsed into `[Pasted text #N]`
- **AND** it SHALL instruct the agent to send an additional Enter after paste operations

Test: `skills::tests::paste_instruction_format_for_a_claude_family_agent`

#### Scenario: Paste instruction for a generic agent names no vendor

- **GIVEN** an agent whose resolved CLI profile has family `generic`
- **WHEN** the paste handling section of its boot block is examined
- **THEN** it SHALL instruct the agent to send an additional Enter after paste operations
- **AND** it SHALL NOT name a vendor product

Test: `skills::tests::paste_instruction_for_a_generic_agent_names_no_vendor`

### Requirement: Template variable substitution

The system SHALL support template variable substitution in boot blocks using the syntax `{{VARIABLE_NAME}}`. The system SHALL replace these variables with actual values at render time.

#### Scenario: Branch ID substitution

- **GIVEN** boot block template containing `{{BRANCH_ID}}`
- **WHEN** `build_boot_block("feat/errors", "http://localhost:9119", &profile)` is called
- **THEN** all occurrences of `{{BRANCH_ID}}` SHALL be replaced with `"feat-errors"`

Test: `skills::tests::boot_template_branch_id_substitution`

#### Scenario: Broker URL substitution

- **GIVEN** boot block template containing `{{GIT_PAW_BROKER_URL}}`
- **WHEN** `build_boot_block("feat/errors", "http://localhost:9119", &profile)` is called
- **THEN** all occurrences of `{{GIT_PAW_BROKER_URL}}` SHALL be replaced with `"http://localhost:9119"`

Test: `skills::tests::boot_template_broker_url_substitution`

### Requirement: Branch ID slugification

The system SHALL apply slugification to branch IDs during substitution to ensure valid agent IDs. Slugification SHALL replace `/` with `-` and remove any special characters.

#### Scenario: Branch slugification

- **GIVEN** branch name `"feat/errors"`
- **WHEN** substituted into boot block
- **THEN** it SHALL become `"feat-errors"`

#### Scenario: Complex branch name slugification

- **GIVEN** branch name `"fix/topological-cycle-fallback"`
- **WHEN** substituted into boot block
- **THEN** it SHALL become `"fix-topological-cycle-fallback"`

### Requirement: Pre-expansion at render time

The system SHALL expand all template variables before the boot block is injected into agent panes. This SHALL prevent shell expansion permission prompts in agent CLIs.

#### Scenario: All templates expanded before injection

- **GIVEN** boot block template with multiple `{{VARIABLE}}` placeholders
- **WHEN** `build_boot_block()` returns
- **THEN** the returned string SHALL contain no `{{` or `}}` characters
- **AND** all variables SHALL be replaced with actual values

#### Scenario: Invalid template variables handled gracefully

- **GIVEN** boot block template with unknown variable `{{UNKNOWN_VAR}}`
- **WHEN** `build_boot_block()` is called
- **THEN** the unknown variable SHALL be left as-is (no crash)
- **AND** a warning SHALL be logged

### Requirement: Shared boot block helper function

The system SHALL provide a shared `build_boot_block()` function in `src/skills.rs` that can be called from both supervisor and manual mode code paths.

#### Scenario: Function is accessible from multiple modules

- **GIVEN** `build_boot_block()` defined in `src/skills.rs`
- **WHEN** called from `src/main.rs` (supervisor mode)
- **THEN** it SHALL return the boot block string

#### Scenario: Same function used in manual mode

- **GIVEN** `build_boot_block()` defined in `src/skills.rs`
- **WHEN** called from `src/tmux.rs` (manual mode)
- **THEN** it SHALL return the same boot block string

### Requirement: Helper function signature

The `build_boot_block()` function SHALL take the branch id, the broker URL, and the agent's resolved CLI profile, and SHALL return the rendered boot block as a `String`:
```rust
pub fn build_boot_block(branch_id: &str, broker_url: &str, cli: &CliProfile) -> String
```
where `CliProfile` is the resolved per-CLI record of the `cli-provider` capability. The profile SHALL be the function's only source of per-CLI choice: its MCP capability picks the helper or the MCP form, and its family picks the CLI-family boot fragment. No caller SHALL pass a CLI name or a separately computed flag.

#### Scenario: Function accepts required parameters

- **WHEN** `build_boot_block("feat/errors", "http://localhost:9119", &profile)` is called with a resolved profile
- **THEN** it SHALL accept the parameters without error

Test: `skills::tests::build_boot_block_accepts_required_parameters`

#### Scenario: Function returns boot block string

- **WHEN** `build_boot_block("feat/errors", "http://localhost:9119", &profile)` is called
- **THEN** it SHALL return a `String` containing the boot instructions

Test: `skills::tests::build_boot_block_returns_boot_block_string`

#### Scenario: The generic profile yields the helper form with the generic fragment

- **GIVEN** the profile of family `generic` with no `mcp` override
- **WHEN** `build_boot_block` is called with it
- **THEN** the result SHALL be the helper form
- **AND** SHALL contain the `generic` boot fragment

Test: `skills::tests::generic_profile_yields_the_helper_form_with_the_generic_fragment`

### Requirement: Helper function reusability

The `build_boot_block()` function SHALL be designed for maximum reusability with no dependencies on calling context or global state.

#### Scenario: Function is pure (no side effects)

- **GIVEN** same input parameters
- **WHEN** `build_boot_block()` is called multiple times
- **THEN** it SHALL return identical output each time

#### Scenario: Function requires no external state

- **WHEN** `build_boot_block()` is called
- **THEN** it SHALL not access any global variables, configuration, or external services
- **AND** it SHALL only use its input parameters

### Requirement: Helper function testing

The `build_boot_block()` function SHALL be fully testable with comprehensive unit test coverage.

#### Scenario: Function can be tested in isolation

- **WHEN** unit tests call `build_boot_block()` with various inputs
- **THEN** the function SHALL produce expected output without requiring tmux or broker

#### Scenario: Edge cases are testable

- **WHEN** tests provide edge case inputs (empty strings, special characters)
- **THEN** the function SHALL handle them gracefully

### Requirement: Supervisor mode boot block prepending

In supervised auto-start mode, the system SHALL prepend the boot instruction block to each coding agent's task prompt before injecting it into the agent's tmux pane (panes 1..N). The dashboard pane (pane 0) is a TUI process and SHALL NOT receive a `send-keys` boot block. No other pane exists in the session.

#### Scenario: Boot block prepended to agent prompts

- **GIVEN** agent task prompt "Implement error handling"
- **WHEN** `cmd_supervisor()` constructs the full prompt for the coding agent pane
- **THEN** the injected text SHALL be:
  ```
  <boot_block>\n\nImplement error handling
  ```

#### Scenario: Boot block comes before task content

- **GIVEN** any coding-agent pane receiving its initial prompt
- **WHEN** the prompt is injected
- **THEN** the boot block SHALL appear first
- **AND** the actual task content SHALL appear after two newlines

#### Scenario: Dashboard pane receives no boot block

- **WHEN** `cmd_supervisor()` injects boot prompts
- **THEN** no boot block SHALL be sent to pane 0

### Requirement: Supervisor boot block timing

The system SHALL inject boot blocks during the supervised launch sequence, after tmux session creation and each coding-agent pane's launch-readiness gate, and before `cmd_supervisor()` returns (or, under `--unattended`, before the drive loop starts).

#### Scenario: Boot blocks injected before cmd_supervisor returns

- **GIVEN** `cmd_supervisor()` is executing without `--unattended`
- **WHEN** coding-agent panes are created and pass the readiness gate
- **THEN** boot blocks SHALL be injected for every coding-agent pane
- **AND** all `send-keys` calls SHALL complete before `cmd_supervisor()` returns

### Requirement: All agents receive boot blocks

In supervised mode, the system SHALL ensure every coding agent pane receives the boot instruction block, regardless of whether the agent has a spec file or uses a default prompt. The dashboard pane is excluded (it runs a TUI process, not a chat-style agent), and no orchestrator pane exists in the session to receive one.

#### Scenario: Coding agents with specs receive boot blocks

- **GIVEN** a coding agent pane with spec file content
- **WHEN** the prompt is constructed
- **THEN** the boot block SHALL be prepended to the spec content

#### Scenario: Coding agents without specs receive boot blocks

- **GIVEN** a coding agent pane with no spec file (default prompt)
- **WHEN** the prompt is constructed
- **THEN** the boot block SHALL be prepended to the default prompt

#### Scenario: No boot block is built for a supervisor identity

- **WHEN** a supervised launch builds its boot blocks
- **THEN** no boot block SHALL be built with `BRANCH_ID = supervisor`

### Requirement: Boot prompt includes governance documents section

When the orchestrator context — the repo-root sidecar `.git-paw/AGENTS.local.md` written by a supervised launch — is rendered AND `config.governance` has at least one path field set to `Some(_)`, the system SHALL append a "Governance documents" section to that context. The section SHALL list one bullet per configured path with the doc's canonical name and the configured path. Path fields whose value is `None` SHALL NOT appear in the bullet list.

When ALL `config.governance` path fields are `None`, the system SHALL omit the entire "Governance documents" section (no header, no empty bullet list, no placeholder text).

The section SHALL be a plain-text block separated from preceding content by a blank line. The section heading SHALL be the literal string `## Governance documents`.

The section SHALL NOT contain a "gates" sub-line, gate-flag summaries, or any per-doc enforcement metadata.

#### Scenario: Section omitted when no paths configured

- **GIVEN** `config.governance` with all five path fields `None`
- **WHEN** the orchestrator context is rendered
- **THEN** it SHALL NOT contain the substring `Governance documents`

#### Scenario: Section present with one path

- **GIVEN** `config.governance.dod = Some("docs/dod.md")` and the other path fields `None`
- **WHEN** the orchestrator context is rendered
- **THEN** it SHALL contain the heading `## Governance documents`
- **AND** the section SHALL contain a bullet referencing `dod` and `docs/dod.md`
- **AND** the section SHALL NOT contain bullets for `adr`, `test_strategy`, `security`, or `constitution`

#### Scenario: Section lists all configured paths in canonical order

- **GIVEN** `config.governance` with all five paths populated
- **WHEN** the orchestrator context is rendered
- **THEN** the section SHALL list five bullets in canonical order: `adr`, `test_strategy`, `security`, `dod`, `constitution`

#### Scenario: Section contains no gates summary

- **GIVEN** any `config.governance` configuration with at least one path set
- **WHEN** the orchestrator context is rendered
- **THEN** the "Governance documents" section SHALL NOT contain a "Gated docs" line, a "Governance gates" sub-section, or any text referencing per-doc gate flags

#### Scenario: The launch path renders the section

- **GIVEN** a configured governance path and `git paw start --supervisor`
- **WHEN** the launch completes
- **THEN** the written sidecar file SHALL contain the section (the renderer SHALL have a production caller on the launch path, not only in tests)

### Requirement: Governance section follows the supervisor skill content

The "Governance documents" section SHALL appear in the rendered orchestrator context (the repo-root sidecar `.git-paw/AGENTS.local.md`) *after* the orchestrator skill content rendered from the supervisor skill template and before any other trailing content, so the orchestrator reads governance configuration in the same context where it reads its own skill instructions. The orchestrator context SHALL carry no per-agent task content (no spec section and no file-ownership section), so no task content can precede or follow the governance section.

The section SHALL be produced by the same assembly the supervisor launch uses to write the orchestrator context (the repo-root sidecar `.git-paw/AGENTS.local.md`), so a configured `[governance]` table reaches every launched supervisor session — not only a context assembled outside the launch path.

#### Scenario: Section position follows the skill content

- **GIVEN** a configured `config.governance` and a supervised session being launched
- **WHEN** the repo-root sidecar is rendered
- **THEN** the position of `## Governance documents` SHALL come after the orchestrator skill heading (`## Supervisor Skills`, or whatever the skill heading is)
- **AND** the sidecar SHALL contain no `### Spec` and no `### File Ownership` heading

#### Scenario: A launched supervisor session carries the governance section

- **GIVEN** a repository whose config sets `[governance] dod = "docs/dod.md"` and `[supervisor] enabled = true`
- **WHEN** `git paw start --supervisor` launches the session
- **THEN** the orchestrator context written to the repo-root sidecar `.git-paw/AGENTS.local.md` SHALL contain the start-of-line heading `## Governance documents` and the bullet `- dod: docs/dod.md`
- **AND** the heading SHALL come after `## Supervisor Skills`

#### Scenario: A launched supervisor session without governance paths is unchanged

- **GIVEN** a repository whose config has no `[governance]` paths set and `[supervisor] enabled = true`
- **WHEN** `git paw start --supervisor` launches the session
- **THEN** the orchestrator context written to the repo-root sidecar `.git-paw/AGENTS.local.md` SHALL NOT contain a start-of-line `## Governance documents` heading

### Requirement: Drive-loop coordination in the supervisor boot context

When a session runs `--unattended` (an in-process drive loop that escalates every live permission prompt and approves none), git-paw SHALL include in the orchestrator context (the repo-root sidecar `.git-paw/AGENTS.local.md`) a directive stating that:

- a drive loop is running; it sweeps every coding-agent surface and records each live permission prompt, judgment call and merge decision on the broker, where the orchestrator reads them;
- no git-paw component approves permission prompts. The orchestrator SHALL relay each escalated permission prompt to the human and SHALL run `sweep.sh approve <agent|pane>` only when the human explicitly tells it to;
- the orchestrator handles the reasoning-level work the loop cannot: relaying prompts, verification, merge orchestration, and conflict handling;
- the loop publishes a `[drive] heartbeat:` question naming what the wave waits on after about 25 minutes without progress, and keeps running; it publishes a `[drive] loop exited:` question when it stops, after which no loop drives the session until `git paw start --unattended` is re-run.

When the session is NOT unattended (no drive loop), the orchestrator context SHALL NOT contain this directive. The orchestrator then finds stuck-on-prompt agents through its own sweep and relays their prompts to the human in the same way.

#### Scenario: Unattended orchestrator context announces the drive loop

- **GIVEN** a supervised session started with `--unattended`
- **WHEN** the repo-root sidecar is rendered
- **THEN** it SHALL contain the directive that a drive loop records escalations on the broker and that no component approves prompts
- **AND** it SHALL tell the orchestrator to relay each permission prompt to the human

#### Scenario: Unattended orchestrator context names the loop's broker notices

- **GIVEN** a supervised session started with `--unattended`
- **WHEN** the repo-root sidecar is rendered
- **THEN** its drive-loop directive SHALL name the `[drive] heartbeat:` and `[drive] loop exited:` questions
- **AND** SHALL say that after a `[drive] loop exited:` question the orchestrator re-runs `git paw start --unattended` to drive the session again

#### Scenario: Attended orchestrator context omits the drive-loop directive

- **GIVEN** a supervised session started WITHOUT `--unattended`
- **WHEN** the repo-root sidecar is rendered
- **THEN** it SHALL NOT contain the drive-loop coordination directive

#### Scenario: No orchestrator context tells the orchestrator to approve by pattern

- **WHEN** the repo-root sidecar is rendered for an attended or an `--unattended` session
- **THEN** it SHALL NOT instruct the orchestrator to approve prompts it judges safe
- **AND** it SHALL NOT instruct the orchestrator to select a "don't ask again" option

### Requirement: Manual mode boot block pre-fill

In manual broker mode on a **bare, human-driven launch** — `git paw start` with no spec selection and no supervisor mode — the system SHALL pre-fill the boot instruction block, followed by the worktree rule ("Launch prompts name the agent's worktree root"), into each agent pane's input line without sending an Enter key. This allows users to paste their actual task after the boot instructions. This pre-fill-only behaviour SHALL NOT apply to a spec-driven launch, where the task is supplied by the spec rather than typed by a human and an unsubmitted prompt would strand the agent; a spec-driven launch submits per "Boot-block injection in cmd_start_from_specs".

#### Scenario: Boot block pre-filled without Enter

- **GIVEN** broker-enabled session in manual mode launched with no spec selection
- **WHEN** agent panes are created
- **THEN** boot block SHALL be sent to input line, followed by the worktree rule naming that pane's worktree root
- **AND** no Enter key SHALL be sent
- **AND** cursor SHALL remain at end of the pre-filled text

#### Scenario: User can append task after boot block

- **GIVEN** boot block pre-filled in agent pane
- **WHEN** user pastes task instructions
- **THEN** task appears after boot block
- **AND** user can press Enter to submit combined content

#### Scenario: Spec-driven launch is not pre-fill-only

- **GIVEN** broker-enabled session launched with `--specs` or `--from-all-specs` and no supervisor mode
- **WHEN** agent panes are created
- **THEN** the boot prompt SHALL be submitted rather than left pre-filled

### Requirement: Manual mode injection timing

The system SHALL inject boot blocks in manual mode immediately after tmux session creation, before returning control to the user.

#### Scenario: Boot blocks injected during session setup

- **GIVEN** `git paw start --from-specs --cli claude` (manual mode)
- **WHEN** tmux session is created
- **THEN** boot blocks SHALL be pre-filled before command returns

### Requirement: Manual mode configuration

The system SHALL respect the same boot block configuration in manual mode as in supervisor mode, ensuring consistent behavior across all usage patterns.

#### Scenario: Configuration applies to manual mode

- **GIVEN** boot block configuration enabled
- **WHEN** manual mode session starts
- **THEN** boot blocks SHALL be pre-filled using same template

#### Scenario: Disabled configuration affects both modes

- **GIVEN** boot block configuration disabled (if implemented)
- **WHEN** manual mode session starts
- **THEN** no boot blocks SHALL be pre-filled

### Requirement: Boot-block injection in cmd_start_from_specs

When `git paw start --from-specs` is invoked WITHOUT supervisor mode (the bare from-specs path, routed by the dispatcher per `cli-parsing` to `cmd_start_from_specs`) AND `[broker] enabled = true` is set in config, the system SHALL inject a broker boot block into each coding agent pane after the tmux session is executed, and SHALL submit it.

The injection SHALL use the split-send + settle-delay submission mechanism required by `cli-resolution` ("Boot prompt submitted via split-send + settle delay"): the prompt text is sent literally, then `Enter` is sent as a separate keystroke after the per-CLI settle delay. A spec-driven launch SHALL NOT leave the prompt unsubmitted.

The injected prompt SHALL carry the boot block, the task prompt's prose and the worktree rule. The boot block carries the agent's `BRANCH_ID`, broker URL, and the publish patterns it needs to participate in broker coordination. The task prompt SHALL name the agent's assignment, and the spec's backend SHALL bring the agent into its format-native workflow — when the backend declares a workflow entry point (the apply invocation), that entry point SHALL be submitted as its own line per "A declared workflow entry point is submitted as its own composer line" — so the agent drives the spec workflow — walking its task list and marking tasks off — rather than improvising a private one. Without it an agent may complete the work while leaving every task unchecked, so `openspec status` and any orchestrator reading progress see none.

When `[broker] enabled = false`, no boot-block injection occurs (matching the existing `cmd_start` behaviour — the boot block is broker-specific content). The task prompt's prose and the worktree rule SHALL still be injected and submitted for a spec-driven launch, and a declared entry point still submitted after them, since the agent's assignment does not depend on the broker.

#### Scenario: Boot block is injected per agent pane in spec-mode-with-broker

- **GIVEN** `[broker] enabled = true` and `[supervisor]` is not configured (spec-mode-only)
- **AND** three pending spec changes are discovered
- **WHEN** `git paw start --from-specs` is invoked
- **THEN** the system SHALL inject once per spec pane (panes 1, 2, 3 with broker enabled and dashboard at pane 0)
- **AND** each injection SHALL carry the boot block produced for that pane's branch

#### Scenario: The spec-driven boot prompt is submitted

- **GIVEN** a spec-driven launch without supervisor mode
- **WHEN** the boot prompt has been injected into an agent pane
- **THEN** a separate `Enter` SHALL be sent after the settle delay
- **AND** the pane SHALL NOT be left with an unsubmitted prompt in its input line

#### Scenario: The task prompt is injected alongside the boot block

- **GIVEN** a spec-driven launch without supervisor mode, for a spec with a known backend
- **WHEN** the agent's prompt is built
- **THEN** it SHALL include the task prompt's prose naming the assignment
- **AND** the prompt SHALL match the one the supervisor path builds for the same spec
- **AND** a backend that declares an entry point SHALL have it submitted as a separate line, not inside the prompt

#### Scenario: Task prompt is injected even with the broker disabled

- **GIVEN** `[broker] enabled = false` and a spec-driven launch without supervisor mode
- **WHEN** agent panes are created
- **THEN** no boot block SHALL be injected
- **AND** the task prompt's prose and the worktree rule SHALL still be injected and submitted

#### Scenario: No boot-block injection when broker is disabled

- **GIVEN** `[broker] enabled = false`
- **AND** spec changes are discovered
- **WHEN** `git paw start --from-specs` is invoked
- **THEN** no broker boot block SHALL be injected
- **AND** the launch SHALL still proceed (panes are created, just without broker boot blocks)

#### Scenario: Boot-block injection failure is non-fatal

- **GIVEN** `[broker] enabled = true` and a pending spec change
- **AND** the underlying `tmux send-keys` invocation returns a non-zero exit (simulating a transient tmux issue)
- **WHEN** `git paw start --from-specs` is invoked
- **THEN** the launch SHALL proceed without erroring out
- **AND** the session SHALL still be saved
- **AND** the user SHALL still be guided to attach (per the non-TTY handling requirement in `cli-parsing`, or the actual attach when TTY is present)

#### Scenario: Pane offset accounts for dashboard

- **GIVEN** `[broker] enabled = true` and N pending spec changes
- **WHEN** the launch flow injects boot blocks
- **THEN** the first spec's boot block SHALL target pane index `1` (dashboard is at index `0`)
- **AND** the Nth spec's boot block SHALL target pane index `N`

### Requirement: AGENTS.md user-guide chapter reflects boot-prompt-full-body

`docs/src/user-guide/agents-md.md` SHALL describe AGENTS.md as
the source of truth for the spec body and SHALL state that the
supervisor-mode boot prompt points the agent at AGENTS.md plus
`openspec/changes/<id>/` rather than embedding the spec body in
the boot prompt. The chapter SHALL NOT describe AGENTS.md as
containing only "Branch + CLI + Spec content + Owned files"
(the v0.4 framing); it SHALL describe AGENTS.md as the full spec
artifact target.

#### Scenario: agents-md chapter describes the boot-prompt-full-body model

- **WHEN** `docs/src/user-guide/agents-md.md` is inspected
- **THEN** it states that AGENTS.md is the source of truth for the spec body
- **AND** it states that the supervisor-mode boot prompt points at AGENTS.md and `openspec/changes/<id>/`

### Requirement: Boot text does not invite peer cherry-picking

The bundled boot-block templates SHALL describe the `exports` field of a manual artifact publish without suggesting that peers will cherry-pick the announced items. Taking a peer's work onto one's own branch by cherry-picking is prohibited by the coordination skill, because it creates a second copy of a commit the supervisor later merges from the peer's branch and leaves the branch unmergeable; boot text shipped to every agent SHALL NOT contradict that rule. The templates SHALL NOT contain the phrase "cherry-pick" except as a prohibition.

#### Scenario: Boot templates describe exports without cherry-picking

- **WHEN** each bundled boot-block template is inspected
- **THEN** its description of `exports` SHALL NOT say peers cherry-pick the announced items
- **AND** the template SHALL NOT contain "cherry-pick" outside a statement prohibiting it

### Requirement: Per-CLI MCP capability override

The system SHALL decide whether a CLI is MCP-capable from its identity (the leading token: the `[clis.<name>]` key or built-in name), never its launch command. An explicit `mcp` on its `[clis.<name>]` entry wins; otherwise its provider family decides (`claude`, `codex`, `cursor-agent` and `agy` are MCP-capable); otherwise it is not. An unset `mcp` SHALL NOT be serialized. Every launch path SHALL apply this resolution.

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

Test: `commands::launch::permission_seeding_removed_tests::mcp_opt_in_with_attached_server_renders_tool_form`

#### Scenario: An opted-in CLI without an attached server reaches the worker in the helper form

- **GIVEN** a broker-enabled config with `[clis.paw-stub]` (`mcp = true`) selected for a worker
- **AND** a launch path that does not attach git-paw's MCP server
- **WHEN** the session is launched
- **THEN** the boot prompt delivered to that worker's pane SHALL contain the `broker.sh` helper invocations, not the MCP publish tool form

Test: `commands::launch::permission_seeding_removed_tests::mcp_opt_in_without_attached_server_reaches_worker_as_helper_form`

### Requirement: Launch prompts name the agent's worktree root

Every prompt git-paw injects into a coding agent pane at launch — the bare pre-fill, the spec-driven and supervised `start` prompts, the `git paw add` prompt, and a prompt held for an agent added while paused — SHALL end with the worktree rule: a bundled, project-agnostic template that names the absolute path of that agent's worktree root and states that every file the agent creates or edits SHALL lie under that directory, and never outside it — neither by an absolute path nor by a relative path that climbs out of it (such as `../` into the repository's main checkout). The path SHALL be the worktree path the session records for the agent, substituted at launch; the template SHALL name no project, tool or CLI.

#### Scenario: A child worktree's prompt names its absolute root

- **GIVEN** child placement and an agent on `feat/x` whose worktree is `<repo>/.git-paw/worktrees/feat-x`
- **WHEN** its launch prompt is composed
- **THEN** the prompt SHALL end with the worktree rule naming the absolute path `<repo>/.git-paw/worktrees/feat-x`
- **AND** the rule SHALL state that edits outside that directory, including through `../`, are not allowed

#### Scenario: Every launch path carries the rule

- **WHEN** the prompts built by the bare pre-fill, spec-driven `start`, supervised `start`, `git paw add`, and `add` to a paused session are inspected
- **THEN** each SHALL end with the worktree rule naming that agent's recorded worktree path

### Requirement: A declared workflow entry point is submitted as its own composer line

When an agent's task prompt declares a workflow entry point, the launch path that submits its prompt — spec-driven `start`, supervised `start`, `git paw add` to an active session, and the submit of a held prompt when a paused session is restarted — SHALL submit the entry point as a separate line after the prompt has been submitted, as follows:

0. The rendered entry point SHALL contain only letters, digits, `.`, `_`, `:`, `/`, space and `-`. The spec id substituted into the backend's template is a change-directory name that nothing validates, and a directory may legally carry shell metacharacters; a pane whose CLI has exited is a command interpreter. Text outside that set SHALL NOT be typed into any pane, and SHALL be reported per rule 4.
1. The system SHALL wait, bounded by a fixed budget and for all such panes concurrently, until the pane is idle: no live permission prompt, no mid-response marker, and an input box that is empty or not recognised, judged by the CLI prompt-shape profile (`cli-prompt-profiles`) on two consecutive captures taken after the prompt's `Enter`. A CLI whose markers the profile does not recognise SHALL be treated as idle. A capture the system could not take SHALL NOT count as idle and SHALL reset the consecutive count, since a failed capture is indistinguishable from an empty one by content alone.
2. Immediately before typing, the system SHALL capture the pane again and SHALL type nothing unless it is still idle; and SHALL read the pane's foreground process, typing nothing when it is a shell rather than an agent CLI. A pane whose CLI exited satisfies every content-based idle marker — it has no input box, no prompt and no mid-response footer — so the pane's process is what distinguishes a waiting composer from a command interpreter. This is distinct from rule 1's unrecognised-CLI allowance: a shell process is not a CLI whose markers went unrecognised.
3. The system SHALL then inject the entry point literally and submit it with a separate `Enter` after the settle delay, using the split-send mechanism (`cli-resolution`). Before that `Enter`, the system SHALL capture the pane once more and SHALL withhold the `Enter` when the pane is no longer responsive, because the settle delay is a window in which a fork or a tool call can raise a permission prompt that the `Enter` would answer. A withheld `Enter` SHALL be reported per rule 4, naming that the text is already in the composer and SHALL NOT be retyped.
4. When the budget elapses before the pane is idle, or any rule above withholds the keystroke, the system SHALL NOT type (or SHALL NOT submit) into the pane, SHALL print to stderr the pane, the agent, the reason and the exact entry point to submit once the agent is idle, and SHALL continue the launch.

An agent added while the session is paused SHALL hold its entry point together with its held prompt, in an additive optional field of the session record. Restarting the session SHALL submit the held prompt and then the held entry point under the rule above; when the held prompt stays held (its pane is blocked on a first-run dialog), the entry point SHALL stay held with it. The system SHALL NOT type an entry point into a pane whose task prompt declares none, and the entry point's text SHALL come only from the backend's bundled template.

#### Scenario: The OpenSpec entry point is submitted after the first message

- **GIVEN** a spec-driven launch of an OpenSpec change `my-change` whose agent's CLI finishes its first turn within the budget
- **WHEN** the launch submits the agent's prompt
- **THEN** the pane SHALL receive the composed prompt and its `Enter`
- **AND** after the pane is idle, the line `/opsx:apply my-change` typed literally and its own separate `Enter`

#### Scenario: A pane at a permission prompt gets nothing typed

- **GIVEN** a spec-driven launch whose agent pane shows a live permission prompt for the whole budget
- **WHEN** the budget elapses
- **THEN** no keystroke SHALL be sent to that pane after the prompt's `Enter`
- **AND** stderr SHALL name the pane and `/opsx:apply my-change`

#### Scenario: A pane whose CLI has exited is not typed into

- **GIVEN** an agent pane whose CLI process has exited, leaving a foreground shell (`tmux-orchestration`, GP-03c)
- **AND** the pane therefore shows no input box, no permission prompt and no mid-response marker
- **WHEN** the system is about to type that pane's entry point
- **THEN** it SHALL read the pane's foreground process and SHALL type nothing, because the keystrokes would reach a command interpreter rather than a composer
- **AND** stderr SHALL name the pane, the shell it is running and the exact entry point

#### Scenario: An unsafe rendered entry point is refused

- **GIVEN** a change directory whose name carries characters outside letters, digits, `.`, `_`, `:`, `/`, space and `-`
- **WHEN** the backend's entry-point template is rendered with that id
- **THEN** the system SHALL type the result into no pane at all, and SHALL NOT wait for any pane on its behalf
- **AND** stderr SHALL name the pane, the agent and the rejected text

#### Scenario: A prompt raised during the settle delay withholds the Enter

- **GIVEN** a pane that was idle when its entry point was typed
- **WHEN** a permission prompt appears during the settle delay, before the separate `Enter`
- **THEN** the `Enter` SHALL be withheld, so that it cannot answer the prompt
- **AND** stderr SHALL report the command as typed but not submitted, and SHALL state that the text is already in the composer and must not be retyped

#### Scenario: A failed capture is not read as idle

- **GIVEN** a pane whose `capture-pane` fails, yielding no content
- **WHEN** the system evaluates whether that pane is idle
- **THEN** the failed capture SHALL NOT count towards the consecutive-idle requirement, and SHALL reset it
- **AND** nothing SHALL be typed into a pane the system could not observe

#### Scenario: A busy pane is not typed into

- **GIVEN** an agent pane showing the mid-response marker of its CLI profile
- **WHEN** the system waits to submit the entry point
- **THEN** it SHALL NOT type until two consecutive captures show the pane idle

#### Scenario: A backend without an entry point is unchanged

- **GIVEN** a spec-driven launch of a Markdown, Spec Kit or Superpowers spec
- **WHEN** the agent's prompt is submitted
- **THEN** no further line SHALL be typed into its pane and the launch SHALL NOT wait for it to become idle

#### Scenario: An agent added while paused holds its entry point

- **GIVEN** a paused session
- **WHEN** `git paw add feat/x --from-spec my-change` is run and then `git paw start` restarts the session
- **THEN** the session record SHALL hold the entry point `/opsx:apply my-change` until the restart
- **AND** the restart SHALL submit the held prompt, then the entry point once the pane is idle, and clear both

#### Scenario: A session saved without the field restarts as before

- **GIVEN** a paused session saved by an earlier binary, with a held prompt and no held entry point
- **WHEN** `git paw start` restarts it
- **THEN** the held prompt SHALL be submitted and no entry point typed

### Requirement: Boot block asks for bare helper calls

Every rendered boot block (the standard and the MCP variant) SHALL open, as its first paragraph after the heading, with an instruction to run each `.git-paw/scripts/broker.sh` call as a bare command, with no appended exit-status probe (such as `; echo "exit=$?"`) and no pipe, so a permission rule matching the helper's path prefix matches every call. The instruction SHALL describe the call's shape and SHALL NOT name any agent CLI or its permission system.

#### Scenario: Standard boot block asks for bare helper calls

- **WHEN** a standard boot block is rendered for any branch
- **THEN** its first paragraph after the heading SHALL instruct running each `broker.sh` call bare, without an exit-status probe or a pipe
- **AND** it SHALL contain no `; echo` appended to any `broker.sh` example

Test: `tests/boot_block_bare_helper_calls.rs::standard_boot_block_asks_for_bare_helper_calls`

#### Scenario: MCP boot block asks for bare helper calls

- **WHEN** an MCP-variant boot block is rendered
- **THEN** it SHALL contain the same bare-call instruction

Test: `tests/boot_block_bare_helper_calls.rs::mcp_boot_block_asks_for_bare_helper_calls`

#### Scenario: The instruction names no agent CLI

- **WHEN** either rendered boot block is audited for vendor and stack tokens
- **THEN** the bare-call instruction SHALL name no agent CLI product

Test: `tests/boot_block_bare_helper_calls.rs::bare_call_instruction_names_no_agent_cli`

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
