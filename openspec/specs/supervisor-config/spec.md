# supervisor-config Specification

## Purpose
Defines the `[supervisor]` config schema — the `SupervisorConfig` struct, its `ApprovalLevel` and nested sub-tables (learnings, conflict, common dev allowlist, gate-command templates), the enabled-mode resolution chain, the `approval_flags` CLI-permission mapping, and the `git paw init` prompts and commented-block that generate it. It also defines the `[supervisor.auto_approve]` config section that controls the supervisor's auto-approval behaviour: an enable flag, an extensible safe-command list appended to composed built-in defaults, a clamped stall threshold, and a coarse `approval_level` preset (`safe`/`conservative`/`off`), with existing configs lacking the section parsing unchanged under sensible defaults.

## Requirements

### Requirement: SupervisorConfig struct with defaults

The system SHALL define a `SupervisorConfig` struct with the following fields:

- `enabled: bool` — defaults to `false` when the field or section is absent
- `cli: Option<String>` — defaults to `None` when absent. Names the orchestrator CLI used for headless escalation invocations and for seeding the roster's `supervisor` row; not required to launch a session.
- `test_command: Option<String>` — defaults to `None` when absent
- `agent_approval: Option<ApprovalLevel>` — `None` when absent, so an unset value never overrides a set one when configurations merge; it resolves to `Auto` (`worker_approval()`) whatever the configuration's version and when no configuration file exists. `Auto` launches the CLI's own auto mode (*Permission flag mapping*). An explicit version-1 value `"auto"` is a written value, not an absent one, and loads as `AcceptEdits` per `core-configuration`'s *Version-1 `auto` approval values load as `accept-edits`*.
- `approval: Option<ApprovalLevel>` — defaults to `None` when absent. The orchestrator's own approval level, applied to git-paw-initiated headless orchestrator invocations. When `None`, those invocations inherit `agent_approval`. The field SHALL be annotated `#[serde(default, skip_serializing_if = "Option::is_none")]` so older TOMLs parse unchanged and unset values omit on round-trip.

The `ApprovalLevel` enum SHALL have four variants, ordered from narrowest to widest: `Manual`, `AcceptEdits`, `Auto`, `FullAuto`, serialized as kebab-case (`"manual"`, `"accept-edits"`, `"auto"`, `"full-auto"`). An invalid value SHALL fail loading with an error naming the value and listing all four names. The meaning of each level is defined by *Permission flag mapping*; how a version-1 file's `"auto"` is read is defined by `core-configuration`'s *Version-1 `auto` approval values load as `accept-edits`*.

#### Scenario: SupervisorConfig is None when section absent

- **GIVEN** a config file with no `[supervisor]` section
- **WHEN** the config is loaded
- **THEN** `supervisor` SHALL be `None`

#### Scenario: SupervisorConfig with all fields populated

- **GIVEN** a config file with `[supervisor]` containing `enabled = true`, `cli = "claude"`, `test_command = "just check"`, `agent_approval = "full-auto"`
- **WHEN** the config is loaded
- **THEN** all fields SHALL match the TOML values

#### Scenario: SupervisorConfig with partial fields

- **GIVEN** a config file with `[supervisor]` containing only `enabled = true`
- **WHEN** the config is loaded
- **THEN** `enabled` SHALL be `true`
- **AND** `cli`, `test_command` SHALL be `None`
- **AND** `agent_approval` SHALL be `None` and the worker approval SHALL resolve to `Auto`, the default
- **AND** `approval` SHALL be `None`

#### Scenario: The default is auto in every version

- **GIVEN** a `claude` worker, no global config, and in turn: a version-1 config that sets no worker approval, a `version = 2` config that sets none, and no config file
- **WHEN** each configuration is loaded and the pane command is built
- **THEN** the worker approval SHALL be `Auto` each time
- **AND** each pane command SHALL contain `--permission-mode auto` and SHALL NOT contain `--permission-mode acceptEdits`
- **AND** the orchestrator approval, unset, SHALL resolve to `Auto`

#### Scenario: Invalid agent_approval value is rejected

- **GIVEN** a config file with `[supervisor]` containing `agent_approval = "yolo"`
- **WHEN** the config is loaded
- **THEN** loading SHALL fail with an error mentioning the invalid value
- **AND** the error SHALL list `manual`, `accept-edits`, `auto` and `full-auto`

#### Scenario: supervisor approval field parses all three levels

- **GIVEN** a version-1 config file with `[supervisor]` containing `approval = "full-auto"`
- **WHEN** the config is loaded
- **THEN** `supervisor.approval` SHALL be `Some(ApprovalLevel::FullAuto)`
- **AND** the equivalent holds for `"manual"`
- **AND** `approval = "auto"` in that version-1 file SHALL load as `Some(ApprovalLevel::AcceptEdits)` (per `core-configuration`)

#### Scenario: accept-edits and a version-2 auto parse

- **GIVEN** a version-2 config file with `[orchestrator] approval = "accept-edits"`, and another with `[orchestrator] approval = "auto"`
- **WHEN** each is loaded
- **THEN** the orchestrator approval SHALL be `Some(ApprovalLevel::AcceptEdits)` and `Some(ApprovalLevel::Auto)` respectively

#### Scenario: Invalid supervisor approval value is rejected

- **GIVEN** a config file with `[supervisor]` containing `approval = "yolo"`
- **WHEN** the config is loaded
- **THEN** loading SHALL fail with an error mentioning the invalid value

#### Scenario: Pre-v0.11 configs load with approval = None

- **GIVEN** a `.git-paw/config.toml` produced before v0.11.0 (no `approval` key)
- **WHEN** the config is loaded
- **THEN** loading SHALL succeed without error
- **AND** `supervisor.approval` SHALL be `None`

#### Scenario: SupervisorConfig round-trips through save and load

- **GIVEN** a `SupervisorConfig` with all fields populated (including `approval = Some(FullAuto)`)
- **WHEN** saved to TOML and loaded back
- **THEN** all fields SHALL match the original

### Requirement: Start-mode resolution chain

The system SHALL decide whether a session runs in coordinated mode or bare mode using this resolution chain, first match wins:

1. `--bare` (or its deprecated spelling `--no-supervisor`) → bare, no prompt
2. `--coordinated` (or its deprecated spelling `--supervisor`) or `--unattended` → coordinated, no prompt
3. `default_mode = "coordinated"` in the merged config → coordinated, no prompt
4. `default_mode = "bare"` in the merged config → bare, no prompt (explicit opt-out)
5. no `default_mode` and `--dry-run` → bare, no prompt
6. no `default_mode` → prompt the user "Start in coordinated mode? (y/n)"; when stdin is not a terminal, bare without prompting

`default_mode` is read after migration, so a version-1 `[supervisor]` table resolves through it (`enabled = true` → coordinated; `enabled = false` or no `enabled` → bare). The distinction between an absent `default_mode` (unconfigured, prompts) and `default_mode = "bare"` (explicitly bare, never prompts) SHALL be preserved.

#### Scenario: The coordinated flag wins over config

- **GIVEN** a config with `default_mode = "bare"`
- **WHEN** `--coordinated` is passed
- **THEN** coordinated mode SHALL be active without prompting

#### Scenario: CLI flag enables supervisor regardless of config

- **GIVEN** a version-1 config with `[supervisor] enabled = false`
- **WHEN** the deprecated `--supervisor` flag is passed
- **THEN** coordinated mode SHALL be active without prompting

#### Scenario: Config selects coordinated mode without a flag

- **GIVEN** a config with `default_mode = "coordinated"`
- **WHEN** no mode flag is passed
- **THEN** coordinated mode SHALL be active without prompting

#### Scenario: Config enables supervisor without flag

- **GIVEN** a version-1 config with `[supervisor] enabled = true`
- **WHEN** no mode flag is passed
- **THEN** coordinated mode SHALL be active without prompting, `default_mode` having resolved to `"coordinated"`

#### Scenario: The bare flag overrides config

- **GIVEN** a config with `default_mode = "coordinated"`
- **WHEN** `--bare` is passed
- **THEN** the session SHALL run in bare mode without prompting

#### Scenario: Explicit bare does not prompt

- **GIVEN** a config with `default_mode = "bare"`
- **WHEN** no mode flag is passed
- **THEN** the session SHALL run in bare mode
- **AND** the user SHALL NOT be prompted

#### Scenario: Config explicitly disables supervisor without prompt

- **GIVEN** a version-1 config with `[supervisor] enabled = false`
- **WHEN** no mode flag is passed
- **THEN** the session SHALL run in bare mode
- **AND** the user SHALL NOT be prompted

#### Scenario: No supervisor section prompts the user

- **GIVEN** a config with no `default_mode` and no `[supervisor]` table, and an interactive terminal
- **WHEN** no mode flag is passed
- **THEN** the user SHALL be prompted "Start in coordinated mode? (y/n)"

#### Scenario: Dry run skips the prompt

- **GIVEN** a config with no `default_mode`
- **WHEN** `--dry-run` is passed without a mode flag
- **THEN** the dry run SHALL assume bare mode (no prompt)

### Requirement: Permission flag mapping

The system SHALL provide a flag-resolution function that maps a CLI and approval level to the CLI-specific permission flags to append to the launch command. Resolution SHALL consult, in order:

1. **Per-CLI config override**: when `[clis.<name>]` defines an `approval_args` map for the requested level (keys are the kebab-case level names), its value SHALL be used verbatim. This remains the seam for a CLI whose family has no built-in row, or whose flags differ from its family's (e.g. a retained `gemini` re-added as `[clis.gemini]`).
2. **Built-in table, keyed by the CLI's provider family** (per `cli-provider`): a known CLI resolves its own family; a `[clis.<name>]` entry resolves the family it declares with `family`, else `generic`. The following mappings SHALL be supported:

| Family | Level | Flags |
|---|---|---|
| `claude` | `FullAuto` | `"--dangerously-skip-permissions"` |
| `claude` | `Auto` | `"--permission-mode auto"` |
| `claude` | `AcceptEdits` | `"--permission-mode acceptEdits"` |
| `claude` | `Manual` | `""` |
| `codex` | `FullAuto` | `"--dangerously-bypass-approvals-and-sandbox"` |
| `codex` | `Auto` | `"--sandbox workspace-write"` |
| `codex` | `AcceptEdits` | `"--sandbox workspace-write"` |
| `codex` | `Manual` | `""` |
| `agy` | `FullAuto` | `"--dangerously-skip-permissions"` |
| `qwen` | `FullAuto` | `"--yolo"` |
| any other | any | `""` |

3. **Fallback**: any family/level pair not covered above resolves to `""` (no flags). A level SHALL NOT borrow another level's row.

The levels SHALL mean:

- `Manual` — no flags: the CLI's own default permission mode.
- `AcceptEdits` — the CLI's mode that applies file edits without a prompt and leaves every other action the CLI's own rules do not allow to a prompt. For Claude this is `--permission-mode acceptEdits`. Codex has no verified edits-only mode distinct from its workspace-write sandbox, so its row equals its `Auto` row. This level launches exactly what `Auto` launched before this change, for every family.
- `Auto` — the CLI's own automatic permission mode, in which the CLI itself decides each action. For Claude this is `--permission-mode auto` (Claude Code's auto mode). Codex keeps `--sandbox workspace-write`. A family with no such mode keeps `""` and relies on the per-CLI `approval_args` override; its prompts reach the human.
- `FullAuto` — the CLI's no-prompt mode, which belongs inside a sandbox.

Each non-empty row SHALL resolve to a deterministic mode rather than the empty string wherever the CLI provides one, so a pane at that level does not silently inherit whatever default the CLI's config directory happens to carry.

The resolved approval flags are git-paw's only influence on whether an agent's command runs without a prompt. git-paw SHALL NOT approve a prompt the resolved mode leaves in place, and SHALL NOT judge any command itself at any level.

The built-in rows SHALL be verified against each CLI's upstream documentation at implementation time; a row whose upstream flag has changed SHALL be corrected via spec amendment before the change lands. In particular, the Claude `Auto` and `AcceptEdits` values SHALL be confirmed against the live Claude Code `--permission-mode` enumeration (on Claude Code 2.1.325, 2026-11-16: `acceptEdits` / `auto` / `bypassPermissions` / `manual` / `dontAsk` / `plan`), and the Claude `Auto` row SHALL additionally pass a recorded behaviour check of a worker launched as git-paw launches it before it lands. The verifying CLI version and date SHALL be recorded beside the row.

> `agy` is the Antigravity CLI, which replaces the retired Gemini CLI. Antigravity's
> full-auto / no-confirmation mode uses `--dangerously-skip-permissions` (the same flag
> as Claude, launched at startup), NOT the Gemini `--yolo` flag — so the former `gemini`
> row is removed and `agy` shares Claude's flag. `qwen` retains `--yolo`. Confirm the
> `agy` full-auto flag against the official Antigravity migration guide at implementation
> time; a retained Gemini install re-added via `[clis.gemini]` can still map `full-auto`
> to `--yolo` through the per-CLI `approval_args` override (path 1).

#### Scenario: Claude with full-auto returns skip-permissions flag

- **WHEN** flags are resolved for `("claude", FullAuto)` with no config override
- **THEN** the result is `"--dangerously-skip-permissions"`

#### Scenario: Claude with auto returns the CLI's own auto mode

- **WHEN** flags are resolved for `("claude", Auto)` with no config override
- **THEN** the result is `"--permission-mode auto"`

#### Scenario: Claude with accept-edits returns an explicit accept-edits permission mode

- **WHEN** flags are resolved for `("claude", AcceptEdits)` with no config override
- **THEN** the result is `"--permission-mode acceptEdits"` (a deterministic mode, not the empty string)

#### Scenario: Claude with auto returns an explicit accept-edits permission mode

- **GIVEN** a version-1 config whose worker approval is `"auto"`, which loads as `AcceptEdits`
- **WHEN** flags are resolved for a `claude` worker with no config override
- **THEN** the result is `"--permission-mode acceptEdits"`, as it was before this change

#### Scenario: Codex with auto returns workspace-write sandbox flag

- **WHEN** flags are resolved for `("codex", Auto)` with no config override
- **THEN** the result is `"--sandbox workspace-write"`

#### Scenario: Codex with accept-edits keeps the workspace-write sandbox

- **WHEN** flags are resolved for `("codex", AcceptEdits)` with no config override
- **THEN** the result is `"--sandbox workspace-write"`

#### Scenario: Accept-edits launches what auto launched before for every family

- **GIVEN** the built-in table as it stood before this change, frozen in a test
- **WHEN** flags are resolved at `AcceptEdits` for every detected CLI and for an unknown CLI
- **THEN** each result SHALL equal that CLI's former `Auto` row

#### Scenario: A level never borrows another level's row

- **WHEN** flags are resolved for `("qwen", AcceptEdits)` and `("qwen", Auto)` with no config override
- **THEN** both results are `""`, although qwen's `FullAuto` row is `"--yolo"`

#### Scenario: Antigravity with full-auto returns skip-permissions flag

- **WHEN** flags are resolved for `("agy", FullAuto)` with no config override
- **THEN** the result is `"--dangerously-skip-permissions"`

#### Scenario: Qwen with full-auto returns yolo

- **WHEN** flags are resolved for `("qwen", FullAuto)` with no config override
- **THEN** the result is `"--yolo"`

#### Scenario: Retired Gemini has no built-in row

- **WHEN** flags are resolved for `("gemini", FullAuto)` with no config override
- **THEN** the result is `""` (the built-in `gemini` row was removed; a retained install maps its flag via a `[clis.gemini] approval_args` override)

#### Scenario: Per-CLI override takes precedence over the built-in table

- **GIVEN** a config with `[clis.claude]` defining `approval_args = { "full-auto" = "--my-custom-flag" }`
- **WHEN** flags are resolved for `("claude", FullAuto)`
- **THEN** the result is `"--my-custom-flag"` (the override wins over the built-in row)

#### Scenario: An override for one level does not apply to another

- **GIVEN** a version-2 config with `[clis.claude]` defining `approval_args = { "auto" = "--some-auto-flag" }`
- **WHEN** flags are resolved for `("claude", AcceptEdits)`
- **THEN** the result is `"--permission-mode acceptEdits"`

#### Scenario: Override enables a CLI with no built-in row

- **GIVEN** a config with `[clis.claude-oss]` defining `command` and `approval_args = { "full-auto" = "--dangerously-skip-permissions" }` and no `family`
- **WHEN** flags are resolved for `("claude-oss", FullAuto)`
- **THEN** the result is `"--dangerously-skip-permissions"`

#### Scenario: A declared family supplies the built-in row

- **GIVEN** a config with `[clis.claude-oss]` defining `command` and `family = "claude"` and no `approval_args`
- **WHEN** flags are resolved for `("claude-oss", AcceptEdits)` and for `("claude-oss", Auto)`
- **THEN** the results are `"--permission-mode acceptEdits"` and `"--permission-mode auto"`

#### Scenario: Unknown CLI returns empty string

- **WHEN** flags are resolved for `("some-agent", FullAuto)` with no config override
- **THEN** the result is `""`

#### Scenario: Any CLI with manual returns empty string

- **WHEN** flags are resolved for `("claude", Manual)` with no config override
- **THEN** the result is `""`

#### Scenario: Flag mapping is deterministic

- **WHEN** flags are resolved twice for the same `(cli, level, config)` triple
- **THEN** both calls return the same value

### Requirement: Learnings opt-in flag

The system SHALL extend `SupervisorConfig` with a `learnings: bool` field. The field SHALL default to `false` when the field or section is absent from `.git-paw/config.toml`.

When `[supervisor] learnings = true` is set AND supervisor mode is otherwise active for the session (per the existing supervisor-cli resolution chain, including respect for `--no-supervisor`), the broker SHALL start the learnings aggregator subsystem (per `learnings-mode`). When `learnings = false` (or absent), the aggregator SHALL NOT start.

#### Scenario: learnings defaults to false when absent

- **GIVEN** a config file with `[supervisor] enabled = true` and no `learnings` field
- **WHEN** the config is loaded
- **THEN** `supervisor.learnings` SHALL be `false`

#### Scenario: learnings = true is loaded

- **GIVEN** a config file with `[supervisor] enabled = true` and `learnings = true`
- **WHEN** the config is loaded
- **THEN** `supervisor.learnings` SHALL be `true`

#### Scenario: learnings round-trips through save and load

- **GIVEN** a `SupervisorConfig` with `learnings = true`
- **WHEN** saved to TOML and loaded back
- **THEN** the loaded value SHALL be `true`

#### Scenario: Pre-v0.5 configs load with learnings = false

- **GIVEN** a `.git-paw/config.toml` produced before v0.5.0 (no `learnings` field)
- **WHEN** the config is loaded with the v0.5.0 binary
- **THEN** loading SHALL succeed without error
- **AND** `supervisor.learnings` SHALL be `false`

### Requirement: LearningsConfig sub-table

The system SHALL extend `SupervisorConfig` with a nested `learnings_config: LearningsConfig` field (or equivalent name matching local conventions). `LearningsConfig` SHALL contain:

- `flush_interval_seconds: u64` — defaults to `60` when the field or section is absent. Used by the learnings aggregator's periodic flush timer.

The `[supervisor.learnings_config]` table (TOML key name follows local serde conventions; design suggests `[supervisor.learnings_config]` to avoid colliding with the boolean `learnings` field) SHALL be optional. A config file with `[supervisor] learnings = true` and no nested table SHALL load with `flush_interval_seconds = 60`.

#### Scenario: LearningsConfig defaults when section absent

- **GIVEN** a config file with `[supervisor] enabled = true`, `learnings = true`, and no `[supervisor.learnings_config]` section
- **WHEN** the config is loaded
- **THEN** `supervisor.learnings_config.flush_interval_seconds` SHALL be `60`

#### Scenario: Custom flush_interval_seconds is honoured

- **GIVEN** a config file with `[supervisor.learnings_config] flush_interval_seconds = 30`
- **WHEN** the config is loaded
- **THEN** the loaded `flush_interval_seconds` SHALL be `30`

#### Scenario: LearningsConfig round-trips through save and load

- **GIVEN** a `LearningsConfig { flush_interval_seconds: 90 }`
- **WHEN** saved to TOML and loaded back
- **THEN** the loaded value matches the original

### Requirement: ConflictConfig sub-table

The system SHALL extend `SupervisorConfig` with a nested `conflict: ConflictConfig` field. `ConflictConfig` SHALL contain:

- `window_seconds: u64` — defaults to `120` when the field or section is absent. Used as the in-flight-conflict escalation window.
- `warn_on_intent_overlap: bool` — defaults to `true` when the field or section is absent. When `false`, forward-conflict warnings are suppressed; the active-intent tracker SHALL still record intents.
- `escalate_on_violation: bool` — defaults to `true` when the field or section is absent. When `false`, ownership violations still emit `agent.feedback` to the violator but SHALL NOT emit a follow-up `agent.question` to the supervisor inbox.

The `[supervisor.conflict]` table SHALL be optional in `.git-paw/config.toml`. A config file with `[supervisor]` but no `[supervisor.conflict]` SHALL load with all three fields at their default values.

#### Scenario: ConflictConfig defaults when section absent

- **GIVEN** a config file with `[supervisor] enabled = true` and no `[supervisor.conflict]` section
- **WHEN** the config is loaded
- **THEN** `supervisor.conflict.window_seconds` SHALL be `120`
- **AND** `supervisor.conflict.warn_on_intent_overlap` SHALL be `true`
- **AND** `supervisor.conflict.escalate_on_violation` SHALL be `true`

#### Scenario: ConflictConfig with all fields populated

- **GIVEN** a config file with `[supervisor] enabled = true` and `[supervisor.conflict]` containing `window_seconds = 300`, `warn_on_intent_overlap = false`, `escalate_on_violation = false`
- **WHEN** the config is loaded
- **THEN** the loaded `ConflictConfig` matches the TOML values exactly

#### Scenario: ConflictConfig with partial fields

- **GIVEN** a config file with `[supervisor.conflict]` containing only `window_seconds = 60`
- **WHEN** the config is loaded
- **THEN** `window_seconds` SHALL be `60`
- **AND** `warn_on_intent_overlap` SHALL be `true`
- **AND** `escalate_on_violation` SHALL be `true`

#### Scenario: ConflictConfig round-trips through save and load

- **GIVEN** a `SupervisorConfig` with `ConflictConfig { window_seconds: 90, warn_on_intent_overlap: false, escalate_on_violation: true }`
- **WHEN** saved to TOML and loaded back
- **THEN** the loaded values match the original

#### Scenario: Pre-v0.5 configs load without error

- **GIVEN** a `.git-paw/config.toml` produced before v0.5.0 (no `[supervisor.conflict]` section)
- **WHEN** the config is loaded with the v0.5.0 binary
- **THEN** loading SHALL succeed without error
- **AND** `supervisor.conflict` SHALL contain default values

### Requirement: SupervisorConfig SHALL carry six gate-command template fields

`SupervisorConfig` in `src/config.rs` SHALL expose the following six optional fields beyond the existing `test_command`:

- `lint_command: Option<String>` — pre-stage lint invocation.
- `build_command: Option<String>` — compile step when distinct from test.
- `doc_build_command: Option<String>` — documentation build (gate 4 input).
- `spec_validate_command: Option<String>` — spec validator (gate 3 input). MAY contain a `{{CHANGE_ID}}` placeholder that the supervisor agent expands at verification time with the change name.
- `fmt_check_command: Option<String>` — formatter check.
- `security_audit_command: Option<String>` — security audit tooling (gate 5 input).

Each field SHALL be annotated with `#[serde(default, skip_serializing_if = "Option::is_none")]` so older TOMLs without the fields deserialise as `None` and configs that set the fields to `None` omit them on round-trip.

#### Scenario: Fields default to None when absent from TOML

- **GIVEN** a `.git-paw/config.toml` containing `[supervisor]\nenabled = true\ncli = "claude"\n` (no gate-command keys)
- **WHEN** `load_config` reads the file
- **THEN** the resulting `SupervisorConfig` has `lint_command = None`, `build_command = None`, `doc_build_command = None`, `spec_validate_command = None`, `fmt_check_command = None`, `security_audit_command = None`
- **AND** the existing `test_command` field is also `None`

#### Scenario: Fields round-trip through serialize + deserialize

- **GIVEN** a `SupervisorConfig` with `test_command = Some("just check")`, `lint_command = Some("cargo clippy -- -D warnings")`, `build_command = None`, `doc_build_command = Some("mdbook build docs/")`, `spec_validate_command = Some("openspec validate {{CHANGE_ID}} --strict")`, `fmt_check_command = Some("cargo fmt --check")`, `security_audit_command = Some("cargo audit")`
- **WHEN** the value is serialised to TOML and deserialised back
- **THEN** the resulting struct SHALL equal the original

#### Scenario: None-valued fields omit from serialised TOML

- **GIVEN** a `SupervisorConfig` with all six gate-command fields set to `None`
- **WHEN** the value is serialised to TOML
- **THEN** the resulting TOML SHALL NOT contain the keys `lint_command`, `build_command`, `doc_build_command`, `spec_validate_command`, `fmt_check_command`, `security_audit_command`

### Requirement: Supervisor-specific approval level resolution

The system SHALL resolve the orchestrator's effective approval level as `supervisor.approval` when the field is `Some(level)`, and as `supervisor.agent_approval` when it is `None`, and SHALL append the flags resolved for `([supervisor].cli, effective level)` to every headless orchestrator invocation the drive loop spawns. Coding-agent panes SHALL continue to resolve from `agent_approval` alone — setting `approval` SHALL NOT change any coding-agent pane's launch flags. When the effective level is `FullAuto` and flag resolution yields `""` (no built-in row and no `[clis.<name>].approval_args` override), the system SHALL print a warning naming the CLI and the `[clis.<name>]` override and SHALL spawn the invocation without flags. The launch SHALL NOT fail.

#### Scenario: approval set to full-auto relaxes only the headless invocation

- **GIVEN** `[supervisor]` containing `agent_approval = "auto"`, `approval = "full-auto"` and `cli = "claude"`
- **WHEN** a headless orchestrator invocation is spawned and the coding-agent pane commands are built
- **THEN** the invocation argv SHALL include `--dangerously-skip-permissions`
- **AND** every coding-agent pane command SHALL NOT include it

#### Scenario: Absent approval inherits agent_approval for the invocation

- **GIVEN** `[supervisor]` containing `agent_approval = "full-auto"`, no `approval` key and `cli = "claude"`
- **WHEN** a headless orchestrator invocation is spawned
- **THEN** its argv SHALL include `--dangerously-skip-permissions`

#### Scenario: Full-auto with an unmapped CLI warns and degrades

- **GIVEN** `[supervisor]` containing `approval = "full-auto"`, `cli = "my-agent"`, `[clis.my-agent].headless_args = "--batch"` and no `[clis.my-agent].approval_args`
- **WHEN** the drive loop starts and later spawns an invocation
- **THEN** a warning SHALL be printed naming `my-agent` and the `[clis.my-agent]` override
- **AND** the invocation argv SHALL be `my-agent --batch`
- **AND** the launch SHALL NOT fail

### Requirement: CustomCli approval_args override field

The `CustomCli` struct (`[clis.<name>]`) SHALL gain an optional `approval_args` map from kebab-case approval-level names (`"manual"`, `"accept-edits"`, `"auto"`, `"full-auto"`) to flag strings. The field SHALL default to absent (`#[serde(default)]`, omitted on round-trip when empty), so existing configs parse unchanged. Unknown level keys SHALL be rejected at config load with an error naming the invalid key and listing the four accepted keys. In a version-1 file the key `auto` SHALL also be read as `accept-edits` (it is copied, per `core-configuration`), so an existing override keeps applying to the same workers.

#### Scenario: approval_args parses and round-trips

- **GIVEN** a config with `[clis.mycli]` containing `command = "mycli"` and `approval_args = { "full-auto" = "--yolo" }`
- **WHEN** the config is loaded and saved back
- **THEN** the loaded map SHALL contain `"full-auto" → "--yolo"` and the round-trip SHALL preserve it

#### Scenario: The accept-edits key is accepted

- **GIVEN** a config with `[clis.mycli]` containing `command = "mycli"` and `approval_args = { "accept-edits" = "--edits-only" }`
- **WHEN** the config is loaded and a worker using `mycli` is launched at `accept-edits`
- **THEN** loading SHALL succeed and the pane command SHALL contain `--edits-only`

#### Scenario: Existing CustomCli entries parse unchanged

- **GIVEN** a pre-v0.11.0 config with `[clis.mycli]` containing only `command = "mycli"`
- **WHEN** the config is loaded
- **THEN** loading SHALL succeed and `approval_args` SHALL be empty/absent

#### Scenario: Invalid level key is rejected

- **GIVEN** a config with `[clis.mycli]` containing `approval_args = { "yolo-mode" = "--x" }`
- **WHEN** the config is loaded
- **THEN** loading SHALL fail with an error mentioning `yolo-mode`
- **AND** the error SHALL list `manual`, `accept-edits`, `auto` and `full-auto`

### Requirement: Resolved approval flags apply on every worker-launch path

Every launch path that spawns a worker CLI SHALL build that pane's command from the resolved approval flags, so `agent_approval` and any `[clis.<name>].approval_args` override take effect regardless of which command started the session. The resolution chain itself is unchanged (per "Permission flag mapping"); what this requires is that no launch path bypass it.

A path that spawns a worker with the bare CLI name SHALL be treated as a defect: the worker then inherits whatever permission mode its CLI's own configuration happens to carry, which silently contradicts the configured `agent_approval` and leaves `approval_args` inert. This applies to the supervisor launch, the bare launch, the spec-driven launch, and `git paw add` alike.

#### Scenario: Spec-driven launch without supervisor applies approval flags

- **GIVEN** a config with `agent_approval = "auto"` and a CLI whose resolved `Auto` flags are non-empty
- **WHEN** a session is launched with `--specs` and no supervisor mode
- **THEN** each worker pane's command SHALL include the resolved flags

#### Scenario: Bare launch applies approval flags

- **GIVEN** a config with `agent_approval = "auto"` and a CLI whose resolved `Auto` flags are non-empty
- **WHEN** a session is launched with no spec selection and no supervisor mode
- **THEN** each worker pane's command SHALL include the resolved flags

#### Scenario: A per-CLI override reaches a non-supervisor launch

- **GIVEN** a config defining `[clis.<name>].approval_args` for the configured approval level
- **WHEN** a session is launched without supervisor mode
- **THEN** the override's value SHALL appear verbatim in the worker pane's command

#### Scenario: Empty resolved flags launch the bare command

- **GIVEN** a CLI and approval level whose resolution yields an empty flag string
- **WHEN** any launch path spawns that worker
- **THEN** the pane command SHALL be the CLI alone, with no trailing separator

### Requirement: `[supervisor.escalation]` config section

The system SHALL accept an optional `[supervisor.escalation]` table with `enabled: bool` (default `true`) and `timeout_seconds: u64` (default `1800`), annotated `#[serde(default)]` so its absence yields the defaults and older configs load unchanged. `timeout_seconds = 0` SHALL be rejected at load with an error naming the key.

#### Scenario: Absent section yields defaults

- **GIVEN** a config with `[supervisor]` and no `[supervisor.escalation]`
- **WHEN** the config is loaded
- **THEN** `escalation.enabled` SHALL be `true` and `escalation.timeout_seconds` SHALL be `1800`

#### Scenario: Section round-trips

- **GIVEN** `[supervisor.escalation]` with `enabled = false` and `timeout_seconds = 600`
- **WHEN** the config is saved and loaded back
- **THEN** both values SHALL match

#### Scenario: Zero timeout is rejected

- **GIVEN** `[supervisor.escalation] timeout_seconds = 0`
- **WHEN** the config is loaded
- **THEN** loading SHALL fail with an error naming `timeout_seconds`

### Requirement: Budget caps in `[supervisor]`

`[supervisor]` SHALL accept two optional budget caps: `budget_max_tokens`, a positive integer
counting input, output, cache-read and cache-write tokens across the attributed usage, and
`budget_max_cost`, a positive number in the currency the CLI's own cost figure uses. Absent means
no cap. A value of `0` or a negative value SHALL be rejected at config load naming the field. Both
SHALL be omitted on save when absent.

#### Scenario: Absent caps load as no cap

- **GIVEN** a `[supervisor]` section with neither budget field
- **WHEN** the config is loaded
- **THEN** no budget cap SHALL be in effect

Test: `src/config/supervisor.rs::absent_budget_caps_load_as_no_cap_and_are_not_written_back`

#### Scenario: A zero cap is rejected

- **GIVEN** `[supervisor] budget_max_tokens = 0`
- **WHEN** the config is loaded
- **THEN** loading SHALL fail with an error naming `budget_max_tokens`

Test: `src/config/supervisor.rs::a_zero_or_negative_cap_is_rejected_naming_the_field`

#### Scenario: Caps round-trip

- **GIVEN** `[supervisor] budget_max_tokens = 2000000` and `budget_max_cost = 25.0`
- **WHEN** the config is loaded and saved back
- **THEN** both values SHALL be preserved

Test: `src/config/supervisor.rs::budget_caps_round_trip`

### Requirement: The budget exhaustion policy

`[supervisor]` SHALL accept an optional `budget_on_exhausted` of `"escalate"` or `"abandon"`,
defaulting to `"escalate"` when absent and omitted on save when absent. Any other value SHALL be
rejected at config load naming the accepted set. It SHALL be independent of
`[supervisor.correction] on_exhausted`.

#### Scenario: The budget policy is independent of the correction policy

- **GIVEN** `budget_on_exhausted = "abandon"` and `[supervisor.correction] on_exhausted = "escalate"`
- **WHEN** the config is loaded and saved back
- **THEN** each policy SHALL keep its own value

Test: `src/config/supervisor.rs::budget_on_exhausted_round_trips_independently_of_the_correction_policy`

#### Scenario: An unknown budget policy is rejected

- **GIVEN** `[supervisor] budget_on_exhausted = "stop"`
- **WHEN** the config is loaded
- **THEN** loading SHALL fail with an error naming `escalate` and `abandon`

Test: `src/config/supervisor.rs::an_unknown_budget_on_exhausted_is_rejected_naming_the_accepted_values`

### Requirement: Doctor flags a cost cap no worker CLI can satisfy

When `budget_max_cost` is set and not every configured CLI reports cost, `git paw doctor` SHALL report a warning naming `budget_max_cost`. The configured CLIs are `default_cli`, `default_spec_cli` and the presets' CLIs; the doctor reads config, not a session, so it checks these and not the running workers the drive loop checks. It SHALL NOT be a config error, and SHALL NOT warn when no CLI is configured.

#### Scenario: Doctor warns about a cost cap no worker CLI can satisfy

- **GIVEN** `budget_max_cost = 25.0` and only Claude-family worker CLIs, which report no cost
- **WHEN** `git paw doctor` runs
- **THEN** it SHALL report a warning for `budget_max_cost`, not a failure

Test: `src/doctor_tests.rs::the_probe_flags_a_cost_cap_over_a_claude_fleet`, `src/doctor_tests.rs::a_cost_cap_no_worker_cli_reports_is_a_warning_not_a_failure`

#### Scenario: No worker CLI configured raises no cost-cap warning

- **GIVEN** `budget_max_cost = 25.0` and no `default_cli`, `default_spec_cli` or preset CLI
- **WHEN** `git paw doctor` runs
- **THEN** it SHALL NOT report a `budget_max_cost` warning

Test: `src/doctor_tests.rs::no_worker_cli_configured_raises_no_cost_cap_warning`

### Requirement: Init prompts for the default start mode

During `git paw init`, when the config has neither `default_mode` nor a version-1 `[supervisor]` table, the system SHALL prompt the user:

1. "Use coordinated mode by default? (y/n)"
2. If yes: "Test command to run after each agent completes (e.g. 'just check', leave empty to skip):"

A yes SHALL write `default_mode = "coordinated"` and, when a test command was entered, `[orchestrator.gates]` with `test_command`. A no SHALL write `default_mode = "bare"` (explicit opt-out, preventing future prompts during `start`). A non-interactive init SHALL write `default_mode = "bare"`. When the config already has `default_mode` or a `[supervisor]` table, init SHALL NOT prompt and SHALL NOT change either.

#### Scenario: Init with coordinated mode enabled

- **WHEN** the user answers "yes" and enters "just check" as test command
- **THEN** the generated config SHALL contain `default_mode = "coordinated"` and `[orchestrator.gates]` with `test_command = "just check"`
- **AND** it SHALL NOT contain `[supervisor]`

#### Scenario: Init with coordinated mode declined

- **WHEN** the user answers "no"
- **THEN** the generated config SHALL contain `default_mode = "bare"`
- **AND** future `git paw start` calls SHALL NOT prompt about the mode

#### Scenario: Init leaves a version-1 table alone

- **GIVEN** an existing config with `[supervisor] enabled = false`
- **WHEN** `git paw init` runs interactively
- **THEN** no mode prompt SHALL be shown and the `[supervisor]` table SHALL be byte-identical

### Requirement: `git paw init` SHALL write commented-out coordination tables enumerating gate keys

The config `git paw init` writes SHALL include commented-out `[orchestrator]`, `[orchestrator.gates]`, `[workers]` and `[drive]` blocks, each line prefixed with `#` so TOML parsing ignores them. The `[orchestrator.gates]` block SHALL list the eight gate-command keys (`test_command`, `lint_command`, `build_command`, `doc_build_command`, `doc_tool_command`, `spec_validate_command`, `fmt_check_command`, `security_audit_command`) with one example value each, illustrating common stacks; the `[orchestrator]` block SHALL list `cli` and `approval`.

#### Scenario: `git paw init` writes the commented tables

- **GIVEN** a fresh repository with no `.git-paw/config.toml`
- **WHEN** `git paw init` is invoked non-interactively
- **THEN** `.git-paw/config.toml` SHALL contain the commented headers `# [orchestrator]`, `# [orchestrator.gates]`, `# [workers]` and `# [drive]` on their own lines
- **AND** a commented line for each of the eight gate-command keys

#### Scenario: The commented tables are valid TOML when uncommented

- **GIVEN** the four `git paw init`-written commented blocks
- **WHEN** every line of those blocks prefixed with `# ` has its prefix stripped
- **THEN** the resulting TOML SHALL parse as a version-2 config without error
- **AND** the eight gate commands, `[orchestrator] cli` and `approval` SHALL carry the example values

### Requirement: Deprecated auto-approval tables are parsed, have no effect and are not saved

The system SHALL continue to accept, in a version-1 configuration, the `[supervisor.auto_approve]` table (`enabled`, `safe_commands`, `stall_threshold_seconds`, `approval_level` with the values `off` / `conservative` / `safe`, and `approve_worktree_writes`) and the `[supervisor.common_dev_allowlist]` table (`enabled`, `stacks`, `extra`) with their existing field names and types, so configurations written for earlier versions load without error. Neither table nor any of its fields SHALL have any behavioural effect. No prompt is approved, no skill text is rendered and no threshold is applied because of them, and a value that previously triggered a clamp warning (such as `stall_threshold_seconds = 0`) SHALL NOT trigger one.

The version-1 to version-2 configuration migration SHALL drop both tables. Version 2 has no path for them, and they SHALL NOT be moved under `[workers]` or any other version-2 table. Because git-paw serializes only the version-2 layout, saving a configuration SHALL NOT write either table, whether or not the loaded file declared it. When `git paw add-cli` or `git paw remove-cli` rewrites a global file that declared either table, its one-line rewrite notice SHALL name each dropped table. git-paw SHALL NOT rewrite any other file to drop them.

When a configuration file declares either table, the system SHALL print exactly one warning line to stderr for that file per git-paw process, through the shared deprecation helper (`core-deprecation`). The line SHALL name every deprecated table the file declares and state that it has no effect and can be removed. A file that declares neither table SHALL produce no such warning. Each table SHALL be one deprecation registry entry of kind configuration key, deprecated in 0.17.0, with no removal release, because version-1 files are read through migration.

#### Scenario: An old configuration with both tables loads with one warning

- **GIVEN** a `.git-paw/config.toml` declaring `[supervisor.auto_approve]` with every field set and `[supervisor.common_dev_allowlist]` with `stacks = ["rust"]` and `extra = ["just lint"]`
- **WHEN** a git-paw subcommand that loads the repository configuration runs
- **THEN** loading SHALL succeed
- **AND** stderr SHALL contain exactly one warning line about the two tables, naming both `[supervisor.auto_approve]` and `[supervisor.common_dev_allowlist]` and stating that they have no effect

#### Scenario: The warning names only the declared table

- **GIVEN** a configuration file that declares `[supervisor.auto_approve]` and not `[supervisor.common_dev_allowlist]`
- **WHEN** it is loaded
- **THEN** the deprecation warning SHALL name `[supervisor.auto_approve]`
- **AND** SHALL NOT name `[supervisor.common_dev_allowlist]`

#### Scenario: A configuration without the tables produces no warning about them

- **GIVEN** a configuration file with an `[orchestrator]` table and neither deprecated table
- **WHEN** it is loaded
- **THEN** loading SHALL succeed
- **AND** no warning naming `[supervisor.auto_approve]` or `[supervisor.common_dev_allowlist]` SHALL be printed

#### Scenario: A rewrite drops the tables

- **GIVEN** a global configuration declaring both tables with non-default values
- **WHEN** it is loaded and saved back by `git paw add-cli`
- **THEN** the saved file SHALL contain neither table, under `[supervisor]`, `[workers]` or any other name
- **AND** the rewrite notice SHALL name both tables as dropped

#### Scenario: An undeclared table is not written on save

- **GIVEN** a configuration with coordination settings and no `[supervisor.common_dev_allowlist]` table
- **WHEN** it is loaded and saved back
- **THEN** the saved file SHALL NOT contain a `[supervisor.common_dev_allowlist]` table, or a `common_dev_allowlist` table under any other name

#### Scenario: A repository file is never rewritten to drop them

- **GIVEN** a `.git-paw/config.toml` declaring `[supervisor.auto_approve] enabled = true`
- **WHEN** `git paw status` and `git paw init` run
- **THEN** the file's `[supervisor.auto_approve]` table SHALL be byte-identical afterwards

#### Scenario: The tables have no effect on a run

- **GIVEN** a configuration declaring `[supervisor.auto_approve] safe_commands = ["ls"]` and `[supervisor.common_dev_allowlist] stacks = ["rust"]`
- **WHEN** an `--unattended` run's agent pane shows a live permission prompt for `ls -la`
- **THEN** the prompt SHALL be escalated
- **AND** no keystroke SHALL be sent to that pane
