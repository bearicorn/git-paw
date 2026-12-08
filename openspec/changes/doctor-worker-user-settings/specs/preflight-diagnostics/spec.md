## ADDED Requirements

### Requirement: Doctor warns when a worker config folder's user settings will not load

`git paw doctor` SHALL report a CLIs-group check with id `clis.worker-user-settings`. It SHALL report ⚠ when `CLAUDE_CONFIG_DIR` is set and non-empty, `$CLAUDE_CONFIG_DIR/settings.json` exists, and a considered worker CLI does not set `inherit_operator_config = true`. The detail SHALL name the file, each such CLI id and `--setting-sources project,local`. The remedy SHALL name a `[clis.<name>]` wrapper entry with `inherit_operator_config = true` and link to Customising Workers.

#### Scenario: A worker config folder that workers ignore is flagged

- **GIVEN** `CLAUDE_CONFIG_DIR=/home/u/.claude-worker` in doctor's environment and `/home/u/.claude-worker/settings.json` exists
- **AND** a repo config with `default_cli = "claude"` and no `[clis.claude]` entry
- **WHEN** `git paw doctor --json` runs
- **THEN** the check `clis.worker-user-settings` SHALL have `"status": "warn"`
- **AND** its `detail` SHALL name `/home/u/.claude-worker/settings.json`, the CLI id `claude` and `--setting-sources project,local`
- **AND** its `remedy` SHALL name `inherit_operator_config = true` and the Customising Workers page
- **AND** the process SHALL exit 0 when no other check fails

### Requirement: The worker user-settings check passes or skips when nothing is ignored

The considered worker CLIs SHALL be the claude-family ids of `default_cli`, `default_spec_cli`, each preset's CLI and each worker profile's CLI, or the built-in `claude` when none is configured and it resolves on PATH. The check SHALL report ✓ when `CLAUDE_CONFIG_DIR` is unset or empty, when the settings file is absent, or when every considered CLI sets `inherit_operator_config = true`, and ○ (skipped) when no considered CLI is claude-family.

#### Scenario: A wrapper entry that inherits the config passes

- **GIVEN** `CLAUDE_CONFIG_DIR=/home/u/.claude-worker` in doctor's environment and its `settings.json` exists
- **AND** a repo config with `default_cli = "claude-worker"` and `[clis.claude-worker] command = "/home/u/bin/claude-worker"`, `family = "claude"`, `inherit_operator_config = true`
- **WHEN** `git paw doctor --json` runs
- **THEN** the check `clis.worker-user-settings` SHALL have `"status": "ok"`

#### Scenario: No separate config folder passes

- **GIVEN** `CLAUDE_CONFIG_DIR` is not set in doctor's environment
- **AND** a repo config with `default_cli = "claude"`
- **WHEN** `git paw doctor --json` runs
- **THEN** the check `clis.worker-user-settings` SHALL have `"status": "ok"`

#### Scenario: A config folder without a settings file passes

- **GIVEN** `CLAUDE_CONFIG_DIR=/home/u/.claude-worker` in doctor's environment and no `/home/u/.claude-worker/settings.json`
- **AND** a repo config with `default_cli = "claude"`
- **WHEN** `git paw doctor --json` runs
- **THEN** the check `clis.worker-user-settings` SHALL have `"status": "ok"`

#### Scenario: No claude-family worker CLI skips the check

- **GIVEN** `CLAUDE_CONFIG_DIR=/home/u/.claude-worker` in doctor's environment and its `settings.json` exists
- **AND** a repo config with `default_cli = "codex"` and no claude-family preset or worker profile CLI
- **WHEN** `git paw doctor --json` runs
- **THEN** the check `clis.worker-user-settings` SHALL have `"status": "skipped"`

### Requirement: The worker user-settings check reads only its own environment and changes nothing

The check SHALL read `CLAUDE_CONFIG_DIR` only from the environment doctor runs in, and SHALL NOT inspect wrapper scripts, parse the settings file or write any file. Its ⚠ SHALL NOT change doctor's exit code.

#### Scenario: The check changes nothing on disk

- **GIVEN** any environment in which the check reports ⚠
- **WHEN** `git paw doctor` runs
- **THEN** the settings file and every config file SHALL keep their bytes and modification times
