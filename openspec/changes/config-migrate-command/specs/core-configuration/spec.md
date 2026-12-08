## MODIFIED Requirements

### Requirement: Configuration schema version 2 relocates the supervisor table

The current configuration schema version SHALL be 2. Version 2 SHALL NOT have a `[supervisor]` table; its keys SHALL live at the version-2 paths below, and the version-1 to version-2 migration step SHALL move every version-1 path to its version-2 path, and SHALL drop every path the table marks dropped, in memory, for any document that declares `version = 1` or no version. A dropped path SHALL NOT be moved to any version-2 table. The step SHALL be one entry of the configuration migration chain, SHALL be a pure function of the document, and SHALL NOT write, rename or touch the file. Only `git paw config migrate` SHALL write the version-2 layout into a version-1 file on request; loading a config SHALL never do so. Every requirement in any capability that names a version-1 path with a version-2 path SHALL be read as naming its version-2 path, with unchanged meaning, type and default.

| Version-1 path | Version-2 path |
|---|---|
| `[supervisor] enabled = true` / `false` | top-level `default_mode = "coordinated"` / `"bare"` |
| a `[supervisor]` table without `enabled` | top-level `default_mode = "bare"` |
| `[supervisor] cli`, `approval`, `verify_on_commit_nudge`, `auto_revert` | `[orchestrator]` same key |
| `[supervisor.escalation]` | `[orchestrator.escalation]` |
| `[supervisor] test_command`, `lint_command`, `build_command`, `doc_build_command`, `doc_tool_command`, `spec_validate_command`, `fmt_check_command`, `security_audit_command` | `[orchestrator.gates]` same key |
| `[supervisor] agent_approval` | `[workers] approval` |
| `[supervisor] strict_branch_guard` | `[workers] strict_branch_guard` |
| `[supervisor.tell]` | `[workers.tell]` |
| `[supervisor.auto_approve]` (every key) | dropped — deprecated 0.17.0, no effect |
| `[supervisor.common_dev_allowlist]` (every key) | dropped — deprecated 0.17.0, no effect |
| `[supervisor.correction]`, `[supervisor.conflict]` | `[drive.correction]`, `[drive.conflict]` |
| `[supervisor] learnings` | `[drive.learnings] enabled` |
| `[supervisor.learnings_config]` `flush_interval_seconds`, `broker_publish` | `[drive.learnings]` same keys |
| `[supervisor] manual_approvals_log`, `branch_refresh`, `no_progress_window_seconds`, `context_bloat_threshold_k`, `budget_max_tokens`, `budget_max_cost`, `budget_on_exhausted` | `[drive]` same key |
| `[supervisor] blocked_on_supervisor_window_seconds` | `[drive] blocked_on_orchestrator_window_seconds` |

`default_mode` SHALL accept exactly `"coordinated"` and `"bare"`; any other value SHALL fail loading with a configuration error naming the key and both accepted values.

#### Scenario: Every version-1 path loads as its version-2 path

- **GIVEN** for each row of the table that has a version-2 path, one config written with the version-1 path and one with the version-2 path and the same value
- **WHEN** both are loaded
- **THEN** they SHALL produce equal configurations

#### Scenario: The deprecated auto-approval tables are dropped, not moved

- **GIVEN** a version-1 config with `[supervisor] test_command = "just check"`, `[supervisor.auto_approve] safe_commands = ["ls"]` and `[supervisor.common_dev_allowlist] stacks = ["rust"]`
- **WHEN** it is loaded
- **THEN** the configuration SHALL equal the one loaded from the same file without the two auto-approval tables
- **AND** it SHALL carry no `[workers.auto_approve]` or `[workers.common_dev_allowlist]` table

#### Scenario: A version-1 file is never rewritten

- **GIVEN** a `.git-paw/config.toml` containing `[supervisor] enabled = true` and `test_command = "just check"`
- **WHEN** any command other than `git paw config migrate` loads the config
- **THEN** the file's bytes and modification time SHALL be unchanged
- **AND** the loaded configuration SHALL resolve coordinated mode by default and the test command `just check`

#### Scenario: A section without enabled means bare

- **GIVEN** a version-1 config whose `[supervisor]` table sets only `cli = "claude"`
- **WHEN** it is loaded
- **THEN** `default_mode` SHALL resolve to `"bare"`

#### Scenario: An invalid default_mode is refused

- **GIVEN** a config with `default_mode = "supervised"`
- **WHEN** it is loaded
- **THEN** loading SHALL fail with an error naming `default_mode`, `coordinated` and `bare`

### Requirement: git-paw writes and stamps only the version-2 layout

Every configuration git-paw serializes SHALL use the version-2 layout and declare `version = 2`; when `git paw add-cli` or `git paw remove-cli` rewrites a global file that used version-1 paths, it SHALL print one line stating that the file was rewritten with the version-2 names, and naming each deprecated auto-approval table the rewrite dropped. `git paw init` SHALL backfill `version = 2` only into a file that contains no `[supervisor]` table; for a file that does, it SHALL leave `version` absent and print one line pointing at `git paw config migrate`. The generated default config SHALL show the version-2 tables as commented examples and SHALL contain no `[supervisor]` text.

#### Scenario: add-cli rewrites a global supervisor table

- **GIVEN** a global config with one custom CLI and `[supervisor] agent_approval = "manual"`
- **WHEN** `git paw add-cli my-agent /usr/local/bin/my-agent` runs
- **THEN** the rewritten file SHALL declare `version = 2`, contain `[workers]` with `approval = "manual"` and no `[supervisor]`
- **AND** stdout SHALL carry one line saying the file now uses the version-2 names

#### Scenario: add-cli drops the deprecated auto-approval tables and names them

- **GIVEN** a global config with one custom CLI, `[supervisor.auto_approve] enabled = true` and `[supervisor.common_dev_allowlist] stacks = ["rust"]`
- **WHEN** `git paw add-cli my-agent /usr/local/bin/my-agent` runs
- **THEN** the rewritten file SHALL contain no `auto_approve` and no `common_dev_allowlist` table under any name
- **AND** the one rewrite line on stdout SHALL name `[supervisor.auto_approve]` and `[supervisor.common_dev_allowlist]` as dropped

#### Scenario: init does not stamp a version-1 file

- **GIVEN** an existing `.git-paw/config.toml` with `[supervisor] enabled = true` and no `version`
- **WHEN** `git paw init` runs
- **THEN** the file SHALL still have no `version` key and its `[supervisor]` table SHALL be byte-identical
- **AND** stdout SHALL carry one line pointing at `git paw config migrate`

#### Scenario: init stamps a layout-neutral file

- **GIVEN** an existing config with only `[broker] enabled = true`
- **WHEN** `git paw init` runs
- **THEN** the file SHALL gain `version = 2`

#### Scenario: The template carries no supervisor table

- **WHEN** the default config string is generated
- **THEN** it SHALL contain the active line `version = 2` and commented `[orchestrator]`, `[orchestrator.gates]`, `[workers]` and `[drive]` examples
- **AND** it SHALL NOT contain the substring `[supervisor`

### Requirement: Stamping a version-1 file keeps its implied dashboard

When git-paw writes `version = 2` into a version-1 file, or rewrites a version-1 file in the version-2 layout, it SHALL write `[dashboard] enabled = true` into that file whenever the rule in "Version-1 configs keep the dashboard they implied" implied it, so the stamped file keeps its meaning. These writes are `git paw init`'s version backfill, the `add-cli` / `remove-cli` rewrite and `git paw config migrate`. The configuration reference SHALL state this rule next to its migration table.

#### Scenario: Stamping a version-1 broker config writes the key

- **GIVEN** an existing `.git-paw/config.toml` with only `[broker] enabled = true`
- **WHEN** `git paw init` backfills `version = 2` into it
- **THEN** the file SHALL declare `version = 2` and `[dashboard] enabled = true`
- **AND** loading it SHALL resolve the dashboard as enabled

#### Scenario: Rewriting a version-1 file through add-cli writes the key

- **GIVEN** a version-1 config with `[broker] enabled = true` and no `[dashboard]` table
- **WHEN** `git paw add-cli my-agent /usr/local/bin/my-agent` rewrites it in the version-2 layout
- **THEN** the file SHALL contain `[dashboard] enabled = true`

#### Scenario: config migrate writes the key

- **GIVEN** a version-1 `.git-paw/config.toml` with `[broker] enabled = true`, `[supervisor] test_command = "just check"` and no `[dashboard]` table
- **WHEN** `git paw config migrate` runs
- **THEN** the file SHALL declare `version = 2` and contain `[dashboard] enabled = true`

#### Scenario: The reference states the stamping rule

- **WHEN** the configuration reference is inspected
- **THEN** its migration table SHALL be accompanied by the rule that a version-1 broker or dashboard config gains `[dashboard] enabled = true`, in memory and when stamped

### Requirement: Init never stamps a file whose `auto` would widen

`git paw init` SHALL NOT backfill `version = 2` into a file that writes `"auto"` at an approval path or uses an `approval_args` key `auto`. For such a file it SHALL leave `version` absent and print its one-line pointer to `git paw config migrate`, exactly as it does for a file with a `[supervisor]` table. Any other file SHALL follow `supervisor-vocabulary-split`'s backfill rule.

#### Scenario: Init does not widen a profile by stamping the version

- **GIVEN** a `.git-paw/config.toml` with no `version`, no `[supervisor]` table and `[profiles.routine] kind = "worker"`, `approval = "auto"`
- **WHEN** `git paw init` runs
- **THEN** the file SHALL still have no `version` key
- **AND** stdout SHALL carry one line pointing at `git paw config migrate`


## ADDED Requirements

### Requirement: `git paw config migrate` rewrites a version-1 file in the version-2 layout

The system SHALL provide `git paw config migrate [--dry-run] [--path <file>]`. It SHALL migrate the repository's `.git-paw/config.toml`, or the file named by `--path`, which is how the user-level config is migrated. For a file declaring `version = 1` or no version, it SHALL apply the in-memory migration step's mapping from the same table, set `version = 2`, write the file atomically and print one stdout line naming the file and what moved or was dropped.

#### Scenario: A version-1 repository config is migrated

- **GIVEN** a `.git-paw/config.toml` with no `version`, `[supervisor] enabled = true`, `test_command = "just check"`, `agent_approval = "manual"` and `[supervisor.correction] max_cycles = 3`
- **WHEN** `git paw config migrate` runs
- **THEN** the file SHALL declare `version = 2`, `default_mode = "coordinated"`, `[orchestrator.gates] test_command = "just check"`, `[workers] approval = "manual"` and `[drive.correction] max_cycles = 3`
- **AND** the file SHALL contain no `[supervisor` text
- **AND** stdout SHALL carry one line naming `.git-paw/config.toml` and each moved path
- **AND** the process SHALL exit 0

#### Scenario: The user-level file is migrated by path

- **GIVEN** a user-level config at `/home/u/.config/git-paw/config.toml` with `[supervisor] cli = "claude"`
- **WHEN** `git paw config migrate --path /home/u/.config/git-paw/config.toml` runs
- **THEN** that file SHALL declare `version = 2` and `[orchestrator] cli = "claude"`
- **AND** the repository's `.git-paw/config.toml` SHALL keep its bytes

### Requirement: A migrated file keeps its meaning

Loading a file rewritten by `git paw config migrate` SHALL produce a configuration equal to the one loaded from the original file. The rewrite SHALL write the version-1 approval value `"auto"` as `"accept-edits"`, copy an `approval_args` key `auto` to `accept-edits`, and name each approval value it rewrote in its stdout line.

#### Scenario: Every mapped path round-trips through the rewrite

- **GIVEN** for each row of the version-1 to version-2 table, a version-1 file that sets that path
- **WHEN** `git paw config migrate` rewrites it
- **THEN** loading the rewritten file SHALL produce a configuration equal to the one loaded from the original file

#### Scenario: The version-1 auto keeps its meaning

- **GIVEN** a version-1 file with `[supervisor] agent_approval = "auto"`
- **WHEN** `git paw config migrate` runs
- **THEN** the file SHALL contain `[workers] approval = "accept-edits"`
- **AND** stdout SHALL name `supervisor.agent_approval` as a rewritten approval value

### Requirement: `git paw config migrate` keeps comments and layout

The rewrite SHALL keep every comment, blank line and key order outside the moved and dropped paths byte-identical. A comment attached to a moved key or table SHALL move with it. A comment inside a dropped table SHALL be removed with the table. Values SHALL keep their written form (quoting, inline or standard tables, arrays) where the value itself is unchanged.

#### Scenario: Comments survive the migration

- **GIVEN** a version-1 file with a header comment `# team config`, `[broker]` with the comment `# fixed port for CI` above `port = 9119`, and `[supervisor]` with the comment `# run the full suite` above `test_command = "just check"`
- **WHEN** `git paw config migrate` runs
- **THEN** the file SHALL still start with `# team config`
- **AND** the `[broker]` table and its comment SHALL be byte-identical
- **AND** `# run the full suite` SHALL appear directly above `test_command = "just check"` under `[orchestrator.gates]`

### Requirement: `git paw config migrate --dry-run` shows the change and writes nothing

With `--dry-run`, the command SHALL print a unified diff between the file as it is and the file it would write, labelled with the file path, and SHALL NOT write, rename or touch any file. For a file it would not change it SHALL print the same nothing-to-do line as a normal run and no diff.

#### Scenario: A dry run prints the diff only

- **GIVEN** a version-1 `.git-paw/config.toml` with `[supervisor] test_command = "just check"`
- **WHEN** `git paw config migrate --dry-run` runs
- **THEN** stdout SHALL carry a unified diff removing `[supervisor]` and adding `version = 2` and `[orchestrator.gates]`
- **AND** the file's bytes and modification time SHALL be unchanged
- **AND** the process SHALL exit 0

### Requirement: `git paw config migrate` is idempotent

For a file that already declares `version = 2`, `git paw config migrate` SHALL print one line saying the file is already version 2, SHALL change nothing and SHALL exit 0.

#### Scenario: A second run changes nothing

- **GIVEN** a file that `git paw config migrate` has already rewritten
- **WHEN** `git paw config migrate` runs again
- **THEN** stdout SHALL carry one line saying the file is already version 2
- **AND** the file's bytes and modification time SHALL be unchanged
- **AND** the process SHALL exit 0

### Requirement: `git paw config migrate` refuses a file it cannot migrate

The command SHALL exit 0 when it migrated the file or had nothing to do. It SHALL exit 1, write nothing and print the reason to stderr when the file is missing, does not parse, declares an unsupported version, sets a version-1 path with its version-2 counterpart, or has `[supervisor]` in a version-2 file. `--dry-run` SHALL use the same exit codes.

#### Scenario: A conflict is refused

- **GIVEN** a version-1 file with `[supervisor] cli = "a"` and `[orchestrator] cli = "b"`
- **WHEN** `git paw config migrate` runs, with or without `--dry-run`
- **THEN** stderr SHALL name `supervisor.cli` and `orchestrator.cli`
- **AND** the file SHALL be unchanged
- **AND** the process SHALL exit 1

#### Scenario: A missing file is refused

- **GIVEN** a repository without `.git-paw/config.toml`
- **WHEN** `git paw config migrate` runs
- **THEN** stderr SHALL name the missing path
- **AND** the process SHALL exit 1

### Requirement: `git paw config migrate` documents itself

The subcommand SHALL carry `about`, `long_about` with examples, and a `help` string on every flag. Its help SHALL state that the repository file is the default and that `--path` names another file, such as the user-level config.

#### Scenario: The help names the default file and the path flag

- **WHEN** the user runs `git paw config migrate --help`
- **THEN** the output SHALL name `.git-paw/config.toml`, `--dry-run` and `--path`
- **AND** it SHALL carry at least one example
