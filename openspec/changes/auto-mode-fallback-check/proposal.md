## Why

Since `approval-level-truth`, `auto` is the default worker approval and Claude workers launch with `--permission-mode auto`. The v0.21 live check (2026-11-30, Claude Code 2.1.332) showed what happens when auto mode is unavailable, here forced with `permissions.disableAutoMode = "disable"`:

- **Interactive worker:** Claude Code starts with "⏸ manual mode on" in its status line and no notice. Every command then waits for a person, so an unattended wave stalls with nobody told why.
- **Headless `-p`:** the run exits 0 and refuses each command that needs approval. Claude Code's docs confirm the fallback ("starts the session in Manual instead") and document no error, exit code or availability probe.

The person decided (2026-11-27): when auto mode is unavailable, git-paw SHALL stop with an error and ask the user to pick another approval level.

## What Changes

- **Start checks the mode each Claude worker actually got.** When a worker's resolved approval is `auto` and its CLI profile declares an auto-mode status marker, `git paw start` and `git paw add` SHALL wait for the worker's ready screen (within the existing launch deadline) and read the status line. If it shows another mode (for Claude, `manual mode on`), the command SHALL fail: it stops the session it created (for `add`, removes only the agent it added), prints an `error:` line naming each affected worker and the mode it got, and tells the user to set another approval level (`[workers] approval = "accept-edits"` or `"manual"`) or to enable auto mode for the account or model (check `disableAutoMode`), then re-run.
- **An unreadable screen is not a failure.** If the ready screen shows no mode marker before the deadline, the command SHALL continue and print one `warning:` line that the auto-mode check could not run for that worker.
- **The profile declares the markers.** The Claude prompt profile gains the status-line markers for auto mode (`auto mode on`) and for the other modes, so other families can declare theirs later; a family without them is not checked.
- **Docs.** The approval-level docs replace "may fall back silently and doctor does not detect it" with what start now does; doctor still does not probe.

## Capabilities

### Modified Capabilities

- `supervisor-launch`: ADDED a worker launched at auto must start in auto mode.

## Impact

- **Code:** the prompt profile (`assets/prompt-profiles/*` or `src/agent_cli/profile.rs`) for the markers; the launch path shared by `start` and `add` (`src/commands/launch.rs`, `src/commands/start.rs`, `src/commands/add.rs`) for the check and the rollback.
- **Tests:** a fake-backend launch whose screen shows `manual mode on` fails with the error and tears down; one showing `auto mode on` passes; one with no marker warns and passes; a non-`auto` approval and a family without markers are not checked.
- **Docs:** `docs/src/user-guide/` approval section, security-posture page, `git paw start --help` if it lists failure causes, CHANGELOG.
- **Depends on:** `approval-level-truth` (the `auto` level and its docs).
