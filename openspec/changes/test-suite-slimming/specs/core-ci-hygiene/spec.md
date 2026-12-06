## MODIFIED Requirements

### Requirement: CI matrix expansion

The project CI workflow SHALL run the test suite once on Linux and once on macOS. The Linux run
SHALL be the coverage job; it SHALL set `TERM=dumb` and SHALL ensure `TMUX` is unset for the
test invocation. The macOS job SHALL run on a runner shape equivalent to the cargo-dist macOS
release-build runner.

#### Scenario: Headless Linux job runs the test suite with TERM=dumb

- **WHEN** the project CI runs against a pushed branch
- **THEN** the workflow SHALL include a job that runs the test
  suite with `TERM=dumb` and `TMUX` unset

#### Scenario: macOS job runs cargo test

- **WHEN** the project CI runs against a pushed branch
- **THEN** the workflow SHALL include a macOS job that runs
  `cargo nextest run --workspace --all-targets` and the doctests with
  `cargo test --workspace --doc`

#### Scenario: Linux runs the suite once

- **GIVEN** the project CI workflow
- **WHEN** its jobs are listed
- **THEN** exactly one Linux job SHALL run the test suite, and it SHALL be the coverage job
