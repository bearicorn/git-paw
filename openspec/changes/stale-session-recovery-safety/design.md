## Context

Line references are at the HEAD of `feat/v0.21.0-specs` (`ca37be8`).

A session is *stale* when its receipt says `active` and `tmux has-session` says the terminal
session is gone (`session::DisplayStatus::from_receipt`, `src/session.rs:115-127`). A crash of
the whole tmux server makes every session on it stale at once. The broker host runs in a tmux
window, so it dies too.

Recovery already exists and is the right answer. `Session::effective_status`
(`src/session.rs:356-363`) maps `active` with a dead terminal to `Stopped`. A `Stopped` session
goes through `handle_existing_session` (`src/commands/start.rs:1208-1234`) to `revive_existing`
(`src/commands/start.rs:1125`), or, under `--unattended`, through `drive_existing`
(`src/main.rs:605-637`) to `revive_for_drive` (`src/commands/supervisor.rs:1070-1100`). Both
call `recover_session_detached` (`src/commands/recover.rs:102`), which rebuilds the panes on
the recorded worktrees and resumes each worker by its recorded CLI session id. Under
`--unattended`, `reattach_bind_mode` (`src/commands/supervisor.rs:1042-1048`) supersedes the
binding a stopped instance left behind.

A stale session never reaches that code. Each `start` path runs `invalidate_if_stale` first.

### Defects

| # | Defect | Evidence |
|---|---|---|
| 1 | `start` purges a stale session before it can recover it. | `invalidate_if_stale` is called first in `start` (`src/commands/start.rs:96-99`), `start_with_specs` (`src/commands/start.rs:649-652`) and `supervisor`, the `--unattended` path (`src/commands/supervisor.rs:396-399`). It returns `true` and the caller launches fresh. |
| 2 | The purge is unconfirmed. | `src/commands/purge.rs:194-227`: the confirmation closure always answers yes (`:216`) and `purge_with_prompt` is called with `force = true` (`:217-225`). |
| 3 | Teardown force-removes dirty worktrees. | `teardown` (`src/commands/purge.rs:662-716`) calls `detach_worktree` (`:341-378`) for every entry. That calls `git::remove_worktree`, which always passes `--force` (`src/git.rs:1194`, rationale at `:1211-1216`: "only called from purge, which is destructive by nature"). |
| 4 | The only warning is about branches. | `warn_unmerged` (`src/commands/purge.rs:601-657`) lists unmerged branches. Dirty worktrees are mentioned only as "including any uncommitted changes" (`:647-650`), and on the stale path nothing waits for an answer. |
| 5 | No-commit branches are deleted. | `retire_created_branch` (`src/commands/purge.rs:504-569`) deletes a created branch whose tip is contained in its base. A branch with no commits always is. Its worktree's uncommitted files go with it. |
| 6 | The UI promises self-heal. | `src/commands/status.rs:381-385` ("run 'git paw start' to self-heal"), `src/cli.rs:530-537`, `docs/src/cli-reference.md:512-515` ("the stale receipt is invalidated automatically before launching"). |
| 7 | `purge --stale` destroys dirty work without a prompt. | `purge_stale` (`src/commands/purge.rs:272-321`) auto-confirms (`:300`) and has no dirty check. `status` names it as the other remedy. |
| 8 | The drive loop ignores the terminal session. | The per-tick check (`src/supervisor/drive.rs:1425-1427`) asks only the instance guard. `FileSessionInstanceGuard::is_current` (`src/supervisor/drive.rs:2777-2788`) reads only the receipt. `BoundInstanceGuard` (`:2811-2825`) adds the binding. A failed pane listing is "no surfaces" (`:2827-2834`), so a dead server just makes every tick empty. The only exit left is the 25-minute heartbeat (`HEARTBEAT_INTERVAL`, `:107`). |

Defect 8 explains a loop that idles on a dead session. It does not fully explain W1-08, where
the loop was still alive after the new `start` replaced the receipt (which should have made
`is_current` false). See Open Questions.

The worktree-dirty check already exists: `git::uncommitted_files` (`src/git.rs:1352`), used by
`remove` (`src/commands/remove.rs:114-135`), which refuses a dirty worktree without `--force`.

## Goals / Non-Goals

**Goals:**
- `git paw start` on a stale session brings it back on its existing worktrees.
- No git-paw command removes uncommitted work unless the user confirmed that removal.
- A drive loop does not outlive its terminal session.
- `start --unattended` on a stale supervised session recovers it and drives it.

**Non-Goals:**
- Reconciling a missing worktree or a dead broker beyond what recovery already does
  (`session-state-reconciliation` owns that).
- A "start fresh and discard the old session" flag. `git paw purge` then `git paw start` does
  that, with the prompt.
- Changing `stop`, `pause`, or recovery of a `stopped` session.
- Changing branch retention rules. Branches with unmerged commits are kept, as today.
- Detecting a tmux server crash while it happens, or restarting the server.

## Decisions

### D1 — Stale is recovered, not invalidated
Delete `invalidate_if_stale`. The three call sites go straight to `effective_status`, which
already classifies stale as `Stopped`. Recovery then runs as it does for a stopped session.

Before recovery, `start` prints:

```
notice: session 'paw-x' was active but its tmux session no longer exists (last seen <t>);
        recovering it on its existing worktrees
```

The cheap probe (`session-state` *Liveness probe is cheap*) is unchanged: one `has-session`.

*Alternatives:*
- Keep the purge but ask first. A crash is the common case, and the answer is almost always
  "bring it back". An `--unattended` run has no one to ask.
- Mark the record `stopped` and refuse, pointing at `start` again. That is one more step for
  the same result.

### D2 — A dirty-worktree policy on teardown
`teardown` and `purge_with_prompt` take `DirtyWorktreePolicy`:

- `Keep`: before touching anything, check every entry with `git::uncommitted_files`. A dirty
  or unreadable worktree (the `remove` rule: unreadable counts as dirty) blocks the whole
  teardown. Nothing is killed or removed, and the call returns the dirty entries
  (`branch`, `path`, changed-file count) for the caller to report.
- `Remove`: today's behaviour.

`purge` uses `Remove` only when the user confirmed or passed `--force`. Every other caller
(`purge --stale` without `--force`, `discard_session`) uses `Keep`.

All-or-nothing keeps a simple rule: a worktree git-paw made is either in a session record or
gone. A partial teardown would leave a kept worktree with no record that `start` can recover.

*Alternative:* make `git::remove_worktree` itself refuse a dirty tree. That breaks the
confirmed `purge`, which must still be able to remove it.

### D3 — `purge --stale` skips stale sessions with uncommitted work
`purge --stale` never prompts, and it can sweep every repository (`--all-repos`). A stale
session with any dirty worktree is skipped and listed:

```
Skipped stale session 'paw-x': 2 worktree(s) have uncommitted changes:
  feat/a  /path/to/x-feat-a  (5 files)
Recover it with `git paw start`, or purge it anyway with `git paw purge --stale --force`.
```

`--stale --force` purges those too, with `Remove`. This changes the meaning of
`--stale --force`, which was documented as a no-op pairing. Nobody depends on a no-op.

### D4 — The `purge` preview names dirty worktrees
`preview` adds one block before the prompt:

```
Warning: 1 worktree(s) have uncommitted changes that will be lost:
  feat/a  /path/to/x-feat-a  (5 files)
```

The prompt's default stays "no".

### D5 — The drive loop probes the terminal session each tick
`FileSessionInstanceGuard` gains a terminal liveness read through the `TerminalBackend`
`liveness` port (`src/terminal/mod.rs:227`), after the receipt check.

- `Stale` (the session is gone) twice in a row: the guard returns not-current with reason
  `TerminalGone`.
- `Alive` or `AgentsExited`: current. `AgentsExited` is not "gone". The loop's own escalation
  handles dead panes.
- `Indeterminate`: current. A missing binary is not evidence that the session died.

Two ticks, not one, so a single misread during a server restart does not end the run. With
the default 15 s poll that is about 30 s.

The loop exits with outcome `session-torn-down` (no new variant). `DriveSummary` gains
`torn_down_reason: Option<String>`. The summary prints it under the outcome:

```
outcome: session-torn-down
reason:  tmux session 'paw-x' no longer exists — run `git paw start --unattended` to recover and drive it
```

The other torn-down causes get reasons too: "receipt replaced by a newer session",
"session stopped", "binding revoked or taken over".

The loop does not write the session record. The record stays `active`, `status` shows it
stale, and `start` recovers it (D1).

*Alternative:* a new `DriveOutcome::TerminalGone`. That adds an enum-variant ripple through
`label`, the summary and every exhaustive match for no gain. The reason line is what a human
reads.

### D6 — Re-binding after stale recovery
No new code. Once D1 lands, `supervisor` returns `DriveExisting` with effective status
`Stopped` for a stale session. `reattach_bind_mode` returns `Supersede`. `revive_for_drive`
recovers. The binding of the dead loop is superseded, and that loop, if still alive, exits on
its next tick through `BoundInstanceGuard`. This change adds the scenario and the e2e test.

## Risks / Trade-offs

- [A user wanted a stale session gone, and `start` now brings it back] → `git paw purge` then
  `git paw start`. The notice says it is recovering, so the outcome is not a surprise.
- [Recovery of a stale session fails, for example a worktree was deleted by hand] → recovery
  errors as it does for a stopped session, and nothing is removed. `git paw doctor` reports the
  drift once `session-state-reconciliation` lands.
- [A dirty check that errors blocks a sweep] → it blocks only that session, which is the safe
  direction. The skip message names the worktree, and `--force` overrides.
- [The per-tick probe adds one `tmux has-session` per tick] → about one process per 15 s.
- [Two-tick confirmation delays the exit] → about 30 s, against 25 minutes today.

## Migration Plan

1. Teardown policy (D2) with unit tests. No caller changes yet.
2. `purge` preview and `purge --stale` dirty handling (D3, D4).
3. Delete `invalidate_if_stale`; stale goes to recovery (D1). Rewrite the stale e2e test.
4. Drive-loop liveness exit and reason (D5); the re-bind e2e (D6).
5. Docs and help text.

Rollback is a revert. No persisted format changes.

## Open Questions

1. **Why was the W1-08 loop still running after the receipt was replaced?** The new `start`
   deleted the receipt and wrote one with a new `created_at`, so `is_current` should have
   failed on the next tick. Candidates: the loop was blocked in a call that waits on the dead
   server or the dead broker (a status fetch, a hand-off drain at `drain_handoff`,
   `src/supervisor/drive.rs:1698-1722`), or the replaced receipt landed within the same second.
   Task 4.4 reproduces this. If a blocking call is found, bound it in this change.
2. **Should `git paw purge --force` also skip dirty worktrees?** This change says no: `--force`
   is the explicit, documented destructive form, and the preview still prints the dirty list.
   Review may want `--force` to require a second flag for dirty work.
