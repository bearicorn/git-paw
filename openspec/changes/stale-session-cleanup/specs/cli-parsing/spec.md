## ADDED Requirements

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
