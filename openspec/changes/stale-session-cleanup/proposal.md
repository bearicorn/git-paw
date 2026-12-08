## Why

In the 0.21 and 0.22 dogfood runs (peer-4-poker, issue 5 and the 0.22 Learnings), the orchestrating
agent had to clean up a stopped session. Its permission classifier refused `git paw purge --stale`
as destructive, so the operator ran it by hand with `!`.

`git paw remove <branch>` per agent worked as a safe substitute. It refuses a worktree with
uncommitted changes, keeps unmerged branches and prints how to resume them. But it leaves the
session record behind, with no agents. Today only `purge` drops that record:

- `purge` asks for confirmation, and `purge --force` reads as destructive.
- `purge --stale` touches only a receipt that claims `active` while tmux is gone. A session
  stopped with `git paw stop` is never stale, so `--stale` leaves it alone.
- `git paw start` with a selection replaces a stopped empty session (0.22), but only when a new
  wave is launched. Ending the last wave leaves the record.

So an agent has no way to finish with a clean repository that does not look like, or risk, data
loss.

## What Changes

- New command `git paw forget`. It drops the current repository's session record when the session
  is down (its terminal session confirmed gone) and records no agents. It removes the same
  session state a purge removes for such a session (session file, discovery file, broker log, the AGENTS.md boot block and the
  post-rewrite hook). It never touches a worktree, a branch or a process.
- `forget` refuses a session whose terminal session is alive or of unknown liveness, naming `git paw stop`.
  It refuses a session that still records agents, naming `git paw remove <branch>` for each.
  So the safety checks stay in `remove`, which already has them.
- It reuses the teardown `start` runs when it replaces a stopped empty session
  (`discard_session`), and the positive liveness probe `purge --stale` relies on.
- The orchestrator skill says how to end a session without purge: `git paw stop`, then
  `git paw remove <branch>` for each agent, then `git paw forget`. If `remove` refuses, it reports
  to the operator and does not purge.

`purge` and `purge --stale` do not change.

## Impact

- `src/cli.rs`, `src/main.rs` dispatch, a new `src/commands/forget.rs` (or a function in
  `src/commands/purge.rs`), `src/commands/mod.rs`.
- `assets/agent-skills/orchestrator/SKILL.md`, `assets/delegate-framing.md`.
- `docs/src/cli-reference.md`, `docs/src/user-guide/session-lifecycle.md`, `CHANGELOG.md`.
- Unit tests next to the command; skill and docs content tests in `tests/`.
- New top-level subcommand; no existing command, flag or output changes.
