## ADDED Requirements

### Requirement: Version-1 `auto` approval values load as `accept-edits`

In a version-1 file `"auto"` means what is now called `accept-edits`. For a document that declares `version = 1` or no version, the version-1 to version-2 step SHALL rewrite the approval value `"auto"` to `"accept-edits"` at `[supervisor] agent_approval`, `[supervisor] approval` and every `[profiles.<name>] approval`, before or together with those keys' moves to `[workers] approval` and `[orchestrator] approval`. It SHALL leave every other approval value as written.

#### Scenario: A version-1 auto worker launches exactly as before

- **GIVEN** a version-1 config with `[supervisor] agent_approval = "auto"` and a `claude` worker
- **WHEN** the worker's pane command is built
- **THEN** it SHALL contain `--permission-mode acceptEdits`
- **AND** it SHALL be byte-identical to the command v0.20.0 built for the same config

#### Scenario: Every version-1 auto path migrates

- **GIVEN** a version-1 config with `[supervisor] agent_approval = "auto"`, `[supervisor] approval = "auto"`, `[profiles.routine] kind = "worker"` with `approval = "auto"`, and `[clis.claude] approval_args = { auto = "--permission-mode auto" }`
- **WHEN** it is loaded
- **THEN** the worker approval, the orchestrator approval and `routine`'s approval SHALL be `accept-edits`
- **AND** `[clis.claude].approval_args` SHALL map both `accept-edits` and `auto` to `--permission-mode auto`

### Requirement: A version-1 `approval_args` key `auto` is copied to `accept-edits`

For a document that declares `version = 1` or no version, the version-1 to version-2 step SHALL copy every `[clis.<name>].approval_args` key `auto` to `accept-edits`, keeping the `auto` key, so the override reaches workers that wrote `"auto"` and workers at the default alike. An existing `accept-edits` key and every other key SHALL be left as written.

#### Scenario: A version-1 override still reaches workers at the default

- **GIVEN** a version-1 config with no worker approval and `[clis.cw] command = "cw"`, `approval_args = { auto = "--permission-mode acceptEdits --disallowedTools Bash(git push:*)" }`, with and without `family = "claude"`
- **WHEN** a `cw` worker's pane command is built
- **THEN** it SHALL end with `--permission-mode acceptEdits --disallowedTools Bash(git push:*)`, as v0.20.0 built it

#### Scenario: A hand-written auto-mode override keeps working

- **GIVEN** a version-1 config with `[supervisor] agent_approval = "auto"` and `[clis.claude] approval_args = { auto = "--permission-mode auto" }`
- **WHEN** a `claude` worker's pane command is built
- **THEN** it SHALL contain `--permission-mode auto` and SHALL NOT contain `acceptEdits`

### Requirement: The version-1 `auto` rewrite is pure and applies to version 1 only

Like the rest of the version-1 to version-2 step, the `auto` rewrite SHALL be a pure, in-memory function of the document, and SHALL NOT write, rename or touch the file. A version-2 document SHALL NOT be rewritten: in it, `"auto"` means the `Auto` level of *Permission flag mapping*. A requirement or scenario in any capability that names a version-1 path set to `"auto"` SHALL be read as naming that path's version-2 name set to `"accept-edits"`.

#### Scenario: A version-2 auto is the CLI's own auto mode

- **GIVEN** a config with `version = 2` and `[workers] approval = "auto"` and a `claude` worker
- **WHEN** its pane command is built
- **THEN** it SHALL contain `--permission-mode auto`

#### Scenario: Migration leaves the file untouched

- **GIVEN** a version-1 `.git-paw/config.toml` containing `[profiles.routine] approval = "auto"`
- **WHEN** any command loads the config
- **THEN** the file's bytes and modification time SHALL be unchanged

### Requirement: An unset worker approval resolves to `auto` in every version

The migration step SHALL rewrite only values a document writes; an absent worker approval SHALL NOT be rewritten. Whenever no loaded document sets the worker approval, whatever its version, and when no configuration file is loaded at all, the worker approval SHALL be the default `auto`. When any loaded document sets one, the usual merge precedence SHALL decide, and an absent value SHALL never override a set one, even where the coordination tables otherwise merge as one unit.

#### Scenario: A version-1 file with no worker approval gets auto

- **GIVEN** a `.git-paw/config.toml` with no `version`, only `[broker] enabled = true`, no global config, and `default_cli = "claude"`
- **WHEN** a worker's pane command is built
- **THEN** it SHALL contain `--permission-mode auto` and SHALL NOT contain `--permission-mode acceptEdits`
- **AND** the orchestrator approval SHALL resolve to `auto`

#### Scenario: A version-2 file with no worker approval gets auto

- **GIVEN** a `.git-paw/config.toml` with `version = 2`, no approval keys, no global config, and `default_cli = "claude"`
- **WHEN** a worker's pane command is built
- **THEN** it SHALL contain `--permission-mode auto`
- **AND** the orchestrator approval SHALL resolve to `auto`

#### Scenario: No configuration file gets auto

- **GIVEN** a repository with no `.git-paw/config.toml`, no global config, and a `claude` worker
- **WHEN** its pane command is built
- **THEN** it SHALL contain `--permission-mode auto`
- **AND** the orchestrator approval SHALL resolve to `auto`

#### Scenario: Repository coordination tables do not unset a global approval

- **GIVEN** a global config with `version = 2`, `[workers] approval = "manual"` and `[orchestrator] approval = "accept-edits"`, and in turn a version-2 repository config whose only coordination table is `[orchestrator.gates]` and a version-1 repository config with `[supervisor] enabled = true`
- **WHEN** the merged configuration is loaded
- **THEN** the worker approval SHALL resolve to `manual` and the orchestrator approval to `accept-edits`

#### Scenario: A set worker approval wins over an unset one

- **GIVEN** a global config with `version = 2` and `[workers] approval = "manual"`, and a version-1 repository config with no approval keys
- **WHEN** the merged configuration is loaded
- **THEN** the worker approval SHALL resolve to `manual`, not the default `auto`

### Requirement: Orchestrator and delegate approvals keep their own defaults

The orchestrator approval, when unset, SHALL inherit the resolved worker approval, as before, so it is `auto` when neither is set. A delegate profile's approval SHALL keep its `manual` default; it SHALL NOT follow the worker default.

#### Scenario: The orchestrator follows the worker default and a delegate stays manual

- **GIVEN** a `version = 2` config with no approval keys and `[profiles.explorer] kind = "delegate"`, `cli = "claude"`, `skill = "explorer"`, with no `approval`
- **WHEN** the config is loaded
- **THEN** the orchestrator approval SHALL resolve to `auto`
- **AND** `explorer`'s effective approval SHALL be `manual`

### Requirement: A version-1 `auto` warns once per file

When a loaded version-1 file writes `"auto"` at an approval path, or an `approval_args` key `auto`, git-paw SHALL print exactly one warning line for that file per process, through the shared deprecation helper (`core-deprecation`). The line SHALL name the file, each such path and the replacement `accept-edits`, SHALL state that in version 2 `auto` launches the CLI's own auto mode, and for a key SHALL say that its override now applies at both `accept-edits` and `auto`.

#### Scenario: One warning names every path

- **GIVEN** a version-1 config with `[supervisor] agent_approval = "auto"` and `[profiles.routine] approval = "auto"`
- **WHEN** `git paw status` runs
- **THEN** stderr SHALL contain exactly one line naming the file, `supervisor.agent_approval`, `profiles.routine.approval`, `accept-edits` and release 0.21.0
- **AND** stdout and the exit code SHALL equal those of a run with both values written as `accept-edits` in a version-2 file

### Requirement: The version-1 `auto` warning touches only stderr and only files that write `auto`

The version-1 `auto` warning SHALL go to stderr only and SHALL NOT change stdout or the exit code. A file that leaves its approvals unset, or uses only other values, SHALL NOT produce it.

#### Scenario: Unset approvals do not warn

- **GIVEN** a version-1 config with `[supervisor] enabled = true` and no approval keys
- **WHEN** `git paw status` runs
- **THEN** stderr SHALL contain no line about `auto`

### Requirement: The registry holds the version-1 `auto` entry and config check reports it

The deprecation registry SHALL hold one entry for the version-1 `auto` with:

- the item `"auto"` as a version-1 approval value;
- the kind `configuration value`, which `supervisor-vocabulary-split` adds to the `core-deprecation` registry kinds;
- the replacement `"accept-edits"`;
- the deprecating release 0.21.0;
- no removal release, because the item is read through migration.

`git paw config check` SHALL report each such path from that entry as a warning.

#### Scenario: Config check reports the version-1 auto

- **GIVEN** a version-1 config with `[clis.claude] approval_args = { auto = "--x" }`
- **WHEN** `git paw config check` runs
- **THEN** it SHALL report a warning for `clis.claude.approval_args.auto` naming `accept-edits` and release 0.21.0

### Requirement: Init never stamps a file whose `auto` would widen

`git paw init` SHALL NOT backfill `version = 2` into a file that writes `"auto"` at an approval path or uses an `approval_args` key `auto`. For such a file it SHALL leave `version` absent and print its one-line pointer to `git paw config check`, exactly as it does for a file with a `[supervisor]` table. Any other file SHALL follow `supervisor-vocabulary-split`'s backfill rule.

#### Scenario: Init does not widen a profile by stamping the version

- **GIVEN** a `.git-paw/config.toml` with no `version`, no `[supervisor]` table and `[profiles.routine] kind = "worker"`, `approval = "auto"`
- **WHEN** `git paw init` runs
- **THEN** the file SHALL still have no `version` key
- **AND** stdout SHALL carry one line pointing at `git paw config check`

### Requirement: Add-cli and remove-cli rewrites keep what `auto` meant

When `git paw add-cli` or `git paw remove-cli` rewrites a version-1 global file, the written file SHALL carry `accept-edits` wherever the version-1 file meant it, and the rewrite notice SHALL name each approval value it rewrote and each key it copied. An unset worker approval SHALL stay unset in the written file.

#### Scenario: Add-cli writes the migrated value

- **GIVEN** a version-1 global config with `[clis.claude] approval_args = { auto = "--permission-mode auto" }`
- **WHEN** `git paw add-cli my-agent my-agent` rewrites it
- **THEN** the written file SHALL declare `version = 2` and map both `accept-edits` and `auto` to `--permission-mode auto` under `[clis.claude].approval_args`
- **AND** the rewrite notice SHALL name `clis.claude.approval_args.auto`

#### Scenario: Add-cli leaves an unset worker approval unset

- **GIVEN** a version-1 global config with one custom CLI and no approval keys
- **WHEN** `git paw add-cli my-agent my-agent` rewrites it
- **THEN** the written file SHALL declare `version = 2` and SHALL contain no `approval` key under `[workers]` or `[orchestrator]`
- **AND** the rewrite notice SHALL name no approval value or key

## MODIFIED Requirements

### Requirement: The coordination tables merge across files as one unit

When the global and repository configs are merged, the `[orchestrator]`, `[workers]` and `[drive]` tables (with their sub-tables) SHALL be treated as one unit: if the repository file sets any of them after its own migration, the global file's three tables SHALL be ignored; otherwise the global file's tables SHALL apply. The worker approval (`[workers] approval`) and the orchestrator approval (`[orchestrator] approval`) SHALL be the exception: each SHALL merge per value, the repository value winning when it sets one and the global value applying when it does not, so an unset approval never overrides a set one. `default_mode` SHALL merge like any other top-level key, the repository value winning. For any pair of version-1 files every other key SHALL resolve as the `[supervisor]` section precedence did before this change.

#### Scenario: A repository table hides the global coordination tables

- **GIVEN** a global config with `[supervisor] agent_approval = "full-auto"` and a repository config with `[supervisor] test_command = "just check"`
- **WHEN** the merged configuration is loaded
- **THEN** the worker approval SHALL resolve to `full-auto`, because the repository file sets none
- **AND** the test command SHALL be `just check`

#### Scenario: Without repository tables the global ones apply

- **GIVEN** a global config with `[workers] approval = "manual"` and a repository config with none of the three tables
- **WHEN** the merged configuration is loaded
- **THEN** the worker approval SHALL resolve to `manual`
