## ADDED Requirements

### Requirement: Every test process starts isolated from the user's tmux server

The repository SHALL configure a Cargo target runner for Unix that starts every test and bench harness binary with `TMUX`, `TMUX_PANE` and `GIT_PAW_BROKER_URL` removed and `TMUX_TMPDIR` set to a new private directory. After the binary exits, or is interrupted, the runner SHALL kill the tmux server in that directory, remove it, and exit with the binary's status. Binaries run by `cargo run` SHALL be passed through unchanged.

#### Scenario: A test process does not inherit the pane's tmux

- **GIVEN** a shell inside a tmux pane, with `TMUX`, `TMUX_PANE` and `GIT_PAW_BROKER_URL` set
- **WHEN** `cargo test` runs a test that reads its own environment
- **THEN** the test SHALL see `TMUX`, `TMUX_PANE` and `GIT_PAW_BROKER_URL` unset
- **AND** `TMUX_TMPDIR` SHALL name a directory created for this run

Test: `tests/test_isolation_e2e.rs::the_runner_strips_the_inherited_tmux_environment`

#### Scenario: A unit test's session lands on the private server

- **GIVEN** an outer tmux server owned by the test, named in `TMUX` when the runner starts a probe harness binary
- **WHEN** the probe runs `tmux new-session -d -s paw-probe` with no socket flags
- **THEN** `paw-probe` SHALL exist on the runner's private server
- **AND** the outer server's session, window and pane lists SHALL be unchanged

Test: `tests/test_isolation_e2e.rs::a_probe_session_never_reaches_the_server_in_tmux`

#### Scenario: The runner cleans up and passes the exit status through

- **GIVEN** a probe harness binary that starts a tmux server and exits with status 3
- **WHEN** the runner runs it
- **THEN** the runner SHALL exit with status 3
- **AND** the private directory SHALL no longer exist and its tmux server SHALL have exited

Test: `tests/test_isolation_e2e.rs::the_runner_passes_the_status_and_cleans_up`

#### Scenario: cargo run is not isolated

- **GIVEN** a binary outside a `deps` directory, as `cargo run` builds it
- **WHEN** the runner is given that binary with `TMUX` set
- **THEN** the binary SHALL run with `TMUX` and `TMUX_TMPDIR` unchanged

Test: `tests/test_isolation_e2e.rs::the_runner_passes_a_cargo_run_binary_through`

### Requirement: Test tmux socket paths fit the platform limit

Every tmux socket directory a test uses, whether made by the runner or by `tmux_test_env()`, SHALL be created under one short base (`/tmp` when writable). Its socket path SHALL be at most 100 bytes, whatever `TMPDIR` or `TMUX_TMPDIR` the caller had. A path over the limit SHALL fail before tmux starts, naming the path, its length and the limit.

#### Scenario: A long worktree-local TMUX_TMPDIR does not break tmux tests

- **GIVEN** a caller environment with `TMPDIR` and `TMUX_TMPDIR` set to a 120-byte directory inside a worktree
- **WHEN** `cargo test` runs a test that starts a tmux session
- **THEN** the test's socket path SHALL be at most 100 bytes
- **AND** no tmux call SHALL fail with "File name too long"

Test: `tests/test_isolation_e2e.rs::a_long_caller_tmpdir_keeps_socket_paths_short`

#### Scenario: An over-long socket path fails early with a clear message

- **GIVEN** a socket base whose socket path would exceed 100 bytes
- **WHEN** a `TmuxTestEnv` is created
- **THEN** it SHALL panic before any tmux process starts
- **AND** the message SHALL name the path, its length and the limit

Test: `tests/helpers/mod.rs::tests::an_over_long_socket_path_fails_before_tmux_starts`

### Requirement: A test process that was not isolated fails before it spawns tmux

`setup_test_repo()`, `tmux_test_env()` and every in-crate test helper that starts a real tmux session SHALL check that `TMUX` is unset or empty and that `TMUX_TMPDIR` names a test socket directory under the short base. When the check fails, the test SHALL panic before spawning tmux, with a message that says how to run it isolated.

#### Scenario: A test binary run by hand inside a pane is refused

- **GIVEN** an integration test binary run directly, not through the runner, with `TMUX` set
- **WHEN** a test calls `setup_test_repo()`
- **THEN** it SHALL panic before any tmux process starts
- **AND** the message SHALL name `cargo test` and the manual `env -u TMUX -u TMUX_PANE TMUX_TMPDIR=…` form

Test: `tests/test_isolation_e2e.rs::an_unisolated_test_binary_refuses_to_spawn_tmux`

#### Scenario: The check passes under the runner

- **WHEN** `cargo test` runs any test that calls `setup_test_repo()`
- **THEN** the isolation check SHALL pass and the test SHALL proceed

Test: every integration test that calls `setup_test_repo()`

### Requirement: The suite runs inside a live session with no opt-out

`cargo test --no-fail-fast`, run from a worker pane or the root checkout of a live git-paw session, SHALL complete without any opt-out variable and SHALL leave the live session's server, sessions, windows and panes unchanged. No test SHALL refuse to run because a `paw-*` session is live.

#### Scenario: A worker pane runs the full suite safely

- **GIVEN** a live `paw-git-paw` session and a shell in one of its worker panes
- **WHEN** the worker runs `cargo test --no-fail-fast` with no `GIT_PAW_*` variable set
- **THEN** every test binary SHALL run to completion
- **AND** `paw-git-paw` SHALL have the same windows and panes before and after
- **AND** no session created by a test SHALL appear on the live server

Test: maintainer smoke check recorded in `tasks.md`; automated part in `tests/test_isolation_e2e.rs::a_probe_session_never_reaches_the_server_in_tmux`

#### Scenario: A live paw session does not stop a test

- **GIVEN** a `paw-*` session live on the default socket
- **WHEN** an integration test that calls `setup_test_repo()` runs under `cargo test`
- **THEN** it SHALL NOT panic because of that session

Test: `tests/test_isolation_e2e.rs::a_live_paw_session_does_not_block_setup`

## MODIFIED Requirements

### Requirement: Tmux-spawning tests SHALL use a dedicated tmux socket

Beyond the per-process isolation the test runner provides, every integration test that starts tmux directly or through a `git paw` subcommand SHALL apply `tests/helpers/mod.rs::tmux_test_env()` to each such `Command`. The helper SHALL set `TMUX_TMPDIR` to a test-owned directory and remove `TMUX`, `TMUX_PANE` and `GIT_PAW_BROKER_URL`. The helper SHALL outlive the tmux server it isolates, and one instance SHALL be shared by commands meant to share a server.

#### Scenario: A test that runs `git paw start` uses a dedicated socket

- **GIVEN** a test in `tests/e2e_tests.rs` (or any other integration test file) that constructs an `assert_cmd::Command` to run `git paw start`
- **WHEN** the test sets up its `Command` builder
- **THEN** the builder SHALL have `TMUX_TMPDIR` set to a path inside a test-owned `TempDir`
- **AND** the builder SHALL have `TMUX` and `TMUX_PANE` removed from its environment
- **AND** the tmux session created by the subprocess SHALL appear on the test-owned socket (`tmux -S <socket_dir>/tmux-<uid>/default ls`) and SHALL NOT appear on the user's default socket (`tmux ls`)

Test: `tests/e2e_tests.rs::broker_session_full_lifecycle` (and every other `git paw start` test) — adapted to apply the helper; verified by listing sessions on both sockets after the test has started the session.

#### Scenario: A test that calls `tmux new-session` directly uses a dedicated socket

- **GIVEN** a test in `tests/sweep_sh_approve.rs` (or any other integration test) that constructs a `std::process::Command::new("tmux")` to run `new-session`
- **WHEN** the test sets up its `Command` builder
- **THEN** the builder SHALL apply `tmux_test_env()` exactly as a `git paw start` test would
- **AND** the resulting session SHALL appear only on the test-owned socket

Test: `tests/sweep_sh_approve.rs::*` and `tests/stop_confirmation_test.rs::*` — every direct `tmux new-session` site applies the helper.

#### Scenario: Two `Command` builders in the same test share a socket when intended

- **GIVEN** a test that first runs `git paw start` and then runs `git paw stop` against the same session
- **WHEN** the test applies the same `tmux_test_env()` instance to both `Command` builders
- **THEN** both subprocesses SHALL see the same `TMUX_TMPDIR`
- **AND** the second subprocess SHALL be able to find the session the first subprocess created (proving they share a tmux server)

Test: `tests/e2e_tests.rs::broker_session_full_lifecycle` (which runs start → stop → purge against one session).

#### Scenario: A `cargo test` run does not touch the user's default tmux socket

- **GIVEN** a user with a `paw-git-paw` session running on the default tmux socket
- **AND** no opt-out variable set
- **WHEN** a full `cargo test --quiet` run completes (pass or fail)
- **THEN** `tmux ls` on the user's default socket SHALL still list `paw-git-paw` with the same window count and pane count it had before the test run
- **AND** no test-created session (matching `paw-unit-test-*`, `paw-e2e-*`, `paw-aa-*`, `paw-test-*`, `paw-rcv-*`, `paw-bootblk-*`, `paw-pause-test-*`, `paw-stop-*`, `paw-dashboard-send-probe`, or `paw-repo`) SHALL appear on the user's default socket at any point during or after the test run

Test: a maintainer-run smoke check — capture `tmux ls` before and after a full `cargo test --quiet` with the live session attached, recorded in `tasks.md`; automated part in `tests/test_isolation_e2e.rs::a_probe_session_never_reaches_the_server_in_tmux`.

## REMOVED Requirements

### Requirement: Tests SHALL refuse to run when a live paw-* session exists on the user's default tmux socket

**Reason**: The guard refused whole suites during any live session unless `GIT_PAW_ALLOW_LIVE_SESSION=1` was set. Workers in Claude auto mode cannot set it (W1-15, 2026-11-17), so they could not run their own test gate. It also never protected the in-crate unit tests, which start tmux without `tests/helpers` (W1-06). Isolation of every test process makes it unnecessary.

**Migration**: Replaced by *Every test process starts isolated from the user's tmux server*, *A test process that was not isolated fails before it spawns tmux* and *The suite runs inside a live session with no opt-out*. `GIT_PAW_ALLOW_LIVE_SESSION` is no longer read; setting it is harmless. "No live paw-* session lets setup_test_repo proceed" and "No tmux server running lets setup_test_repo proceed" now hold unconditionally.
