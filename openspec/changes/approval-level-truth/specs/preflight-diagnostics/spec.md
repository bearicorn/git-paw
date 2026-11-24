## ADDED Requirements

### Requirement: Doctor reports what each approval level launches

`git paw doctor` SHALL include a read-only check named `approval levels`, built from the launch builder's own resolution and invoking no CLI. It SHALL cover every CLI a launch can use: the default, spec-driven and preset worker CLIs, each worker and delegate profile's CLI, and the orchestrator CLI. For each it SHALL list the provider family and the levels `manual`, `accept-edits`, `auto` and `full-auto`, each with the exact flags it launches, or `no flags` when empty.

#### Scenario: Every level is listed with its flags

- **GIVEN** a config with `default_cli = "claude"`, no worker approval and no global config
- **WHEN** `git paw doctor` runs
- **THEN** the `approval levels` check SHALL list for `claude`: `manual` no flags, `accept-edits` `--permission-mode acceptEdits`, `auto` `--permission-mode auto` marked in effect for workers, and `full-auto` `--dangerously-skip-permissions`
- **AND** it SHALL report ✓

#### Scenario: The check appears in JSON output

- **WHEN** `git paw doctor --json` is run
- **THEN** the output SHALL contain a check named `approval levels` with its status and, per CLI, each level's flags, source and in-effect marks

### Requirement: The approval-levels check attributes overrides and the levels in effect

For each CLI, the `approval levels` check SHALL mark which levels come from a `[clis.<id>].approval_args` override rather than the family's built-in row, and which levels are in effect and for whom: the worker default, each profile by name, and the orchestrator.

#### Scenario: An override is marked

- **GIVEN** `[clis.claude] approval_args = { "auto" = "--permission-mode auto --model opus" }`
- **WHEN** `git paw doctor` runs
- **THEN** the `auto` row for `claude` SHALL show `--permission-mode auto --model opus` tagged `[clis.claude].approval_args`

#### Scenario: Profiles and the orchestrator are marked

- **GIVEN** a worker default of `accept-edits`, `[profiles.deep] kind = "worker"`, `cli = "claude"`, `approval = "auto"`, and an orchestrator `cli = "claude"` with `approval = "full-auto"`
- **WHEN** `git paw doctor` runs
- **THEN** the `claude` rows SHALL mark `accept-edits` for workers, `auto` for profile `deep`, and `full-auto` for the orchestrator

### Requirement: The approval-levels check warns only for a level in effect with no flags

When a level in effect other than `manual` launches no flags, the `approval levels` check SHALL report ⚠, naming the CLI and the level, saying that its panes run in the CLI's default permission mode, and giving the remedy `[clis.<id>].approval_args`. Otherwise it SHALL report ✓. It SHALL never report ✗. When a Claude-family CLI is in effect at `accept-edits`, the detail SHALL add one line saying that `auto` launches the CLI's own auto mode and naming its flags.

#### Scenario: A level in effect with no flags warns

- **GIVEN** a version-2 config with `[workers] approval = "auto"` and `default_cli = "qwen"`
- **WHEN** `git paw doctor` runs
- **THEN** the check SHALL report ⚠ naming `qwen` and `auto`, with a remedy naming `[clis.qwen].approval_args`
- **AND** the exit code SHALL be the warning exit code, not the failure exit code

#### Scenario: An accept-edits worker is shown with the auto hint

- **GIVEN** a version-1 config with `default_cli = "claude"`, `[supervisor] agent_approval = "auto"` and no global config
- **WHEN** `git paw doctor` runs
- **THEN** the `claude` rows SHALL mark `accept-edits` in effect for workers
- **AND** its detail SHALL say that `auto` launches the CLI's own auto mode
- **AND** it SHALL report ✓
