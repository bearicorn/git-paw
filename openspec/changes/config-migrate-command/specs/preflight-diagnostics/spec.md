## MODIFIED Requirements

### Requirement: Version-1 coordination keys are reported with their version-2 names

`git paw config check` SHALL report each version-1 `[supervisor]` path in a version-1 file as one warning finding naming the path, its version-2 path and the deprecating release, taken from the deprecation registry; the `[supervisor.auto_approve]` and `[supervisor.common_dev_allowlist]` tables, which version 2 drops, SHALL each stay one warning finding naming the table, release 0.17.0 and that it has no effect, from their registry entries, with no version-2 path; a `[supervisor]` table in a file that declares `version = 2`, and a version-1 path set together with its version-2 counterpart, SHALL each be an error finding naming both paths. The file's `config_version` SHALL be reported as 1 for a file that declares no version. The remedy of each version-1 path warning SHALL name `git paw config migrate` for the repository file and `git paw config migrate --path <file>` for any other file. `git paw doctor`'s Config group SHALL report ⚠ when a config file uses version-1 paths, with a remedy naming the same `git paw config migrate` command.

#### Scenario: Each old key is a finding with its new name

- **GIVEN** a repo config with `[supervisor] test_command = "just check"` and `agent_approval = "manual"`
- **WHEN** `git paw config check --json` runs
- **THEN** `findings` SHALL contain a warning for `supervisor.test_command` naming `orchestrator.gates.test_command` and one for `supervisor.agent_approval` naming `workers.approval`
- **AND** the remedy of each SHALL name `git paw config migrate`
- **AND** the repo file's `config_version` SHALL be 1
- **AND** the process SHALL exit 0, and 1 under `--strict`

#### Scenario: A dropped table has no version-2 name

- **GIVEN** a repo config with `[supervisor.common_dev_allowlist] stacks = ["rust"]`
- **WHEN** `git paw config check --json` runs
- **THEN** `findings` SHALL contain one warning for `supervisor.common_dev_allowlist` naming release 0.17.0 and stating that it has no effect
- **AND** no finding SHALL name a `workers.` path

#### Scenario: A conflict is an error finding

- **GIVEN** a repo config with `[supervisor] cli = "a"` and `[orchestrator] cli = "b"`
- **WHEN** `git paw config check` runs
- **THEN** it SHALL report an error naming `supervisor.cli` and `orchestrator.cli`
- **AND** the process SHALL exit 1

#### Scenario: Doctor flags a version-1 file

- **GIVEN** a repo config with `[supervisor] enabled = true`
- **WHEN** `git paw doctor` runs
- **THEN** the Config group SHALL report ⚠ with a remedy naming `git paw config migrate`
- **AND** the exit code SHALL be unaffected by this ⚠

#### Scenario: A user-level version-1 file names its path

- **GIVEN** a user-level config at `/home/u/.config/git-paw/config.toml` with `[supervisor] cli = "claude"`
- **WHEN** `git paw config check --json` runs
- **THEN** the warning for `supervisor.cli` SHALL have a remedy naming `git paw config migrate --path /home/u/.config/git-paw/config.toml`
