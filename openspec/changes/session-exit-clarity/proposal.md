## Why

Wave 5 of the v0.21 dogfood found two ways a session ends without telling the user why.

- **A coordinated start can fail silently (W5-08).** About one run in six, `git paw start` in coordinated mode exits non-zero with nothing on stderr but deprecation warnings. Two end-to-end tests hit it (`e2e_supervisor_launch::launch_does_not_require_an_orchestrator_cli`, `cli_supervisor_no_config::supervisor_without_section_uses_default_when_default_cli_present`); both are in the known-flakes register only because nobody found the cause. A failed launch that names no cause leaves the user nothing to act on.
- **Removing the last agent ends the session (W5-09).** Since the dashboard became opt-in, a session without the broker has no dashboard pane. `git paw remove` on its last agent closes the last tmux pane, so tmux ends the session. The receipt then reads as stopped and `git paw add` asks for `git paw start`. Before, the dashboard pane kept the session open.

## What Changes

- **Every failed start says why.** Each path by which `git paw start` (bare or coordinated) exits non-zero SHALL print an `error:` line naming the cause on stderr. Find and fix the silent path behind W5-08; the likely suspects are the launch guard's interrupt handling (exit 130 after a short wait), a provisioning or broker-readiness failure swallowed before reporting, and an early `std::process::exit` that skips the error report. Remove the two tests from `tests/known_flakes.toml` once the cause is fixed and they pass reliably.
- **`remove` refuses to remove the last agent of a session with no other pane.** When removing the agent would close the session's last pane, `git paw remove` SHALL refuse before touching anything, exit non-zero, and name `git paw stop` (ends the session, keeps worktrees) and `git paw purge` as the ways to end the session. A session with a dashboard pane is unaffected: its last agent can still be removed, leaving the session empty and live, as today.

## Capabilities

### Modified Capabilities

- `git-add-remove-branch`: ADDED remove refuses to close a session's last pane.
- `supervisor-launch`: ADDED a failed start always names its cause.

## Impact

- **Code:** `src/commands/remove.rs` (or wherever remove decides the pane), `src/commands/supervisor.rs`, `src/commands/start.rs`, `src/commands/launch_guard.rs`, `src/main.rs` (error reporting and exit codes).
- **Tests:** a remove test on a dashboard-less session (refused, nothing changed) and one with a dashboard (allowed, session stays live); a test per start failure path asserting a non-empty `error:` line; the two flaky launch tests must pass 10 runs in a row alone and be removed from the register. `tests/add_remove_e2e.rs` and `tests/prompt_profile_cli_swap_e2e.rs` already keep a bystander agent where they remove one, so they are unaffected; check every other test that removes the last agent.
- **Docs:** `git paw remove --help`, the user guide's add/remove section and the CHANGELOG (Bug Fixes).
