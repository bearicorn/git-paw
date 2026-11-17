## 1. Teardown policy

- [ ] 1.1 `src/commands/purge.rs`: add `DirtyWorktreePolicy { Keep, Remove }`; `teardown` and `purge_with_prompt` take it; under `Keep`, check every entry with `git::uncommitted_files` (unreadable counts as dirty, git-paw-managed paths ignored as `remove` ignores them) before any kill or removal, and return the dirty entries without touching anything
- [ ] 1.2 `purge` passes `Remove` only when `force` or `confirmed`; `discard_session` passes `Keep`
- [ ] 1.3 `preview` prints the dirty-worktree block (branch, path, changed-file count, "will be lost") before the prompt; `purge --force` prints it too
- [ ] 1.4 `purge_stale`: run each stale session with `Keep` unless `--force`; print the skip block naming `git paw start` and `git paw purge --stale --force`; a skipped session does not change the exit code
- [ ] 1.5 `src/cli.rs`: `purge --help` and `long_about` say `--stale --force` also purges stale sessions with uncommitted work; update the CLI help test

## 2. Stale sessions are recovered

- [ ] 2.1 Delete `invalidate_if_stale` (`src/commands/purge.rs:180-227`) and its imports
- [ ] 2.2 `src/commands/start.rs` (`start`, `start_with_specs`) and `src/commands/supervisor.rs` (`supervisor`): drop the pre-step; when the receipt is stale per the cheap probe, print the recovery notice (session name, last seen, tmux session gone, recovering), then continue to `effective_status` and the existing revive/recover path
- [ ] 2.3 Confirm the MCP start tool (`src/mcp/tools/session.rs`) reaches the same path and reports the recovery outcome

## 3. Drive loop exits when its terminal session is gone

- [ ] 3.1 `src/supervisor/drive.rs`: `FileSessionInstanceGuard` reads terminal liveness through the `TerminalBackend` port after the receipt check; two consecutive `Stale` readings make it not-current with reason `TerminalGone`; `Alive`, `AgentsExited` and `Indeterminate` keep it current
- [ ] 3.2 Carry a torn-down reason from the guard (`TerminalGone`, receipt replaced, session stopped, binding revoked) to `DriveSummary::torn_down_reason`; print it under the outcome with the `git paw start --unattended` remedy for `TerminalGone`
- [ ] 3.3 The loop releases its binding on this exit, as on every exit; it does not write the session record

## 4. Tests (one or more per scenario)

- [ ] 4.1 Unit: `keep_policy_leaves_a_dirty_session_untouched`, `keep_policy_treats_an_unreadable_worktree_as_dirty`, `keep_policy_tears_down_a_clean_session` (session-state *Only a confirmed purge removes a worktree with uncommitted changes*)
- [ ] 4.2 E2E (`tests/session_stale_hygiene.rs`, isolated HOME and tmux socket): rewrite `start_with_stale_receipt_emits_notice_and_purges` as `start_recovers_a_stale_session_on_its_worktrees` (kill the test's tmux server; one dirty worktree, one no-commit branch; assert surfaces, file bytes, branches, `active`); add `start_on_a_stale_session_prints_the_recovery_notice` and `stale_recovery_ignores_the_launch_selection`
- [ ] 4.3 E2E: `purge_preview_lists_dirty_worktrees` (answer no through the PTY harness), `purge_stale_skips_a_session_with_uncommitted_work`; update `purge_stale_with_force_is_well_defined` to the new meaning (dirty stale session purged)
- [ ] 4.4 Drive loop unit tests through the fake terminal and clock: `a_gone_terminal_session_ends_the_loop_with_its_reason`, `a_single_gone_reading_does_not_end_the_loop`, `an_indeterminate_terminal_probe_does_not_end_the_loop`; while writing them, reproduce W1-08 (receipt replaced while the loop waits on a dead broker or hand-off) and bound any call that blocks past one poll interval
- [ ] 4.5 E2E (`tests/unattended_drive_e2e.rs`): `killing_the_tmux_server_ends_the_drive_loop`, `unattended_recovers_a_stale_session_then_drives`, `a_stale_rebind_supersedes_the_dead_loop`
- [ ] 4.6 Existing suites still pass unchanged: `purge_stale_*` scoping and liveness tests, `unattended_recovers_a_stopped_session_then_drives`, `stop_revokes_the_drive_loop_binding`

## 5. Docs

- [ ] 5.1 `docs/src/cli-reference.md`: `status` stale hint ("`git paw start` recovers it"), `purge` (dirty-worktree preview), `purge --stale` (skip and `--force`), `start` on a stale session
- [ ] 5.2 `docs/src/user-guide/session-lifecycle.md`: crash recovery ("tmux died → `git paw start`"; how to discard instead); drive-loop exit reasons in `docs/src/user-guide/supervisor.md`
- [ ] 5.3 `session-state` Purpose line: "`start` auto-invalidates stale receipts" becomes "`start` recovers stale sessions" at archive
- [ ] 5.4 CHANGELOG: behaviour change for `start` on a stale session and for `purge --stale --force`

## 6. Gates

- [ ] 6.1 Security and safety review per `.agents/skills/security-and-safety-review/SKILL.md` (destructive paths: every caller of `teardown`, `detach_worktree` and `git::remove_worktree`); record the outcome in the PR
- [ ] 6.2 `cargo fmt`, then `just lint`
- [ ] 6.3 `GIT_PAW_ALLOW_LIVE_SESSION=1 cargo test --no-fail-fast`, checking the real exit code (plain `cargo test --no-fail-fast` once `live-session-safe-tests` has landed)
- [ ] 6.4 `just deny`
- [ ] 6.5 `mdbook build docs/`
- [ ] 6.6 `openspec validate stale-session-recovery-safety --type change --strict`
- [ ] 6.7 Rebase over `session-state-locking` if it lands first (it edits `purge_with_prompt` and `invalidate_if_stale`)
