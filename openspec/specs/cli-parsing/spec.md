## Purpose

Define the command-line interface for git-paw using clap v4. Declares all subcommands (`start`, `stop`, `purge`, `status`, `list-clis`, `add-cli`, `remove-cli`), their flags, and argument validation. When no subcommand is given, defaults to `start`. This includes the `git paw start --force` flag that suppresses the uncommitted-spec validation warning (logging force usage to stderr for audit and propagating `git status` failures as `PawError::GitError`), and the guarantee that `git paw start --supervisor --specs <names>` passes the resolved `--specs` value (not just its presence) to the supervisor launch path so it launches worktrees only for the named subset — pinned by a regression matrix across every selection-flag/supervisor-flag combination and required to behave identically across all spec backends (OpenSpec, Markdown, Spec Kit).

## Requirements

### Requirement: Default to start when no subcommand is given

The system SHALL treat no arguments as equivalent to `start` with no flags.

The system SHALL also accept the hidden internal subcommands `__broker`, which hosts the session's broker in its detached service surface; `__dashboard`, which renders the dashboard as a thin client of that broker in pane 0; and `__prompt-profile`, which prints one resolved CLI prompt-shape profile field for the bundled helper. None of them SHALL appear in `--help` output.

#### Scenario: No arguments yields None command
- **GIVEN** no arguments are passed
- **WHEN** the CLI is parsed
- **THEN** `command` SHALL be `None` (handled as `Start` in main)

#### Scenario: __dashboard subcommand parses
- **GIVEN** `__dashboard` is passed
- **WHEN** the CLI is parsed
- **THEN** the command SHALL be `Command::Dashboard`

#### Scenario: __broker subcommand parses
- **GIVEN** `__broker` is passed
- **WHEN** the CLI is parsed
- **THEN** the command SHALL be `Command::Broker`

#### Scenario: Hidden subcommands do not appear in help
- **GIVEN** `--help` is passed
- **WHEN** the help text is rendered
- **THEN** the output SHALL NOT contain `__dashboard`, `__broker` or `__prompt-profile`

### Requirement: Start subcommand with optional flags

The `start` subcommand SHALL accept a `--coordinated` flag (boolean, defaults to `false`). The flag MAY be combined with any other `start` flag except `--bare`.

When `--coordinated` is passed, the parsed `StartArgs` struct SHALL have `coordinated: bool` set to `true`.

The `start` subcommand SHALL also accept a `--no-rebase` flag (boolean, defaults to `false`). When `--no-rebase` is passed, the parsed `StartArgs` struct SHALL have `no_rebase: bool` set to `true`. The dispatch SHALL invoke `create_worktree` with `rebase_onto_main = !args.no_rebase` for every worktree creation in the launch. When `--no-rebase` is omitted (i.e. `no_rebase == false`), agent branches SHALL be rebased onto the repository's default branch before their worktrees are opened. When `--no-rebase` is present, agent branches SHALL NOT be rebased, matching the post-`worktree-resume-fix` v0.5.0 behaviour.

The `--no-rebase` flag MAY be combined with any other `start` flags including `--coordinated`, `--from-all-specs`, `--cli`, and `--branches`.

#### Scenario: Start with --coordinated flag

- **GIVEN** `start --coordinated`
- **WHEN** the CLI is parsed
- **THEN** `coordinated` SHALL be `true`

#### Scenario: Start with --coordinated combined with other flags

- **GIVEN** `start --coordinated --cli claude --branches feat/a,feat/b`
- **WHEN** the CLI is parsed
- **THEN** `coordinated` SHALL be `true`
- **AND** `cli` SHALL be `Some("claude")`
- **AND** `branches` SHALL be `["feat/a", "feat/b"]`

#### Scenario: Start without --coordinated defaults to false

- **GIVEN** `start --cli claude`
- **WHEN** the CLI is parsed
- **THEN** `coordinated` SHALL be `false`

#### Scenario: Start with --supervisor flag

- **GIVEN** `start --supervisor` (the deprecated alias of `--coordinated`)
- **WHEN** the CLI is parsed
- **THEN** `coordinated` SHALL be `true`

#### Scenario: Start with --supervisor combined with other flags

- **GIVEN** `start --supervisor --cli claude --branches feat/a,feat/b`
- **WHEN** the CLI is parsed
- **THEN** `coordinated` SHALL be `true`
- **AND** `cli` SHALL be `Some("claude")`
- **AND** `branches` SHALL be `["feat/a", "feat/b"]`

#### Scenario: Start without --supervisor defaults to false

- **GIVEN** `start --cli claude`, with neither `--coordinated` nor its alias `--supervisor`
- **WHEN** the CLI is parsed
- **THEN** `coordinated` SHALL be `false`
- **AND** `StartArgs` SHALL have no separate `supervisor` field

#### Scenario: Start with --no-rebase flag

- **GIVEN** `start --no-rebase`
- **WHEN** the CLI is parsed
- **THEN** `no_rebase` SHALL be `true`

#### Scenario: Start without --no-rebase defaults to false

- **GIVEN** `start --cli claude`
- **WHEN** the CLI is parsed
- **THEN** `no_rebase` SHALL be `false`

#### Scenario: Start with --no-rebase combined with other flags

- **GIVEN** `start --no-rebase --coordinated --from-all-specs`
- **WHEN** the CLI is parsed
- **THEN** `no_rebase` SHALL be `true`
- **AND** `coordinated` SHALL be `true`
- **AND** `from_all_specs` SHALL be `true`

#### Scenario: --no-rebase propagates to create_worktree as rebase_onto_main = false

- **GIVEN** `start --branches feat/a --no-rebase` is invoked
- **WHEN** the dispatch reaches the worktree-creation loop
- **THEN** `create_worktree(repo_root, "feat/a", rebase_onto_main)` SHALL be called with `rebase_onto_main = false`

#### Scenario: Default start propagates rebase_onto_main = true

- **GIVEN** `start --branches feat/a` is invoked without `--no-rebase`
- **WHEN** the dispatch reaches the worktree-creation loop
- **THEN** `create_worktree(repo_root, "feat/a", rebase_onto_main)` SHALL be called with `rebase_onto_main = true`

### Requirement: Stop subcommand

The `stop` subcommand SHALL take no confirmation flag and SHALL NOT prompt for confirmation. Stopping is recoverable — the worktrees, branches and session state survive, and `git paw start` recovers the session — so `stop` SHALL proceed immediately whether or not stdin is a TTY. The `stop` subcommand SHALL NOT accept a `--force` flag; passing one SHALL be rejected by argument parsing as an unexpected argument.

The `long_about` help text for `stop` SHALL name all three teardown verbs (`pause`, `stop`, `purge`) with a one-line summary of each, so users can choose the right verb at `--help` time, and SHALL NOT describe a confirmation prompt or a `--force` flag.

#### Scenario: Stop parses without flags

- **GIVEN** `stop` is passed
- **WHEN** the CLI is parsed
- **THEN** the command SHALL be `Command::Stop`

#### Scenario: Stop rejects --force

- **GIVEN** `stop --force` is passed
- **WHEN** the CLI is parsed
- **THEN** parsing SHALL fail with an unexpected-argument error naming `--force`

#### Scenario: Stop help names all three teardown verbs

- **WHEN** `git paw stop --help` is run
- **THEN** the output SHALL mention `pause` as the soft alternative
- **AND** the output SHALL mention `purge` as the full reset
- **AND** the output SHALL describe what `stop` itself does (kills CLI processes, preserves worktrees)
- **AND** the output SHALL NOT mention a confirmation prompt or a `--force` flag

#### Scenario: Stop from a TTY does not prompt

- **GIVEN** an active session and stdin attached to a TTY
- **WHEN** `git paw stop` is run
- **THEN** no interactive prompt SHALL be rendered
- **AND** the session SHALL be stopped immediately

### Requirement: Purge subcommand with optional --force flag

The `purge` subcommand SHALL accept an optional `--force` flag (defaults to `false`).

#### Scenario: Purge without --force
- **GIVEN** `purge` is passed without flags
- **WHEN** the CLI is parsed
- **THEN** `force` SHALL be `false`

Test: `cli::tests::purge_without_force`

#### Scenario: Purge with --force
- **GIVEN** `purge --force` is passed
- **WHEN** the CLI is parsed
- **THEN** `force` SHALL be `true`

Test: `cli::tests::purge_with_force`

### Requirement: Status subcommand

The `status` subcommand SHALL parse with no positional arguments and SHALL accept an optional `--json` flag selecting the machine-readable document defined by `cli-machine-output`.

#### Scenario: Status parses
- **GIVEN** `status` is passed
- **WHEN** the CLI is parsed
- **THEN** the command SHALL be `Command::Status` with `json` false

Test: `cli::tests::status_parses`

#### Scenario: Status accepts --json
- **GIVEN** `status --json` is passed
- **WHEN** the CLI is parsed
- **THEN** the command SHALL be `Command::Status` with `json` true

Test: `cli::tests::status_json_flag_parses`

### Requirement: List-CLIs subcommand

The `list-clis` subcommand SHALL parse with no positional arguments and SHALL accept an optional `--json` flag. With `--json` it SHALL print a `cli-machine-output` document containing `schema_version` and `clis`, an array whose entries carry `name` (the binary name), `display_name`, `source` (`detected` or `custom`), and `path`. When no CLI is found, `clis` SHALL be an empty array and the command SHALL exit 0.

#### Scenario: List-CLIs parses
- **GIVEN** `list-clis` is passed
- **WHEN** the CLI is parsed
- **THEN** the command SHALL be `Command::ListClis` with `json` false

Test: `cli::tests::list_clis_parses`

#### Scenario: List-CLIs accepts --json
- **GIVEN** `list-clis --json` is passed
- **WHEN** the CLI is parsed
- **THEN** the command SHALL be `Command::ListClis` with `json` true

#### Scenario: list-clis --json lists detected and custom CLIs
- **GIVEN** a custom CLI `my-agent` registered in config and resolvable on PATH
- **WHEN** `git paw list-clis --json` is run
- **THEN** `clis` SHALL contain an entry with `name` `"my-agent"`, `source` `"custom"`, and its resolved `path`

#### Scenario: An empty roster is an empty array
- **GIVEN** no detected or custom CLI resolves
- **WHEN** `git paw list-clis --json` is run
- **THEN** the document SHALL contain `"clis": []` and the command SHALL exit 0

### Requirement: Add-CLI subcommand with required and optional arguments

The `add-cli` subcommand SHALL require `name` and `command` positional arguments and accept an optional `--display-name` flag.

#### Scenario: Add-CLI with required arguments only
- **GIVEN** `add-cli my-agent /usr/local/bin/my-agent`
- **WHEN** the CLI is parsed
- **THEN** `name` SHALL be `"my-agent"`, `command` SHALL be the path, and `display_name` SHALL be `None`

Test: `cli::tests::add_cli_with_required_args`

#### Scenario: Add-CLI with --display-name
- **GIVEN** `add-cli my-agent my-agent --display-name "My Agent"`
- **WHEN** the CLI is parsed
- **THEN** `display_name` SHALL be `Some("My Agent")`

Test: `cli::tests::add_cli_with_display_name`

#### Scenario: Add-CLI missing required arguments is rejected
- **GIVEN** `add-cli` with no positional arguments
- **WHEN** the CLI is parsed
- **THEN** parsing SHALL fail

Test: `cli::tests::add_cli_missing_required_args_is_rejected`

### Requirement: Remove-CLI subcommand with required argument

The `remove-cli` subcommand SHALL require a `name` positional argument.

#### Scenario: Remove-CLI parses
- **GIVEN** `remove-cli my-agent`
- **WHEN** the CLI is parsed
- **THEN** `name` SHALL be `"my-agent"`

Test: `cli::tests::remove_cli_parses`

### Requirement: Standard flags --version and --help

The CLI SHALL accept `--version` and `--help` flags.

#### Scenario: --version flag is accepted
- **GIVEN** `--version` is passed
- **WHEN** the CLI is parsed
- **THEN** clap SHALL emit a `DisplayVersion` response

Test: `cli::tests::version_flag_is_accepted`

#### Scenario: --help flag is accepted
- **GIVEN** `--help` is passed
- **WHEN** the CLI is parsed
- **THEN** clap SHALL emit a `DisplayHelp` response

Test: `cli::tests::help_flag_is_accepted`

### Requirement: Unknown subcommands are rejected

The CLI SHALL reject unrecognized subcommands with a parse error.

#### Scenario: Unknown subcommand fails
- **GIVEN** an unrecognized subcommand is passed
- **WHEN** the CLI is parsed
- **THEN** parsing SHALL fail

Test: `cli::tests::unknown_subcommand_is_rejected`

### Requirement: Help output contains all subcommands and quick start

The `start --help` output SHALL list the `--supervisor` flag with a description.

#### Scenario: Start help shows --supervisor flag

- **GIVEN** `start --help` is passed
- **WHEN** the binary runs
- **THEN** stdout SHALL contain `--supervisor`

### Requirement: Version output includes binary name

The `--version` output SHALL include the binary name.

#### Scenario: Version output
- **GIVEN** `--version` is passed
- **WHEN** the binary runs
- **THEN** stdout SHALL contain "git-paw"

Test: `cli_tests::version_output`

### Requirement: No arguments behaves like start

When no subcommand is provided, the binary SHALL behave identically to `start`.

#### Scenario: No args produces same error as start
- **GIVEN** the binary is run with no arguments outside a git repo
- **WHEN** both `git-paw` and `git-paw start` are run
- **THEN** they SHALL produce identical stderr output

Test: `cli_tests::no_args_behaves_like_start`

### Requirement: Subcommands run without error when applicable

Subcommands that don't require a session SHALL succeed in a valid git repo.

#### Scenario: Stop runs without error
- **GIVEN** the binary is run in a git repo
- **WHEN** `stop` is passed
- **THEN** it SHALL succeed

Test: `cli_tests::stop_runs_without_error`

#### Scenario: Status runs without error
- **GIVEN** the binary is run in a git repo
- **WHEN** `status` is passed
- **THEN** it SHALL succeed

Test: `cli_tests::status_runs_without_error`

#### Scenario: List-CLIs runs without error
- **GIVEN** the binary is run in a git repo
- **WHEN** `list-clis` is passed
- **THEN** it SHALL succeed

Test: `cli_tests::list_clis_runs_without_error`

### Requirement: Binary rejects missing required arguments

Subcommands with required arguments SHALL fail when they are missing.

#### Scenario: Add-CLI requires arguments
- **GIVEN** `add-cli` is passed with no arguments
- **WHEN** the binary runs
- **THEN** it SHALL fail with stderr mentioning "required"

Test: `cli_tests::add_cli_requires_arguments`

#### Scenario: Remove-CLI requires argument
- **GIVEN** `remove-cli` is passed with no arguments
- **WHEN** the binary runs
- **THEN** it SHALL fail with stderr mentioning "required"

Test: `cli_tests::remove_cli_requires_argument`

### Requirement: Not-a-repo error from binary

Commands requiring a git repo SHALL fail with an actionable error when run outside one.

#### Scenario: Start from non-git directory
- **GIVEN** the binary is run outside a git repository
- **WHEN** `start` is passed
- **THEN** it SHALL fail with stderr containing "Not a git repository"

Test: `cli_tests::start_from_non_git_dir`

#### Scenario: Unknown subcommand from binary
- **GIVEN** the binary is passed an unrecognized subcommand
- **WHEN** it runs
- **THEN** it SHALL fail with stderr containing "error"

Test: `cli_tests::unknown_subcommand_fails`

### Requirement: Replay subcommand

The `replay` subcommand SHALL accept an optional `<agent>` positional argument and the flags
`--list`, `--session <name>`, `--json` and `--raw`. `--raw` SHALL require `<agent>` and SHALL conflict
with `--json` and `--list`. With no argument and no flag, `replay` SHALL parse successfully and select
the whole-session timeline. The `--color` flag SHALL NOT be accepted.

#### Scenario: Replay with branch
- **WHEN** `replay feat/add-auth` is passed
- **THEN** `agent` SHALL be `Some("feat/add-auth")`, and `list`, `json` and `raw` SHALL be `false`

#### Scenario: Replay with no arguments and no --list
- **WHEN** `replay` is passed with no arguments
- **THEN** parsing SHALL succeed with `agent` `None` and `list` `false`

#### Scenario: Replay with --list
- **WHEN** `replay --list` is passed
- **THEN** `list` SHALL be `true` and `agent` SHALL be `None`

#### Scenario: Replay with --session
- **WHEN** `replay feat/add-auth --session paw-myproject` is passed
- **THEN** `session` SHALL be `Some("paw-myproject")`

#### Scenario: Replay with --json
- **WHEN** `replay --json` is passed
- **THEN** `json` SHALL be `true`

#### Scenario: Replay with --raw
- **WHEN** `replay feat/add-auth --raw` is passed
- **THEN** `raw` SHALL be `true` and `agent` SHALL be `Some("feat/add-auth")`

#### Scenario: --raw without an agent is rejected
- **WHEN** `replay --raw` is passed
- **THEN** parsing SHALL fail with an error indicating that an agent is required

#### Scenario: --raw with --json is rejected
- **WHEN** `replay feat/add-auth --raw --json` is passed
- **THEN** parsing SHALL fail with a conflict error

#### Scenario: Replay with --color
- **WHEN** `replay feat/add-auth --color` is passed
- **THEN** parsing SHALL fail with an unexpected-argument error

#### Scenario: Replay help text
- **WHEN** `replay --help` is passed
- **THEN** stdout SHALL describe `<agent>`, `--list`, `--session`, `--json` and `--raw`, with examples
- **AND** it SHALL state that `--raw` output is written unmodified, escape sequences included

### Requirement: Init subcommand

The `init` subcommand SHALL parse with no required arguments.

#### Scenario: Init parses
- **WHEN** `init` is passed
- **THEN** the command SHALL be `Command::Init`

#### Scenario: Init help text
- **WHEN** `init --help` is passed
- **THEN** stdout SHALL contain a description of project initialization and examples

### Requirement: Spec mode + supervisor mode dispatch

The `start` subcommand dispatch SHALL evaluate the supervisor-mode resolution chain (per `supervisor-cli`) BEFORE branching on `--from-specs`. Specifically:

1. Resolve supervisor-mode-enabled state from the `--supervisor` flag, `--no-supervisor` flag, `[supervisor]` config, and the prompt fallback.
2. If supervisor mode is enabled, route to `cmd_supervisor`. When `--from-specs` is also set, pass `branches_flag = None` so `cmd_supervisor`'s existing `scan_specs(...)` fallback runs to determine branches from configured specs.
3. Otherwise, if `--from-specs` is set, route to `cmd_start_from_specs`.
4. Otherwise, route to bare `cmd_start`.

This ordering ensures `--from-specs --supervisor` (or `--from-specs` with `[supervisor] enabled = true` in config) actually engages supervisor mode end-to-end, rather than silently degrading to spec-mode-without-supervisor.

`--from-specs` combined with `--branches` continues to follow v0.4's existing behaviour (the spec-mode flow ignores explicit branches when from-specs is set); this change does not introduce a new mutual-exclusion error for that combination.

#### Scenario: --from-specs --supervisor engages supervisor mode

- **GIVEN** `git paw start --from-specs --supervisor` is invoked
- **WHEN** the dispatch resolves
- **THEN** the supervisor-mode resolution chain SHALL evaluate `supervisor = true`
- **AND** the dispatch SHALL route to `cmd_supervisor`
- **AND** `cmd_supervisor` SHALL receive `branches_flag = None`, triggering its `scan_specs(...)` fallback

#### Scenario: --from-specs without supervisor uses spec mode

- **GIVEN** `git paw start --from-specs` is invoked, no `--supervisor` flag, and `[supervisor]` config indicates supervisor mode is not enabled (either explicitly false or absent + non-interactive)
- **WHEN** the dispatch resolves
- **THEN** the dispatch SHALL route to `cmd_start_from_specs`

#### Scenario: --from-specs with `[supervisor] enabled = true` config engages supervisor mode

- **GIVEN** `git paw start --from-specs` is invoked with no `--supervisor` flag
- **AND** `.git-paw/config.toml` contains `[supervisor] enabled = true`
- **WHEN** the dispatch resolves
- **THEN** supervisor mode SHALL be active per the resolution chain
- **AND** the dispatch SHALL route to `cmd_supervisor` (not `cmd_start_from_specs`)

#### Scenario: --no-supervisor --from-specs uses spec mode

- **GIVEN** `git paw start --from-specs --no-supervisor` is invoked
- **AND** `[supervisor] enabled = true` is set in config
- **WHEN** the dispatch resolves
- **THEN** supervisor mode SHALL be disabled per the resolution chain
- **AND** the dispatch SHALL route to `cmd_start_from_specs`

#### Scenario: Bare start (no --from-specs, no supervisor) uses cmd_start

- **GIVEN** `git paw start` is invoked with no `--from-specs`, no `--supervisor`, and supervisor mode is not enabled in config
- **WHEN** the dispatch resolves
- **THEN** the dispatch SHALL route to `cmd_start`

### Requirement: Non-TTY launch handling

When a `git paw start` invocation reaches its session-launch step (after worktrees are created, panes added, and `tmux_session.execute()` succeeds), the system SHALL detect whether stdin is connected to a terminal via `std::io::IsTerminal::is_terminal(&std::io::stdin())`.

When stdin is **not** a terminal:
- The system SHALL skip the `tmux::attach(...)` call.
- The system SHALL print an informational message to stdout naming the launched session and the manual-attach command (`tmux attach -t <session>`).
- The system SHALL exit with status `0`.
- For supervisor mode specifically, the system SHALL also skip the foreground supervisor-CLI launch (`Command::new(supervisor_cli).status()`) with an additional hint that supervisor mode requires an interactive terminal.

When stdin **is** a terminal, the launch flow proceeds as before (call `tmux::attach`, run the supervisor CLI in foreground for supervisor mode).

This SHALL apply to all three start paths: `cmd_start`, `cmd_start_from_specs`, and `cmd_supervisor`.

#### Scenario: Non-TTY bare start exits cleanly with attach hint

- **GIVEN** `git paw start --branches feat/x,feat/y` is invoked with stdin redirected from `/dev/null` (or otherwise non-TTY)
- **WHEN** the launch flow completes its session-build steps
- **THEN** the command SHALL exit with status `0`
- **AND** stdout SHALL contain "Session '<name>' started in detached mode."
- **AND** stdout SHALL contain "Attach with:  tmux attach -t <name>"
- **AND** the tmux session SHALL exist and be alive after exit

#### Scenario: Non-TTY --from-specs exits cleanly

- **GIVEN** `git paw start --from-specs` is invoked from a non-TTY context
- **WHEN** the launch flow completes
- **THEN** the command SHALL exit with status `0`
- **AND** the attach-hint message SHALL be printed
- **AND** the tmux session SHALL exist and be alive

#### Scenario: Non-TTY --supervisor skips supervisor CLI launch

- **GIVEN** `git paw start --supervisor --from-specs` is invoked from a non-TTY context
- **WHEN** the launch flow completes
- **THEN** the command SHALL exit with status `0`
- **AND** the foreground supervisor-CLI launch SHALL be skipped
- **AND** stdout SHALL contain a hint indicating supervisor mode requires an interactive terminal
- **AND** stdout SHALL contain the manual-attach command for the launched session

#### Scenario: TTY launch attaches as before

- **GIVEN** `git paw start --branches feat/x,feat/y` is invoked from a real TTY
- **WHEN** the launch flow completes its session-build steps
- **THEN** the system SHALL call `tmux::attach(...)` for the launched session
- **AND** SHALL NOT print the "started in detached mode" hint

### Requirement: --from-all-specs flag

The `start` subcommand SHALL accept a `--from-all-specs` flag (boolean, default `false`). When passed, the resulting `StartArgs` SHALL indicate the "launch every discovered spec" mode — the v0.4 behaviour previously gated by `--from-specs`.

The flag SHALL appear in `git paw start --help` output with a description naming it as the canonical name for this behaviour.

#### Scenario: --from-all-specs sets the launch-all mode

- **GIVEN** the user invokes `git paw start --from-all-specs`
- **WHEN** the CLI is parsed
- **THEN** the parsed `StartArgs` SHALL indicate the launch-all-discovered-specs mode

#### Scenario: --from-all-specs combined with --supervisor

- **GIVEN** `start --from-all-specs --supervisor`
- **WHEN** the CLI is parsed
- **THEN** both `from_all_specs` and `supervisor` SHALL be `true`

#### Scenario: --from-all-specs appears in help output

- **WHEN** `git paw start --help` is run
- **THEN** the output contains `--from-all-specs`
- **AND** the output describes the flag as launching every discovered spec

### Requirement: --from-specs is a hidden alias of --from-all-specs

The `start` subcommand SHALL accept `--from-specs` as a hidden alias of `--from-all-specs`. When the user passes `--from-specs`, the parsed `StartArgs` SHALL be byte-for-byte identical to the parse result for `--from-all-specs`. No stderr warning SHALL be emitted at runtime; the alias is silent.

The alias SHALL NOT appear in `git paw start --help` output. The alias SHALL be removed in v1.0.0; v0.5.0 keeps it for backward compatibility with v0.4 scripts.

#### Scenario: --from-specs parses identically to --from-all-specs

- **GIVEN** two CLI invocations: `start --from-specs` and `start --from-all-specs`
- **WHEN** both are parsed
- **THEN** the resulting `StartArgs` values SHALL be equal

#### Scenario: --from-specs does not appear in help

- **WHEN** `git paw start --help` is run
- **THEN** the output SHALL NOT contain the substring `--from-specs`

#### Scenario: --from-specs emits no stderr warning

- **GIVEN** the user runs a command containing `--from-specs`
- **WHEN** the CLI parses
- **THEN** no stderr warning SHALL be emitted regarding the flag's deprecation
- **AND** the command proceeds exactly as if `--from-all-specs` had been passed

### Requirement: --specs flag with comma-separated values

The `start` subcommand SHALL accept a `--specs` flag whose value is a comma-separated list of spec names (mirroring the existing `--branches feat/a,feat/b` syntax). The flag SHALL accept zero or more values:

- `--specs` (no values) — indicates the picker mode.
- `--specs NAME` — narrows to a single named spec.
- `--specs NAME1,NAME2,NAME3` — narrows to the listed specs.
- `--specs NAME1,NAME2 --specs NAME3` — equivalent to `--specs NAME1,NAME2,NAME3` if clap's value-accumulation across repetitions is enabled (implementation choice; tests assert behaviour for the comma-separated form).

The parsed value distinguishes three states:
- Flag absent → no spec mode requested.
- Flag present with zero values → picker mode.
- Flag present with one or more values → narrow mode with the listed names.

The flag SHALL appear in `git paw start --help` output.

#### Scenario: --specs with single value parses as narrow

- **GIVEN** `start --specs add-auth`
- **WHEN** the CLI is parsed
- **THEN** `StartArgs` SHALL indicate narrow mode with `["add-auth"]`

#### Scenario: --specs with comma-separated values parses as narrow with multiple names

- **GIVEN** `start --specs add-auth,fix-session,add-logging`
- **WHEN** the CLI is parsed
- **THEN** `StartArgs` SHALL indicate narrow mode with `["add-auth", "fix-session", "add-logging"]`

#### Scenario: --specs with no values parses as picker

- **GIVEN** `start --specs`
- **WHEN** the CLI is parsed
- **THEN** `StartArgs` SHALL indicate picker mode

#### Scenario: --specs absent leaves spec mode unset

- **GIVEN** `start --supervisor` (no `--specs`, no `--from-all-specs`)
- **WHEN** the CLI is parsed
- **THEN** `StartArgs` SHALL indicate no spec mode (falls through to standard branch selection)

### Requirement: --from-all-specs and --specs are mutually exclusive

The system SHALL reject any invocation that combines `--from-all-specs` (or its alias `--from-specs`) with `--specs`. clap's parse step SHALL produce an error before the command runs. The error message SHALL clearly state that the two flags express opposing intents and SHALL list both flags.

#### Scenario: --from-all-specs and --specs together are rejected

- **GIVEN** `start --from-all-specs --specs add-auth`
- **WHEN** the CLI is parsed
- **THEN** parsing SHALL fail with an error mentioning both `--from-all-specs` and `--specs`

#### Scenario: --from-specs alias and --specs together are also rejected

- **GIVEN** `start --from-specs --specs add-auth`
- **WHEN** the CLI is parsed
- **THEN** parsing SHALL fail with an error mentioning both flags
- **AND** the alias SHALL enforce the same mutual-exclusion rule as the canonical name

### Requirement: --coordinated and --bare are mutually exclusive

The system SHALL reject any invocation that combines `--coordinated` and `--bare` on the same `start` command, under any spelling of either flag. clap's parse step SHALL produce an error before the command runs. The error message SHALL clearly state that the two flags express opposing intents and SHALL list both.

#### Scenario: Both flags together are rejected

- **GIVEN** `start --coordinated --bare`
- **WHEN** the CLI is parsed
- **THEN** parsing SHALL fail with an error mentioning both `--coordinated` and `--bare`

#### Scenario: --bare combines with other flags

- **GIVEN** `start --bare --cli claude --branches feat/a,feat/b`
- **WHEN** the CLI is parsed
- **THEN** `bare` SHALL be `true`
- **AND** `cli` SHALL be `Some("claude")`
- **AND** `branches` SHALL contain `feat/a` and `feat/b`
- **AND** parsing SHALL succeed

#### Scenario: --no-supervisor combines with other flags

- **GIVEN** `start --no-supervisor --cli claude --branches feat/a,feat/b` (the deprecated alias of `--bare`)
- **WHEN** the CLI is parsed
- **THEN** `bare` SHALL be `true`
- **AND** `cli` SHALL be `Some("claude")`
- **AND** `branches` SHALL contain `feat/a` and `feat/b`
- **AND** parsing SHALL succeed

### Requirement: Pause subcommand

The `pause` subcommand SHALL parse with no additional arguments and SHALL be visible in `git paw --help` output. The subcommand SHALL include an `about` string ("Pause the session (detaches client, stops broker, leaves CLIs running)") and a `long_about` string that names the RAM trade-off and points the reader at `stop` and (forthcoming v1.0.0) `hibernate` for the destructive and RAM-free alternatives respectively.

The pause subcommand SHALL appear in the root `after_help` quick-start guide alongside `start`, `stop`, and `purge`.

#### Scenario: Pause parses

- **GIVEN** `pause` is passed
- **WHEN** the CLI is parsed
- **THEN** the command SHALL be `Command::Pause`

#### Scenario: Pause accepts no flags

- **GIVEN** `pause --anything` is passed (any flag)
- **WHEN** the CLI is parsed
- **THEN** parsing SHALL fail with an unknown-argument error

#### Scenario: Pause appears in help

- **WHEN** `git paw --help` is run
- **THEN** the output SHALL list a `pause` subcommand
- **AND** the output SHALL include the `pause` line in the quick-start `after_help` block

#### Scenario: Pause help text names the RAM trade-off

- **WHEN** `git paw pause --help` is run
- **THEN** the output SHALL mention that CLI processes remain running
- **AND** the output SHALL mention the RAM-allocation trade-off (or words conveying "RAM stays held")
- **AND** the output SHALL suggest `git paw stop` for the RAM-releasing alternative

### Requirement: `git paw purge` interactive confirmation SHALL honour `y`+Enter under all conditions

The `cmd_purge` interactive confirmation prompt SHALL be reliably readable by the dialoguer `Confirm` widget regardless of preceding stderr output. When the unmerged-commits warning has been written to stderr immediately before the prompt, the warning writer SHALL flush stderr before the prompt's `interact()` call begins, so the user's `y`+Enter input is not racing the warning's buffered bytes.

#### Scenario: Purge with unmerged commits and `y`+Enter proceeds

- **GIVEN** a session with at least one branch carrying commits not in `main`
- **AND** `git paw purge` is invoked from a TTY
- **WHEN** the prompt "Purge is irreversible. Continue?" appears and the user types `y` followed by Enter
- **THEN** the purge SHALL proceed (kill tmux session + remove worktrees + delete session JSON)
- **AND** the exit code SHALL be 0
- **AND** stdout SHALL contain `Purged session 'paw-...'`

#### Scenario: Purge with unmerged commits and `n`+Enter cancels

- **GIVEN** same setup as above
- **WHEN** the user types `n` followed by Enter
- **THEN** the purge SHALL NOT proceed
- **AND** the exit code SHALL be 0
- **AND** stdout SHALL contain `Purge cancelled.`
- **AND** the session worktrees SHALL still be on disk

#### Scenario: Purge with bare Enter (no y/n) defaults to no

- **GIVEN** same setup
- **WHEN** the user types Enter without first typing `y` or `n`
- **THEN** the prompt SHALL default to false (No)
- **AND** the purge SHALL NOT proceed
- **AND** stdout SHALL contain `Purge cancelled.`

### Requirement: `git paw purge --force` SHALL propagate `--force` to `git worktree remove` and emit per-worktree progress

When `git paw purge` is invoked with `--force`, the underlying `git worktree remove` invocations SHALL pass `--force` so the removal succeeds on worktrees with uncommitted changes. The command SHALL also emit per-worktree progress messages to stderr (e.g. `Removing worktree <path>...` before each removal and `done (<elapsed>s)` after) so the user can distinguish a slow-but-progressing removal from an actual hang.

#### Scenario: `purge --force` removes dirty worktrees

- **GIVEN** a session with one worktree containing uncommitted edits
- **WHEN** `git paw purge --force` is invoked
- **THEN** the dirty worktree SHALL be removed successfully
- **AND** the exit code SHALL be 0
- **AND** the underlying `git worktree remove` invocation SHALL include the `--force` flag

#### Scenario: `purge --force` emits per-worktree progress to stderr

- **GIVEN** a session with two or more worktrees
- **WHEN** `git paw purge --force` is invoked
- **THEN** stderr SHALL contain a `Removing worktree <path>...` line for each worktree being removed
- **AND** stderr SHALL contain a `done` or completion marker after each removal
- **AND** the order SHALL match the worktree iteration order

#### Scenario: `purge` without `--force` does NOT pass `--force` to `git worktree remove`

- **GIVEN** a session with one worktree containing uncommitted edits
- **WHEN** `git paw purge` (no `--force`) is invoked and the user confirms with `y`
- **THEN** the underlying `git worktree remove` SHALL NOT include the `--force` flag
- **AND** if `git worktree remove` fails because of the dirty state, the failure SHALL be reported to stderr as `warning: failed to remove worktree '<path>': <git error>` per the existing error-handling path
- **AND** purge SHALL continue with the remaining worktrees

### Requirement: `git paw stop` and `git paw purge` SHALL strip the supervisor boot-block injection from AGENTS.md

`cmd_stop` and `cmd_purge` (`src/main.rs`) SHALL invoke a helper that removes the supervisor-pane boot-block injection block from `<repo>/AGENTS.md`. The block is bounded by HTML comment markers `<!-- git-paw:start -->` ... `<!-- git-paw:end -->` (or similar — the actual marker strings are owned by the injection code path and SHALL match exactly). The helper SHALL be idempotent and SHALL preserve all surrounding content byte-for-byte.

#### Scenario: Stop strips the boot-block injection

- **GIVEN** a session in which `cmd_supervisor` or `cmd_start` injected a `<!-- git-paw:start -->`...`<!-- git-paw:end -->` block into `AGENTS.md`
- **WHEN** `git paw stop` (with or without `--force`) is invoked
- **AND** the teardown completes successfully
- **THEN** the resulting `AGENTS.md` SHALL contain no `<!-- git-paw:start -->` marker
- **AND** no `<!-- git-paw:end -->` marker

#### Scenario: Purge strips the boot-block injection

- **GIVEN** the same setup
- **WHEN** `git paw purge` (with or without `--force`) is invoked
- **THEN** `AGENTS.md` SHALL contain neither marker after the purge completes

#### Scenario: Stop/purge on AGENTS.md without markers is a no-op

- **GIVEN** an `AGENTS.md` with no `<!-- git-paw:start -->` marker
- **WHEN** `git paw stop` or `git paw purge` runs the cleanup helper
- **THEN** `AGENTS.md` SHALL be byte-identical to its pre-cleanup state
- **AND** the helper SHALL return success

### Requirement: `git paw init` SHALL be idempotent and additive on existing config files

`src/init.rs::run_init` SHALL parse the existing `.git-paw/config.toml` (if any) and compare its top-level keys/tables against the bundled-default schema. The init flow SHALL append commented stanzas ONLY for keys/tables missing from the user's config. It SHALL NEVER:

1. Modify the value of an existing key.
2. Add a second occurrence of any top-level table (e.g. a second `[supervisor]`) when the user already has that section commented OR uncommented.
3. Re-order or reformat existing keys/sections.
4. Strip existing user comments or blank lines.

When every bundled-default key is already present in the user's config, init SHALL print `config.toml already has all default keys; no changes` and return Ok without writing.

Init invocations SHALL be idempotent: running `git paw init` a second time on a config that the first run produced SHALL leave the file byte-identical.

#### Scenario: First init writes a complete commented default config

- **GIVEN** a fresh repo with no `.git-paw/config.toml`
- **WHEN** `git paw init` is invoked
- **THEN** the file SHALL be created
- **AND** SHALL parse as valid TOML
- **AND** SHALL contain commented stanzas for every bundled-default top-level key/section

#### Scenario: Second init on the just-written file is a no-op

- **GIVEN** the same repo after the first init
- **WHEN** `git paw init` is invoked again
- **THEN** the file SHALL be byte-identical to the first-run output
- **AND** the exit SHALL be 0

#### Scenario: Init preserves a user-authored `[supervisor]` block

- **GIVEN** a `.git-paw/config.toml` containing only:
  ```toml
  [supervisor]
  enabled = true
  cli = "claude-oss"
  ```
- **WHEN** `git paw init` is invoked
- **THEN** the resulting file SHALL contain `enabled = true` and `cli = "claude-oss"` byte-identical to the input
- **AND** SHALL NOT contain a second `[supervisor]` section header (commented or uncommented)
- **AND** SHALL parse as valid TOML (no `duplicate key` errors)

#### Scenario: Init appends missing top-level sections

- **GIVEN** a `.git-paw/config.toml` containing only `branch_prefix = "feat/"`
- **WHEN** `git paw init` is invoked
- **THEN** the resulting file SHALL preserve `branch_prefix = "feat/"` byte-identical
- **AND** SHALL gain commented stanzas for every bundled-default section the user is missing (`[broker]`, `[dashboard]`, `[supervisor]`, etc.)
- **AND** SHALL parse as valid TOML

#### Scenario: Init never modifies existing user values

- **GIVEN** a `.git-paw/config.toml` with `[broker] port = 9200` (non-default port)
- **WHEN** `git paw init` is invoked
- **THEN** the resulting file SHALL still have `port = 9200`
- **AND** SHALL NOT introduce a second `port` key or a commented `# port = 9119` stanza inside `[broker]`

### Requirement: --unattended flag

The `start` subcommand SHALL accept an `--unattended` flag (boolean, default `false`). When passed, the parsed `StartArgs` SHALL have `unattended: bool` set to `true`. When omitted, `unattended` SHALL be `false`.

The flag SHALL appear in `git paw start --help` output with a description naming the use case: drive a coordinated wave to completion in-process (escalate every permission prompt for a human decision without blocking the rest of the wave, detect completion, exit with a summary). The help text SHALL NOT claim that the flag approves prompts, and its long help SHALL state that prompt-free unattended runs need the agent CLI's own allow rules or the `full-auto` approval level inside a sandbox.

`--unattended` engages coordinated mode: when `--unattended` is passed, the start-mode resolution chain SHALL resolve coordinated mode (equivalent to `--coordinated`) so the dispatch routes to the coordinated launch path. `--unattended` MAY be combined with `--coordinated`, `--from-all-specs`, `--specs`, `--cli`, and `--branches`.

`--unattended` SHALL NOT be combined with `--bare`; the system SHALL reject any invocation that combines `--unattended` with `--bare`, under any spelling, with a parse error naming both flags, because they express opposing intents.

#### Scenario: --unattended sets the flag

- **GIVEN** the user invokes `git paw start --unattended`
- **WHEN** the CLI is parsed
- **THEN** the parsed `StartArgs.unattended` SHALL be `true`

#### Scenario: --unattended absent leaves flag false

- **GIVEN** the user invokes `git paw start` without `--unattended`
- **WHEN** the CLI is parsed
- **THEN** `StartArgs.unattended` SHALL be `false`

#### Scenario: --unattended combines with other flags

- **GIVEN** `start --unattended --from-all-specs --cli claude`
- **WHEN** the CLI is parsed
- **THEN** `unattended` SHALL be `true`
- **AND** the spec-mode launch-all state SHALL be set
- **AND** `cli` SHALL be `Some("claude")`
- **AND** parsing SHALL succeed

#### Scenario: --unattended appears in help output

- **WHEN** `git paw start --help` is run
- **THEN** the output SHALL contain `--unattended`
- **AND** the output SHALL describe the flag as driving the wave to completion and escalating permission prompts
- **AND** the output SHALL NOT describe the flag as auto-approving prompts

#### Scenario: --unattended engages coordinated mode

- **GIVEN** `git paw start --unattended --branches feat/a,feat/b` is invoked
- **WHEN** the dispatch resolves the start-mode resolution chain
- **THEN** coordinated mode SHALL resolve active
- **AND** the dispatch SHALL route to the coordinated launch path

#### Scenario: --unattended with --bare is rejected

- **GIVEN** `start --unattended --bare`
- **WHEN** the CLI is parsed
- **THEN** parsing SHALL fail with an error mentioning both `--unattended` and `--bare`

#### Scenario: --unattended engages supervisor mode

The title keeps the pre-v0.21 name for coordinated mode.

- **GIVEN** `git paw start --unattended` is invoked with `default_mode = "bare"` (or a version-1 `[supervisor] enabled = false`) and no `--coordinated`
- **WHEN** the dispatch resolves the start-mode resolution chain
- **THEN** coordinated mode SHALL resolve active and the dispatch SHALL route to the coordinated launch path (`cmd_supervisor`)

#### Scenario: --unattended with --no-supervisor is rejected

- **GIVEN** `start --unattended --no-supervisor` (the deprecated alias of `--bare`)
- **WHEN** the CLI is parsed
- **THEN** parsing SHALL fail with an error naming `--unattended` and the conflicting flag

### Requirement: Force flag definition

The `git paw start` command SHALL accept an optional `--force` boolean flag that defaults to `false`. The flag SHALL appear in `git paw start --help` output with descriptive text explaining that it bypasses the uncommitted-spec validation warning. The flag SHALL parse according to Clap's boolean flag rules.

#### Scenario: Force flag is parsed by clap

- **GIVEN** the `git paw start` command
- **WHEN** the user invokes `git paw start --from-specs --force`
- **THEN** the parsed `Start` arguments expose `force = true`
- **AND** when invoked without `--force`, `force = false`

#### Scenario: Force flag appears in help text

- **WHEN** the user runs `git paw start --help`
- **THEN** the output contains a description for `--force` mentioning uncommitted-spec validation

### Requirement: Validation bypass with force flag

When `--force` is provided, the command SHALL proceed with execution even if uncommitted spec changes are detected. When `--force` is NOT provided and uncommitted specs exist, the command SHALL display a warning that lists the IDs of specs with uncommitted changes and SHALL continue execution. Uncommitted-spec detection SHALL iterate through pending specs from `scan_specs()`, check each spec's directory using `git status --porcelain`, and collect IDs of specs with non-empty git status output.

#### Scenario: No uncommitted specs

- **GIVEN** all pending specs are committed in git
- **WHEN** the user runs `git paw start --from-specs`
- **THEN** the command proceeds normally without any uncommitted-spec warning

#### Scenario: Uncommitted specs without force

- **GIVEN** at least one pending spec has uncommitted changes per `git status --porcelain`
- **WHEN** the user runs `git paw start --from-specs`
- **THEN** stderr contains a warning listing the IDs of specs with uncommitted changes
- **AND** the command continues execution

#### Scenario: Uncommitted specs with force

- **GIVEN** at least one pending spec has uncommitted changes
- **WHEN** the user runs `git paw start --from-specs --force`
- **THEN** the uncommitted-spec warning is suppressed
- **AND** the command logs force usage to stderr for audit purposes
- **AND** the command continues execution

#### Scenario: Force combined with dry run

- **GIVEN** at least one pending spec has uncommitted changes
- **WHEN** the user runs `git paw start --from-specs --force --dry-run`
- **THEN** dry-run output is shown without the uncommitted-spec warning

### Requirement: Force flag error handling

When checking spec git status, the command SHALL propagate `git status` failures as `PawError::GitError`. Invalid spec paths SHALL be skipped without aborting the overall validation.

#### Scenario: Git status failure is reported as PawError

- **GIVEN** a spec directory where `git status --porcelain` exits non-zero
- **WHEN** uncommitted-spec validation runs
- **THEN** the command returns a `PawError::GitError`

### Requirement: --specs list honoured under --supervisor

The dispatcher SHALL pass the `--specs` flag's resolved value
(not just its presence) to the supervisor launch path. When the
user invokes `git paw start --supervisor --specs <names>`, the
system SHALL launch worktrees ONLY for the named subset of
discovered specs, matching the non-supervisor `--specs`
behaviour exactly.

#### Scenario: --supervisor --specs subset filters correctly

- **GIVEN** an `openspec/changes/` directory containing N
  discovered specs (N > 2)
- **WHEN** the user runs
  `git paw start --supervisor --specs a,b` where `a` and `b`
  are exactly two of the N specs
- **THEN** the launch SHALL create exactly two worktrees
  (for `a` and `b`) and SHALL NOT create worktrees for any
  other spec in the directory

#### Scenario: --supervisor --from-all-specs still launches all

- **GIVEN** the same N discovered specs
- **WHEN** the user runs
  `git paw start --supervisor --from-all-specs`
- **THEN** the launch SHALL create worktrees for all N
  discovered specs (current behaviour preserved)

#### Scenario: --supervisor with no spec flag uses branch picker

- **WHEN** the user runs `git paw start --supervisor` with
  neither `--specs` nor `--from-all-specs`
- **THEN** the launch SHALL behave identically to
  `git paw start` (branch picker) but with supervisor mode
  enabled — no automatic discovery of every spec

#### Scenario: --supervisor --specs (picker, no values) opens interactive picker

- **GIVEN** an interactive TTY
- **WHEN** the user runs `git paw start --supervisor --specs`
  with no values
- **THEN** the system SHALL open the multi-select picker;
  selected specs alone SHALL determine the launched worktrees

#### Scenario: --supervisor + --specs without --from-all-specs

- **GIVEN** N discovered specs in `openspec/changes/`
- **WHEN** the user runs
  `git paw start --supervisor --specs cold-start-ci-parity`
  (a single named spec)
- **THEN** exactly one worktree SHALL be created (for
  `cold-start-ci-parity`); no worktree SHALL exist for any
  other spec

### Requirement: Regression matrix for selection-flag combinations

The test suite SHALL include a matrix of integration tests
covering every combination of selection flag and supervisor
flag. The matrix SHALL include at minimum the 15 combinations
of `{none, --from-all-specs, --specs <names>, --specs (picker),
--branches}` × `{no supervisor, --supervisor, --no-supervisor}`.

#### Scenario: Matrix passes for every combination

- **WHEN** the integration matrix runs
- **THEN** every cell SHALL pass — each combination produces
  the documented worktree set, and no combination produces
  worktrees for specs outside the filter

#### Scenario: Matrix catches a regression in any cell

- **GIVEN** a hypothetical regression in any cell (e.g.
  someone re-introduces the v0.6.0 bug where
  `--supervisor --specs <list>` launches all discovered specs)
- **WHEN** the matrix runs
- **THEN** the failing cell's test SHALL fail with a message
  identifying the offending flag combination

### Requirement: Stack-agnostic and backend-agnostic

The filter behaviour SHALL be identical across all configured
spec backends (OpenSpec, Markdown, Spec Kit). The bug fix
SHALL NOT introduce new backend-specific code paths.

#### Scenario: Same filter behaviour on Markdown backend

- **GIVEN** a Markdown-backend repo with N specs
- **WHEN** the user runs
  `git paw start --supervisor --specs a`
- **THEN** the launch SHALL create exactly one worktree for
  spec `a`, matching the OpenSpec-backend behaviour

#### Scenario: Same filter behaviour on Spec Kit backend

- **GIVEN** a Spec Kit `.specify/specs/` repo with N features
- **WHEN** the user runs
  `git paw start --supervisor --specs 003-feature-name`
- **THEN** the launch SHALL create exactly one worktree for
  that feature

### Requirement: Spec-driven launch chapter uses the canonical flag name

`docs/src/user-guide/spec-driven-launch.md` SHALL use
`--from-all-specs` as the canonical flag name in every example.
The hidden v0.4 alias `--from-specs` SHALL NOT appear in
example command lines in the chapter (per the
`cross-format-spec-selection` archive's documentation policy,
the alias is intentionally undocumented to nudge
migration).

#### Scenario: Spec-driven launch chapter uses --from-all-specs

- **WHEN** `docs/src/user-guide/spec-driven-launch.md` is inspected
- **THEN** every example command launching all discovered specs
  uses `--from-all-specs`
- **AND** no example command line uses `--from-specs`

### Requirement: CLI reference lists every top-level subcommand

`docs/src/cli-reference.md`'s top-level commands list SHALL
include every public subcommand. Currently the list SHALL
include (at minimum) `start`, `stop`, `purge`, `status`,
`list-clis`, `add-cli`, `remove-cli`, `init`, and `replay`. The
v0.4 omission of `init` and `replay` SHALL be repaired.

#### Scenario: CLI reference lists init

- **WHEN** the top-level commands section of `docs/src/cli-reference.md` is inspected
- **THEN** it contains the substring `init`

#### Scenario: CLI reference lists replay

- **WHEN** the top-level commands section of `docs/src/cli-reference.md` is inspected
- **THEN** it contains the substring `replay`

### Requirement: CLI reference start-flag table lists every flag

`docs/src/cli-reference.md`'s start-flag table SHALL include
every flag defined in `src/cli.rs::StartArgs`. Currently the
table SHALL include (at minimum) `--cli`, `--branches`,
`--dry-run`, `--preset`, `--from-all-specs`, `--specs`,
`--specs-format`, `--supervisor`, `--no-supervisor`, and
`--force`.

#### Scenario: CLI reference includes --specs-format

- **WHEN** the start-flag table in `docs/src/cli-reference.md` is inspected
- **THEN** it contains the substring `--specs-format`

#### Scenario: CLI reference includes --no-supervisor

- **WHEN** the start-flag table in `docs/src/cli-reference.md` is inspected
- **THEN** it contains the substring `--no-supervisor`

#### Scenario: CLI reference includes --from-all-specs and --specs

- **WHEN** the start-flag table in `docs/src/cli-reference.md` is inspected
- **THEN** it contains the substring `--from-all-specs`
- **AND** it contains the substring `--specs` (as a distinct flag, not as a prefix of `--specs-format`)

#### Scenario: CLI reference includes --force

- **WHEN** the start-flag table in `docs/src/cli-reference.md` is inspected
- **THEN** it contains the substring `--force`

### Requirement: Attach subcommand

The `attach` subcommand SHALL reattach the current terminal to the running tmux session for the current repository, resolving the session by the repository path (as `status` does) and invoking the tmux attach path. When no session exists for the repository, or the session is not alive, it SHALL exit with an actionable error naming that no session is running and how to start one. This provides a first-class `git paw attach` in place of the raw `tmux attach -t paw-<project>`.

#### Scenario: Attach reattaches to the repository's running session

- **GIVEN** a running session for the current repository
- **WHEN** the user runs `git paw attach`
- **THEN** the system SHALL attach the terminal to that session

#### Scenario: Attach with no running session errors actionably

- **GIVEN** no running session exists for the current repository
- **WHEN** the user runs `git paw attach`
- **THEN** the system SHALL exit with an error stating no session is running and how to start one

### Requirement: Completions subcommand

The `completions` subcommand SHALL print a shell-completion script for a requested shell (bash, zsh, fish) to stdout, generated from the clap command definition, so a user can install completions through their shell's standard mechanism. A missing or unsupported shell argument SHALL produce an actionable error.

#### Scenario: Completions prints a script for a supported shell

- **WHEN** the user runs `git paw completions bash`
- **THEN** the system SHALL print a bash completion script to stdout and exit successfully

#### Scenario: Completions rejects an unsupported shell

- **WHEN** the user runs `git paw completions <unsupported>`
- **THEN** the system SHALL exit with an actionable error naming the supported shells

### Requirement: No `resume` subcommand; reattach is `attach`, revival is `start`

The CLI SHALL NOT provide a `resume` subcommand. Reattaching the current terminal to a running session SHALL be `git paw attach`; reviving a paused or stopped session SHALL remain `git paw start`. The documentation (CLI reference, README, user guide) SHALL NOT reference a `git paw resume` command.

#### Scenario: `git paw resume` is not a valid subcommand

- **WHEN** the user runs `git paw resume`
- **THEN** the system SHALL reject it as an unknown subcommand

#### Scenario: Docs do not reference a resume command

- **WHEN** the CLI reference and user guide are inspected
- **THEN** they SHALL NOT reference a `git paw resume` command; reattach is documented as `git paw attach` and session revival as `git paw start`

### Requirement: Purge --all-repos flag for a machine-wide stale sweep

`git paw purge` SHALL accept an `--all-repos` flag that broadens the `--stale` sweep from the current repository (the default) to every repository with a receipt on the machine. `--all-repos` SHALL be meaningful only in combination with `--stale`; used without `--stale` it SHALL be rejected with an actionable error (or treated as inert) per the CLI's flag rules. The machine-wide sweep SHALL still only ever purge stale receipts and SHALL never purge a live session.

#### Scenario: --all-repos requires --stale

- **WHEN** the user runs `git paw purge --all-repos` without `--stale`
- **THEN** the CLI SHALL reject the combination with an actionable error (or treat `--all-repos` as inert), per the flag rules

#### Scenario: --stale --all-repos broadens the sweep

- **GIVEN** stale receipts in multiple repositories
- **WHEN** the user runs `git paw purge --stale --all-repos`
- **THEN** the sweep SHALL cover every repository's stale receipts
- **AND** live sessions SHALL remain intact

### Requirement: `--profile` flag on start and add

`git paw start` and `git paw add` SHALL accept `--profile <NAME>` selecting a worker profile for every branch they launch, with a `help` string and an example in each subcommand's `long_about`. `--profile` SHALL conflict with `--cli` on both subcommands and with `--preset` on `start`; a conflicting combination SHALL be rejected at parse time naming both flags. `git paw add --from-spec <spec> --profile <NAME>` SHALL launch the spec's branch with the named profile.

#### Scenario: start parses --profile

- **WHEN** `git paw start --profile routine --branches feat/a` is parsed
- **THEN** the start command SHALL carry profile `routine` and branch `feat/a`

#### Scenario: add parses --profile

- **WHEN** `git paw add feat/a --profile routine` is parsed
- **THEN** the add command SHALL carry profile `routine`

#### Scenario: --profile conflicts with --cli and --preset

- **WHEN** `git paw start --profile routine --cli claude`, `git paw start --profile routine --preset dev` and `git paw add feat/a --profile routine --cli claude` are parsed
- **THEN** each SHALL be rejected naming both conflicting flags

### Requirement: Delegate subcommand

The system SHALL provide `git paw delegate [NAME] [--task <TEXT>] [--list]` with `about`, a `long_about` carrying examples, and a `help` string on every argument. `NAME` SHALL be required unless `--list` is given; `--list` SHALL conflict with `NAME` and `--task`. The subcommand SHALL be listed in the root help and in the CLI reference.

#### Scenario: delegate parses a name and a task

- **WHEN** `git paw delegate explorer --task "map the config loader"` is parsed
- **THEN** the delegate command SHALL carry name `explorer` and that task

#### Scenario: delegate --list needs no name

- **WHEN** `git paw delegate --list` is parsed
- **THEN** parsing SHALL succeed with the list mode selected

#### Scenario: delegate without a name or --list is rejected

- **WHEN** `git paw delegate` is parsed
- **THEN** parsing SHALL fail stating that a name or `--list` is required

#### Scenario: delegate appears in help

- **WHEN** `git paw --help` runs
- **THEN** its output SHALL list the `delegate` subcommand

### Requirement: Add subcommand accepts --dry-run

The `add` subcommand SHALL accept an optional `--dry-run` flag, combinable with a branch or `--from-spec`, `--cli` or `--profile`, `--no-rebase` and `--json`. Its help SHALL say it previews the added pane's plan without changing anything and that the `runs:` line is the pane command.

#### Scenario: Add parses --dry-run

- **GIVEN** `add feat/x --dry-run` is passed
- **WHEN** the CLI is parsed
- **THEN** the command SHALL be `Command::Add` with `branch` `feat/x` and `dry_run` true

#### Scenario: Add defaults to no dry run

- **GIVEN** `add feat/x` is passed
- **WHEN** the CLI is parsed
- **THEN** the command SHALL be `Command::Add` with `dry_run` false

#### Scenario: --dry-run combines with --from-spec

- **GIVEN** `add --from-spec add-export --dry-run` is passed
- **WHEN** the CLI is parsed
- **THEN** the command SHALL be `Command::Add` with `from_spec` `add-export` and `dry_run` true

### Requirement: --bare flag

The `start` subcommand SHALL accept a `--bare` flag (boolean, default `false`). When passed, the parsed `StartArgs` SHALL have `bare: bool` set to `true`, and the session SHALL run in bare mode whatever `default_mode` says. The flag SHALL appear in `git paw start --help` output with a description that names the use case (running one session without coordination, overriding `default_mode = "coordinated"`).

#### Scenario: --bare sets the flag

- **GIVEN** the user invokes `git paw start --bare`
- **WHEN** the CLI is parsed
- **THEN** the parsed `StartArgs.bare` SHALL be `true`
- **AND** `StartArgs.coordinated` SHALL be `false`

#### Scenario: --bare absent leaves flag false

- **GIVEN** the user invokes `git paw start` with neither `--coordinated` nor `--bare`
- **WHEN** the CLI is parsed
- **THEN** `StartArgs.bare` SHALL be `false`
- **AND** `StartArgs.coordinated` SHALL be `false`

#### Scenario: --bare appears in help output

- **WHEN** `git paw start --help` is run
- **THEN** the output contains `--bare` and `--coordinated`
- **AND** the output describes `--bare` as running the session without coordination and overriding `default_mode = "coordinated"`
- **AND** the output SHALL NOT contain the substring `supervisor`

### Requirement: --supervisor and --no-supervisor are deprecated aliases

Until v1.0.0 the `start` subcommand SHALL accept `--supervisor` as a hidden alias of `--coordinated` and `--no-supervisor` as a hidden alias of `--bare`. Each alias SHALL parse to exactly the `StartArgs` its canonical flag produces and SHALL be subject to the same conflict rules. Each use SHALL print one deprecation warning through the shared deprecation helper naming the alias, its deprecating release, its removal in v1.0.0 and its canonical flag; the warning SHALL NOT change stdout or the exit code. Neither alias SHALL appear in `git paw start --help` or in any generated shell completion script. Requirements that name `--supervisor`, `--no-supervisor`, "supervisor mode" or "supervised session" SHALL be read as naming `--coordinated`, `--bare` and coordinated mode.

#### Scenario: Aliases parse like their canonical flags

- **GIVEN** the pairs `start --supervisor` / `start --coordinated` and `start --no-supervisor` / `start --bare`
- **WHEN** each is parsed
- **THEN** the two members of each pair SHALL produce equal `StartArgs`

#### Scenario: An alias warns and still works

- **GIVEN** a repository with two agent branches
- **WHEN** `git paw start --no-supervisor --dry-run --branches feat/a,feat/b` runs
- **THEN** stderr SHALL contain one warning naming `--no-supervisor`, v1.0.0 and `--bare`
- **AND** stdout and the exit status SHALL equal those of the same command with `--bare`

#### Scenario: Aliases keep the conflict rules

- **WHEN** `start --supervisor --no-supervisor` and `start --unattended --no-supervisor` are parsed
- **THEN** both SHALL fail to parse

#### Scenario: Aliases are not advertised

- **WHEN** `git paw start --help` is run and `git paw completions bash`, `zsh` and `fish` are generated
- **THEN** none of the outputs SHALL contain `--supervisor` or `--no-supervisor`

### Requirement: --dashboard flag

The `start` subcommand SHALL accept a `--dashboard` flag (boolean, default `false`). When passed, the parsed `StartArgs.dashboard: bool` SHALL be `true` and the launch SHALL have a dashboard pane regardless of `[dashboard] enabled`, per `broker-runtime`'s "Start flow conditionally creates dashboard pane". The flag SHALL combine with `--coordinated`, `--bare`, `--unattended` and every spec or branch selection flag.

#### Scenario: --dashboard sets the flag

- **GIVEN** the user invokes `git paw start --coordinated --dashboard`
- **WHEN** the CLI is parsed
- **THEN** the parsed `StartArgs.dashboard` SHALL be `true`
- **AND** `StartArgs.coordinated` SHALL be `true`

#### Scenario: --dashboard absent leaves flag false

- **GIVEN** the user invokes `git paw start` without `--dashboard`
- **WHEN** the CLI is parsed
- **THEN** `StartArgs.dashboard` SHALL be `false`

#### Scenario: --dashboard combines with mode and selection flags

- **GIVEN** the user invokes `git paw start --bare --dashboard --branches feat/a`, or `git paw start --unattended --dashboard --from-all-specs`
- **WHEN** the CLI is parsed
- **THEN** parsing SHALL succeed with `StartArgs.dashboard` set to `true` and the other flags kept

### Requirement: --dashboard is described in start help

The `--dashboard` flag SHALL appear in `git paw start --help` output with a description that names the usage-and-events view and states that the dashboard needs the broker.

#### Scenario: --dashboard appears in help output

- **WHEN** `git paw start --help` is run
- **THEN** the output contains `--dashboard`
- **AND** the output describes it as opening the usage-and-events dashboard and states that it needs the broker

### Requirement: Replay --cast flag

The `replay` subcommand SHALL accept a `--cast` flag that requires the `<agent>` argument and
conflicts with `--raw`, `--json` and `--list`. The `replay --help` text SHALL describe `--cast` as
animated playback through `asciinema`, with an example.

#### Scenario: Replay with --cast
- **WHEN** `replay feat/add-auth --cast` is passed
- **THEN** `cast` SHALL be `true` and `agent` SHALL be `Some("feat/add-auth")`

#### Scenario: --cast without an agent is rejected
- **WHEN** `replay --cast` is passed
- **THEN** parsing SHALL fail with an error indicating that an agent is required

#### Scenario: --cast with --raw is rejected
- **WHEN** `replay feat/add-auth --cast --raw` is passed
- **THEN** parsing SHALL fail with a conflict error

#### Scenario: Help describes --cast
- **WHEN** `replay --help` is passed
- **THEN** stdout SHALL describe `--cast` and mention `asciinema`

### Requirement: Forget subcommand

The CLI SHALL accept a `forget` subcommand that takes no arguments and no flags and never prompts. Its help SHALL say that it drops only a down session's record that lists no agents, that it never deletes a worktree or branch, and SHALL name `git paw remove <branch>` and `git paw stop` as the steps before it. The top-level command list in `docs/src/cli-reference.md` SHALL include `forget`.

#### Scenario: Forget parses without arguments

- **GIVEN** `forget` is passed
- **WHEN** the CLI is parsed
- **THEN** the command SHALL be `Command::Forget`

#### Scenario: Forget rejects --force

- **GIVEN** `forget --force` is passed
- **WHEN** the CLI is parsed
- **THEN** parsing SHALL fail with an unexpected-argument error naming `--force`

#### Scenario: Forget help says what it keeps

- **WHEN** `git paw forget --help` is run
- **THEN** the output SHALL say that no worktree or branch is deleted
- **AND** the output SHALL name `git paw stop` and `git paw remove`

#### Scenario: CLI reference lists forget

- **WHEN** the top-level commands section of `docs/src/cli-reference.md` is inspected
- **THEN** it SHALL contain `forget`
