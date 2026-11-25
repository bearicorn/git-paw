## Purpose

Define the central error type `PawError` used across all git-paw modules. Every variant carries an actionable, user-facing message and maps to a process exit code.

## Requirements

### Requirement: Actionable error messages for each variant

Each `PawError` variant SHALL produce a user-facing message that explains the problem and suggests a remedy where appropriate.

#### Scenario: NotAGitRepo is actionable
- **GIVEN** `PawError::NotAGitRepo`
- **WHEN** formatted with `Display`
- **THEN** the message SHALL mention "git repository" and name the tool

Test: `error::tests::test_not_a_git_repo_is_actionable`

#### Scenario: TmuxNotInstalled includes install instructions
- **GIVEN** `PawError::TmuxNotInstalled`
- **WHEN** formatted with `Display`
- **THEN** the message SHALL include both `brew install` and `apt install` hints

Test: `error::tests::test_tmux_not_installed_includes_install_instructions`

#### Scenario: NoCLIsFound suggests add-cli
- **GIVEN** `PawError::NoCLIsFound`
- **WHEN** formatted with `Display`
- **THEN** the message SHALL suggest the `add-cli` command

Test: `error::tests::test_no_clis_found_suggests_add_cli`

#### Scenario: WorktreeError includes detail
- **GIVEN** `PawError::WorktreeError("failed to create")`
- **WHEN** formatted with `Display`
- **THEN** the message SHALL include the inner detail string

Test: `error::tests::test_worktree_error_includes_detail`

#### Scenario: SessionError includes detail
- **GIVEN** `PawError::SessionError("file corrupt")`
- **WHEN** formatted with `Display`
- **THEN** the message SHALL include the inner detail string

Test: `error::tests::test_session_error_includes_detail`

#### Scenario: ConfigError includes detail
- **GIVEN** `PawError::ConfigError("invalid toml")`
- **WHEN** formatted with `Display`
- **THEN** the message SHALL include the inner detail string

Test: `error::tests::test_config_error_includes_detail`

#### Scenario: BranchError includes detail
- **GIVEN** `PawError::BranchError("not found")`
- **WHEN** formatted with `Display`
- **THEN** the message SHALL include the inner detail string

Test: `error::tests::test_branch_error_includes_detail`

#### Scenario: UserCancelled has a message
- **GIVEN** `PawError::UserCancelled`
- **WHEN** formatted with `Display`
- **THEN** the message SHALL not be empty

Test: `error::tests::test_user_cancelled_is_not_empty`

#### Scenario: TmuxError includes detail
- **GIVEN** `PawError::TmuxError("session failed")`
- **WHEN** formatted with `Display`
- **THEN** the message SHALL include the inner detail string

Test: `error::tests::test_tmux_error_includes_detail`

#### Scenario: CliNotFound includes CLI name
- **GIVEN** `PawError::CliNotFound("my-agent")`
- **WHEN** formatted with `Display`
- **THEN** the message SHALL include the missing CLI name

Test: `error::tests::test_cli_not_found_includes_cli_name`

### Requirement: Exit codes distinguish cancellation from errors

`UserCancelled` and `NotAttempted` SHALL exit with code 2; `IntegrationRefused` — an integration that `git paw finish` declined under its merge policy (not fast-forwardable, or a conflicting merge) after changing nothing — SHALL exit with code 3; all other errors SHALL exit with code 1. `NotAttempted` reports that a command wrote nothing because a condition for proceeding was not met — a declined confirmation, a confirmation that could not be shown because standard input is not a terminal, or a requested item that is not supported or not enabled for its target. Its message SHALL state that condition and, where one exists, name the flag or command that proceeds, and SHALL NOT read only `Cancelled.`.

#### Scenario: UserCancelled exit code
- **GIVEN** `PawError::UserCancelled`
- **WHEN** `exit_code()` is called
- **THEN** it SHALL return `2`

Test: `error::tests::test_user_cancelled_exit_code`

#### Scenario: NotAttempted exit code and message
- **GIVEN** `PawError::NotAttempted` built for a confirmation that could not be shown, naming `--yes`
- **WHEN** `exit_code()` is called and the error is formatted with `Display`
- **THEN** `exit_code()` SHALL return `2`
- **AND** the message SHALL name `--yes`
- **AND** the message SHALL NOT be `Cancelled.`

Test: `error::tests::test_not_attempted_exit_code_and_message`

#### Scenario: IntegrationRefused exit code
- **GIVEN** `PawError::IntegrationRefused` with any message
- **WHEN** `exit_code()` is called
- **THEN** it SHALL return `3`

#### Scenario: General errors exit code
- **GIVEN** any error variant other than `UserCancelled`, `NotAttempted` and `IntegrationRefused`
- **WHEN** `exit_code()` is called
- **THEN** it SHALL return `1`

Test: `error::tests::test_general_errors_exit_code`

### Requirement: Exit method prints to stderr and exits with correct code

`PawError::exit()` SHALL print the error message to stderr and terminate with the appropriate exit code.

#### Scenario: NotAGitRepo exits with code 1
- **GIVEN** the binary is run outside a git repository
- **WHEN** the error propagates to `exit()`
- **THEN** the process SHALL exit with code 1 and stderr SHALL contain the error message

Test: `e2e_tests::error_exit_code_is_1_for_not_a_git_repo`

#### Scenario: ConfigError exits with code 1
- **GIVEN** a nonexistent preset is requested
- **WHEN** the error propagates to `exit()`
- **THEN** the process SHALL exit with code 1 and stderr SHALL mention "not found"

Test: `e2e_tests::error_exit_code_is_1_for_preset_not_found`

### Requirement: Debug representation is derivable

All `PawError` variants SHALL support `Debug` formatting.

#### Scenario: Debug format includes variant name
- **GIVEN** `PawError::NotAGitRepo`
- **WHEN** formatted with `Debug`
- **THEN** the output SHALL contain `"NotAGitRepo"`

Test: `error::tests::test_debug_derived`

### Requirement: SkillError variants with actionable messages

The system SHALL define a `SkillError` type with variants for skill loading failures. Each variant SHALL produce a user-facing message that explains the problem and suggests a remedy. `SkillError` SHALL be wrappable inside `PawError` as a variant.

The following variants SHALL exist:

- `UnknownSkill { name: String }` — no embedded or user override found for the requested skill name
- `UserOverrideRead { path: PathBuf, source: std::io::Error }` — a user override file exists but cannot be read

#### Scenario: UnknownSkill is actionable
- **GIVEN** `SkillError::UnknownSkill { name: "nonexistent" }`
- **WHEN** formatted with `Display`
- **THEN** the message SHALL mention the skill name `"nonexistent"` and indicate no embedded default exists

#### Scenario: UserOverrideRead is actionable
- **GIVEN** `SkillError::UserOverrideRead { path: "/home/user/.config/git-paw/agent-skills/coordination/SKILL.md", .. }`
- **WHEN** formatted with `Display`
- **THEN** the message SHALL include the file path and suggest checking permissions

#### Scenario: SkillError exit code
- **GIVEN** any `SkillError` variant wrapped in `PawError`
- **WHEN** `exit_code()` is called
- **THEN** it SHALL return `1`

### Requirement: BrokerError variants with actionable messages

The system SHALL define a `BrokerError` type with variants for broker-specific failures. Each variant SHALL produce a user-facing message that explains the problem and suggests a remedy. `BrokerError` SHALL be wrappable inside `PawError` as a variant.

The following variants SHALL exist:

- `PortInUse { port: u16, source: std::io::Error }` — the configured port is already occupied by a process that is not a git-paw broker; `source` carries the underlying bind/probe `io::Error` so callers can chain or log the original cause
- `PortHeldByOtherRepo { port: u16, repo_root: Option<String> }` — the configured port is held by a git-paw broker serving a different repository, or one that reports no repository at all (an older git-paw). Distinct from `PortInUse`, because the two have different causes and different fixes and must be distinguishable to users and to tests
- `ProbeTimeout { port: u16 }` — the stale-broker probe timed out
- `BindFailed(std::io::Error)` — socket bind failed for a reason other than port-in-use
- `RuntimeFailed(std::io::Error)` — tokio runtime construction failed

`PortInUse.source` SHALL be marked `#[source]` (or equivalent thiserror attribute) so it participates in `std::error::Error::source()` chains. The `Display` output SHALL NOT include the source by default — it is reserved for explicit chaining via `{:?}` or programmatic `.source()` access — to avoid duplicated diagnostics in user-facing CLI output.

`PortHeldByOtherRepo.repo_root` is reported by whatever process answered the probe and is therefore untrusted; it SHALL be stripped of control characters and capped in length before it appears in the `Display` output.

#### Scenario: PortInUse is actionable

- **GIVEN** `BrokerError::PortInUse { port: 9119, source: io::Error::from(io::ErrorKind::AddrInUse) }`
- **WHEN** formatted with `Display`
- **THEN** the message SHALL mention port `9119` and suggest changing `[broker] port` in config
- **AND** the message SHALL NOT contain the underlying `io::Error` Display text

#### Scenario: PortInUse exposes underlying cause

- **GIVEN** a `PortInUse` value with an `AddrInUse` source
- **WHEN** `std::error::Error::source()` is called on it
- **THEN** the result SHALL be `Some(&dyn Error)` referencing the wrapped `io::Error`

#### Scenario: PortHeldByOtherRepo is actionable

- **GIVEN** `BrokerError::PortHeldByOtherRepo { port: 9119, repo_root: Some("/home/you/other-repo".to_string()) }`
- **WHEN** formatted with `Display`
- **THEN** the message SHALL mention port `9119`
- **AND** the message SHALL name the holding repository `/home/you/other-repo`
- **AND** the message SHALL tell the user to set a distinct `[broker] port`

#### Scenario: PortHeldByOtherRepo names an unknown holder without guessing

- **GIVEN** `BrokerError::PortHeldByOtherRepo { port: 9119, repo_root: None }`
- **WHEN** formatted with `Display`
- **THEN** the message SHALL mention port `9119` and the `[broker] port` fix
- **AND** the message SHALL say an older git-paw broker may be holding the port
- **AND** the message SHALL NOT claim the broker belongs to the caller

#### Scenario: PortHeldByOtherRepo renders untrusted text safely

- **GIVEN** a `PortHeldByOtherRepo` whose `repo_root` was reported with ANSI escape sequences and other control characters
- **WHEN** formatted with `Display`
- **THEN** the rendered message SHALL contain no control characters

#### Scenario: ProbeTimeout is actionable

- **GIVEN** `BrokerError::ProbeTimeout { port: 9119 }`
- **WHEN** formatted with `Display`
- **THEN** the message SHALL mention the port and suggest checking for stuck processes

#### Scenario: BrokerError exit code

- **GIVEN** any `BrokerError` variant wrapped in `PawError`
- **WHEN** `exit_code()` is called
- **THEN** it SHALL return `1`

### Requirement: A wrapping error's Display does not embed a redundant error prefix

A `PawError` variant that wraps a message SHALL NOT embed the word `error` in its
own `Display`, because the top-level exit path prepends `error: ` when printing.
Doubling it produces user-facing output like `error: Worktree error: …`. Each
string-wrapping variant SHALL render as `<Category>: <message>` (e.g. `Worktree: …`,
`Session: …`), so the printed line carries exactly one `error:` prefix.

#### Scenario: A wrapping variant prints a single error prefix

- **GIVEN** a `PawError` variant that wraps a message (e.g. a worktree failure)
- **WHEN** its `Display` is rendered and the exit path prepends `error: `
- **THEN** the resulting line SHALL contain exactly one `error:` prefix
- **AND** the variant's own `Display` SHALL NOT contain the word `error`

#### Scenario: Standalone messages are unchanged

- **GIVEN** a variant whose message stands alone (e.g. the not-a-git-repository or cancelled messages)
- **WHEN** its `Display` is rendered
- **THEN** it SHALL be unchanged by this requirement

### Requirement: A budget abandon is reported as a budget error

When an unattended run stops because a budget cap was reached under `budget_on_exhausted = "abandon"`, the command SHALL fail with a dedicated budget-exhausted error variant whose message begins `Budget:`, states that a budget cap ended the run and that the agents are still running, and SHALL exit with the general error code (1). It SHALL NOT be reported as a session error.

#### Scenario: An abandoned run prints a budget error

- **GIVEN** an unattended run with `budget_on_exhausted = "abandon"` whose usage reaches `budget_max_tokens`
- **WHEN** the drive loop stops on the cap
- **THEN** stderr SHALL contain `error: Budget:` and SHALL NOT contain `Session:`
- **AND** the exit code SHALL be 1

#### Scenario: The variant maps to the general error code

- **WHEN** the exit code of the budget-exhausted error is read
- **THEN** it SHALL be 1

### Requirement: Configuration value constructors return a typed error

A configuration value type that validates its input on construction, such as the budget cost cap, SHALL return a dedicated error type that carries the rejected value, not a bare string. Its rendered message SHALL name the field and the rejected value, and the configuration error a user sees for that value SHALL be unchanged.

#### Scenario: A non-positive cost cap is a typed error

- **WHEN** the budget cost cap is constructed from `0`
- **THEN** it SHALL return the cost-cap error type holding `0`
- **AND** its message SHALL name `budget_max_cost` and `0`

#### Scenario: The config error text is unchanged

- **GIVEN** a config file with `budget_max_cost = -1`
- **WHEN** the config is loaded
- **THEN** the load SHALL fail with a configuration error naming the file, `budget_max_cost` and `-1`
