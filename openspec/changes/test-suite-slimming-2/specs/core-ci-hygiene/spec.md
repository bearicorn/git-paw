## ADDED Requirements

### Requirement: Every CI job that runs the test suite uses cargo nextest

Every step in `.github/workflows/ci.yml` that runs the test suite, including a coverage step inside the docs job, SHALL run it with `cargo nextest run` or `cargo llvm-cov nextest`, never with plain `cargo test` or plain `cargo llvm-cov`. Doctests are the one exception and SHALL run with `cargo test --doc`. The suite is written for one process per test, and plain `cargo test` runs a binary's tests as threads of one process.

#### Scenario: The docs job's coverage step runs under nextest

- **GIVEN** the CI workflow
- **WHEN** a test reads every `run:` step that invokes `cargo test` or `cargo llvm-cov`
- **THEN** each one SHALL use `nextest` or `--doc`

Test: `tests/ci_workflow_conventions.rs`

### Requirement: Test terminals start bash

The test runner SHALL set `SHELL` to the bash that runs it, so every tmux pane a test starts runs bash. It SHALL NOT use `/bin/sh`: on Linux that is dash, which stays the pane's running program instead of handing over to the pane's command, so a test waiting for the pane to show that command never sees it.

#### Scenario: A pane started with a command shows that command

- **GIVEN** a test that starts a tmux session whose pane runs `sleep 3600`
- **WHEN** the test reads the pane's current command
- **THEN** it SHALL be `sleep`, on Linux and on macOS

Test: `tests/cmd_golden_output.rs` (every fixture that waits for `sleep` through `helpers::wait_for_pane_command`), run by both CI test jobs
