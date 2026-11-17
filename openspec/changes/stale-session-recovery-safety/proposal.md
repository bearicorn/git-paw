## Why

The v0.21 wave-1 dogfood (2026-11-17, git-paw 0.20.0) lost about 20 files of uncommitted work
across two agents.

- **W1-07 (severe, data loss).** The whole tmux server died mid-wave. `git paw status` showed the
  session as stale and said "run 'git paw start' to self-heal". The operator ran
  `git paw start --unattended --specs a,b,c,d`. It printed "notice: removed stale session
  receipt", then the unmerged-branch warning ("Their worktrees (including any uncommitted
  changes) and the session state will be removed"), and then, with no confirmation:
  - removed every agent worktree, uncommitted changes included;
  - deleted the branches that had no commits;
  - launched a fresh session, re-using the branches that had commits.

  "Self-heal" meant "purge". Recovery already exists for a stopped session (rebuild the panes on
  the recorded worktrees, resume each agent), but `start` purges an `active` receipt whose
  terminal is gone before it ever reaches recovery.
- **W1-08.** The old `start --unattended` drive loop kept running, bound to the dead session,
  after the tmux server died. The operator had to find its pid and kill it. The loop checks the
  session record and its binding every tick, but never asks whether the terminal session still
  exists.

## What Changes

- **`start` recovers a stale session instead of purging it.** When the receipt says `active`
  and the terminal session is gone, every `start` path (attended, `--unattended`,
  `--specs`/`--branches`, the MCP start tool) takes the existing recovery path:
  - rebuild the surfaces on the recorded worktrees;
  - relaunch each agent, resuming its recorded conversation where it can;
  - restart the broker host.

  No worktree, branch or receipt is removed. The notice says the session is being recovered.
  A launch selection given with the command is not applied, as for any existing session.
- **Only a confirmed purge removes a dirty worktree.** Teardown gains a policy. Automatic callers
  keep any worktree with uncommitted changes and name it. Uncommitted changes are judged as
  `git paw remove` judges them. Only `git paw purge` answered yes, `purge --force`, and
  `remove --force` remove one. The `purge` preview lists each dirty worktree with its count of
  changed files before it asks.
- **`purge --stale` skips stale sessions with uncommitted work** and lists them, unless
  `--force` is given. It never prompts, so it must not destroy work silently.
- **The drive loop exits when its terminal session is gone.** Each tick it probes the terminal
  session once. After two ticks in a row that say the session is gone, it exits with outcome
  `session-torn-down`. The summary says why and names `git paw start --unattended` as the
  remedy. An indeterminate probe never ends the loop. The binding is released on exit.
- **Re-binding after recovery works.** `start --unattended` on a stale supervised session
  recovers it, supersedes any binding left for it, and runs a new loop. A loop still bound to
  the dead instance exits on its next tick without acting.

## Capabilities

### New Capabilities

<!-- none -->

### Modified Capabilities

- `session-state`:
  - ADDED *start recovers a session whose terminal session is gone*;
  - ADDED *Only a confirmed purge removes a worktree with uncommitted changes*;
  - ADDED *The purge preview lists worktrees with uncommitted changes*;
  - MODIFIED *purge --stale flag* (skip stale sessions with uncommitted work unless `--force`);
  - REMOVED *start invalidates stale receipts automatically*.
- `supervisor-unattended-operation`:
  - MODIFIED *The drive loop is bound to a specific session instance* (exit when the terminal
    session is gone, with the reason in the summary);
  - ADDED *A stale supervised session is recovered, then driven*.

## Impact

- **Code:**
  - `src/commands/purge.rs`: delete `invalidate_if_stale`; add a `DirtyWorktreePolicy` to
    `teardown` / `purge_with_prompt`; dirty check in `purge_stale`; dirty list in `preview`;
  - `src/commands/start.rs` (`start`, `start_with_specs`) and `src/commands/supervisor.rs`
    (`supervisor`): drop the `invalidate_if_stale` pre-step; print the recovery notice;
  - `src/supervisor/drive.rs`: a terminal-liveness check in the per-tick instance guard, and a
    torn-down reason carried to the summary;
  - `src/commands/status.rs` and `src/cli.rs`: hint text already says "self-heal"; it now
    matches the behaviour. `purge --help` gains the `--stale --force` meaning.
- **Tests:** stale-recovery e2e (attended and `--unattended`) with a dirty worktree and a
  no-commit branch; teardown policy unit tests; `purge --stale` dirty-skip e2e; drive-loop
  liveness exit through the fake terminal; the existing
  `tests/session_stale_hygiene.rs::start_with_stale_receipt_emits_notice_and_purges` is
  rewritten to assert recovery.
- **Docs:** `docs/src/cli-reference.md` (status hint, `purge --stale`, `start` on a stale
  session), `docs/src/user-guide/session-lifecycle.md` (crash recovery), `purge --help`.
- **Enum-variant ripple:** none. `DriveOutcome` is unchanged; the reason is a new summary field.
- **Security / safety:** this change removes an unconfirmed destructive path. The only new
  write is the recovered session record, through the existing recovery code.
- **Cross-change sequencing (v0.21):**
  - `session-state-locking` routes `purge_with_prompt` and `invalidate_if_stale` through its
    store. Whichever lands second rebases; after this change there is no `invalidate_if_stale`.
  - `session-state-reconciliation` lists `start`'s stale purge as unchanged (Non-Goal). Its
    `SessionGone` → `stopped` repair stays useful for `doctor`, but `start` no longer needs it.
    Its remedy text for `SessionGone` should drop "or the session is purged".
  - `start-resume-summary` prints its per-agent summary on recovery. A stale session now takes
    that path, so the summary shows each worktree's uncommitted files.
  - `worker-resume-recovery` decides resume versus fresh per worker. Stale recovery uses the
    same decision.
