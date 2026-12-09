# core-ci-hygiene Specification

## Purpose
Isolates the test suite from the developer's live environment — tmux-spawning tests use a tempdir-rooted socket via a shared helper, a cargo target runner gives every test binary a private, short tmux socket directory and strips the live session's `TMUX` variables, so the suite runs safely inside a live `paw-*` session, `git paw` subcommand tests override `HOME`/`XDG_DATA_HOME`, and broker ports come from an OS-assigned ephemeral bind rather than a collision-prone PID-modulo scheme — and closes the gap between passing tests on a developer's machine and passing in CI by providing cold-start smoke recipes (`just smoke`, `smoke-container`, `smoke-all`) that strip inherited tmux/broker context and mirror CI's environment, plus convention-enforcement tests (every `new-session` carries `-x`/`-y`/`-c`, no stdin-claiming pipe in `sweep.sh`), an expanded CI matrix (headless Linux + macOS), and a CONTRIBUTING rule to run the smoke suite before pushing tmux/broker/worktree changes.

## Requirements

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

### Requirement: Tests invoking git paw subcommands SHALL override HOME and XDG_DATA_HOME

Every integration test that constructs an `assert_cmd::Command` (via the test-helper `cmd()` function or equivalent) to run a `git paw` subcommand against the compiled binary SHALL configure the `Command` builder to:

- Set `HOME` to a `tempfile::TempDir`-rooted path that is unique to the test and whose lifetime exceeds the subprocess.
- Remove `XDG_DATA_HOME` via `env_remove("XDG_DATA_HOME")`.

The pattern SHALL be the existing one demonstrated by `tests/cli_tests.rs:278-279`:

```rust
let fake_home = TempDir::new().expect("home tempdir");
let output = cmd()
    .current_dir(repo_path)
    .env("HOME", fake_home.path())
    .env_remove("XDG_DATA_HOME")
    .args(["<subcommand>", ...])
    .output()
    .expect("run <subcommand>");
```

This ensures the subprocess resolves `crate::dirs::data_dir()` (and the sessions directory below it) into the test-owned `TempDir`, not into the user's real `~/Library/Application Support/git-paw/` (macOS) or `~/.local/share/git-paw/` (Linux).

The audit SHALL cover every `cmd().args(["<subcommand>", ...])` invocation in `tests/` and SHALL specifically fix `tests/e2e_tests.rs::broker_session_full_lifecycle` (around line 874 in the v0.5.0 baseline, the `["start", "--cli", "echo", "--branches", ...]` call), the matching `stop` and `purge --force` calls in the same test, and any other call sites the audit surfaces. Calls that already follow the pattern (e.g. `tests/cli_tests.rs::test_purge_no_unmerged_runs_without_warning`) SHALL be left as-is.

Conformance SHALL be enforced by a standing test rather than by a one-time audit. The suite SHALL fail when any `assert_cmd` builder in `tests/` that invokes the compiled binary lacks the override and is not accompanied by an explicit comment documenting why it needs the real `HOME`. A review-time audit is insufficient: the rule has regressed twice by way of new test files added after an audit passed, and a regression writes into the developer's real session directory where their live session state lives.

#### Scenario: `broker_session_full_lifecycle` does not write into the real sessions directory

- **GIVEN** a developer with `~/Library/Application Support/git-paw/sessions/` populated with the live `paw-git-paw.json` (and other real session files)
- **WHEN** `cargo test --test e2e_tests broker_session_full_lifecycle` runs
- **THEN** the test SHALL apply the HOME/XDG override pattern to every `cmd()` builder in the test (start, stop, purge)
- **AND** the test SHALL NOT create, modify, or delete any file inside the user's real `~/Library/Application Support/git-paw/sessions/`
- **AND** the live `paw-git-paw.json` file SHALL be byte-identical before and after the test runs

Test: maintainer-run smoke check during the change rollout — record the directory contents before/after the test runs. Documented in `tasks.md` as the rollout verification step.

#### Scenario: Every `git paw start` test in `tests/` applies the override

- **GIVEN** the v0.5.0 source tree after this change is applied
- **WHEN** the audit step in `tasks.md` is complete
- **THEN** every `assert_cmd::Command` builder in `tests/*.rs` that invokes a `git paw` subcommand SHALL either (a) have `.env("HOME", <tempdir>)` and `.env_remove("XDG_DATA_HOME")` applied, or (b) be explicitly documented in a code comment as needing the user's real HOME (no such case exists today and none is expected)
- **AND** the audit's grep query `grep -n 'cmd()\|args(\["start"\|args(\["stop"\|args(\["purge"' tests/*.rs` SHALL be cross-checked against the test bodies to confirm

Test: covered by `cargo test --test e2e_tests` plus the spec-audit grep documented in `tasks.md` step 3.

#### Scenario: A test file without the override fails the suite

- **GIVEN** a test file in `tests/` containing an `assert_cmd` builder that invokes the compiled binary without setting `HOME` to a tempdir and removing `XDG_DATA_HOME`
- **AND** no comment documenting that it requires the real `HOME`
- **WHEN** the suite runs
- **THEN** the convention-enforcement test SHALL fail
- **AND** its failure message SHALL name the offending file

#### Scenario: Previously-regressed files conform

- **GIVEN** `tests/default_branch_fallback_integration.rs` and `tests/rebase_integration.rs`
- **WHEN** the convention-enforcement test runs
- **THEN** it SHALL pass for both files
- **AND** running their tests SHALL create no file under the user's real platform data directory

#### Scenario: A documented exception is permitted

- **GIVEN** an `assert_cmd` builder accompanied by a comment documenting that it requires the real `HOME`
- **WHEN** the convention-enforcement test runs
- **THEN** that builder SHALL NOT cause a failure

### Requirement: Tests SHALL select the broker port via an OS-assigned ephemeral port

Every integration test and the `selftest` harness that needs a free TCP port for the broker (or any helper named `pick_broker_port`, `broker_port`, `pick_port`, or equivalent) SHALL obtain that port by binding `127.0.0.1:0`, reading back the OS-assigned local port, and releasing the listener so the broker can claim the port. The helper SHALL NOT derive the port from the process id via a `BASE + (std::process::id() % N)` scheme.

The former scheme `24_000 + (std::process::id() % 200)` (and its siblings such as `BASE + (process::id() % 100)`, `% 1000`, `% 5000`) keyed the port on the process id modulo a small constant, yielding at most `N` distinct ports. `N` concurrent `cargo test` runs collided modulo that constant, the broker failed to bind with "address already in use", and the verify run reported a false-negative failure. This was the real cause of the in-session verify flakes — not a live-session collision. An OS-assigned ephemeral port is collision-proof at any concurrency because the kernel guarantees each `bind 127.0.0.1:0` returns a port not currently in use.

The canonical implementation SHALL be the helper already present at `tests/e2e_supervisor_stop.rs::pick_broker_port`:

```rust
fn pick_broker_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .expect("bind ephemeral port")
        .local_addr()
        .expect("read local addr")
        .port()
}
```

Tests that previously used a PID-derived port base SHALL be migrated to this helper (or an equivalent ephemeral-bind call). There is an inherent, accepted race window between releasing the listener and the broker binding the port; because the window is microseconds and the port is OS-assigned (not contended by other test workers), this is dramatically less collision-prone than the PID-mod scheme and is the same trade-off the broker's own free-port discovery already makes.

#### Scenario: The broker-port helper returns a free, OS-assigned port

- **GIVEN** a test (or the `selftest` harness) needs a broker port
- **WHEN** it calls the ephemeral-port helper
- **THEN** the helper SHALL bind `127.0.0.1:0`, read back the kernel-assigned port, and release the listener
- **AND** the returned port SHALL be one the broker can immediately bind

#### Scenario: Concurrent test runs do not collide on the broker port

- **GIVEN** two or more `cargo test` invocations run concurrently on the same host (e.g. under `cargo llvm-cov` or parallel CI shards)
- **WHEN** each invocation allocates a broker port via the ephemeral-port helper
- **THEN** each invocation SHALL receive a distinct OS-assigned port
- **AND** no invocation SHALL fail the broker bind with "address already in use" caused by a PID-modulo collision

#### Scenario: No test relies on the PID-modulo port scheme

- **GIVEN** the source tree after this change is applied
- **WHEN** the broker-port helpers across `tests/` are audited
- **THEN** no broker-port helper SHALL compute its port as `BASE + (std::process::id() % N)`
- **AND** every broker-port helper SHALL obtain its port by binding `127.0.0.1:0`

### Requirement: just smoke recipe

The justfile SHALL provide a `smoke` target that runs the
integration test suite in a cold-start environment. The target
SHALL refuse to run when a `paw-*` tmux session is detected on the
default socket, instructing the developer to kill or pause it.
The target SHALL set `TMUX=` and unset `GIT_PAW_ALLOW_LIVE_SESSION`
for the test invocation so the tests do not inherit any live tmux
or broker context.

#### Scenario: Smoke refuses with a paw-* session active

- **GIVEN** a developer machine where `tmux ls` shows a session
  matching `paw-*`
- **WHEN** the developer runs `just smoke`
- **THEN** the recipe SHALL exit non-zero with a message
  identifying the offending session and SHALL NOT run any tests

#### Scenario: Smoke runs cleanly with no paw-* session

- **GIVEN** no `paw-*` session on the default tmux socket
- **WHEN** the developer runs `just smoke`
- **THEN** the recipe SHALL run the integration tests with
  `TMUX` empty and `GIT_PAW_ALLOW_LIVE_SESSION` unset

### Requirement: just smoke-container recipe

The justfile SHALL provide a `smoke-container` target that runs
the integration tests inside a containerised Ubuntu 24.04 image
matching CI's tmux version. The recipe SHALL detect `podman` or
`docker` on PATH and SHALL fail with a clear error when neither
is present. The recipe SHALL build a `git-paw-ci` image
idempotently (skip rebuild when the image already exists locally)
and SHALL mount a named cargo cache volume so re-runs reuse
compiled dependencies.

#### Scenario: smoke-container uses podman when available

- **GIVEN** a host with `podman` on PATH
- **WHEN** the developer runs `just smoke-container`
- **THEN** the recipe SHALL invoke `podman` (not `docker`) to
  build the image and run the tests

#### Scenario: smoke-container falls back to docker

- **GIVEN** a host with `docker` on PATH and no `podman`
- **WHEN** the developer runs `just smoke-container`
- **THEN** the recipe SHALL invoke `docker` to build and run

#### Scenario: smoke-container refuses with no engine on PATH

- **GIVEN** a host with neither `podman` nor `docker` on PATH
- **WHEN** the developer runs `just smoke-container`
- **THEN** the recipe SHALL exit non-zero with a message
  instructing the developer to install either engine

#### Scenario: Image build is skipped when image already exists

- **GIVEN** the `git-paw-ci` image already exists locally
- **WHEN** the developer runs `just smoke-container`
- **THEN** the recipe SHALL skip the build step and run the
  existing image

### Requirement: just smoke-all recipe

The justfile SHALL provide a `smoke-all` target that runs
`smoke` and, on macOS hosts, additionally runs `smoke-container`.
On Linux hosts the recipe SHALL run only `smoke` (the host
matches CI's environment).

#### Scenario: smoke-all on macOS runs both layers

- **GIVEN** a macOS development host
- **WHEN** the developer runs `just smoke-all`
- **THEN** the recipe SHALL invoke `just smoke` followed by
  `just smoke-container`

#### Scenario: smoke-all on Linux runs only the host suite

- **GIVEN** a Linux development host
- **WHEN** the developer runs `just smoke-all`
- **THEN** the recipe SHALL invoke `just smoke` and SHALL NOT
  invoke the container layer

### Requirement: tmux convention-enforcement unit tests

The `tmux` module SHALL include unit tests that walk every
`new-session` command produced by the module's builders
(including `TmuxSession::command_strings`, `build_supervisor_session`,
and any future builder) and SHALL assert each command contains
both `-x` and `-y` flags. A parallel test SHALL assert each
`new-session` command contains a `-c <cwd>` argument.

#### Scenario: every_new_session_passes_x_and_y passes today

- **WHEN** the unit test suite runs against current source
- **THEN** the `every_new_session_passes_x_and_y` test SHALL
  pass

#### Scenario: missing -x on a new builder fails the test

- **GIVEN** a hypothetical new builder that constructs a
  `new-session` argv without `-x`
- **WHEN** the unit test suite runs
- **THEN** the `every_new_session_passes_x_and_y` test SHALL
  fail and SHALL identify the offending builder

#### Scenario: missing -c on a new builder fails the test

- **GIVEN** a hypothetical new builder that constructs a
  `new-session` argv without `-c`
- **WHEN** the unit test suite runs
- **THEN** the `every_new_session_passes_c` test SHALL fail and
  SHALL identify the offending builder

### Requirement: sweep.sh convention-enforcement test

The test suite SHALL include a test that reads
`assets/scripts/sweep.sh` and asserts no stdin-claiming pipe
pattern (`python3 - <<`, `sh - <<`, or equivalent) remains in
the file. This pins the v0-5-0-audit-cleanup §10 fix against
regression.

#### Scenario: Current sweep.sh passes the convention test

- **WHEN** the convention test runs against the current
  `sweep.sh`
- **THEN** the test SHALL pass

#### Scenario: A reintroduced python3 - << pattern fails the test

- **GIVEN** a `sweep.sh` edit that adds a `python3 - <<EOF` block
- **WHEN** the convention test runs
- **THEN** the test SHALL fail and SHALL identify the offending
  line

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

### Requirement: CONTRIBUTING workflow rule

The CONTRIBUTING.md document SHALL include a section instructing
contributors to run `just smoke-all` before pushing branches that
touch tmux, broker, or worktree code. The section SHALL describe
how to pause or kill a dogfood `paw-git-paw` session before
running the recipes.

#### Scenario: CONTRIBUTING describes the smoke-before-push rule

- **WHEN** a contributor reads CONTRIBUTING.md
- **THEN** they SHALL find an explicit instruction to run
  `just smoke-all` (or `just smoke` on Linux) before pushing
  changes to tmux/broker/worktree code, with the dogfood-session
  cleanup steps included

### Requirement: Unit tests in the binary crate run under the default test and lint gates

The `git-paw` binary target SHALL be testable by default: `Cargo.toml` SHALL NOT set `test = false` on the `[[bin]]` target, so a plain `cargo test` compiles and runs every `#[cfg(test)]` module in `src/main.rs` and `src/commands/*.rs`, and `cargo clippy --all-targets` lints that test code. A unit test written beside binary-crate code SHALL therefore be exercised by `just check` and by CI exactly like a library-crate unit test.

#### Scenario: A failing binary-crate unit test fails cargo test

- **GIVEN** a `#[test]` in a `#[cfg(test)]` module of `src/commands/*.rs` that fails
- **WHEN** `cargo test` runs with no target-selection flags
- **THEN** the run SHALL report that test as failed and exit non-zero

Test: the `cargo test` gate (verified at implementation by temporarily adding a failing `#[test]` to `src/commands/start.rs` and observing a non-zero exit naming `commands::start::tests`); configuration pinned by `tests/production_panic_free.rs::bin_target_is_not_excluded_from_testing`

#### Scenario: The binary target is not excluded from testing

- **WHEN** `Cargo.toml` is inspected
- **THEN** the `[[bin]]` entry for `git-paw` SHALL NOT contain `test = false`

Test: `tests/production_panic_free.rs::bin_target_is_not_excluded_from_testing`

### Requirement: Script-running tests SHALL clear the session broker address

A test that runs a bundled helper script SHALL build the command through the shared builder in `tests/helpers/script_cmd.rs`, which clears `GIT_PAW_BROKER_URL`, so a test run inside a live git-paw session never publishes to that session's broker. `TmuxTestEnv::apply` SHALL clear it too.

#### Scenario: A test never inherits the session's broker address

- **GIVEN** a test run inside a live git-paw session, whose environment sets `GIT_PAW_BROKER_URL` to the session's broker
- **WHEN** the test runs a bundled helper against its own broker
- **THEN** the helper SHALL publish to the test's broker and nothing SHALL reach the session's

Test: `tests/helper_publish_contract.rs::a_script_test_ignores_an_inherited_broker_url`

### Requirement: Binary tests also remove XDG_CONFIG_HOME

Every function in `tests/` that overrides `HOME` for the compiled binary SHALL also remove or redirect `XDG_CONFIG_HOME`, so a user skill override under the developer's real config directory can never reach a test. Tests that run `git paw init` SHALL override `HOME`, `XDG_DATA_HOME` and `XDG_CONFIG_HOME`. The convention-enforcement test SHALL check both.

#### Scenario: A test file that keeps XDG_CONFIG_HOME fails the suite

- **GIVEN** a test file in `tests/` whose `assert_cmd` builder sets `HOME` to a tempdir and removes `XDG_DATA_HOME` but not `XDG_CONFIG_HOME`
- **AND** no comment documenting that it requires the real configuration directory
- **WHEN** the suite runs
- **THEN** the convention-enforcement test SHALL fail
- **AND** its failure message SHALL name the offending file

#### Scenario: Redirecting XDG_CONFIG_HOME into the tempdir satisfies the convention

- **GIVEN** a test file in `tests/` whose builder sets `HOME` to a tempdir, removes `XDG_DATA_HOME`, and sets `XDG_CONFIG_HOME` to a path inside that tempdir
- **WHEN** the suite runs
- **THEN** the convention-enforcement test SHALL accept it, as it accepts `env_remove("XDG_CONFIG_HOME")`

#### Scenario: A documented exception is exempt

- **GIVEN** a test file whose override omits `XDG_CONFIG_HOME`, or a test that runs `git paw init` with the real `HOME`
- **AND** a comment documenting that it requires the real directory
- **WHEN** the suite runs
- **THEN** the convention-enforcement test SHALL not flag it, under the same documented-exception rule as the `XDG_DATA_HOME` check

#### Scenario: A real user override does not change a binary test's output

- **GIVEN** `XDG_CONFIG_HOME` pointing at a directory holding `git-paw/agent-skills/coordination/SKILL.md`
- **WHEN** a binary test that asserts the coordination skill text runs
- **THEN** it SHALL see the embedded text, not the override

#### Scenario: A test running git paw init with the real HOME fails the suite

- **GIVEN** a test in `tests/` whose builder rooted at the compiled binary passes `init` (as `.args(["init", …])` or `.arg("init")`) without overriding `HOME`
- **AND** no comment documenting that it requires the real home directory
- **WHEN** the suite runs
- **THEN** the convention-enforcement test SHALL fail naming the file and the test

### Requirement: CI builds every target on the declared MSRV

The CI workflow SHALL include a job that installs the toolchain named by `rust-version` in `Cargo.toml` and runs `cargo +<rust-version> check --all-targets --locked`. A failure of that job SHALL fail the workflow. The job SHALL NOT be marked `continue-on-error`.

#### Scenario: Code that needs a newer compiler fails CI

- **GIVEN** `rust-version = "1.96"` and a change that calls a std API stabilised after 1.96
- **WHEN** CI runs on the change
- **THEN** the MSRV job SHALL fail and the workflow SHALL report failure

Test: the `msrv` job in `.github/workflows/ci.yml` (verified at implementation by a throwaway branch that calls a post-1.96 API)

#### Scenario: Test and bench targets are checked too

- **WHEN** the MSRV job runs
- **THEN** its command SHALL include `--all-targets`, so integration tests and binary-crate test modules compile on the MSRV

Test: `tests/ci_workflow_conventions.rs::the_msrv_job_checks_all_targets_on_the_declared_rust_version`

### Requirement: The MSRV job and rust-version cannot drift

A convention test SHALL read `rust-version` from `Cargo.toml` and the MSRV job's toolchain from `.github/workflows/ci.yml`, and SHALL fail when they differ, naming both values.

#### Scenario: Raising rust-version alone fails the suite

- **GIVEN** `Cargo.toml` changed to `rust-version = "1.97"` while the MSRV job still installs 1.96
- **WHEN** the suite runs
- **THEN** the convention test SHALL fail naming `1.97` and `1.96`

Test: `tests/ci_workflow_conventions.rs::the_msrv_job_checks_all_targets_on_the_declared_rust_version`

### Requirement: Known timing flakes are recorded in a register

The repository SHALL keep one register under `tests/` of tests known to fail intermittently under load. Each entry SHALL name the test by file and function, describe the observed failure, and give the date first seen. A convention test SHALL fail when an entry names a test function that does not exist.

#### Scenario: The known tmux timing flakes are registered

- **WHEN** the register is read
- **THEN** it SHALL list `tests/e2e_supervisor_approval_flags.rs::coding_agents_resolve_flags_from_agent_approval`, `tests/e2e_supervisor_stop.rs::stop_revokes_the_drive_loop_binding` and `tests/agent_pane_liveness_e2e.rs::doctor_warns_that_the_agent_panes_exited_with_the_start_remedy`, until each meets the exit criterion

Test: `tests/flake_register.rs::every_registered_test_exists`

#### Scenario: A stale entry fails the suite

- **GIVEN** a register entry naming a test function that was renamed or deleted
- **WHEN** the suite runs
- **THEN** the convention test SHALL fail naming the entry

Test: `tests/flake_register.rs::every_registered_test_exists`

### Requirement: A registered flake leaves the register only when fixed

A test SHALL be removed from the flake register only when every wait in it polls the condition it asserts, with no fixed sleep standing in for that condition, and it has passed ten consecutive runs of its test binary while the rest of the suite runs in parallel. The change that removes the entry SHALL record those ten runs.

#### Scenario: A test with a fixed sleep stays registered

- **GIVEN** a registered test that still sleeps a fixed time before reading a pane
- **WHEN** a change proposes removing its register entry
- **THEN** review SHALL keep the entry until the sleep is replaced by a condition wait

Test: review rule recorded in `CONTRIBUTING.md`; checked when an entry is removed

### Requirement: Processes left by a killed test are reaped by the next run

Every test-owned tmux socket directory, and every long-lived `git-paw` child a test spawns directly, SHALL record the process id of the test process that owns it. Creating a `TmuxTestEnv` or spawning such a child SHALL first kill every recorded tmux server and child whose owner process no longer exists. It SHALL NOT signal a process whose owner is alive, and SHALL NOT touch the user's default tmux socket.

#### Scenario: A killed test's dashboard does not survive the next run

- **GIVEN** a test killed with SIGKILL while its private tmux server runs a `git-paw __dashboard` pane
- **WHEN** the next test creates a `TmuxTestEnv`
- **THEN** that tmux server and its `__dashboard` process SHALL have exited

Test: `tests/helpers/mod.rs::tests::a_dead_owners_tmux_server_is_reaped`

#### Scenario: A killed test's broker host does not survive the next run

- **GIVEN** a test killed with SIGKILL while a `git-paw __broker` child it spawned is running
- **WHEN** the next test spawns a long-lived `git-paw` child
- **THEN** the orphaned `__broker` process SHALL have exited

Test: `tests/helpers/mod.rs::tests::a_dead_owners_child_is_reaped`

#### Scenario: A concurrent run is left alone

- **GIVEN** two `cargo test` runs in progress on the same host
- **WHEN** either creates a `TmuxTestEnv`
- **THEN** no tmux server or child owned by the other run SHALL be signalled

Test: `tests/helpers/mod.rs::tests::a_live_owners_tmux_server_is_left_alone`

### Requirement: Fixtures wait for a pane's stand-in command through one shared helper

`tests/helpers` SHALL provide one function that polls a pane's current command until it equals an expected command or a timeout passes, then fails the test naming the pane and the last command seen. A fixture that starts a stand-in process in a pane and then reads session liveness SHALL call it before the first liveness read, and SHALL NOT carry its own copy of the poll.

#### Scenario: A pause fixture reads liveness only after its stand-in runs

- **GIVEN** a fixture that types `sleep 3600` into an agent pane, as `tests/pause_e2e.rs` does
- **WHEN** the machine is loaded enough that the pane's shell starts late
- **THEN** the fixture SHALL wait until the pane's command is `sleep` before the test runs `git paw pause` or reads status

Test: `tests/pause_e2e.rs` (all fixtures), via `helpers::wait_for_pane_command`

#### Scenario: A stand-in fixture without the shared wait fails the suite

- **GIVEN** a test file in `tests/` that starts a `sleep` stand-in in a tmux pane and never calls the shared helper
- **WHEN** the convention test scans `tests/`
- **THEN** it SHALL fail naming the file

Test: `tests/ci_workflow_conventions.rs::stand_in_fixtures_use_the_shared_pane_wait`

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

#### Scenario: A harness binary in Cargo's build-dir layout is isolated

- **GIVEN** a probe harness binary at `build/<pkg>/<hash>/out/`, where Cargo 1.100 and later puts test binaries
- **WHEN** the runner is given that binary with `TMUX` set
- **THEN** the binary SHALL see `TMUX` unset and `TMUX_TMPDIR` naming a directory created for this run

Test: `tests/test_isolation_e2e.rs::the_runner_isolates_a_harness_binary_in_the_build_dir_layout`

#### Scenario: cargo run is not isolated

- **GIVEN** a binary outside a `deps` directory and outside a build-dir `out` directory, as `cargo run` builds it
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
