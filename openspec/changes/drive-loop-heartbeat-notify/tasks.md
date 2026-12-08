## 1. Spec

- [ ] 1.1 Review the deltas in `specs/` against the main specs and run `openspec validate drive-loop-heartbeat-notify --strict`
- [ ] 1.2 After archiving, check that no main spec still names a `heartbeat` exit outcome (`rg -n 'heartbeat exit|exited on .heartbeat|outcome .heartbeat' openspec/specs`)
- [ ] 1.3 Fix the stale `Test:` references the archive keeps, which name e2e tests that no longer exist (`unattended_heartbeat_exits_with_summary`, `detached_unattended_run_completes_past_the_heartbeat`, `unattended_rebind_uses_the_recorded_broker_endpoint`): point them at the tests from section 4 or mark them unit-only

## 2. Drive loop

- [ ] 2.1 Remove `DriveOutcome::Heartbeat` and add `DriveOutcome::Interrupted` (label `interrupted`); update `label()`, the summary render and every match on the enum
- [ ] 2.2 Turn the heartbeat branch in `drive_loop_logged` into a notice: keep the fresh look, publish instead of `break`, and track the last-notice instant so the next notice is due one interval after the later of the last progress and the last notice
- [ ] 2.3 Track verify-now state from `deps.messages.poll_new()`: record each `orchestrator.verify-now` per branch (trigger, sha), and clear it on a later `agent.verified`, `agent.feedback` for that agent or an `agent.advanced-main` merging its branch
- [ ] 2.4 Add a pure `decide::heartbeat_notice(...)` that builds the `[drive] heartbeat:` text from minutes idle, the ref-derived merge state, the resolved phases, the tips and the unanswered verify-now set
- [ ] 2.5 Add a pure `decide::exit_announcement(...)` that builds the `[drive] loop exited: <outcome>` text with the `N/M branches merged` line and the teardown reason
- [ ] 2.6 Add a notice effect (for example `DriveEffect::PublishNotice`) applied through a new port, so a notice never joins `shell.escalations`, the manual-decision log or the learnings. Implement it in production as an `agent.question` from `ROOT_AGENT_ID` over `publish_to_broker_http`, with a warning on stderr on failure
- [ ] 2.7 Publish the exit announcement on every exit path before `summary.render()` is printed, bounded to about 5 seconds and using the session's recorded broker URL
- [ ] 2.8 Install a `SIGINT`/`SIGTERM`/`SIGHUP` handler for the loop process that sets an interrupt flag (follow the pattern in `src/commands/finish/rebase.rs`). Check the flag at the top of each tick and while sleeping (sleep in slices no longer than the poll interval); a second signal restores the default action and re-raises
- [ ] 2.9 Make sure an interrupted loop releases its drive-loop binding and that `run_drive_loop`'s caller exits non-zero for `interrupted`

## 3. Unit tests (fake clock, no tmux)

- [ ] 3.1 Rewrite `loop_exits_on_heartbeat_when_never_completing` as `heartbeat_publishes_a_notice_and_keeps_driving`: no progress for one interval publishes one notice, then a completion exits `completed`
- [ ] 3.2 `an_idle_wave_gets_one_notice_per_interval`: 5 s heartbeat, 17 s idle, exactly three notices
- [ ] 3.3 `heartbeat_notice_names_idle_agents_and_unanswered_verify_now`: two committed agents with verify-now and no verdict (the peer-4-poker shape); assert agents, tips, phases and verify-now SHAs in the text
- [ ] 3.4 `a_verdict_answers_the_verify_now`: table over `agent.verified`, `agent.feedback` and `agent.advanced-main`
- [ ] 3.5 Update the existing heartbeat tests (`branch_tip_movement_defers_the_heartbeat`, `an_unmoving_tip_lets_the_heartbeat_fire_from_the_start`, `a_phase_advance_defers_the_heartbeat`, `re_escalations_do_not_defer_the_heartbeat`, `a_tip_moved_by_the_loops_own_branch_refresh_is_not_progress`, `a_failing_tip_read_is_no_observation`, `a_fresh_look_defers_the_heartbeat_at_most_once_without_progress`) to assert when the first notice is published instead of when the loop exits. Their scenarios need a way to stop the loop, for example an injected interrupt after N ticks
- [ ] 3.6 Rename `a_heartbeat_takes_a_fresh_look_before_exiting` to `a_heartbeat_takes_a_fresh_look_before_notifying` and assert no notice and outcome `completed`
- [ ] 3.7 `a_heartbeat_notice_is_not_an_escalation` and `a_failed_heartbeat_notice_does_not_stop_the_loop`
- [ ] 3.8 `the_exit_is_announced_before_the_summary`, `every_outcome_is_announced_once` (table over all outcomes), `a_failed_exit_announcement_does_not_change_the_exit` and `the_exit_announcement_is_not_an_escalation`
- [ ] 3.9 `an_interrupt_ends_the_loop_at_the_next_tick`, `an_interrupted_loop_types_nothing_more` and `a_second_interrupt_ends_the_wind_down` (injected interrupt flag, fake clock)
- [ ] 3.10 Update `summary_keeps_a_heartbeat_outcome_and_still_reports_merge_truth` in `src/supervisor/drive/decide.rs` to use another non-completed outcome, and every other test that builds `DriveOutcome::Heartbeat`

## 4. End-to-end tests

- [ ] 4.1 Rename `unattended_rebinds_a_loop_to_a_live_session_after_heartbeat` to `unattended_rebinds_a_loop_to_a_live_session_after_an_interrupt`: end the first run with `SIGTERM`, assert `Unattended drive loop exited: interrupted` and a `[drive] loop exited: interrupted` line in the broker log, then re-bind at once
- [ ] 4.2 Add `unattended_heartbeat_notifies_and_keeps_running`: a detached run with a short `GIT_PAW_DRIVE_HEARTBEAT_MS` and idle agents, a `[drive] heartbeat` line in the broker log after two intervals, the child still running, then `SIGTERM`
- [ ] 4.3 Audit every `wait_child` in `tests/unattended_drive_e2e.rs` (`launched_then_idle_session`, the revive, recover and stale-recover tests, and any other run that has no completion) and end those runs with `SIGTERM` instead of waiting for a heartbeat exit
- [ ] 4.4 Run only `tests/unattended_drive_e2e.rs` and the drive-loop unit tests with `cargo nextest`

## 5. Docs and couplings

- [ ] 5.1 `src/config/broker.rs`: rewrite the `DEFAULT_WAVE_STALL_MINUTES` comment. The loop now notifies at 25 minutes and keeps running, so the broker's `stalled` flag at 30 minutes follows a notice the orchestrator has already had. Keep the value
- [ ] 5.2 `src/cli.rs` `start --unattended` help: drop "exits on the heartbeat"; say the loop publishes a heartbeat notice and keeps running, and that re-running the command re-binds after the loop ends or is interrupted
- [ ] 5.3 `src/supervisor/drive.rs` doc comments (`HEARTBEAT_INTERVAL`, `drive_loop`, `run_drive_loop`) and `src/commands/supervisor.rs` comments that list the heartbeat as an exit
- [ ] 5.4 `docs/src/user-guide/supervisor.md` (exit conditions, outcome list, re-attach), `docs/src/cli-reference.md` (lines about the heartbeat exit), `docs/src/configuration/README.md` and `docs/src/user-guide/coordination.md` (wave-stall reasoning), and `docs/src/user-guide/tiered-model-workflow.md`
- [ ] 5.5 CHANGELOG entry under the breaking-behaviour heading: `start --unattended` no longer returns after an idle interval

## 6. Skill and orchestrator context

- [ ] 6.1 `assets/agent-skills/orchestrator/SKILL.md` monitoring section: replace "Re-attach a drive loop after a heartbeat exit" with what to do on `[drive] heartbeat:` (act on the named agents, no reply) and on `[drive] loop exited:` (re-run `git paw start --unattended` when the outcome is not `completed` and the session is live)
- [ ] 6.2 Same file, drive-loop directive (between the `drive-loop-directive` markers, rendered into `.git-paw/AGENTS.local.md`): add a line naming both notices
- [ ] 6.3 Update `drive_loop_directive_region_is_byte_identical_to_ground_truth` and the other skill-text tests in `src/skills.rs`, and the sidecar check in `src/commands/supervisor.rs`
