# Design

## Context

See proposal.md, "Why". This document is the audit the tasks ask for (1.1–1.3) and the plan the
test moves follow (section 3).

**Timings.** Times below are each test binary's wall time from one full `cargo test` run on the
maintainer's machine, binaries run one after another (`.git-paw/tmp/suite-timings.txt`). Summed,
the suite takes 3,407 s (57 min) that way: 145 s for the unit tests in the crate, 2,893 s for the
139 `tests/` files in scope and 368 s for the other `tests/` files.

**Scope.** A `tests/` file is in scope when it starts tmux (`TmuxTestEnv`, `Command::new("tmux")`,
`create_detached_session`, a `tmux(&[..])` call) or runs the built binary (`cargo_bin`,
`CARGO_BIN_EXE_git-paw`). 139 files match; the proposal's 151 was an earlier, looser count. Three
matches are false positives (`sweep_sh_roster_resolution.rs` and `sweep_sh_approve_options.rs`
already use a fake `tmux` on `PATH`; `home_xdg_override_conventions.rs` only scans source text).

**Fakes already in place.** `src/terminal/fake.rs` has `FakeBackend`, which implements the
`TerminalBackend` port, records each operation and answers reads from a script. Unit tests in
`src/commands/{add,remove,start,launch,send,recover,pane,…}.rs` already use it.
`src/supervisor/drive.rs` has a `Clock` trait with a `FakeClock`, plus `PaneCapture` and
`PaneEnumerator` fakes. Task 3.2 therefore adds no new fake; it only threads the backend through
the command entry points that still build their own (see Decisions).

## Goals / Non-Goals

**Goals:**

- Each command keeps one or two end-to-end tests of its normal path against real tmux and the
  real binary.
- Every other test in scope becomes a unit test over a pure function, a test over `FakeBackend`
  and the fake clock, a helper-script test without tmux or the binary, or a merge into a test that
  already covers it.
- Coverage stays at or above 80% after each batch.

**Non-Goals:**

- Changing any behaviour of `git-paw`. Production changes are limited to extracting pure functions
  and passing the terminal backend in.
- Moving the out-of-scope `tests/` files (no tmux, no binary), even slow ones such as
  `slugify_parity.rs` (120 s). They are left as they are.
- Fixing the five flake entries this plan does not move (see Flake register).

## Decisions

### Verdicts

Every test in scope gets one verdict:

| Verdict | Meaning | Tests |
|---|---|--:|
| Keep | The command's normal-path end-to-end test; stays in `tests/` | 66 |
| Unit | Decision logic; becomes a unit test over a named pure function, existing or extracted | 465 |
| Fake | Orchestration; becomes a test over `FakeBackend` and/or the fake clock, in-process | 178 |
| Merge | Already covered; deleted, or folded into the named target as a table row | 186 |
| Script | Tests a bundled shell helper (`broker.sh`, `sweep.sh`); stays a script test but drops real tmux and the binary | 146 |
| Leave | Starts no tmux and runs no binary after all (source audits, library calls on real git) | 83 |

The 66 Keep tests are an upper bound: where a batch finds two Keep tests covering the same command
path, it merges them.

### Pass the terminal backend into the command entry points

Most Fake verdicts call a command in-process. Today several entry points build
`TmuxBackend::new()` themselves: `add` (src/commands/add.rs), `remove` (src/commands/remove.rs),
`start`, `launch_spec_session`, `restart_from_pause_detached` (src/commands/start.rs),
`recover_session_detached` (src/commands/recover.rs), status liveness
(src/commands/helpers.rs), `broker_host` (src/commands/broker_host.rs), and `pause`, `stop`,
`status`, `purge_stale`, `resolve_attach_session_name`. Each gets a `*_with(backend: &dyn
TerminalBackend, …)` variant that the public function calls with `TmuxBackend::new()`, the way
`finish::finish_with` already works.

Alternative considered: a process-wide backend override (an environment variable or global) that
the binary reads. Rejected: it keeps the tests spawning the binary and reaches production code
paths only tests use.

### Start and recover tests stay end-to-end

`start`, `launch_spec_session`, `restart_from_pause_detached` and `recover_session_detached` cannot
yet run in-process over `FakeBackend`, for two reasons. They read and write the session store and
the global config under `HOME` (`crate::dirs`), so a test could not run in parallel with others
without a passed-in sessions and config directory. They also wait for the broker host to answer
over HTTP before they go on, and no probe can be swapped for a test one. About 78 Fake verdicts
need one of these paths (about 420 s today, mostly in `start_spec_launch_parity_integration.rs`,
`broker_first_launch_e2e.rs`, `broker_verdict_authority_e2e.rs` and
`worker_resume_recovery_e2e.rs`). Those tests stay end-to-end. Each batch moves only their pure
decisions into unit tests and merges end-to-end tests that cover the same path.

Follow-up work, outside this change, adds the two seams: a sessions and config directory passed
into these entry points, and a broker-readiness probe the caller can replace. The remaining
start/recover Fake verdicts move once those seams exist.

### Helper-script tests stop installing through the binary

Script tests run `git paw init` only to get the helper scripts into a temp repo, and put the
binary on `PATH` only so `git paw __authority` / `__pane` / `__prompt-profile` / `__broker-url`
answer. They switch to `helpers::packages::install_helper` (as `sweep_sh_live_gate_parity.rs`
already does) and a small `git` shim answering those subcommands (as `sweep_sh_targets.rs`
already does). Where a test's subject *is* the subcommand, it keeps the binary.

### Batches by command

Section 3 moves tests in this order; the files named are the main ones, and the time covers every file in the batch, largest saving first. Each batch is one commit and keeps
coverage at or above 80%.

| Batch | Files | Time now (s) |
|---|---|--:|
| 1. add / remove | `add_remove_e2e.rs`, `session_lock_concurrency.rs`, `remove_last_pane_e2e.rs`, `json_output_contract.rs` | 514 |
| 2. start and grid | `configurable_grid_e2e.rs`, `broker_first_launch_e2e.rs`, `start_*`, `e2e_start_root_packages.rs`, `cli_launch_identity_e2e.rs`, `no_color_session_e2e.rs` | 558 |
| 3. supervisor / unattended | `unattended_drive_e2e.rs`, `e2e_supervisor_*`, `attended_no_approver_e2e.rs`, `broker_verdict_authority_e2e.rs` | 402 |
| 4. helper scripts | `helper_publish_contract.rs`, `sweep_sh_*`, `wire_script_parity.rs`, `sweep_verdict_authority.rs` | 552 |
| 5. broker host, pause, stop, recover | `broker_host*_e2e.rs`, `pause_e2e.rs`, `worker_resume_recovery_e2e.rs`, `emptied_session_refill_e2e.rs` | 195 |
| 6. doctor, delegate, the rest | `doctor*_e2e.rs`, `agent_pane_liveness_e2e.rs`, `delegate_e2e.rs`, `selftest_e2e.rs`, every remaining file | 673 |

### Expected suite time

Estimated per file as (Keep share × file time) + (Script share × file time × ½, for dropping the
per-test `git paw init`) + Leave share, plus a small cost for the new unit and fake tests:

| Part | Now (s) | Expected (s) |
|---|--:|--:|
| Unit tests in the crate (+ moved tests) | 145 | ~175 |
| In-scope `tests/` files | 2,893 | ~885 (Keep ~176, start/recover Fake ~420, Script ~250, Leave ~38) |
| Other `tests/` files | 368 | 368 |
| **Total, binaries one after another** | **3,407 (57 min)** | **~1,430 (24 min)** |

The start/recover Fake share stays end-to-end (see "Start and recover tests stay end-to-end"),
less what merges remove. The Keep share is proportional, so it understates the fixed per-test cost
of a real tmux session; 4.1 records the measured figure.

### Flake register

Of the 19 entries in `tests/known_flakes.toml`, 14 leave the register as their tests move:

| Entry | Verdict |
|---|---|
| `add_remove_e2e.rs::paused_add_holds_its_entry_point_and_the_restart_submits_both` | Fake |
| `add_remove_e2e.rs::add_no_rebase_on_a_dirty_worktree_prints_no_notice` | Unit |
| `broker_host_e2e.rs::bind_failure_exits_instead_of_looping` | Unit |
| `broker_host_e2e.rs::dashboard_starts_and_stops_cleanly_with_a_live_broker` | Fake |
| `e2e_supervisor_stop.rs::stop_revokes_the_drive_loop_binding` | Fake |
| `session_lock_concurrency.rs::remove_preserves_a_pause_recorded_while_it_waits` | Fake |
| `sweep_sh_stuck_detection.rs::permission_prompt_with_stale_heartbeat_publishes_stuck` | Script |
| `sweep_sh_stuck_detection.rs::each_shape_dedups_per_agent_and_shape` | Script |
| `sweep_sh_answer_advanced_main.rs::answer_publishes_an_agent_answer_to_the_recipient` | Script |
| `sweep_sh_conflict_ack.rs::conflict_ack_publishes_a_tagged_feedback_to_both_agents` | Script |
| `delegate_e2e.rs::timeout_kills_the_process_group` | Fake |
| `delegate_e2e.rs::an_orphaned_delegate_group_counts_until_its_deadline_then_is_killed` | Unit |
| `unattended_drive_e2e.rs::unattended_reports_escalated_for_review_when_branch_unmerged` | Merge |
| `agent_pane_liveness_e2e.rs::doctor_warns_that_the_agent_panes_exited_with_the_start_remedy` | Merge |

A Script test that stays in `tests/` leaves the register only under its existing rule: every
wait polls its condition, and ten consecutive parallel runs pass, recorded in the commit.

Five entries stay: `unattended_drive_e2e.rs::unattended_reports_completed_when_branch_is_merged`
(Keep; its fixture should commit before launch, then it follows the register's rule), the two
`tests/helpers/mod.rs` reaper entries and the two `src/broker/watcher.rs` entries (not in scope).

## Outcome of section 3

Against `feat/v0.22.0-specs`, `tests/` holds 236 fewer test functions (1,759 to 1,523), `src/`
23 more unit tests, and the moves delete about 11,100 lines of test code. Measured file times
(single runs, machine under load) include `add_remove_e2e.rs` 482 s to about 290 s,
`configurable_grid_e2e.rs` 238 s to 108 s, `unattended_drive_e2e.rs` 204 s to about 120 s,
`sweep_sh_live_gate_parity.rs` 77 s to 11 s and `selftest_e2e.rs` 49 s to 11 s. 4.1 records the
full-suite figure.

Where the batches differ from the per-test appendix:

- Fake verdicts that need `start`, `launch_spec_session`, `restart_from_pause_detached` or
  `recover_session_detached` stay end-to-end (see "Start and recover tests stay end-to-end").
  Their pure decisions moved: `recovery_broker_config` and `restamped_broker_log_path`
  (src/commands/recover.rs), `select_stale` (src/commands/purge.rs), `agent_fallback`
  (src/commands/supervisor.rs), `refuse_root_identity` / `locate_agent` /
  `refuse_uncommitted_work` (src/commands/remove.rs), `rebase_choice` / `check_add_cap` /
  `add_grid` (src/commands/add.rs), plus unit tests over existing functions.
- Where several end-to-end tests ran the same launch, they were folded into one launch with the
  union of their assertions rather than moved (NO_COLOR, approval flags, CLI identity, stale
  recovery, verdict-authority confinement and branch-guard feedback).
- Unit and Merge verdicts on tests that start no tmux and run the binary once (about 0.5 s each:
  most of `json_output_contract.rs`, `e2e_tests.rs`, `doctor_e2e.rs`, `cli_init_*`, `finish_*`
  outside the plan rows) were left where moving them would need a new seam for no time saved.
- Script tests that ran `git paw init` only to install a helper install it from the bundled
  registry instead. `sweep_sh_conflict_ack.rs` keeps the real binary for `__authority`, so the
  real credential path stays covered.
- `attended_no_approver_e2e.rs` is deleted: it slept 20 s to show a deleted thread sends
  nothing. `broker_host_e2e.rs`'s dashboard test is deleted as a duplicate of
  `dashboard_opt_in_e2e.rs`'s live-broker test; its exit-status check is not carried over.

Flake register: 11 of the 14 planned entries left. Still registered:
`add_remove_e2e.rs::paused_add_holds_its_entry_point_and_the_restart_submits_both` (a
restart-from-pause test, so it stays end-to-end), `session_lock_concurrency.rs::remove_preserves_a_pause_recorded_while_it_waits`
(its wait budget is now 30 s, but 1 of 10 loaded runs still failed), and
`delegate_e2e.rs::timeout_kills_the_process_group` (process-group handling needs real processes).
Removed entries record their ten-run evidence in their commits; those runs put two or three test
binaries in parallel, not the full suite.

## Risks / Trade-offs

- [A moved test stops covering code only the real binary reaches, and coverage drops] → each
  batch checks coverage before it commits; a drop below 80% keeps the end-to-end test.
- [Fake tests pass while real tmux disagrees with `FakeBackend`] → the Keep tests and the real
  tmux adapter smoke tests in `terminal_service_surface.rs` cover the real backend.
- [The verdicts were made by reading the code, not by running each test] → each batch re-reads
  its tests before moving them, and a test whose verdict turns out wrong is reported in that
  batch's commit, not silently kept.
- [Dropping the Linux test job loses the non-instrumented Linux build] → the `Lint` and `MSRV`
  jobs still build every target on Linux.

## Migration Plan

CI changes land first (section 2). Test batches land one commit each in the order above; any
batch can be reverted on its own because it only touches its own tests and the seams it adds.

## Audit by file

All 139 files in scope, slowest first. Counts are tests per verdict.

| File | Tests | Time (s) | Keep | Unit | Fake | Merge | Script | Leave |
|---|--:|--:|--:|--:|--:|--:|--:|--:|
| `add_remove_e2e.rs` | 41 | 482.3 | 2 | 23 | 13 | 3 |  |  |
| `configurable_grid_e2e.rs` | 14 | 238.4 |  | 11 | 3 |  |  |  |
| `unattended_drive_e2e.rs` | 21 | 204.4 | 1 | 3 | 8 | 9 |  |  |
| `helper_publish_contract.rs` | 25 | 140.3 |  |  |  | 5 | 20 |  |
| `start_spec_launch_parity_integration.rs` | 14 | 94.4 | 1 | 3 | 10 |  |  |  |
| `sweep_sh_stuck_detection.rs` | 15 | 83.7 |  |  |  |  | 15 |  |
| `sweep_sh_live_gate_parity.rs` | 3 | 77.3 |  | 1 |  |  | 2 |  |
| `broker_first_launch_e2e.rs` | 8 | 76.8 |  |  | 8 |  |  |  |
| `no_color_session_e2e.rs` | 7 | 74.1 |  | 3 | 2 | 2 |  |  |
| `dashboard_opt_in_e2e.rs` | 13 | 64.8 | 2 | 6 | 3 | 2 |  |  |
| `broker_verdict_authority_e2e.rs` | 10 | 60.9 | 1 |  | 7 | 1 | 1 |  |
| `broker_host_lifecycle_e2e.rs` | 19 | 57.6 | 4 | 5 | 7 | 3 |  |  |
| `selftest_e2e.rs` | 7 | 48.9 | 1 | 4 |  | 2 |  |  |
| `session_orchestration_robustness_e2e.rs` | 4 | 46.0 | 2 | 1 |  | 1 |  |  |
| `sweep_sh_approve.rs` | 8 | 45.6 |  |  |  | 2 | 6 |  |
| `e2e_supervisor_launch.rs` | 9 | 43.9 | 1 | 8 |  |  |  |  |
| `broker_host_e2e.rs` | 16 | 40.7 | 2 | 2 | 4 | 4 |  | 4 |
| `e2e_supervisor_stop.rs` | 3 | 39.1 | 1 | 1 | 1 |  |  |  |
| `worktree_helper_provisioning.rs` | 5 | 37.0 |  |  | 4 | 1 |  |  |
| `worker_resume_recovery_e2e.rs` | 8 | 35.3 | 1 | 2 | 5 |  |  |  |
| `doctor_e2e.rs` | 46 | 33.1 | 1 | 15 |  | 23 |  | 7 |
| `emptied_session_refill_e2e.rs` | 6 | 32.2 |  | 4 | 2 |  |  |  |
| `pause_e2e.rs` | 8 | 28.7 | 1 | 1 | 6 |  |  |  |
| `attended_no_approver_e2e.rs` | 1 | 27.5 |  |  | 1 |  |  |  |
| `sweep_verdict_authority.rs` | 15 | 27.2 |  |  |  |  | 15 |  |
| `discovery_file_pane_indices.rs` | 5 | 24.7 | 2 |  | 3 |  |  |  |
| `sweep_sh_targets.rs` | 15 | 24.1 |  |  |  |  | 15 |  |
| `wire_script_parity.rs` | 1 | 23.7 |  |  |  |  | 1 |  |
| `cli_setup_launch_guards.rs` | 5 | 22.7 |  | 1 | 2 | 2 |  |  |
| `sweep_sh_answer_advanced_main.rs` | 5 | 21.8 |  | 1 |  |  | 4 |  |
| `session_stale_hygiene.rs` | 14 | 21.5 | 1 | 9 | 1 | 3 |  |  |
| `cli_launch_identity_e2e.rs` | 7 | 20.7 |  | 6 | 1 |  |  |  |
| `e2e_supervisor_approval_flags.rs` | 4 | 20.3 |  | 3 | 1 |  |  |  |
| `broker_repo_identity_e2e.rs` | 13 | 19.3 | 1 | 5 | 6 | 1 |  |  |
| `sweep_sh_conflict_ack.rs` | 3 | 17.4 |  |  |  |  | 3 |  |
| `worker_operator_isolation_e2e.rs` | 3 | 15.3 |  | 2 | 1 |  |  |  |
| `terminal_output_guard.rs` | 6 | 15.3 |  |  |  | 2 |  | 4 |
| `sweep_sh_per_pane_profile.rs` | 6 | 15.2 |  | 1 |  |  | 5 |  |
| `agent_pane_liveness_e2e.rs` | 4 | 15.1 |  | 2 |  | 2 |  |  |
| `e2e_start_root_packages.rs` | 5 | 14.4 |  | 4 |  | 1 |  |  |
| `e2e_tests.rs` | 32 | 14.0 | 4 | 11 | 2 | 15 |  |  |
| `sweep_sh_status_publish.rs` | 5 | 13.9 |  |  |  |  | 5 |  |
| `start_dirty_rebase_e2e.rs` | 6 | 13.4 |  | 4 | 1 | 1 |  |  |
| `doctor_session_e2e.rs` | 10 | 12.7 | 1 | 5 | 4 |  |  |  |
| `session_logging_capture_integration.rs` | 2 | 12.3 |  |  | 1 | 1 |  |  |
| `sweep_sh_delivery.rs` | 9 | 12.3 |  |  |  |  | 9 |  |
| `finish_queue_e2e.rs` | 22 | 11.7 | 2 | 3 | 15 | 2 |  |  |
| `json_output_contract.rs` | 18 | 11.3 | 2 | 11 | 3 | 2 |  |  |
| `supervisor_reattach_integration.rs` | 2 | 10.5 |  | 1 | 1 |  |  |  |
| `session_lock_concurrency.rs` | 10 | 10.5 |  | 5 | 3 |  |  |  |
| `remove_last_pane_e2e.rs` | 3 | 9.8 |  |  | 1 | 2 |  |  |
| `cli_supervisor_non_tty.rs` | 2 | 9.6 |  | 1 |  | 1 |  |  |
| `mcp_lifecycle_e2e.rs` | 5 | 9.5 | 1 | 3 | 1 |  |  |  |
| `start_resume_summary_e2e.rs` | 3 | 9.3 |  | 1 | 2 |  |  |  |
| `cli_supervisor_no_config.rs` | 2 | 9.3 |  | 2 |  |  |  |  |
| `sweep_sh_roster_resolution.rs` | 6 | 9.2 |  |  |  |  | 6 |  |
| `sweep_sh_approve_claim.rs` | 5 | 9.2 |  |  |  |  | 5 |  |
| `cli_init_orchestrator_export.rs` | 16 | 9.1 | 1 | 14 | 1 |  |  |  |
| `finish_e2e.rs` | 27 | 9.0 | 1 | 4 | 15 | 7 |  |  |
| `worktree_command_isolation.rs` | 3 | 8.8 |  |  |  | 3 |  |  |
| `prompt_profile_cli_swap_e2e.rs` | 1 | 8.8 |  |  | 1 |  |  |  |
| `agent_id_collision_e2e.rs` | 5 | 8.6 |  |  | 4 | 1 |  |  |
| `sweep_sh_session_discovery.rs` | 2 | 8.5 |  |  |  |  | 2 |  |
| `sweep_sh_approve_options.rs` | 6 | 8.3 |  |  |  |  | 6 |  |
| `prompt_profile_security_boundary.rs` | 5 | 8.1 |  | 1 |  |  | 4 |  |
| `sweep_sh_startup_cost.rs` | 4 | 7.9 |  |  |  |  | 4 |  |
| `recover_integration.rs` | 2 | 7.4 | 1 |  | 1 |  |  |  |
| `start_force_integration.rs` | 10 | 7.3 | 1 | 5 |  | 4 |  |  |
| `cli_prompt_matrix.rs` | 16 | 7.3 | 1 | 8 |  | 4 |  | 3 |
| `start_tracked_generated_e2e.rs` | 1 | 7.2 |  |  | 1 |  |  |  |
| `attach_e2e.rs` | 2 | 6.5 | 1 | 1 |  |  |  |  |
| `skill_user_override_launch_e2e.rs` | 1 | 6.5 |  | 1 |  |  |  |  |
| `broker_url_discovery.rs` | 3 | 6.5 |  |  |  |  | 3 |  |
| `rebase_integration.rs` | 2 | 6.4 |  | 1 | 1 |  |  |  |
| `e2e_supervisor_returns.rs` | 1 | 5.8 | 1 |  |  |  |  |  |
| `sweep_sh_tmux_fallback.rs` | 3 | 4.8 |  |  |  |  | 3 |  |
| `per_cli_fragment_sidecar_e2e.rs` | 1 | 4.6 |  | 1 |  |  |  |  |
| `delegate_e2e.rs` | 12 | 4.6 | 2 | 8 | 1 | 1 |  |  |
| `cli_setup_e2e.rs` | 26 | 4.6 | 2 | 8 | 2 | 14 |  |  |
| `cli_init_installs_packages.rs` | 8 | 4.5 | 1 | 7 |  |  |  |  |
| `worktree_shared_deps.rs` | 10 | 4.4 |  |  | 2 |  |  | 8 |
| `mcp_spec_authoring.rs` | 31 | 4.4 | 1 | 26 |  | 4 |  |  |
| `worktree_lifecycle_hooks.rs` | 11 | 4.3 |  |  | 3 | 8 |  |  |
| `approval_level_truth_e2e.rs` | 14 | 4.1 |  | 13 |  | 1 |  |  |
| `mcp_e2e.rs` | 25 | 3.8 | 1 | 15 |  |  |  | 9 |
| `cli_init_upgrade.rs` | 4 | 3.6 |  | 1 |  | 3 |  |  |
| `authority_cli.rs` | 6 | 3.6 | 1 | 5 |  |  |  |  |
| `doctor_sandbox_check.rs` | 7 | 3.5 |  | 7 |  |  |  |  |
| `worktree_env_provisioning.rs` | 6 | 3.4 |  |  | 1 |  |  | 5 |
| `from_specs_launch_fixes_integration.rs` | 5 | 3.2 |  | 3 |  | 2 |  |  |
| `stop_confirmation_test.rs` | 2 | 3.1 | 1 |  |  | 1 |  |  |
| `init_interactive_specs.rs` | 4 | 3.1 | 1 | 3 |  |  |  |  |
| `cli_recover_cwd.rs` | 1 | 3.0 | 1 |  |  |  |  |  |
| `cross_format_spec_selection.rs` | 8 | 2.9 |  | 5 |  | 3 |  |  |
| `broker_sh_session_discovery.rs` | 1 | 2.8 |  |  |  |  | 1 |  |
| `status_wave_e2e.rs` | 4 | 2.8 |  | 4 |  |  |  |  |
| `cli_resolution_integration.rs` | 4 | 2.8 | 1 | 3 |  |  |  |  |
| `supervisor_integration.rs` | 8 | 2.5 | 1 | 6 |  | 1 |  |  |
| `test_isolation_e2e.rs` | 10 | 2.5 |  |  |  |  | 10 |  |
| `config_check_e2e.rs` | 15 | 2.5 | 1 | 12 |  | 2 |  |  |
| `speckit_wave_e2e.rs` | 4 | 2.4 |  | 1 |  | 3 |  |  |
| `cli_init_writes_coordination_tables.rs` | 3 | 2.4 |  | 2 |  | 1 |  |  |
| `sweep_sh_broker_window.rs` | 1 | 2.2 |  |  |  |  | 1 |  |
| `supervisor_specs_cli_resolution_integration.rs` | 3 | 2.1 |  | 3 |  |  |  |  |
| `cli_provider_dry_run.rs` | 5 | 2.0 |  | 4 |  |  |  | 1 |
| `start_mode_flags_e2e.rs` | 5 | 1.9 |  | 5 |  |  |  |  |
| `command_library.rs` | 7 | 1.9 |  | 3 | 4 |  |  |  |
| `skill_package_registry.rs` | 11 | 1.9 | 1 | 9 |  | 1 |  |  |
| `init_config_backfill_e2e.rs` | 4 | 1.8 |  |  |  | 3 |  | 1 |
| `default_branch_fallback_integration.rs` | 1 | 1.7 |  | 1 |  |  |  |  |
| `cmd_golden_output.rs` | 10 | 1.6 |  | 4 | 6 |  |  |  |
| `broker_first_grid_layout.rs` | 2 | 1.6 |  | 1 |  | 1 |  |  |
| `status_json_cli_session_id.rs` | 3 | 1.5 | 1 | 2 |  |  |  |  |
| `specs_supervisor_filter_matrix.rs` | 18 | 1.5 |  | 18 |  |  |  |  |
| `boot_block_integration.rs` | 2 | 1.5 |  | 1 | 1 |  |  |  |
| `config_v2_warnings.rs` | 10 | 1.4 | 1 | 8 |  | 1 |  |  |
| `cli_init_writes_sweep_script.rs` | 3 | 1.4 |  | 2 |  | 1 |  |  |
| `mcp_worktree_session_lookup.rs` | 2 | 1.3 | 1 | 1 |  |  |  |  |
| `deprecated_auto_approval_tables_e2e.rs` | 2 | 1.3 |  |  |  | 2 |  |  |
| `no_supervisor_flag_integration.rs` | 2 | 1.3 |  | 1 |  | 1 |  |  |
| `cli_tests.rs` | 24 | 1.1 |  | 4 |  | 13 |  | 7 |
| `agent_profiles_e2e.rs` | 5 | 1.0 |  | 4 | 1 |  |  |  |
| `cli_init_writes_broker_script.rs` | 2 | 1.0 |  |  |  | 2 |  |  |
| `cli_init_writes_docs_fetch_script.rs` | 2 | 1.0 |  | 1 |  | 1 |  |  |
| `production_panic_free.rs` | 6 | 0.9 |  | 2 |  |  |  | 4 |
| `cli_init_writes_common_script.rs` | 2 | 0.9 |  | 1 |  | 1 |  |  |
| `terminal_port_audit.rs` | 8 | 0.9 |  |  |  |  |  | 8 |
| `status_json_usage.rs` | 11 | 0.8 |  | 11 |  |  |  |  |
| `ci_workflow_conventions.rs` | 4 | 0.7 |  |  |  |  |  | 4 |
| `terminal_service_surface.rs` | 3 | 0.6 | 3 |  |  |  |  |  |
| `cli_unavailable_markers_profile_parity.rs` | 1 | 0.6 |  | 1 |  |  |  |  |
| `delegate_role_packages.rs` | 7 | 0.5 |  | 6 |  | 1 |  |  |
| `session_schema_version_e2e.rs` | 5 | 0.5 |  | 2 |  | 1 |  | 2 |
| `broker_integration.rs` | 21 | 0.3 |  | 21 |  |  |  |  |
| `approvals_integration.rs` | 9 | 0.3 | 1 | 8 |  |  |  |  |
| `home_xdg_override_conventions.rs` | 14 | 0.2 |  |  |  |  |  | 14 |
| `prompt_profile_threading.rs` | 10 | 0.1 |  | 8 |  |  |  | 2 |
| `completions_e2e.rs` | 3 | 0.0 | 1 | 2 |  |  |  |  |
| `config_versioning.rs` | 8 | 0.0 | 1 | 6 |  | 1 |  |  |

## Audit by test

Per-test verdicts and targets, by file. FB is `FakeBackend`, FC the fake clock.

#### tests/add_remove_e2e.rs — 41 tests, 482.28s
- keep 2 (add normal path, remove normal path), unit 23, fake 13, merge 3
- known flakes: paused_add_holds_its_entry_point_and_the_restart_submits_both, add_no_rebase_on_a_dirty_worktree_prints_no_notice
- add_attaches_pane_and_registers_agent → KEEP — add normal path (also exercises start --supervisor)
- remove_clean_agent_detaches_and_updates_session → KEEP — remove normal path
- remove_supervisor_is_refused_with_stop_hint → UNIT — the refusal comes before any IO; extract `refuse_root_identity(branch)` from remove::detach_agent (src/commands/remove.rs) over surface::is_root_identity
- add_without_active_session_errors → UNIT — refusal table over add::resolve_add / preview_add (src/commands/add.rs) with an empty session store
- remove_keeps_a_created_branch_that_has_unmerged_commits, remove_deletes_a_created_branch_that_is_fully_merged (x2) → UNIT — extract `branch_fate(branch_created, merged, tip)` from purge::detach_worktree (src/commands/purge.rs:435); the git probes are already unit-tested in git.rs (branch_is_merged_into)
- remove_dirty_refuses_then_keep_worktree_succeeds, remove_refuses_a_worktree_whose_status_cannot_be_read, remove_just_started_clean_agent_succeeds_without_force, remove_refuses_genuine_edit_and_hides_managed_files (x4) → UNIT — extract `removal_blockers(status: Result<Vec<String>>, worktree, force, keep_worktree)` from remove::detach_agent; agents::is_managed_path is already unit-tested
- remove_nonexistent_branch_lists_live_agents → UNIT — extract `locate_agent(&Session, branch)` (src/commands/remove.rs), which carries the "Live agents:" error text
- add_to_paused_session_holds_prompt_for_resume → FAKE — add::attach_new_agent on a paused session over FakeBackend: pending_boot_prompt is recorded and no SendText goes out
- paused_add_holds_its_entry_point_and_the_restart_submits_both → FAKE — held fields recorded over FakeBackend, and the restart is tested via entry_points::submit_entry_points_with with a fake EntryPointClock (src/commands/entry_points.rs); this removes the flaky probe-log wait
- a_receipt_without_a_held_entry_point_restarts_unchanged → FAKE — recover over FakeBackend with a legacy receipt (same harness as src/commands/recover.rs::a_task_less_bare_worker_is_prefilled_not_submitted)
- add_preserves_existing_pane_current_paths → FAKE — no Relaunch/SendText on existing surfaces (FakeBackend::operations_on); the `split-window -c` shape belongs in src/tmux/tests.rs
- add_from_spec_resolves_and_attaches → FAKE — add --from-spec over FakeBackend; spec resolution is already unit-tested in src/specs
- add_attaches_to_a_bare_grid_session, add_attaches_to_a_brokerless_grid_session, add_still_works_on_a_supervised_session_saved_without_a_layout (x3) → UNIT — target index from helpers::agent_pane_offset + SessionLayout::of/is_legacy_tiled (src/commands/helpers.rs:35, src/surface.rs); placement is already faked in add.rs tests
- remove_detaches_from_a_bare_grid_session → FAKE — remove::close_agent_surface over FakeBackend (Layout/ReflowRows ops); needs the backend parameter
- adding_past_the_agent_cap_is_rejected_without_creating_anything → UNIT — SurfaceLayout::check_cap (src/surface.rs:127); also show that resolve_add calls it before create_worktree (FakeBackend has no ops)
- an_earlier_tiled_bare_session_is_refused_without_mutating_anything → UNIT — SessionLayout::is_legacy_tiled + helpers::legacy_tiled_layout_unsupported (src/commands/helpers.rs:471)
- a_seven_agent_bare_start_puts_every_agent_in_its_own_pane, a_seven_agent_brokerless_start_puts_every_agent_in_its_own_pane (x2) → FAKE — helpers::fill_session_grid over FakeBackend: the launch command for agent i lands on surface offset+i; geometry is already unit-tested (surface.rs layout_for_*)
- a_bare_start_gives_its_agent_row_equal_widths → FAKE — assert that ReflowRows/Layout is requested over FakeBackend; the widths come from tmux's own rebalance and add nothing
- adding_a_sixth_agent_opens_a_row_and_types_into_no_other_pane → FAKE — FakeBackend: new surface at index 6, a ReflowRows op, and no Operation::is_keystroke on any other surface
- adding_a_sixth_agent_to_a_pre_relocation_session_keeps_its_offset → MERGE — src/tmux/tests.rs::add_agent_to_a_pre_relocation_session_uses_its_recorded_offset (+ the no-keystroke check from the bullet above)
- a_cli_swap_on_a_dirty_kept_worktree_completes, add_skips_the_rebase_over_a_modified_tracked_file, add_skips_the_rebase_when_the_worktree_status_cannot_be_read, add_rebases_a_kept_worktree_whose_only_changes_are_managed (x4) → UNIT — git::rebase_skip_reason_with over a fake CommandRunner (src/git.rs:1371); notice text from add::add_rebase_skip_notice
- add_no_rebase_on_a_dirty_worktree_prints_no_notice, add_no_rebase_keeps_a_clean_kept_worktree_on_its_base, add_rebases_a_clean_kept_worktree_by_default (x3) → UNIT — extract `add_rebase_decision(no_rebase, skip_reason) -> {Rebase, Skip(notice), Silent}` from add::resolve_add; the real rebase is covered by git.rs create_worktree_rebase_* tests
- a_failed_add_rebase_names_no_rebase_and_attaches_nothing → FAKE — failing rebase via CommandRunner; FakeBackend records no spawn/layout op; error names --no-rebase
- add_dry_run_refuses_exactly_where_a_real_add_refuses → UNIT — table over add::preview_add vs add::resolve_add errors (no session / stopped / already agent / unknown CLI / main checkout); liveness comes from FakeBackend::script_session
- add_dry_run_prints_the_plan_and_changes_nothing → UNIT — add::render_add_plan (already exists: the_add_plan_shows_status_only_for_a_paused_session); "nothing created" = FakeBackend has no ops
- remove_with_an_overlapping_peer_raises_no_false_conflict → FAKE — in-process start_broker + FakeBackend: unwatch is sent before detach_worktree
- remove_with_the_broker_down_warns_and_succeeds → FAKE — broker URL on a closed port + FakeBackend; assert the warning and the session entry is dropped
- agent_panes_start_without_the_actor_marker, the_first_agent_pane_starts_without_a_server_wide_actor_marker (x2) → MERGE — src/tmux/tests.rs::a_session_unsets_the_actor_marker_before_creating_panes (the `set-environment -r` ordering); if the -g case must be proven, use one real-tmux adapter test in src/terminal/tmux_tests.rs with no binary

#### tests/agent_id_collision_e2e.rs — 5 tests, 8.61s
- fake 4, merge 1 (logic already UNIT: `ensure_distinct_agent_ids` src/broker/messages.rs:1018, tests :1124/:1145)
- bare_start_refuses_branches_that_derive_one_agent_id → FAKE — bare start over FB: error names both branches + id, no ops, no worktree
- supervised_start_refuses_branches_that_derive_one_agent_id → MERGE — into the bare FAKE as a table over launch paths
- spec_driven_start_refuses_branches_that_derive_one_agent_id → FAKE — spec-driven start over FB with the speckit fixture
- broker_disabled_launches_colliding_branches_as_before → FAKE — start over FB with broker off: check skipped, both surfaces spawned
- add_refuses_a_branch_colliding_with_a_live_agent → FAKE — add over FB, session ops unchanged
- flakes: none

#### tests/agent_pane_liveness_e2e.rs — 4 tests, 15.06s
- unit 2, merge 2. Flaky: `doctor_warns_that_the_agent_panes_exited_with_the_start_remedy`.
- status_reports_a_session_whose_panes_reverted_to_shells_as_stopped_with_tmux_running → MERGE src/tmux/tests.rs::session_liveness_for_reports_agents_exited_when_all_agent_panes_are_bare_shells (+ `from_receipt` AgentsExited→Stopped)
- purge_stale_leaves_a_session_whose_agent_panes_exited → UNIT proposed `select_stale` (purge.rs) with AgentsExited
- a_paused_session_with_a_live_agent_is_not_reported_as_exited → UNIT `session_liveness_for_with` (src/tmux/session.rs:164) with a paused session's offset after dashboard removal, fed by a FakeCommandRunner
- doctor_warns_that_the_agent_panes_exited_with_the_start_remedy → MERGE src/doctor_tests.rs::exited_agents_warn_with_the_start_and_stop_remedies (removes the flake)

#### tests/agent_profiles_e2e.rs — 5 tests, 1.01s
- unit 4, fake 1
- profile_flag_maps_every_branch, no_profiles_leaves_the_launch_plan_unchanged → UNIT — `profile_flag_choice`/`resolve_start_worker` (src/worker.rs:105/:221)
- a_full_auto_profile_on_an_unsandboxed_cli_warns_once → UNIT — warning from `resolve_for_launch` (src/agent_cli/profile.rs:734)
- a_delegate_profile_cannot_launch_a_worker → UNIT — `worker_profile`/`resolve_add_worker` (src/worker.rs:66/:248)
- an_unavailable_profile_cli_fails_before_any_worktree → FAKE — in-process start: `ensure_profile_clis_resolve` (src/worker.rs:187) fails before worktree/FB ops
- flakes: none

#### tests/approval_level_truth_e2e.rs — 14 tests, 4.10s
- unit 13, merge 1. No tmux; every test runs start --dry-run or doctor through the binary
- the_default_level_is_auto_in_every_version, a_version1_explicit_auto_shows_accept_edits, an_override_is_attributed, a_level_with_no_flags_says_so, profiles_show_their_own_level → UNIT — launch::approval_line (src/commands/launch.rs:440), as one table test
- doctor_lists_every_level_with_its_flags, doctor_shows_an_accept_edits_worker_with_the_auto_hint, doctor_marks_an_override, doctor_warns_for_a_level_in_effect_with_no_flags, doctor_marks_profiles_and_the_orchestrator → UNIT — doctor::check_approval_levels (src/doctor.rs:808)
- a_version1_auto_warns_once_on_stderr_only → MERGE — into config_v2_warnings.rs::the_warning_leaves_stdout_and_the_exit_code_alone; the warn-once key is a UNIT test of deprecation::warn_at (src/deprecation.rs:252)
- unset_approvals_do_not_warn_about_auto → UNIT — config::migrate::v1_auto_paths (src/config/migrate.rs:348)
- config_check_reports_the_version1_auto → UNIT — config::validate::validate_file (src/config/validate.rs:76)
- an_auto_worker_carries_only_the_cli_mode_flag_and_writes_no_settings → UNIT — launch::dry_run_launch_command (src/commands/launch.rs:463)

#### tests/approvals_integration.rs — 9 tests, 0.27s
- keep 1 (approvals normal path), unit 8. No tmux. Not in known_flakes.
- approvals_lists_three_patterns_with_counts_and_suggestions → KEEP — approvals end to end
- approvals_skips_newer_schema_lines_with_one_notice, approvals_json_has_documented_shape, approvals_empty_log_text_and_json, approvals_limit_caps_output → UNIT `approvals` (src/commands/approvals.rs:64) in-process with a capturing Output
- aggregate_first_and_last_seen_track_min_and_max_timestamp, recorded_lines_declare_schema_version_one, opt_out_recorder_writes_no_log_file, first_seen_emits_exactly_one_permission_pattern_learning → UNIT — already library-level; move to src/supervisor/manual_approvals.rs tests

#### tests/attach_e2e.rs — 2 tests, 6.48s
- keep 1 (attach normal path), unit 1. Not in known_flakes.
- attach_resolves_the_repos_running_session → KEEP — attach targets the repo's live session
- attach_with_no_session_errors_actionably → UNIT `resolve_attach_session_name` (src/commands/attach.rs:45), no-receipt branch; needs no tmux

#### tests/attended_no_approver_e2e.rs — 1 test, 27.52s
- fake 1
- attended_session_sends_no_approval_keystroke → FAKE — run the dashboard poll over FakeBackend with a FakeClock and assert no SendText/SendKey/AnswerDialog. It guards code that has been deleted; its time is a fixed STALL×PERIODS sleep, so deleting it is also reasonable

#### tests/authority_cli.rs — 6 tests, 3.61s
- keep 1 (__authority normal path), unit 5. No tmux. Not in known_flakes.
- authority_prints_the_credential_at_the_repo_root → KEEP
- authority_refuses_from_a_linked_worktree, authority_without_a_session_names_git_paw_start, authority_for_a_session_without_a_credential_names_git_paw_start → UNIT `authority(runner, cwd)` (src/commands/authority.rs:28) with FakeCommandRunner + temp sessions dir
- authority_refuses_inside_a_delegate_run → UNIT `authority_marked` (src/commands/authority.rs:42)
- authority_is_hidden_from_help → UNIT clap help (src/cli.rs)

#### tests/boot_block_integration.rs — 2 tests, 1.46s
- unit 1, fake 1. Not in known_flakes.
- boot_inject_args_use_literal_flag_with_no_enter → UNIT — already pure (`tmux::build_boot_inject_args`); move to src/tmux/tests.rs
- manual_mode_boot_block_lands_in_agent_pane → FAKE — manual-mode start over FakeBackend; assert a type-text op on the agent surface with no submit

#### tests/broker_first_grid_layout.rs — 2 tests, 1.58s
- unit 1, merge 1. A TmuxBackend adapter contract test: real tmux, no binary
- filled_grid_matches_the_default_layout → UNIT — adapter contract for TmuxBackend::fill_grid; move it to src/terminal/tmux_tests.rs
- filled_grid_matches_a_configured_column_count → MERGE — into filled_grid_matches_the_default_layout (table over GridSettings)

#### tests/broker_first_launch_e2e.rs — 8 tests, 76.76s
- fake 8. Each test runs a real start under tmux with 20 s sleeping hooks. The ordering assertions are better made on the FakeBackend `Operation` log (SpawnService before the hook, StopService/CloseSession on failure) with a stub hook runner.
- the_broker_answers_while_a_slow_hook_runs_and_its_ready_line_comes_first → FAKE — SpawnService and the "broker ready" output come before the on_create hook runs
- a_failing_hook_takes_the_broker_down_with_the_session → FAKE — a failing hook stub leads to stop_service + close_session
- each_agent_registers_with_the_broker_as_it_attaches → FAKE — per-agent POST /watch to an in-process broker, with a FakeBackend session
- an_interrupt_during_provisioning_takes_the_session_and_broker_down → FAKE — a cancel flag during provisioning leads to teardown ops; mapping the cancel to exit 130 is a UNIT test
- an_unattended_reattach_to_a_live_session_prints_broker_ready → FAKE — reattach path with script_session(alive)
- an_unattended_recovery_of_a_stopped_session_prints_broker_ready → FAKE — recover_session_detached (src/commands/recover.rs:247) after the backend is injected
- a_broker_that_cannot_start_fails_the_launch_with_a_named_error → FAKE — script_service(dead) gives the named error
- a_receipt_that_cannot_be_written_fails_the_launch_with_a_named_error → FAKE — FakeBackend plus a read-only session store dir

#### tests/broker_host_e2e.rs — 16 tests, 40.69s
- keep 2 (__broker normal path, __dashboard normal path), unit 2, fake 4, merge 4, leave 4
- known flakes: bind_failure_exits_instead_of_looping, dashboard_starts_and_stops_cleanly_with_a_live_broker
- host_serves_the_broker → KEEP — __broker normal path (plain child, no tmux)
- dashboard_runs_outside_tmux → KEEP — __dashboard normal path (a real terminal is needed to render)
- host_runs_outside_tmux → MERGE — host_serves_the_broker (spawn_host already strips $TMUX; identical body)
- host_of_a_fresh_launch_writes_the_per_session_log, sighup_shuts_the_host_down_with_a_final_flush, sigint_does_not_terminate_the_host (x3) → LEAVE — real process/signal contract of the host binary, no tmux; replace the fixed 800 ms sleep in the SIGINT test with a poll
- bind_failure_exits_instead_of_looping → UNIT — extract `bind_or_exit` from commands::broker_host::cmd_broker_host (src/commands/broker_host.rs:139); test that the bind error returns Err, with no loop; this removes a known flake
- host_exits_when_this_repositorys_broker_already_serves_the_port → LEAVE — process exits next to a live broker; cheap, no tmux
- host_ignores_a_same_named_receipt_of_another_repository → MERGE — src/commands/broker_host.rs::a_same_named_receipt_of_another_repository_is_ignored
- host_renders_nothing → UNIT — the host path never calls the TUI init; assert cmd_broker_host takes no terminal (or drop it: the separate __dashboard subcommand pins this); the tmux pane + 2 s fixed sleep go
- dashboard_with_no_live_broker_renders_degraded → MERGE — src/dashboard/view.rs::an_unreachable_broker_keeps_a_stale_stalled_warning
- dashboard_of_a_session_without_a_broker_shows_broker_disabled → MERGE — src/dashboard.rs::a_session_without_a_broker_shows_broker_disabled_not_unreachable
- dashboard_of_a_session_still_recorded_paused_connects, dashboard_started_before_the_receipt_connects_once_it_is_saved (x2) → FAKE — the dashboard's broker-URL resolution loop over a session store + fake clock (src/dashboard.rs poll/model); no tmux
- dashboard_holds_no_broker → FAKE — assert the dashboard path never calls start_broker (dashboard model test); separately, host_serves_the_broker shows that the host owns it
- dashboard_starts_and_stops_cleanly_with_a_live_broker → FAKE — the `q` key handling → exit 0 in the dashboard event loop with an injected key source; removes a known flake

#### tests/broker_host_lifecycle_e2e.rs — 19 tests, 57.58s
- keep 4 (start with broker, start recovery, pause, stop), fake 7, unit 5, merge 3
- start_launches_the_host_before_the_first_boot_prompt → KEEP — start, normal path with a broker
- pane_indices_are_unaffected_by_the_host → FAKE — the SessionPlan surfaces plus spawn_service: the host is not in window 0
- a_launch_that_fails_after_the_host_starts_saves_no_receipt → FAKE — service up but not answering, so no receipt is saved
- host_that_never_answers_fails_the_launch_clearly → FAKE — FakeClock for the readiness bound instead of real waiting
- a_fresh_launch_registers_its_agents_with_the_host → MERGE — into broker_first_launch_e2e.rs::each_agent_registers_with_the_broker_as_it_attaches
- recovery_recreates_the_host → KEEP — start, recovery normal path
- pause_stops_the_host_and_keeps_the_dashboard → KEEP — pause normal path
- start_against_paused_session_restarts_the_host_without_a_second_dashboard → FAKE — restart_from_pause_detached (src/commands/start.rs:1591)
- stop_kills_the_session_and_the_host_flushes_the_log → KEEP — stop normal path
- status_after_stop_does_not_report_the_broker_running → MERGE — into src/commands/status.rs::a_stopped_session_with_no_broker_reports_not_responding
- status_shows_running_broker_with_agents → MERGE — into src/commands/status.rs::a_live_host_with_three_agents_reports_running_and_the_agent_count
- recovery_uses_the_saved_broker_port_not_the_current_config, recovery_uses_the_saved_broker_when_the_config_disables_it, session_recovery_without_original_broker_creates_no_host → UNIT — extract `recovery_broker_config(saved: &Session, current: &BrokerConfig) -> Option<BrokerConfig>` in src/commands/recover.rs
- recovery_whose_host_fails_restores_the_receipt → FAKE — script_service(dead) during recovery, then the receipt is restored and close_session runs
- restart_from_pause_recreates_a_dashboard_that_quit → FAKE — recreate_dashboard_if_gone (src/commands/start.rs:1538) with script_foreground_process(shell)
- pause_of_a_session_started_before_the_split_falls_back → FAKE — src/commands/pause.rs with no broker service: Kill on surface 0
- start_with_the_broker_window_selected_reattaches_instead_of_recovering, remove_finds_the_agent_pane_with_the_broker_window_selected → UNIT — adapter contract test in src/terminal/tmux_tests.rs (`liveness` and `surface_owned_by` list window 0 while another window is selected). Still real tmux, but no binary and no launch

#### tests/broker_integration.rs — 21 tests, 0.30s
- unit 21 (already in-process; no real tmux; only one binary call)
- dashboard_outside_tmux_is_not_refused → UNIT — the only binary call; test the `__dashboard` guard in src/dashboard.rs or MERGE into a dashboard KEEP
- session_state_includes/omits_broker_fields…, v020_session_loads_with_broker_fields_as_none → UNIT — move to src/session.rs tests
- purge_removes_broker_log_when_exists, purge_succeeds_when_broker_log_does_not_exist → UNIT — src/commands/purge.rs (pair with proposed `broker_log_to_purge`)
- tmux_builder_with_dashboard_pane_and_env_var → UNIT — src/tmux/tests.rs (builder argv only)
- broker_config_defaults, broker_config_parses_from_toml, missing_broker_section_defaults_to_disabled, dashboard_subcommand_parses_as_the_dashboard_variant → UNIT — src/config, src/cli.rs
- full_orchestration_publish_poll_status_via_http, http_publish_and_poll_verified_and_feedback, http_publish_and_poll_answer_targets_only_the_answered_agent, broker_log_flush_on_shutdown, drive_loop_escalations_create_no_supervisor_row, the_old_root_spelling_is_stored_as_the_new_one, both_inbox_paths_serve_the_root_inbox, sender_fields_are_normalized_and_routed, the_verify_nudge_uses_the_new_type, the_old_spelling_cannot_bypass_verdict_authority → UNIT — in-process broker HTTP tests; fine where they are or in src/broker/server.rs; replace the fixed sleep in full_orchestration… with a poll
- flakes: none

#### tests/broker_repo_identity_e2e.rs — 13 tests, 19.29s
- keep 1 (purge normal path), unit 5, fake 6, merge 1
- start_in_a_second_repository_is_refused_before_any_pane_launches → FAKE — start over FB with a neighbour broker: no `open_session` op; detection already UNIT in src/broker/mod.rs (`ensure_port_free_for_repo` :1146, tests :2151)
- a_dry_run_prints_its_plan_even_when_the_port_is_held → UNIT — in-process dry-run start never calls the port probe (src/commands/start.rs:139)
- start_refuses_before_the_branch_and_cli_pickers → FAKE — in-process start: probe precedes interactive selection (no picker call recorded)
- recovery_probes_the_port_the_agents_will_be_given → FAKE — recover over FB (src/commands/recover.rs) probes the recorded port
- the_recovered_dashboard_writes_the_re_stamped_log_not_the_old_one → FAKE — recover over FB: dashboard surface command carries the re-stamped log path (removes a fixed sleep)
- a_failed_resume_leaves_the_session_paused_with_the_log_path_re_stamped → FAKE — resume over FB with `fail_spawn_surface`; saved session stays Paused with new log path
- recovering_a_session_without_a_broker_gets_no_log_path, recovery_re_stamps_a_shared_broker_log_path → UNIT — extract `restamp_broker_log_path(&Session) -> Option<PathBuf>` in src/commands/recover.rs
- start_records_a_per_session_broker_log_path → FAKE — start over FB, saved session has per-session `broker_log_path`
- purge_force_deletes_only_its_own_sessions_broker_log → KEEP — `purge --force` normal path (no tmux)
- purge_force_honours_an_old_format_shared_broker_log_path → UNIT — extract `broker_log_to_purge(&Session)` in src/commands/purge.rs
- status_reports_a_port_held_by_another_repository → UNIT — status rendering of a "held by another repo" probe result (extract in src/commands/status.rs); probe itself already unit-tested in src/broker/mod.rs
- an_unpinned_start_steps_past_a_derived_port_another_repository_holds → MERGE — src/broker/mod.rs::a_held_derived_port_steps_to_the_next_and_eight_held_refuse (`resolve_start_port` :1182); recorded port is part of the start FAKE above
- flakes: none

#### tests/broker_sh_session_discovery.rs — 1 test, 2.84s
- script 1. No tmux. Not in known_flakes.
- broker_sh_targets_configured_broker_port → SCRIPT — broker.sh URL discovery against a stub. The binary is used for `git paw init` only; install via `packages::install_helper` (droppable).

#### tests/broker_url_discovery.rs — 3 tests, 6.46s
- script 3
- known flakes: none
- an_unpinned_repository_asks_the_binary_and_a_pinned_port_wins → SCRIPT — the helper preamble's discover_broker_url; the real binary answers `__broker-url` (keep it real here: this is the contract)
- a_non_loopback_answer_from_the_binary_is_ignored, a_pinned_address_maps_an_unspecified_bind_and_refuses_a_remote_one (x2) → SCRIPT — they already use a stub git-paw (or none); no tmux

#### tests/broker_verdict_authority_e2e.rs — 10 tests, 60.85s
- keep 1 (start bare+broker normal path), fake 7, merge 1, script 1. Not in known_flakes.
- bare_start_records_the_credential_the_host_enforces → KEEP — start: minted credential, receipt == host, /publish enforced
- supervised_start_records_a_credential → FAKE — in-process supervised launch over FakeBackend; assert receipt has `broker_authority`
- spec_driven_start_records_a_credential → FAKE — same, `start_with_specs`
- a_failed_start_persists_no_credential → FAKE — FakeBackend `fail_open_session`/host failure; no receipt, no hand-off (session.rs handoff tests cover the file part)
- credential_never_appears_on_a_command_line_or_in_the_environment → FAKE — assert no FakeBackend spawn op's command/env contains the credential
- restart_from_pause_keeps_a_backfilled_credential → FAKE — `restart_from_pause_detached` once it takes a backend
- recovery_backfills_a_session_without_a_credential → FAKE — `recover_session_detached` with a backend
- recovery_keeps_the_saved_credential → FAKE — same fixture as above (table it)
- credential_is_confined_to_root_side_surfaces → MERGE src/session.rs::discovery_file_carries_no_broker_authority (+ status JSON unit in src/commands/status.rs)
- branch_guard_hook_feedback_is_still_accepted → SCRIPT — exercises the installed post-commit hook. tmux and the binary only stand up a broker; drop both by installing hooks via `agents::install_git_hooks` and running an in-process broker with authority (cf. broker/server.rs::non_verdict_verbs_need_no_authority)

#### tests/ci_workflow_conventions.rs — 4 tests, 0.65s
- leave 4
- known flakes: none
- stand_in_fixtures_use_the_shared_pane_wait, the_msrv_job_checks_all_targets_on_the_declared_rust_version, verify_recipe_runs_the_suite_without_an_opt_out, no_test_or_source_reads_the_live_session_opt_out (x4) → LEAVE — file/convention greps; the "tmux" flag is only text matched in sources. (The file also has a 5th fn, ci_runs_the_suite_once_on_headless_linux_and_once_on_macos, beyond the 4 counted.)

#### tests/cli_init_installs_packages.rs — 8 tests, 4.50s
- keep 1 (init), unit 7. In-process tests need `init::run_init()` to take a root: extract `run_init_in(repo_root)` in src/init.rs
- init_installs_every_package_at_the_root → KEEP — init normal path
- re_install_refreshes_a_stale_package, no_temporary_file_is_left_behind, installing_packages_leaves_setup_grants_untouched → UNIT — init::refresh_root_scripts (src/init.rs:344)
- the_compatibility_copy_matches_the_package_copy → UNIT — init::render_root_packages (src/init.rs:364)
- the_exported_orchestrator_skill_names_the_package_helper → UNIT — skills::substitute_helper_paths / render_package (src/skills.rs:186, :556)
- package_directory_is_gitignored, runtime_state_is_not_staged_by_git_add → UNIT — init::required_gitignore_entries (src/init.rs:79) plus an in-process git check-ignore

#### tests/cli_init_orchestrator_export.rs — 16 tests, 9.08s
- keep 1 (init normal path), unit 14, fake 1
- init_installs_the_orchestrator_skill_in_a_fresh_repo → KEEP — `init` normal path
- init_renders_configured_gate_commands, init_renders_the_skill_without_a_session, init_without_a_spec_system_renders_the_sentinel, a_headless_hand_off_that_reads_skill_md_reaches_the_gates → UNIT — `render_root_packages` (src/init.rs:364) output
- init_overwrites_stale_exported_skills_and_reports_updates, rerun_with_current_content_reports_nothing_to_do, stale_helper_is_updated_and_the_closing_line_agrees → UNIT — `install_packages` (src/init.rs:451) outcomes + report; extract `run_init_in(root, out)` from `run_init` (src/init.rs:187, cwd-bound today)
- init_gitignores_the_skill_directory, exports_stay_untracked_without_the_root_gitignore_entry → UNIT — `ensure_gitignore_entry` (src/init.rs:1232) / `required_gitignore_entries` (:79)
- init_installs_the_cli_setup_skill, init_installs_exactly_the_registered_packages → UNIT — `skills::bundled_packages` vs installed set via `run_init_in`
- init_injects_the_pointer_into_an_existing_agents_md, init_creates_agents_md_when_absent, rerunning_init_replaces_the_pointer_in_place → UNIT — extract `upsert_agents_md_pointer(existing: Option<&str>) -> String` in src/init.rs
- stop_and_purge_leave_the_pointer → FAKE — in-process stop/purge over FB leave AGENTS.md untouched
- flakes: none

#### tests/cli_init_upgrade.rs — 4 tests, 3.64s
- unit 1, merge 3
- tracked_helper_copies_are_reported_and_left_in_the_index → MERGE — src/init.rs::tracked_helper_copies_are_found_under_their_entry (+ report line via `tracked_generated_detail` :140)
- a_clean_repository_reports_no_tracked_files → MERGE — src/init.rs::an_untracked_generated_file_is_not_listed
- a_second_run_changes_nothing → MERGE — cli_init_orchestrator_export.rs::rerun_with_current_content_reports_nothing_to_do
- a_config_that_does_not_load_stops_before_rendering → UNIT — proposed `run_init_in(root, out)` (src/init.rs) returns the load error before any write
- flakes: none

#### tests/cli_init_writes_broker_script.rs — 2 tests, 0.97s
- merge 2
- init_writes_executable_broker_script → MERGE — into cli_init_installs_packages.rs::init_installs_every_package_at_the_root (that test already checks the executable bit)
- init_overwrites_existing_broker_script → MERGE — into cli_init_installs_packages.rs::re_install_refreshes_a_stale_package

#### tests/cli_init_writes_common_script.rs — 2 tests, 0.93s
- unit 1, merge 1
- init_writes_executable_common_script → UNIT — `install_script` (src/init.rs:593) sets mode 0755
- init_overwrites_existing_common_script → MERGE — cli_init_orchestrator_export.rs::stale_helper_is_updated_and_the_closing_line_agrees
- flakes: none

#### tests/cli_init_writes_coordination_tables.rs — 3 tests, 2.37s
- unit 2, merge 1
- init_writes_the_commented_tables_with_every_gate_key, the_commented_tables_are_valid_toml_when_uncommented → UNIT — on the template constant in src/init.rs (cf. src/config/supervisor.rs:1058 the_init_template_carries_both_caps_as_loadable_examples)
- init_is_idempotent_and_does_not_duplicate_the_commented_tables → MERGE — cli_init_orchestrator_export.rs::rerun_with_current_content_reports_nothing_to_do
- flakes: none

#### tests/cli_init_writes_docs_fetch_script.rs — 2 tests, 0.97s
- unit 1, merge 1. No tmux. Not in known_flakes.
- init_writes_executable_docs_fetch_script → UNIT — src/init.rs test beside provision_writes_executable_broker_helper_when_broker_enabled
- init_overwrites_existing_docs_fetch_script → MERGE src/init.rs::refresh_root_scripts_replaces_a_stale_script

#### tests/cli_init_writes_sweep_script.rs — 3 tests, 1.40s
- unit 2, merge 1
- known flakes: none
- init_writes_executable_sweep_script, init_overwrites_existing_sweep_script (x2) → UNIT — the init script installer (src/init.rs, the bundled-scripts install fn) over a temp repo; check the mode bits
- init_creates_and_gitignores_repo_local_tmp → MERGE — src/init.rs::repo_local_tmp_added_to_gitignore_and_not_duplicated

#### tests/cli_launch_identity_e2e.rs — 7 tests, 20.74s
- unit 6, fake 1
- worker_pane_launches_configured_command_not_key, worker_overrides_resolve_by_key_and_launch_command → UNIT — launch::compose_agent_launch (src/commands/launch.rs:543)
- saved_session_records_cli_key → UNIT — worker::resolve_start_worker returns the key and the saved entry records it
- supervisor_cli_is_never_launched_in_a_pane → FAKE — the session plan or the SpawnSurface ops never carry the supervisor command
- recovery_launches_configured_command_with_resume_args → UNIT — recover::cli_command_for_recovery (src/commands/recover.rs:87)
- mcp_opt_in_reaches_worker_boot_prompt, declared_family_reaches_worker_boot_prompt → UNIT — skills::cli_speaks_mcp (src/skills.rs:1351) and build_boot_block (:1384)

#### tests/cli_prompt_matrix.rs — 16 tests, 7.34s
- keep 1 (start TTY picker), unit 8, merge 4, leave 3
- known flakes: none
- start_no_flags_shows_branch_picker → KEEP — one real PTY (tmux-hosted) picker test for start
- start_branches_without_cli_shows_mode_picker, bare_specs_on_tty_shows_spec_picker, start_cli_picker_preselects_the_configured_default_cli (x3) → UNIT — interactive::resolver::run_selection / resolve_cli_for_specs with the scripted Prompter fake (src/interactive/resolver.rs tests: uniform/per_branch/for_specs)
- supervised_launch_honours_the_uniform_cli_pick, supervised_launch_with_branches_keeps_the_session_wide_fallback (x2) → UNIT — resolver with a fake Prompter + the supervisor CLI fallback chain (extract `supervised_worker_cli(pick, flag, default_cli, supervisor_cli)` in src/commands/supervisor.rs)
- start_all_flags_bypass_all_pickers, start_supervisor_flag_enters_supervisor_mode, from_all_specs_launches_every_spec_without_picker (x3) → UNIT — dispatch resolution (start::resolve_dispatch_target / resolver with flags set → Prompter never called); dry-run only, no tmux
- from_all_specs_unconfigured_spec_format_errors → MERGE — into the src/specs/mod.rs::unconfigured_repo_resolves_to_none_even_with_layouts_present area + start error text unit
- init_non_tty_bypasses_prompts_and_writes_commented_template, init_non_tty_is_idempotent, init_non_tty_migrates_supervisor_as_opt_out (x3) → LEAVE — cheap binary non-TTY init (no tmux); is_idempotent duplicates e2e_tests::init_is_idempotent, so MERGE target later
- stop_does_not_prompt, purge_force_bypasses_confirmation (x2) → MERGE — e2e_tests::stop_with_no_session / purge_with_no_session (same invocation)
- stop_help_names_three_verbs → MERGE — src/cli.rs::subcommand_help_surfaces_expected_anchors

#### tests/cli_provider_dry_run.rs — 5 tests, 2.05s
- unit 4, leave 1
- known flakes: none
- a_dry_run_shows_the_command_and_args_the_pane_would_run → UNIT — launch::dry_run_launch_command / runs_line (src/commands/launch.rs:463, 488)
- an_ambiguous_shim_fails_the_dry_run_and_doctor → UNIT — the shim check (launch.rs::attach_agent_refuses_an_ambiguous_shim_before_creating_the_worktree exists) + doctor::check_cli_identities
- a_full_auto_launch_with_no_declared_sandbox_warns → UNIT — the sandbox warning in LaunchAdmission::admit (src/commands/launch.rs:169)
- a_native_sandbox_disabled_by_full_auto_refuses_the_launch_with_nothing_created → LEAVE — real launch refusal with nothing created (binary, refuses before tmux); cheap
- a_dry_run_reports_the_native_sandbox_refusal_instead_of_a_command → UNIT — dry_run_launch_line with a refused admission

#### tests/cli_recover_cwd.rs — 1 test, 2.99s
- keep 1 (recover normal path)
- known flakes: none
- recovered_agent_panes_use_each_agents_worktree_cwd → KEEP — recovery normal path (stopped session → start rebuilds panes in each worktree)

#### tests/cli_resolution_integration.rs — 4 tests, 2.76s
- keep 1 (list-clis normal path), unit 3
- known flakes: none
- cli_flag_overrides_paw_cli_and_default_spec_cli_for_all_branches, paw_cli_wins_over_default_spec_cli_and_fills_rest, default_spec_cli_fills_all_branches_without_prompt (x3) → UNIT — interactive::resolve_cli_for_specs (src/interactive/resolver.rs:350) with a Prompter fake that panics if called
- custom_cli_overrides_detected_cli_of_same_binary_name_in_list_clis → KEEP — list-clis normal path (detect::detect_clis merge); cheap, no tmux

#### tests/cli_setup_e2e.rs — 26 tests, 4.57s
- keep 2 (setup-cli apply; setup-cli undo), unit 8, fake 2, merge 14. No tmux. Not in known_flakes.
- yes_applies_the_plan_records_it_and_leaves_git_status_clean → KEEP — setup-cli normal path
- undo_removes_what_was_added_and_keeps_what_the_user_had → KEEP — setup-cli undo normal path
- an_item_flag_is_required → UNIT clap (src/cli.rs)
- the_plan_names_no_worktree_path, the_plan_never_echoes_an_existing_secret → UNIT `render_plan` (src/cli_setup/render.rs:35)
- the_configured_settings_path_is_never_a_target → UNIT `plan` (src/cli_setup/plan.rs:261)
- a_dry_run_writes_nothing_even_with_yes, no_terminal_and_no_yes_writes_nothing_and_says_what_to_do, undo_is_gated_the_same_way → UNIT — extract `apply_gate(dry_run, yes, stdin_tty) -> Gate` (src/commands/setup_cli.rs); one table test
- init_creates_no_settings_directory_and_no_record → UNIT — src/init.rs test that init writes no CLI settings dir or record
- an_unknown_cli_is_rejected_naming_it → MERGE src/cli_setup/facts.rs::an_identity_without_a_row_is_unknown_to_the_table
- running_from_a_linked_worktree_is_refused → MERGE src/cli_setup/shell.rs::running_from_a_linked_worktree_is_refused_naming_the_main_checkout
- trust_is_not_supported_for_claude → MERGE src/cli_setup/plan.rs::a_single_unsupported_item_plans_nothing
- a_mixed_request_writes_nothing → MERGE plan.rs::a_mixed_request_plans_nothing_at_all
- a_cli_without_a_fact_row_supports_no_item → MERGE plan.rs::a_row_declaring_nothing_supports_no_item
- the_plan_names_the_main_checkout_file_and_its_entries → MERGE plan.rs::the_only_settings_target_is_the_main_checkouts_file
- a_tracked_target_is_refused → MERGE plan.rs::a_tracked_target_is_refused_naming_the_file
- a_symlinked_settings_directory_is_refused → MERGE plan.rs::a_symlinked_component_is_refused_naming_the_link
- malformed_json_is_refused_naming_the_file → MERGE plan.rs::malformed_json_is_refused_naming_the_file
- a_wrong_typed_key_is_refused_naming_file_and_key → MERGE plan.rs::a_wrong_typed_key_is_refused_naming_file_and_key
- unrelated_settings_keep_their_value_and_order → MERGE shell.rs::unrelated_settings_keep_their_value_and_their_order
- nothing_to_do_exits_zero_without_writing → MERGE plan.rs::nothing_to_do_when_every_entry_is_present
- undo_deletes_a_file_it_created_and_leaves_nothing_behind → MERGE shell.rs::a_skeleton_only_created_file_is_deleted_with_its_directory
- an_entry_the_user_already_had_is_never_claimed_by_undo → MERGE shell.rs::an_entry_already_present_is_neither_written_twice_nor_recorded
- adding_a_worktree_does_not_extend_an_earlier_setup → FAKE — `add` over FakeBackend; assert record bytes unchanged
- read_only_commands_leave_the_record_and_its_files_byte_identical → FAKE — run status/doctor in-process with a capturing sink

#### tests/cli_setup_launch_guards.rs — 5 tests, 22.69s
- unit 1, fake 2, merge 2
- known flakes: none
- starting_a_session_writes_no_settings_file_and_no_record → MERGE — src/commands/launch.rs::attach_agent_creates_no_claude_directory_or_exclude_entry
- starting_an_auto_claude_worker_writes_no_settings_file_and_no_record → FAKE — attach_agent for a claude worker at approval=auto over FakeBackend + temp HOME; assert no .claude dir
- a_settings_file_a_previous_version_wrote_is_left_byte_identical → MERGE — src/commands/launch.rs::attach_agent_leaves_a_pre_existing_settings_file_byte_identical
- adding_a_worktree_after_setup_extends_nothing → UNIT — add::attach_new_agent never calls cli_setup apply; test it over FakeBackend after a recorded setup (record unchanged); the setup-cli step can stay in the binary
- recovering_a_stopped_session_writes_no_setup_entries → FAKE — recover_session_detached over FakeBackend; the setup record and settings are byte-identical

#### tests/cli_supervisor_no_config.rs — 2 tests, 9.30s
- unit 2. Not in known_flakes.
- supervisor_without_section_uses_default_when_default_cli_present, supervisor_without_section_or_default_cli_still_errors → UNIT — extract `resolve_supervisor_cli(config, cli_flag) -> Result<String, PawError>` from `supervisor` (src/commands/supervisor.rs:~472); one table test

#### tests/cli_supervisor_non_tty.rs — 2 tests, 9.63s
- merge 1, unit 1
- non_tty_supervisor_skips_cli_launch → MERGE — into e2e_supervisor_launch.rs::auto_start_launches_the_dashboard_and_agent_panes_only (assert_cmd already gives that test a non-TTY stdin)
- supervised_launch_refuses_an_absent_profile_cli_before_any_worktree → UNIT — worker::ensure_profile_clis_resolve / absent_cli_error (src/worker.rs:187, :136)

#### tests/cli_tests.rs — 24 tests, 1.06s
- merge 13, unit 4, leave 7
- known flakes: none
- help_shows_all_subcommands, help_contains_quick_start, start_help_shows_flags, start_help_shows_unattended_flag, purge_help_shows_force_flag, add_cli_help_shows_arguments, setup_cli_help_documents_every_item_and_option, root_help_lists_setup_cli (x8) → MERGE — src/cli.rs::root_help_lists_public_subcommands / subcommand_help_surfaces_expected_anchors / start_help_describes_unattended_as_escalating_not_approving
- version_output, unknown_subcommand_fails, add_cli_requires_arguments, remove_cli_requires_argument, setup_cli_requires_an_item_flag_or_undo (x5) → MERGE — src/cli.rs::version_flag_is_accepted / unknown_subcommand_is_rejected + try_parse_from cases
- setup_cli_accepts_undo_without_an_item_flag, setup_cli_accepts_an_item_flag_together_with_undo (x2) → UNIT — Cli::try_parse_from in src/cli.rs (the --dry-run run adds nothing)
- no_args_behaves_like_start, start_from_non_git_dir (x2) → UNIT — dispatch resolution (no subcommand → Start) in src/cli.rs / main.rs
- stop_runs_without_error, status_runs_without_error, list_clis_runs_without_error (x3) → LEAVE — cheap binary smoke tests (stop/status duplicate e2e_tests::*_with_no_session, a MERGE candidate)
- test_purge_no_unmerged_runs_without_warning, test_purge_succeeds_with_force_flag, test_purge_force_flag_works, test_purge_cancel_preserves_worktrees (x4) → LEAVE — purge over a seeded receipt, no tmux, cheap; the first two are near-duplicates (fold into one)

#### tests/cli_unavailable_markers_profile_parity.rs — 1 test, 0.56s
- unit 1. Not in known_flakes.
- loop_and_prompt_profile_subcommand_agree_for_overridden_cli → UNIT — compare `prompt_profile_field` (src/main.rs:986; move to lib) with `resolve_prompt_profile`; table it with sweep_sh_live_gate_parity::one_source_is_read_by_both_consumers

#### tests/cmd_golden_output.rs — 10 tests, 1.60s
- unit 4, fake 6. Not in known_flakes. Keep the goldens and change only the harness.
- golden_status_without_a_session, golden_pause_without_a_session, golden_stop_without_a_session, golden_purge_force_without_a_session → UNIT — the no-receipt branch touches no tmux; call the command in-process with a capturing Output
- golden_status_of_a_stopped_session_with_a_silent_broker, golden_status_of_a_live_session, golden_pause_of_a_live_session, golden_pause_of_a_dead_session, golden_stop_of_a_live_session, golden_purge_force_deletes_merged_and_keeps_unmerged_branches → FAKE — in-process `*_with(FakeBackend)` + capturing Output, same goldens

#### tests/command_library.rs — 7 tests, 1.92s
- unit 3, fake 4. Not in known_flakes.
- pause_runs_in_process_with_a_capturing_sink + child_pause, status_runs_in_process_with_a_capturing_sink + child_status → FAKE — once pause/status take a backend, run in-process over FakeBackend; drop the child re-exec and the tmux socket
- stop_options_carry_no_force_or_confirmation_field → UNIT — move to src/commands/stop.rs
- setup_cli_prepare_writes_nothing → UNIT — move to src/commands/setup_cli.rs
- every_command_family_is_a_library_function → UNIT — compile/link check; move to src/commands/mod.rs

#### tests/completions_e2e.rs — 3 tests, 0.04s
- keep 1 (completions normal path), unit 2
- completions_prints_a_nonempty_script_for_each_supported_shell → KEEP — `completions` normal path
- completions_rejects_an_unsupported_shell_naming_the_supported_ones, completions_requires_a_shell_argument → UNIT — clap parse tests in src/cli.rs
- flakes: none

#### tests/config_check_e2e.rs — 15 tests, 2.47s
- keep 1 (config check), unit 12, merge 2
- an_unknown_key_in_the_global_file_is_a_warning_naming_the_file_and_key → KEEP — config check normal path through the binary (no tmux)
- each_deprecated_auto_approval_table_is_one_finding, an_unknown_default_cli_is_a_warning, an_explicitly_empty_list_is_not_flagged, a_syntax_error_names_its_line_and_exits_1, a_value_rejected_at_load_is_an_error_on_its_key, a_newer_config_version_is_the_migration_api_finding, each_version1_key_is_a_finding_with_its_version2_name, a_dropped_table_has_no_version2_name, a_conflict_is_an_error_finding → UNIT — config::validate::validate_file (src/config/validate.rs:76)
- checking_never_creates_modifies_or_deletes_a_file, json_lists_the_files_and_every_finding, a_broken_repo_file_still_lets_the_global_file_be_validated → UNIT — commands::config::config_check (src/commands/config.rs:31), in-process
- the_exit_status_follows_errors_and_strict_warnings → MERGE — into src/commands/config.rs::the_exit_status_follows_errors_and_strict_warnings (same name)
- json_with_invalid_toml_prints_the_document_and_exits_1 → MERGE — into src/commands/config.rs::the_json_document_is_printed_even_when_a_file_has_an_error

#### tests/config_v2_warnings.rs — 10 tests, 1.41s
- keep 1 (deprecation warning contract through the binary), unit 8, merge 1
- the_warning_leaves_stdout_and_the_exit_code_alone → KEEP — stderr-only warning and unchanged exit code, through the binary; no tmux
- two_families_print_two_warnings_once_each, an_old_configuration_with_both_tables_loads_with_one_warning → UNIT — config::version1_warning_groups (src/config/mod.rs:888)
- a_repository_file_is_never_rewritten_to_drop_the_tables, add_cli_rewrites_a_global_supervisor_table_in_the_version2_layout, add_cli_drops_the_deprecated_auto_approval_tables_and_names_them → UNIT — config::migrate::migrate_v1_to_v2 (src/config/migrate.rs:472) and add-cli in-process
- init_leaves_a_version1_file_unstamped_with_a_hint, init_stamps_a_layout_neutral_file → UNIT — init config stamping through the proposed `run_init_in`, or config::migrate::declared_version (:574)
- an_in_process_command_captures_the_warning → UNIT — already runs list_clis in-process
- start_prints_the_deprecated_table_warning_exactly_once → MERGE — into the_warning_leaves_stdout_and_the_exit_code_alone (start --dry-run row)

#### tests/config_versioning.rs — 8 tests, 0.03s
- keep 1 (add-cli normal path), unit 6, merge 1. No tmux. Not in known_flakes.
- add_cli_stamps_an_unversioned_global_config_and_keeps_both_clis → KEEP — add-cli via binary
- unsupported_versions_are_refused_naming_the_file_and_value → MERGE src/config/migrate.rs::version_errors_name_the_value_and_the_supported_version
- version_1_loads_the_same_as_no_version, a_versioned_global_config_merges_like_an_unversioned_one, loading_leaves_the_file_bytes_and_mtime_unchanged, an_unknown_key_in_version_1_is_ignored, a_fully_populated_model_round_trips_through_the_file_format, the_specs_type_key_keeps_its_spelling_when_written_back → UNIT — already library-level; move to src/config/tests.rs

Totals (264 tests): keep 16, unit 67, fake 75, merge 57, script 41, static 8.

#### tests/configurable_grid_e2e.rs — 14 tests, 238.36s
- keep 0, unit 11, fake 3 (biggest single win: 238 s of real tmux for grid arithmetic)
- a_raised_config_cap_launches_28_agents → UNIT — `Config::grid_settings` (src/config/mod.rs:682) + `GridSettings::check_cap` (src/surface.rs:127)
- the_flag_overrides_the_config_cap → UNIT — `Config::grid_settings(Some(12))`; recorded value covered by the add/recover FAKEs below
- a_zero_setting_is_rejected → UNIT — config-load validation (src/config/mod.rs) + `--max-agents 0` clap parse test (src/cli.rs)
- add_refuses_at_the_recorded_cap_despite_a_raised_config → FAKE — add over FB in src/commands/add.rs, cap from `Session::grid_settings` (src/session.rs:376); assert no spawn op
- recovery_rebuilds_past_a_lowered_cap → FAKE — recover over FB (src/commands/recover.rs), 20 surfaces opened despite config cap 10
- an_older_session_file_adds_with_the_default_columns → UNIT — deserialize old session JSON, `Session::grid_settings` returns default 5 columns
- a_bare_launch_over_the_configured_cap_is_refused → UNIT — `GridSettings::check_cap` error text (same table as first test)
- a_bare_session_lays_out_rows_of_the_configured_width → UNIT — `GridSettings::layout` (src/surface.rs:198) / `agent_row_widths` (src/tmux/layout.rs:31)
- add_retiles_with_the_recorded_column_count → FAKE — add over FB, assert `layout`/`reflow_rows` op carries recorded `GridGeometry` (3 cols)
- a_remove_then_two_adds_keeps_equal_width_columns → UNIT — `rebalance_agent_rows_with` (src/tmux/layout.rs:120) + `build_remove_retile_commands` (src/tmux/command.rs:1306); DV-19 regression as a pure sequence
- a_row_of_twelve_panes_launches, thirty_one_pane_rows_launch → UNIT — split sizes from `build_agent_grid_commands` (src/tmux/command.rs:1032) never drop below the tmux minimum; at most one real-tmux large-grid smoke may live in terminal_service_surface.rs
- a_grid_too_tall_for_the_window_fails_and_leaves_no_session → UNIT — extract `GridGeometry::fits(window_lines)` (src/surface.rs); the "no half-built session" half is FB `fail_spawn_surface` + `close_session` op in start
- max_agents_on_an_existing_session_is_reported_as_not_applied → UNIT — `max_agents_ignored_notice` (src/commands/start.rs:1433) exists; wiring is one FB start case
- flakes: none listed

#### tests/cross_format_spec_selection.rs — 8 tests, 2.88s
- unit 5, merge 3
- from_all_specs_dry_run_lists_every_discovered_spec → MERGE — specs_supervisor_filter_matrix.rs::from_all_specs_launches_all_no_supervisor
- specs_single_name_narrows_dry_run_to_one_spec, specs_comma_separated_narrows_dry_run_to_listed_specs → MERGE — specs_supervisor_filter_matrix.rs::specs_named_subset_no_supervisor
- from_specs_alias_produces_identical_dry_run_plan_to_canonical, from_specs_alias_emits_no_deprecation_warning_on_stderr, from_all_specs_and_specs_together_are_rejected_at_parse_time → UNIT — clap parse tests in src/cli.rs + `SpecMode::from_flags` (src/commands/spec_mode.rs:28)
- specs_unknown_name_errors_with_candidates_listed, bare_specs_in_non_tty_environment_exits_with_actionable_error → UNIT — `apply_spec_mode` (src/commands/spec_mode.rs:96) error cases
- flakes: none

#### tests/dashboard_opt_in_e2e.rs — 13 tests, 64.85s
- keep 2 (start coordinated; start bare with broker+dashboard), unit 6, fake 3, merge 2
- a_version2_coordinated_launch_has_no_dashboard_but_runs_the_host → KEEP — `start --coordinated` normal path (agents only + host running)
- a_version1_broker_config_keeps_its_dashboard → KEEP — bare `start` with broker: dashboard pane 0 titled `dashboard`
- a_version2_bare_broker_launch_has_no_dashboard, the_config_key_enables_the_dashboard, the_flag_enables_the_dashboard_on_a_coordinated_launch, the_config_key_without_a_broker_adds_no_pane → UNIT — one table over `launch_has_dashboard` (src/commands/launch.rs:29)
- the_flag_without_a_broker_fails_before_creating_anything → UNIT — `launch_has_dashboard` error case; (optional) FB start asserts no `open_session` op
- a_broker_session_without_a_dashboard_uses_the_full_height → UNIT — `GridSettings::layout(6, has_top_row=false)` (src/surface.rs:198)
- recovery_rebuilds_no_dashboard_for_a_session_that_had_none, recovery_rebuilds_the_recorded_dashboard_whatever_the_config_says → FAKE — recover over FB (src/commands/recover.rs) driven by `Session::has_dashboard` (src/session.rs:442), config ignored
- a_paused_session_without_a_dashboard_does_not_gain_one → FAKE — start-on-paused (resume) over FB: no dashboard spawn, no CLI respawn
- the_dashboard_runs_against_a_live_broker_and_q_leaves_the_broker_serving → MERGE — tests/broker_host_e2e.rs::dashboard_starts_and_stops_cleanly_with_a_live_broker (same scenario; keep one dashboard e2e, the other is a known flake)
- configured_columns_shape_the_rows_without_a_dashboard → MERGE — configurable_grid_e2e.rs::a_bare_session_lays_out_rows_of_the_configured_width (same `GridSettings::layout` table, has_top_row=false row)
- flakes: none here (merge target broker_host_e2e dashboard test is listed)

#### tests/default_branch_fallback_integration.rs — 1 test, 1.74s
- unit 1
- start_rebases_an_existing_branch_without_origin_head → UNIT — `default_branch_with` / `rebase_branch_onto_default_with` (src/git.rs:161/:388) in a no-remote repo; tmux unnecessary (GP-12)
- flakes: none

#### tests/delegate_e2e.rs — 12 tests, 4.60s
- keep 2 (delegate normal path; signal teardown), unit 8, fake 1, merge 1
- a_successful_run_prints_its_result → KEEP — `delegate` normal path
- an_interrupted_delegate_kills_its_process_group → KEEP — signal handling is only observable on the real process
- a_failing_delegate_exits_non_zero → MERGE — delegate_e2e.rs::a_successful_run_prints_its_result (exit-code row)
- refused_from_a_linked_worktree → UNIT — extract worktree refusal check in src/commands/delegate.rs
- no_nested_delegates → UNIT — `refusal_inside_delegate` / `current_delegate_run` (src/delegate.rs:40/:34)
- the_task_may_arrive_on_stdin → UNIT — extract `read_task(arg, stdin)` in src/commands/delegate.rs; `document` (src/delegate.rs:59)
- oversized_output_is_truncated → UNIT — `truncate_result` (src/delegate.rs:78)
- the_ledger_holds_metadata_only, listing_shows_delegates_only → UNIT — ledger write/`read_ledger` (src/delegate.rs:187) + listing filter
- an_orphaned_delegate_group_counts_until_its_deadline_then_is_killed → UNIT — `classify` (src/delegate.rs:278) / `admit` (:301) with explicit `now`
- the_delegate_environment_carries_no_broker_url_or_credential → UNIT — extract `delegate_env(parent)` in src/commands/delegate.rs
- timeout_kills_the_process_group → FAKE — deadline decision with a fake clock; one in-process real-child kill test in src/delegate_tests.rs that polls instead of reading a pid file
- flakes: timeout_kills_the_process_group, an_orphaned_delegate_group_counts_until_its_deadline_then_is_killed

#### tests/delegate_role_packages.rs — 7 tests, 0.52s
- unit 6, merge 1
- auditors_render_the_orchestrators_gate_references, each_gate_procedure_has_one_source, auditors_define_the_verdict_and_never_publish, explorer_returns_a_map, delegate_role_packages_never_reach_a_worktree, the_role_packages_are_vendor_neutral → UNIT — these already call the library (skills::render_package / packages_for_worktree); move them to src/skills.rs
- delegate_role_packages_are_exported_at_the_root → MERGE — into cli_init_installs_packages.rs::init_installs_every_package_at_the_root (add the delegate packages to its expected set)

#### tests/deprecated_auto_approval_tables_e2e.rs — 2 tests, 1.32s
- merge 2. No tmux. Not in known_flakes.
- both_declared_tables_produce_exactly_one_warning_naming_both → MERGE src/config/tests.rs::both_deprecated_tables_load_with_one_no_effect_warning (+ deprecation.rs::a_deprecated_configuration_value_warns_once_per_file)
- a_config_without_the_tables_produces_no_warning → MERGE src/config/tests.rs::both_deprecated_tables_load_with_one_no_effect_warning (add the negative row)

#### tests/discovery_file_pane_indices.rs — 5 tests, 24.68s
- keep 2 (start recover path; start resume-from-pause path), fake 3
- spec_driven_launch_records_live_pane_indices → FAKE — spec-driven start over FB: roster `pane_index` equals surface positions passed to `write_repo_discovery_file_with_agents` (src/commands/launch.rs:1011)
- recovery_rewrites_the_discovery_file_with_rebuilt_pane_indices → KEEP — `start` recovery of a stopped session (live pane_current_path check is the one thing FB cannot show)
- restart_from_pause_rewrites_the_discovery_file_with_live_pane_indices → KEEP — `start` resume from pause
- supervised_launch_and_resume_write_no_orchestrator_entry → FAKE — supervised start + resume over FB: roster starts at pane 1, no orchestrator entry
- restart_from_pause_survives_a_malformed_config → FAKE — resume over FB with an unparsable config.toml completes on defaults
- flakes: none

#### tests/doctor_e2e.rs — 46 tests, 33.14s
- keep 1 (doctor normal path), unit 15, merge 23, leave 7
- known flakes: none
- doctor_prints_a_grouped_report_with_a_status_on_every_check → KEEP — doctor normal path (static run, no tmux)
- json_document_carries_the_required_fields_on_every_check, json_mode_suppresses_the_human_report_and_matches_its_exit_code (x2) → MERGE — src/doctor_tests.rs::json_report_carries_the_schema_version_and_check_ids (render_json + exit_code)
- every_non_passing_check_prints_a_remedy, exit_code_is_non_zero_exactly_when_a_check_fails (x2) → UNIT — doctor::render_human / doctor::exit_code / worst_status over synthetic CheckResults (src/doctor.rs:2571-2592)
- doctor_outside_a_git_repository_fails_with_a_remedy → LEAVE — binary-level error path, cheap
- an_uninitialised_repository_is_reported_once, an_older_setup_names_init_once_and_init_clears_it (x2) → MERGE — src/doctor_tests.rs::the_summary_counts_a_stale_pointer_and_skips_an_uninitialised_repository / an_older_setup_adds_one_init_summary_row_and_keeps_the_findings
- a_missing_package_helper_fails_naming_init, provisioning_resolves_the_bundled_script_failures_and_warnings_alone_exit_zero (x2) → UNIT — doctor::check_bundled_scripts over a BundledScriptsProbe (src/doctor.rs:1663)
- a_root_skill_rendered_before_a_config_change_is_stale → MERGE — src/doctor_tests.rs::a_stale_rendered_root_skill_warns_naming_start_or_init
- an_uncommitted_workflow_definition_warns_under_sibling_placement, the_same_uncommitted_definition_passes_under_child_placement, a_committed_workflow_definition_passes_under_sibling_placement, a_missing_definition_warns_under_sibling_placement, a_family_variant_finds_its_familys_workflow_definitions, an_unverifiable_workflow_cli_warns_with_a_provisioning_remedy, a_repository_without_a_spec_system_reports_no_workflow_command (x7) → MERGE — src/doctor_tests.rs::spec_workflow_check_* (warns_on_sibling…, passes_on_child…, passes_when_committed, warns_when_no_definition, not_applicable_for_a_format_without…, warns_on_an_unknown_cli)
- a_staged_but_uncommitted_definition_warns_under_sibling_placement, child_placement_still_passes_when_doctor_runs_inside_the_worktree (x2) → UNIT — probe side: doctor::is_committed (src/doctor.rs:3257) and probe_spec_workflow over a real temp repo, with no binary
- an_out_of_date_orchestrator_pointer_warns → MERGE — src/doctor_tests.rs::an_out_of_date_orchestrator_pointer_warns_with_the_init_remedy
- doctor_does_not_mutate_the_repository, the_skill_sources_probe_writes_nothing, doctor_leaves_the_record_the_settings_and_every_helper_byte_identical (x3) → LEAVE — whole-binary "writes nothing" contract; fold all three into one run with one snapshot comparison
- a_static_run_carries_no_live_smoke_group → MERGE — src/doctor_tests.rs::the_live_group_is_absent_from_a_static_report
- live_folds_the_lifecycle_verdict_in_and_keeps_json_parseable → UNIT — doctor::check_live_smoke over a LiveSmokeProbe (src/doctor.rs:2473) + render_json; this run starts a real tmux selftest
- a_failing_lifecycle_step_is_a_hard_failure_naming_the_step → MERGE — selftest_e2e's forced-failure UNIT target + check_live_smoke(fail) unit; currently a second full tmux selftest
- doctor_help_offers_only_the_records_only_fix, doctor_is_listed_in_the_root_help (x2) → MERGE — src/cli.rs::doctor_help_describes_the_groups_and_the_records_only_fix / root_help_lists_public_subcommands
- doctor_reports_setup_availability_before_anything_is_applied, doctor_lists_a_broad_grant_the_user_already_had, doctor_warns_about_grant_residue_in_both_settings_files_and_edits_neither (x3) → UNIT — cli_setup::doctor::check_cli_setup / check_broad_grants / check_grant_residue (src/cli_setup/doctor.rs:70, 512, 805)
- undo_and_reapply_converge_when_entries_pre_existed → LEAVE — exercises setup-cli apply/undo over the binary (no tmux); belongs with the cli_setup suite
- every_registered_helper_is_installed_by_init_and_reported_by_doctor → LEAVE — cross-check of the init + doctor registries; could become a unit over skills registry × check_bundled_scripts
- skill_sources_appears_in_json_naming_every_package_embedded, skill_sources_names_a_user_override_with_its_path, skill_sources_warns_on_an_ignored_cli_setup_override, skill_sources_fails_on_a_broken_override_naming_it (x4) → MERGE — src/doctor_tests.rs::skill_sources_check_table (check_skill_sources)
- entries_applied_before_the_package_move_are_out_of_date → MERGE — src/cli_setup/doctor.rs::entries_applied_before_the_package_move_are_out_of_date
- a_modified_preamble_beside_a_granted_helper_is_reported_at_both_paths, an_unplanned_allow_value_over_a_tampered_helper_is_reported (x2) → UNIT — cli_setup::doctor::check_cli_setup drift path + granted_helper_path (src/cli_setup/doctor.rs:1060; a_modified_granted_helper_warns_naming_its_path is the template)
- doctor_reports_the_config_schema_version → MERGE — src/doctor_tests.rs::config_check_grades_the_schema_version
- a_config_syntax_error_skips_the_config_derived_groups_instead_of_defaulting, a_config_syntax_error_still_reports_environment_and_hygiene, a_config_syntax_error_reports_skipped_checks_in_json_with_a_fail_status (x3) → UNIT — doctor::run_checks over Probes with a config error (src/doctor.rs:2502; CheckResult::not_evaluated)
- an_absent_configured_cli_is_a_warning_row_not_a_stderr_line → LEAVE — "nothing on stderr" is a whole-binary property; the row itself is doctor::check_configured_clis (unit)

#### tests/doctor_sandbox_check.rs — 7 tests, 3.49s
- unit 7
- all 7 (a_declared_wrapper_sandbox_is_reported_as_declared … a_specs_profile_resolves_to_its_cli) → UNIT — doctor::check_sandbox_mode / check_sandbox (src/doctor.rs:974, :936) over SandboxModeProbe; one table test

#### tests/doctor_session_e2e.rs — 10 tests, 12.69s
- keep 1 (doctor --fix), unit 5, fake 4
- a_killed_session_is_reported_marked_stopped_and_recovered_by_start → KEEP — doctor --fix then start, normal path
- fix_json_lists_each_repair_with_the_five_keys → FAKE — fix_session (src/doctor.rs:4205) with FakeBackend, then render_json
- a_hand_deleted_worktree_of_a_down_session_is_reported_then_dropped, a_hand_deleted_worktree_of_a_live_session_is_kept_and_reported, a_foreign_stale_registration_blocks_the_prune, an_untracked_dirty_worktree_directory_is_never_touched → UNIT — session::reconcile::{reconcile, repair_plan} over Observations (same pattern as the src/doctor_tests.rs:2846 tests)
- a_live_sessions_deleted_discovery_file_is_rewritten → FAKE — apply_repair (src/doctor.rs:4030) rewrite-discovery, with FakeBackend surfaces
- fix_starts_and_signals_nothing_for_an_unreachable_broker, doctor_without_fix_is_read_only_over_a_drifted_session → FAKE — the FakeBackend op log has no spawn, kill or send
- a_foreign_broker_fails_and_no_session_is_informational → UNIT — doctor::check_broker (src/doctor.rs:1875)

#### tests/e2e_start_root_packages.rs — 5 tests, 14.39s
- unit 4, merge 1. Start calls init::refresh_root_scripts (src/commands/start.rs:360) before any pane; the start KEEP tests cover that call
- a_bare_start_after_a_fresh_clone_installs_the_root_packages, a_start_leaves_current_root_packages_untouched, a_start_does_not_take_over_inits_files, a_gate_command_configured_after_init_reaches_the_root_skill → UNIT — init::refresh_root_scripts (src/init.rs:344) on a temp repo
- installing_packages_leaves_setup_grants_untouched → MERGE — into cli_init_installs_packages.rs::installing_packages_leaves_setup_grants_untouched (same scenario, same name)

#### tests/e2e_supervisor_approval_flags.rs — 4 tests, 20.33s
- unit 3, fake 1
- known flakes: none
- approval_changes_no_pane_command → UNIT — config::resolve_approval_flags ignores [supervisor].approval for agents; the dashboard command is helpers::dashboard_command (no flags)
- coding_agents_resolve_flags_from_agent_approval → UNIT — config::resolve_approval_flags(agent_approval) (src/config/supervisor.rs:903; config/tests.rs resolve_approval_flags_*)
- a_config_with_approval_launches_without_a_warning → UNIT — config load emits no deprecation warning for [supervisor].approval (src/config/tests.rs / deprecation.rs)
- recovery_of_a_pre_relocation_session_rebuilds_the_new_layout → FAKE — recover over FakeBackend with dashboard_pane=1: the plan puts the dashboard at 0 and re-saves dashboard_pane=0 (cf. recover.rs::a_pre_hardening_session_is_rebuilt_under_its_recorded_name)

#### tests/e2e_supervisor_launch.rs — 9 tests, 43.93s
- keep 1 (start --supervisor), unit 8
- auto_start_launches_the_dashboard_and_agent_panes_only → KEEP — start --supervisor, normal path
- a_broker_less_coordinated_launch_has_only_coding_panes → UNIT — launch::launch_has_dashboard (src/commands/launch.rs:29)
- launch_does_not_require_an_orchestrator_cli, supervisor_cli_is_the_agents_last_fallback → UNIT — worker::resolve_start_worker / available_default (src/worker.rs:221, :154)
- launched_supervisor_boot_context_carries_the_governance_section, launched_supervisor_without_governance_paths_has_no_governance_section → UNIT — skills::supervisor_boot_context (src/skills.rs:2093) and governance_section_paths (:1876)
- supervised_launch_writes_the_session_context_and_refreshes_the_exports → UNIT — skills::orchestrator_session_context (src/skills.rs:2007) and init::refresh_root_scripts (src/init.rs:344)
- supervised_launch_refreshes_the_skill_after_a_config_change, a_supervised_launch_refreshes_a_stale_root_helper_script → UNIT — init::refresh_root_scripts / render_root_packages (src/init.rs:344, :364)

#### tests/e2e_supervisor_returns.rs — 1 test, 5.77s
- keep 1 (start --supervisor normal path). Not in known_flakes.
- cmd_supervisor_returns_immediately_with_attach_hint → KEEP — supervisor launch returns with the attach hint

#### tests/e2e_supervisor_stop.rs — 3 tests, 39.12s
- keep 1 (stop normal path), unit 1, fake 1
- stop_kills_tmux_and_shuts_down_broker → KEEP — `stop` normal path
- stop_tears_down_cleanly_with_the_deprecated_auto_approve_table → UNIT — config parses `[supervisor.auto_approve]` as a no-op (src/config/mod.rs / supervisor.rs); no-`auto_approved` assertion is a property of drive loop config, not stop
- stop_revokes_the_drive_loop_binding → FAKE — drive loop over FB + FC in src/supervisor/drive.rs: after `loop_binding::revoke` (src/supervisor/loop_binding.rs:351) the next tick ends the loop even with an identical session record; plus an assertion in src/commands/stop.rs that stop calls revoke (line 73)
- flakes: stop_revokes_the_drive_loop_binding (60 s wait) — removed by the FAKE

#### tests/e2e_tests.rs — 32 tests, 14.03s
- keep 4 (start+purge lifecycle, attach, init, replay), unit 11, fake 2, merge 15
- known flakes: none
- broker_session_full_lifecycle → KEEP — bare start with broker → status → purge normal path
- attach_succeeds_for_live_session → KEEP — attach normal path
- init_creates_git_paw_dir → KEEP — init normal path (no tmux)
- replay_strips_ansi_from_log → KEEP — replay normal path (no tmux)
- dry_run_with_flags_shows_plan, from_specs_dry_run_with_valid_specs_shows_plan, from_specs_markdown_format_dry_run (x3) → UNIT — the start dry-run plan renderer (launch::dry_run_launch_line / runs_line, src/commands/launch.rs:420-494) over a resolved selection
- preset_not_found_returns_error, error_exit_code_is_1_for_preset_not_found (x2) → MERGE — one test; then UNIT on preset lookup in config (src/config) + the exit-code mapping in main.rs
- stop_with_no_session, purge_with_no_session, status_with_no_session (x3) → UNIT — the no-session branch of each cmd_* given an empty session store (src/commands/{stop,purge,status}.rs)
- stop_from_non_git_dir_fails, status_from_non_git_dir_fails, error_exit_code_is_1_for_not_a_git_repo, init_outside_git_repo_fails (x4) → MERGE — into one table test (binary, cheap) over [stop,status,init] outside a repo checking exit 1
- init_is_idempotent → MERGE — src/init.rs::migrate_existing_config_is_idempotent / idempotent_gitignore
- from_specs_no_specs_config_returns_error, from_specs_empty_specs_dir_prints_no_pending, from_specs_skips_done_markdown_specs (x3) → UNIT — spec discovery in src/specs (markdown.rs/mod.rs) + the start selection error; no tmux reached
- replay_list_with_no_logs_shows_message, replay_list_shows_sessions_and_branches, replay_nonexistent_branch_shows_error (x3) → MERGE — src/replay.rs::display_list_no_sessions / display_list_with_sessions / find_log_no_match_lists_available
- purge_force_removes_the_worktree_and_session_but_keeps_an_unmerged_branch → MERGE — into broker_session_full_lifecycle (give its branch a commit) + the branch_fate UNIT
- tmux_session_create_and_kill_lifecycle → FAKE — this is the tmux adapter contract; move it to src/terminal/tmux_tests.rs as the single real-tmux adapter smoke test (no binary). Counted as FAKE because it leaves tests/
- tmux_session_with_five_panes_and_different_clis → MERGE — into tmux_session_create_and_kill_lifecycle (same builder; assert pane count/titles there)
- tmux_mouse_mode_enabled_by_default, tmux_session_applies_border_affordances_by_default, tmux_session_opt_out_inherits_tmux_defaults (x3) → MERGE — src/tmux/tests.rs::builder_emits_all_five_affordances_scoped_to_session_by_default / opt_out_omits_every_affordance_and_title (command shape; mouse is one of the affordances)
- tmux_is_session_alive_returns_false_for_nonexistent → FAKE — adapter liveness on an empty socket; fold into the tmux_tests.rs adapter smoke test
- attach_fails_for_nonexistent_session → UNIT — the attach error when the session store or liveness says absent (src/commands/attach.rs) via FakeBackend::script_session(alive=false)
- a_bare_start_past_the_agent_cap_is_refused_before_any_worktree_exists → UNIT — surface::layout_for is called before create_worktree in start (start.rs:341); assert the ordering with FakeBackend / no worktree; mirrors add's cap test

#### tests/emptied_session_refill_e2e.rs — 6 tests, 32.20s
- unit 4, fake 2
- add_refills_a_live_session_emptied_by_remove → FAKE — add over FB with only the dashboard surface scripted alive; liveness via `Session::reconcile_liveness` (src/session.rs:401)
- add_on_a_stopped_session_is_refused_naming_start → FAKE — add over FB with `script_session(alive=false)`; assert error names `start`, no ops
- closed_agent_panes_with_agents_recorded_still_recover → UNIT — `Session::reconcile_liveness` (src/session.rs:401; neighbour test an_emptied_session_with_no_agent_pane_is_alive at :2302)
- start_with_a_selection_on_a_live_empty_session_refuses_naming_add, a_stopped_empty_session_is_replaced_by_the_selection_and_otherwise_recovered, a_selection_on_a_session_with_agents_keeps_the_old_behaviour → UNIT — extract `existing_session_action(liveness, agent_count, has_selection) -> {RefuseNameAdd, Replace, Recover, Reattach+selection_ignored_notice}` in src/commands/start.rs (notice fn at :1444)
- flakes: none

#### tests/finish_e2e.rs — 27 tests, 9.04s
- keep 1 (finish single-branch normal path), unit 4, fake 15, merge 7. Not in known_flakes.
- finish_fast_forwards_the_default_branch_and_tears_the_agent_down → KEEP — finish end to end
- both_policy_flags_are_a_usage_error → UNIT clap (src/cli.rs)
- a_worktree_dirty_only_with_managed_files_is_clean → UNIT — extract a pure managed-path filter from `residual_dirty` (src/commands/finish/mod.rs:727)
- an_invalid_or_self_target_is_refused → UNIT `check_preconditions` (src/commands/finish/plan.rs:159)
- ff_only_overrides_the_configured_merge_commit_strategy → UNIT — extract `effective_strategy(flag, config)` (src/commands/finish/mod.rs)
- an_unknown_branch_is_refused, a_dirty_worktree_is_refused_with_the_file_list, a_worktree_in_the_middle_of_a_rebase_is_refused → MERGE src/commands/finish/plan.rs::each_failed_precondition_is_refused_with_what_to_fix
- a_diverged_branch_is_refused_with_exit_3_and_nothing_torn_down → MERGE plan.rs::the_not_fast_forward_message_counts_commits_and_suggests_both_ways_out + decide_integration_covers_every_plan
- an_already_integrated_branch_only_tears_down → MERGE plan.rs::decide_integration_covers_every_plan
- a_conflicting_merge_is_refused_naming_the_paths_with_no_merge_state → MERGE finish/mod.rs::a_merge_that_conflicts_while_applied_is_a_refusal_not_an_error + plan.rs::the_conflict_message_names_the_paths
- a_pre_existing_branch_is_kept_after_its_worktree_is_removed → MERGE src/commands/purge.rs::detach_worktree_leaves_a_pre_existing_branch_untouched
- a_clean_root_checkout_follows_the_fast_forward_without_a_merge_commit, finish_from_inside_a_linked_worktree_changes_nothing, the_default_target_is_the_resolved_default_branch, a_missing_target_is_created_and_the_created_branch_deleted, the_merge_commit_strategy_creates_a_merge_with_both_parents, a_dirty_root_checkout_of_the_target_is_refused_naming_it, a_target_checked_out_nowhere_moves_without_switching_any_checkout, an_agent_of_a_stopped_session_is_integrated_and_torn_down, an_unmanaged_worktree_is_integrated_and_left_in_place, finish_json_reports_an_integration, finish_json_prints_a_refusal_and_exits_3, finish_json_with_a_dirty_worktree_leaves_stdout_empty, a_live_broker_receives_one_advanced_main, no_broker_is_one_warning_and_exit_0, work_written_after_the_check_keeps_the_worktree_and_session_entry → FAKE — `finish_with` in-process, FakeBackend + temp git repo + capturing Output/stub broker

#### tests/finish_queue_e2e.rs — 22 tests, 11.71s
- keep 2 (finish queue normal path; Ctrl-C), unit 3, fake 15, merge 2. Not in known_flakes. tmux only provides live agent surfaces, which FakeBackend replaces via `finish_with`.
- a_queue_integrates_branches_in_the_given_order → KEEP — finish queue end to end
- an_interrupt_during_the_retest_kills_the_test_and_restores_the_branch → KEEP — SIGINT handling (`guard_interrupts`) is only provable in a real process
- verified_without_a_broker_exits_non_zero_and_changes_nothing → UNIT `verified_branches` (src/commands/finish/mod.rs:391)
- verified_with_branch_names_is_a_usage_error → UNIT clap parse (src/cli.rs)
- the_queue_document_lists_every_branch_and_directive → UNIT `report` (src/commands/finish/mod.rs:218) over a built outcome
- overlapping_paths_are_skipped_even_when_merge_tree_is_clean → MERGE src/commands/finish/plan.rs::overlapping_paths_keeps_only_paths_on_both_sides + decide_rebase_rebases_only_when_every_precondition_holds
- no_test_command_means_no_mechanical_rebase → MERGE src/commands/finish/plan.rs::skip_reasons_name_the_paths_and_the_missing_test_command
- verified_selects_only_verified_agents_in_session_order, a_disjoint_branch_is_rebased_retested_and_integrated, a_busy_agent_is_skipped_with_its_worktree_untouched (FakeBackend `script_screens` mid-response), a_failing_retest_restores_the_branch_and_leaves_the_target, a_failed_rebase_restores_the_branch, each_skipped_live_agent_gets_one_directive_naming_the_final_tip, an_error_stops_the_queue_and_keeps_earlier_integrations, a_queue_stopped_mid_way_prints_its_document_with_the_error, an_integration_error_after_the_retest_restores_the_branch, a_target_that_moves_during_the_retest_restores_and_skips_the_branch, uncommitted_tracked_managed_files_block_the_rebase_and_survive, a_dirty_worktree_in_a_queue_is_skipped_and_the_queue_continues, without_a_broker_the_directives_are_printed_and_reported, a_single_branch_refusal_sends_no_directive, a_branch_moved_during_the_retest_is_reported_unrestored_without_a_directive → FAKE — `finish_with` in-process over FakeBackend + temp git repo + stub broker; no binary or tmux

#### tests/from_specs_launch_fixes_integration.rs — 5 tests, 3.25s
- unit 3, merge 2
- from_specs_with_supervisor_routes_to_supervisor_dry_run, from_specs_without_supervisor_routes_to_start_from_specs_dry_run, from_specs_with_supervisor_config_routes_to_supervisor_dry_run → UNIT — dispatch/mode resolution in src/main.rs (next to resolve_dry_run_* tests :1404) as one table
- from_specs_supervisor_dry_run_succeeds_in_non_tty, from_specs_dry_run_succeeds_in_non_tty → MERGE — the two routing rows above (assert_cmd is already non-TTY; identical invocations)
- flakes: none

#### tests/helper_publish_contract.rs — 25 tests, 140.28s
- script 20, merge 5. Every test runs broker.sh/sweep.sh against an in-process `start_broker`, with no tmux. The binary is only put on PATH so that `git paw __authority` works for the verdict verbs (feedback-gate, conflict-ack). A two-line `git-paw` shim that echoes TEST_AUTHORITY can replace it, which also makes the HOME session fixture unnecessary.
- intent_without_a_ttl_sends_the_default_and_is_accepted, intent_with_an_explicit_ttl_sends_that_ttl → SCRIPT — broker.sh intent wire shape; the binary is not used
- broker_sh_publish_rejected_by_the_broker_exits_non_zero → SCRIPT — make it a table test over broker.sh/sweep.sh/conflict-ack rejections
- sweep_sh_publish_rejected_by_the_broker_exits_non_zero, conflict_ack_rejected_by_the_broker_exits_non_zero → MERGE — into helper_publish_contract.rs::broker_sh_publish_rejected_by_the_broker_exits_non_zero (table rows); the authority shim is enough
- publish_with_no_broker_listening_exits_non_zero → SCRIPT
- conflict_ack_with_no_broker_listening_exits_non_zero → MERGE — into helper_publish_contract.rs::publish_with_no_broker_listening_exits_non_zero (table row)
- learn_against_a_broker_that_never_answers_returns_within_the_bound → SCRIPT — up to 20 s per run; the curl `--max-time` bound could be set lower through an env variable for the test
- a_script_test_ignores_an_inherited_broker_url, learn_publishes_to_the_broker_url_override, a_non_loopback_broker_url_override_is_ignored → SCRIPT — URL resolution in _paw_common.sh
- every_broker_curl_in_the_helpers_passes_the_bounds → SCRIPT — a static scan of the scripts, with no process and no binary; cheap, leave it
- learn_id_matches_the_aggregator_deterministic_id, learn_id_is_independent_of_the_title → SCRIPT — checks that the script's ids match `LearningRecord::deterministic_id`
- learn_rejects_numbers_whose_canonical_form_would_not_match → SCRIPT — make it a table test of the refused number forms
- learn_rejects_a_negative_zero, learn_rejects_a_lone_surrogate_with_a_clean_diagnostic → MERGE — into helper_publish_contract.rs::learn_rejects_numbers_whose_canonical_form_would_not_match (table rows)
- status_carries_an_activity_phrase_only_when_given, intent_carries_declared_regions, a_malformed_region_is_refused_unpublished, a_region_path_containing_a_hash_keeps_it, poll_prints_the_next_cursor, broker_sh_still_identifies_its_agent_by_the_current_worktree, artifact_carries_the_worktree_tip_and_omits_it_without_a_commit → SCRIPT
- malformed_region_newline_and_poll_cursor_are_refused → MERGE — into helper_publish_contract.rs::a_malformed_region_is_refused_unpublished (table rows)

#### tests/home_xdg_override_conventions.rs — 30 tests (14 real; the other 16 fn names sit inside fixture strings), 0.19s
- leave 14. A source-scan lint over tests/ that runs no tmux and no binary; it matched the scope only through fixture text (false positive)
- every_home_override_also_removes_xdg_config_home, every_session_touching_subcommand_test_overrides_home_and_xdg, no_file_claims_the_real_home_exception_today, create_detached_session_is_recognised_as_a_compliant_cross_file_helper, detector_* (10) → UNIT — already pure and cheap; leave them. As binary tests are removed, its rule covers fewer files


#### tests/init_config_backfill_e2e.rs — 4 tests, 1.84s
- merge 3, leave 1
- known flakes: none
- init_backfills_placement_and_warns_about_existing_sibling_worktree → MERGE — src/init.rs::backfilling_placement_warns_without_touching_existing_worktrees
- init_backfills_placement_without_warning_when_no_worktrees_exist → MERGE — src/init.rs::backfilling_placement_with_no_worktrees_writes_key_without_warning
- second_init_does_not_duplicate_the_backfilled_key → MERGE — src/init.rs::migrate_is_noop_when_every_section_and_top_level_key_is_present
- init_does_not_stamp_a_file_that_writes_a_version1_auto → LEAVE — cross-module (migrate + stdout pointer), cheap binary; partly src/config/approval_level_tests.rs::version1_auto_paths_migrate_without_a_supervisor_table

#### tests/init_interactive_specs.rs — 4 tests, 3.10s
- keep 1 (interactive init through the PTY), unit 3
- interactive_init_records_chosen_spec_system_in_config → KEEP — interactive init normal path (dialoguer needs a TTY)
- interactive_init_records_supervisor_choice_in_config, interactive_init_migrates_supervisor_into_existing_config, interactive_init_leaves_a_version1_table_alone → UNIT — extract an `InitPrompter` trait in src/init.rs over the dialoguer Select/Confirm calls (:1124, :1164) and test the config writes with a scripted prompter

#### tests/json_output_contract.rs — 18 tests, 11.28s
- keep 2 (--json roster contract, add/remove live), unit 11, fake 3, merge 2
- the_json_flag_set_matches_the_roster → UNIT — a clap introspection test that already runs in-process; move it to src/cli.rs
- the_cli_reference_documents_every_roster_document → UNIT — doc scan with no binary; leave it
- every_session_free_roster_command_prints_one_versioned_object → KEEP — one-object-on-stdout contract for --json; no tmux
- status_json_outside_a_repository_fails_like_human_mode_with_empty_stdout → MERGE — into every_session_free_roster_command_prints_one_versioned_object (table row)
- doctor_json_with_a_failing_check_prints_the_document_and_exits_non_zero, doctor_ids_are_well_formed_unique_and_stable_across_runs → UNIT — doctor::render_json / exit_code / id_slug (src/doctor.rs:2648, :2583, :218)
- approvals_json_is_versioned_with_entry_keys, approvals_json_with_no_log_is_an_empty_array → UNIT — src/commands/approvals.rs, in-process with CaptureOutput
- list_clis_json_lists_a_custom_cli_as_custom, list_clis_json_with_no_cli_is_an_empty_array → UNIT — commands::clis::list_clis with CaptureOutput (already callable in-process)
- config_check_json_carries_the_golden_keys_and_prints_on_error → MERGE — into src/commands/config.rs::the_json_document_is_printed_even_when_a_file_has_an_error
- status_json_without_a_session_is_a_versioned_null_document → UNIT — status::status_json (src/commands/status.rs:52)
- status_json_reports_a_live_terminal_session_as_alive_with_no_broker, status_json_reports_exited_agents_in_a_live_terminal_session_as_stopped_and_alive, status_json_reports_a_stale_receipt_as_not_alive → FAKE — status liveness through FakeBackend (script_session or liveness); helpers.rs:169 needs the backend injected
- add_json_without_a_session_leaves_stdout_empty → UNIT — commands::add in-process, no session, returns an error and writes no output
- a_live_session_reports_its_broker_and_adds_and_removes_agents_as_json → KEEP — add/remove normal path (--json) on a live session
- finish_json_carries_the_golden_keys_on_success_and_refusal → UNIT — the finish JSON document builder (src/commands/finish) on a git fixture, in-process

#### tests/mcp_e2e.rs — 25 tests, 3.75s
- keep 1 (mcp normal path), unit 15, leave 9
- known flakes: none
- full_lifecycle_initialize_list_call_shutdown → KEEP — mcp stdio normal path
- a_root_session_publish_without_a_broker_errors_and_the_server_keeps_running, invalid_spec_type_exits_nonzero_with_clear_message, non_git_repo_exits_nonzero_with_clear_message, the_old_skill_name_warns_on_stderr_and_still_works, a_legacy_override_directory_warns (x5) → LEAVE — process-level framing/exit/stderr contract; cheap, no tmux
- an_ambient_xdg_config_home_override_does_not_reach_a_binary_test → LEAVE — a guard on test isolation itself
- no_agent_cli_binary_is_spawned_anywhere_in_mcp_module → LEAVE — source audit, no binary
- cold_repo_specs_and_learnings_are_empty, superpowers_repo_starts_serves_and_renders_skill, optional_parameters_are_marked_optional_in_schema (x3) → UNIT — call the tool handlers / tool schema in process (src/mcp/server.rs, src/mcp/tools/project.rs)
- active_broker_populates_intents_and_conflicts, wait_for_events_returns_an_entry_published_during_the_wait, a_timed_out_wait_still_reports_a_stalled_wave, wait_for_events_reports_an_epoch_that_changes_with_the_broker, get_session_status_reports_a_stalled_wave (x5) → UNIT — coordination/session tools in process against an in-process start_broker (src/mcp/tools/coordination.rs, session.rs)
- get_skill_reports_a_user_override_as_user_override, get_skill_with_repo_reads_that_repositorys_override_from_an_outside_cwd, get_skill_in_a_linked_worktree_ignores_the_worktrees_override, get_skill_with_no_override_reports_embedded_and_writes_nothing, get_skill_serves_cli_setup_embedded_despite_overrides, get_skill_with_a_path_shaped_name_reads_nothing_outside_the_override_dirs (x6) → UNIT — skill source resolution in src/skills.rs (override lookup); the MCP tool is a thin wrapper
- a_delegates_mcp_server_has_no_root_tools → UNIT — the tool list filter for delegate/root context in src/mcp/server.rs (in-process list_tools with GIT_PAW_DELEGATE context)
- session_status_reports_session_mode_beside_the_deprecated_mode, the_session_schema_marks_mode_deprecated (x2) → LEAVE — schema/output shape over the wire; could be in-process but already cheap

#### tests/mcp_lifecycle_e2e.rs — 5 tests, 9.50s
- keep 1 (mcp start_session normal path), unit 3, fake 1
- known flakes: none
- a_root_session_drives_the_lifecycle_and_verdicts_and_a_worktree_cannot → KEEP — mcp lifecycle tools normal path (real start/stop over stdio)
- lifecycle_tools_without_a_session_answer_no_session → UNIT — call the session tool handlers in src/mcp/tools/session.rs in process with an empty store
- start_session_never_prompts_and_a_dry_run_creates_nothing → UNIT — start_session tool argument validation + dry-run path in process (src/mcp/tools/session.rs); no tmux
- start_session_reports_a_skipped_rebase_as_a_warning → FAKE — start_session over FakeBackend with git::rebase_skip_reason → the warnings field; stdout cleanliness is pinned by the KEEP
- inherited_git_location_env_does_not_make_a_worktree_a_root_session → UNIT — root detection in src/mcp/mod.rs (resolve_repo / RepoContext) with GIT_DIR/GIT_WORK_TREE set; no tmux needed (only the binary is used)

#### tests/mcp_spec_authoring.rs — 31 tests, 4.38s
- keep 1 (mcp spec-authoring over stdio), unit 26, merge 4
- create_spec_scaffolds_an_openspec_change → KEEP — `git paw mcp` stdio normal path
- writes_are_off_by_default, a_by_name_call_while_off_names_the_switch_and_creates_nothing, consent_lists_the_write_tools, a_worktree_session_neither_lists_nor_executes_the_write_tools, no_advertised_schema_has_a_consent_parameter → UNIT — in-process tool list / `repo_write_gate` (src/mcp/tools/spec_authoring.rs:308), `repo_write_access` (src/mcp/repo_write.rs:57)
- the_user_level_config_cannot_consent → UNIT — extend src/mcp/repo_write.rs::access_table_over_root_and_switch
- create_spec_refuses_an_existing_change, write_spec_artifact_writes_a_delta_spec, write_spec_artifact_replaces_an_existing_artifact, write_spec_artifact_needs_an_existing_change, writes_are_logged_and_never_committed, metadata_path_and_oversized_content_are_refused, another_spec_format_is_not_supported, no_spec_system_configured_names_specs → UNIT — in-process `create_spec`/`write_spec_artifact`/`openspec_dir` (src/mcp/tools/spec_authoring.rs:179/:233/:100) over a tempdir
- create_spec_refuses_invalid_names, a_non_kebab_change_name_is_refused → MERGE — src/mcp/repo_write.rs::change_segment_table
- path_traversal_is_refused, absolute_paths_and_git_components_are_refused → MERGE — src/mcp/repo_write.rs::artifact_path_table
- a_user_level_specs_section_cannot_redirect_writes, the_repository_specs_dir_wins_over_a_user_level_one → UNIT — `resolve_specs_dir` (src/specs/mod.rs:550)
- a_symlinked_directory_leading_out_is_refused, a_symlinked_target_file_is_refused, a_spec_directory_outside_the_repository_is_refused, a_symlinked_spec_directory_leading_out_is_refused, a_spec_directory_at_the_root_or_in_git_paw_cannot_reach_the_config → UNIT — `resolve_spec_dir`/`write_in_change` (src/mcp/repo_write.rs:144/:213) on a tempdir
- a_well_formed_change_is_valid, structural_defects_are_reported_on_the_delta_file, a_scaffold_only_change_reports_missing_proposal_and_delta, validation_is_available_from_a_worktree_without_consent_and_modifies_nothing, validate_spec_names_an_unknown_change → UNIT — in-process `validate_spec` (src/mcp/tools/spec_authoring.rs:289)
- flakes: none

#### tests/mcp_worktree_session_lookup.rs — 2 tests, 1.33s
- keep 1 (mcp from a worktree), unit 1
- mcp_started_inside_a_worktree_sees_the_owning_session_and_its_broker → KEEP — `git paw mcp` normal path from an agent worktree (child-process env is the point)
- an_inherited_git_dir_does_not_redirect_the_owner_resolution → UNIT — extract `resolve_repo_with(flag, cwd, env)` from `resolve_repo` (src/mcp/mod.rs:287)
- flakes: none

#### tests/no_color_session_e2e.rs — 7 tests, 74.06s
- unit 3, fake 2, merge 2
- known flakes: none
- a_plain_start_copies_no_color_into_the_session, a_start_without_no_color_leaves_the_session_without_it (x2) → UNIT — start::bare_plan env (src/commands/start.rs:670) and terminal_env::no_color_session_entry (already unit-tested in terminal_env.rs)
- a_supervised_start_copies_no_color_into_the_session → UNIT — the supervisor plan builder's env includes launch_no_color_entry (src/commands/supervisor.rs plan fn)
- recovery_copies_the_no_color_set_at_recovery, supervised_recovery_copies_the_no_color_set_at_recovery (x2) → FAKE — recover_session_detached over FakeBackend; the OpenSession plan env carries NO_COLOR
- the_dashboard_draws_without_colour_under_no_color, the_dashboard_draws_colour_without_no_color (x2) → MERGE — src/dashboard/view.rs NO_COLOR tests ("Selection visible under NO_COLOR") + terminal_env::colour_enabled; that the env reaches the process is a tmux guarantee

#### tests/no_supervisor_flag_integration.rs — 2 tests, 1.30s
- merge 1, unit 1
- no_supervisor_overrides_config_enabled_in_dry_run → MERGE — into src/main.rs::resolve_no_supervisor_overrides_config_enabled
- supervisor_config_enabled_routes_to_supervisor_dry_run → UNIT — resolve_start_mode in src/main.rs (its unit tests are at :1441ff)

#### tests/pause_e2e.rs — 8 tests, 28.73s
- keep 1 (pause normal path), unit 1, fake 6. Not in known_flakes.
- pause_detaches_and_stops_broker → KEEP — pause: dashboard killed, broker port freed, receipt paused
- pause_idempotent_on_already_paused → UNIT — `pause` (src/commands/pause.rs:55) returns `AlreadyPaused` before touching tmux; run in-process with a Paused receipt
- stop_after_pause_kills_remaining_panes → FAKE — `stop_with(backend)` on a paused receipt; assert kill-session op
- restart_from_pause_gates_a_held_prompt → FAKE — `submit_held_boot_prompts` (src/commands/start.rs:1850) with `script_screens` showing a first-run dialog
- restart_from_pause_keeps_a_held_prompt_whose_pane_is_gone → FAKE — same, with the surface owned by another worktree (`position_owned_by`)
- restart_from_pause_keeps_a_held_entry_point_with_its_held_prompt → FAKE — same fixture; assert entry point retained
- restart_from_pause_shows_the_config_warning_once, recovery_after_stop_shows_the_config_warning_once → FAKE — `handle_existing_session` revive/recover paths with a capturing Output; count warnings (one table test)

#### tests/per_cli_fragment_sidecar_e2e.rs — 1 test, 4.63s
- unit 1
- known flakes: none
- agents_on_different_clis_in_one_session_get_different_fragments → UNIT — the sidecar managed block per CLI family: launch::render_role_skill / agents setup for two CLI profiles (src/commands/launch.rs:508, src/agents.rs); tmux is incidental

#### tests/production_panic_free.rs — 6 tests, 0.95s
- leave 4, unit 2
- known flakes: none
- crate_roots_enable_unwrap_and_expect_lints, clippy_toml_exempts_test_code, static_regex_helper_is_the_only_panic_lint_suppression, bin_target_is_not_excluded_from_testing (x4) → LEAVE — source/config convention checks, no binary
- add_without_branch_or_spec_errors_without_panic, replay_without_branch_or_list_errors_without_panic (x2) → UNIT — call commands::add / replay with an empty branch arg in process; assert Err, not a panic

#### tests/prompt_profile_cli_swap_e2e.rs — 1 test, 8.76s
- fake 1
- known flakes: none
- a_cli_swap_on_a_kept_worktree_re_resolves_the_profile → FAKE — remove --keep-worktree then add --cli mycli over FakeBackend: the session receipt and discovery roster record cli=mycli (resolution reads the launch record); same setup as add_remove_e2e::a_cli_swap_on_a_dirty_kept_worktree_completes

#### tests/prompt_profile_security_boundary.rs — 5 tests, 8.09s
- unit 1, script 4
- known flakes: none
- a_profile_cannot_widen_the_live_prompt_window → UNIT — it is already pure: approval_gate::is_live_prompt over a compiled profile, with no tmux/binary. Move it to src/supervisor/approval_gate.rs tests
- a_profile_cannot_make_approve_select_another_option, a_profile_cannot_disarm_the_durable_grant_guard, a_long_modal_does_not_push_option_one_out_of_the_guards_view, the_pane_zero_refusal_ignores_profile_content (x4) → SCRIPT — sweep.sh approve with a fake tmux on PATH (no real tmux). The real binary is needed for `__prompt-profile` because the hostile profile must come through config, so keep it; pane-0 never calls the binary

#### tests/prompt_profile_threading.rs — 10 tests, 0.08s
- unit 8, leave 2
- known flakes: none
- no_override_reproduces_every_detector_decision, an_empty_marker_fails_the_load_naming_the_field, a_shell_matched_pattern_outside_grep_e_fails_the_load, an_empty_menu_marker_fails_the_load, an_empty_menu_list_fails_the_load_naming_the_field, an_invalid_override_pattern_fails_the_load_naming_the_field, every_pattern_field_is_validated_at_load, a_valid_override_pattern_is_used_by_the_detector (x8) → UNIT — already pure library calls (config profile compile + detectors); move to src/agent_cli/tests.rs. No tmux/binary
- prompt_profile_subcommand_fails_on_an_invalid_config, prompt_profile_subcommand_prints_the_menu_fields (x2) → LEAVE — the `__prompt-profile` binary contract that sweep.sh depends on; cheap

#### tests/rebase_integration.rs — 2 tests, 6.40s
- unit 1, fake 1
- start_default_rebases_feat_branch_onto_main → UNIT — `rebase_branch_onto_default_with` (src/git.rs:388) / existing src/git.rs tests
- start_with_no_rebase_preserves_old_baseline → FAKE — in-process start: `--no-rebase` reaches worktree creation (no rebase call); real tmux unnecessary
- flakes: none

#### tests/recover_integration.rs — 2 tests, 7.38s
- keep 1 (start recover normal path), fake 1. Not in known_flakes.
- recover_session_reconstructs_dashboard_and_watchers → KEEP — recover rebuilds dashboard, panes, broker on the saved port
- recovery_rebuilds_a_tiled_bare_session_as_a_grid → FAKE — `recover_session_detached` with a backend, asserting layout ops and the re-saved grid. The decision is already in src/surface.rs::a_recorded_layout_decides_tiled_versus_grid_not_the_mode

#### tests/remove_last_pane_e2e.rs — 3 tests, 9.78s
- fake 1, merge 2. Not in known_flakes.
- removing_the_last_pane_is_refused_and_changes_nothing → MERGE src/commands/remove.rs::the_last_pane_of_a_live_session_is_refused_naming_stop_and_purge + the_broker_window_does_not_keep_the_grid_open
- the_last_agent_of_a_session_with_a_dashboard_is_removed → MERGE src/commands/remove.rs::a_dashboard_pane_keeps_the_session_open
- add_refuses_a_session_without_its_agent_grid → FAKE — src/commands/add.rs unit over FakeBackend (session alive, only a broker service, no grid surfaces)

#### tests/selftest_e2e.rs — 7 tests, 48.86s
- keep 1 (selftest normal path), unit 4, merge 2
- known flakes: none
- selftest_passes_and_exits_zero_on_healthy_build → KEEP — selftest normal path (it is itself a real-tmux lifecycle)
- selftest_observes_roster_grow_on_add_and_shrink_on_remove → MERGE — into selftest_passes_and_exits_zero_on_healthy_build (same run; assert the roster lines in its stdout)
- selftest_session_lands_on_private_socket_not_default → MERGE — into selftest_passes_and_exits_zero_on_healthy_build (assert the default socket has no session after the same run)
- selftest_forced_failure_exits_nonzero_and_names_step → UNIT — selftest::maybe_force_fail + step_failure (both already unit-tested: maybe_force_fail_triggers_only_for_the_named_step, step_failure_message_names_the_step); the exit-code mapping is run_verdict
- selftest_leaves_a_live_drive_loop_binding_intact → UNIT — extract `namespace_root(repo)` from Harness::new (src/selftest.rs:292) and assert it is a strict child of `.git-paw/tmp/`
- selftest_throwaway_repo_lives_under_git_paw_tmp_and_is_removed → UNIT — the same `namespace_root`, plus Harness::cleanup over a temp dir (remove_dir_all_with_retry is already tested)
- selftest_strips_tmux_env_from_children → UNIT — Harness::isolate(cmd) (src/selftest.rs:364): inspect Command::get_envs for TMUX/TMUX_PANE removal

#### tests/session_lock_concurrency.rs — 10 tests, 10.51s
- unit 5 (already library-level, stay), fake 3, helper 2
- child_helper, add_remove_lock_holder → helper entry points (re-run test binary), not tests; move with whatever uses them
- concurrent_read_modify_writes_from_two_processes_lose_no_update, a_sigkilled_lock_holder_does_not_block_the_next_update, concurrent_saves_from_two_processes_leave_one_complete_file_and_no_temp_file, discovery_file_matches_the_session_file_after_concurrent_mutations, add_remove_lock_of_a_sigkilled_holder_is_released → UNIT — already drive `SessionStore`/`lock` directly with a helper process; no tmux, no git-paw binary; leave (cross-process is the point)
- status_completes_while_another_process_holds_the_session_lock → FAKE — in-process status over FB while the lock is held; tmux env only isolates
- pause_fails_naming_the_session_and_lock_file_when_the_lock_stays_held → FAKE — in-process pause over FB (session scripted alive) with short lock timeout; drops the real `tmux new-session sleep 600`
- remove_preserves_a_pause_recorded_while_it_waits → FAKE — in-process remove over FB with a barrier between read and lock (src/commands/remove.rs); removes the polling race
- flakes: remove_preserves_a_pause_recorded_while_it_waits

#### tests/session_logging_capture_integration.rs — 2 tests, 12.32s
- fake 1, merge 1
- known flakes: none
- logging_enabled_start_creates_per_branch_logs → MERGE — src/commands/helpers.rs::launch_session_streams_each_coding_surface_to_its_log_before_the_layout (+ logging::log_file_path unit tests); "pipe-pane really writes a file" fits the tmux_tests.rs adapter smoke test
- logging_enabled_bare_start_creates_per_branch_logs → FAKE — bare start over FakeBackend records StreamTo per coding surface (the wiring-gap regression); needs the start backend seam

#### tests/session_orchestration_robustness_e2e.rs — 4 tests, 46.00s
- keep 2 (add normal path; remove normal path), unit 1, merge 1
- three_agent_row_renders_equal_thirds_not_50_25_25 → UNIT — `agent_row_widths` (src/tmux/layout.rs:31) table
- dashboard_row_spans_full_width_and_five_agent_row_is_one_fifth_each → MERGE — into the `agent_row_widths` table above (row with dashboard top row)
- add_preserves_every_agent_pane_mapping → KEEP — `add` normal path (pane count == roster, pane_current_path mapping)
- remove_middle_agent_kills_only_that_pane → KEEP — `remove` normal path (only that pane killed)
- flakes: none

#### tests/session_schema_version_e2e.rs — 5 tests, 0.51s
- leave 2, merge 1, unit 2
- known flakes: none
- status_errors_on_a_newer_session_file_for_this_repo, start_fails_and_leaves_a_newer_session_file_byte_identical (x2) → LEAVE — binary refuses before tmux is touched (TmuxTestEnv is only a safety net); cheap
- another_repositorys_newer_session_file_is_skipped → UNIT — session::find_session_for_repo_in (library call already; move to src/session tests)
- saving_never_replaces_a_newer_session_file → MERGE — the src/session store newer-schema save guard (library call save_session_in; no binary)
- saving_never_replaces_a_file_whose_schema_version_is_not_an_integer → UNIT — session::wire::decode_value non-integer schema case (src/session/wire.rs)

#### tests/session_stale_hygiene.rs — 14 tests, 21.50s
- keep 1 (purge --stale normal path), unit 9, fake 1, merge 3. Not in known_flakes.
- purge_stale_removes_stale_receipt_only → KEEP — purge --stale end to end (no tmux session created)
- status_reports_stale_for_active_receipt_with_dead_tmux → UNIT `DisplayStatus::from_receipt` (src/session.rs:123) + status over FakeBackend `script_session(.., Stale)`
- start_recovers_a_stale_session_on_its_worktrees → FAKE — `recover_session_detached` with a backend; assert same worktrees
- start_on_a_stale_session_prints_the_recovery_notice → UNIT `warn_if_recovering_stale` (src/commands/start.rs:1409)
- stale_recovery_ignores_the_launch_selection → MERGE src/commands/start.rs::existing_session_action_table (+ `selection_ignored_notice`)
- purge_stale_with_nothing_stale_exits_zero, purge_stale_with_force_is_well_defined, purge_stale_default_scope_leaves_other_repo_stale_session_intact, purge_stale_all_repos_sweeps_every_repository, purge_stale_never_purges_a_live_session_in_the_current_repository, purge_stale_all_repos_never_purges_a_live_session_in_another_repository → UNIT — extract `select_stale(sessions, repo_root: Option<&Path>, liveness: impl Fn(&Session)->SessionLiveness) -> Vec<Session>` from `purge_stale` (src/commands/purge.rs:329); one table test
- purge_stale_skips_a_session_with_uncommitted_work → MERGE src/commands/purge.rs::keep_policy_leaves_a_dirty_session_untouched
- purge_preview_lists_dirty_worktrees → UNIT `dirty_worktree_lines` / `preview` (src/commands/purge.rs:160/194); drop the real TTY
- purge_all_repos_without_stale_is_rejected_by_the_binary → MERGE src/cli.rs::purge_all_repos_without_stale_is_rejected

#### tests/skill_package_registry.rs — 11 tests, 1.91s
- keep 1 (binary carries embedded assets), unit 9, merge 1
- the_binary_renders_bundled_skills_with_no_assets_on_disk → KEEP — init with a copied binary; an embedding property that only the binary can show; no tmux
- every_package_file_is_registered_and_every_registered_file_exists, the_conformance_check_names_an_unregistered_file, every_bundled_package_validates_as_a_standardized_skill, each_helper_belongs_to_one_package, the_cli_setup_skill_is_a_registered_package_without_helpers, every_helper_shipping_package_carries_the_shared_preamble, an_overrides_script_is_not_installed, each_pre_package_path_maps_to_one_registered_package_file, a_content_requirement_on_a_pre_package_path_is_checked_against_the_package_file → UNIT — these already call the library (skills::bundled_packages, validate_skill_dir); move them to src/skills.rs
- init_writes_the_same_files → MERGE — into cli_init_installs_packages.rs::init_installs_every_package_at_the_root

#### tests/skill_user_override_launch_e2e.rs — 1 test, 6.47s
- unit 1
- a_user_override_reaches_agents_launched_by_start_and_added_by_add → UNIT — skills::resolve_from (src/skills.rs:1028) with roots built from a temp HOME, plus a check that render_worktree_skills (:1743) uses the production roots

#### tests/speckit_wave_e2e.rs — 4 tests, 2.42s
- merge 3, unit 1
- known flakes: none
- only_the_first_open_feature_launches → MERGE — src/specs/speckit.rs::feature_wave_launches_the_first_open_feature_and_holds_the_rest
- all_features_restores_the_full_wave → MERGE — src/specs/speckit.rs::all_features_wave_launches_every_current_phase
- a_phase_of_only_human_tasks_launches_nothing_and_says_why → MERGE — src/specs/speckit.rs::phase_of_only_human_tasks_produces_no_entry_and_waits
- a_named_selection_is_not_narrowed → UNIT — the selection path in start: plan_wave is applied only for --from-all-specs (extract the guard next to speckit::plan_wave callers)

#### tests/specs_supervisor_filter_matrix.rs — 18 tests, 1.47s
- unit 18
- all 18 cells (from_all_specs ×3, specs_named ×4, branches_explicit ×3, picker_requires_tty ×3, bare ×3, markdown/speckit backend ×2) → UNIT — one table over a pure selection fn: extract `launch_targets(selection, supervisor, tty) -> Vec<branch> | Err` from `apply_spec_mode`/`discover_specs` (src/commands/spec_mode.rs:96/:50)
- flakes: none

#### tests/start_dirty_rebase_e2e.rs — 6 tests, 13.39s
- unit 4, fake 1, merge 1. Not in known_flakes.
- start_reuses_a_dirty_surviving_worktree_without_a_rebase → UNIT `rebase_skip_reason_with` (src/git.rs:1371) with the existing `dirty_check_fake` + `rebase_skip_notice` (src/commands/launch.rs:271)
- start_rebases_a_branch_without_a_worktree_and_leaves_a_dirty_main_checkout_alone → MERGE src/git.rs::create_worktree_rebases_a_branch_without_a_worktree_in_its_new_worktree
- start_rebases_a_surviving_worktree_whose_only_changes_are_managed → UNIT `rebase_skip_reason_with` (managed-only status → None)
- supervised_start_completes_over_a_dirty_worktree → FAKE — supervisor launch over FakeBackend + FakeCommandRunner dirty status
- help_documents_the_dirty_tree_rebase_skip → UNIT clap help text in src/cli.rs (cf. start_help_describes_unattended_as_escalating_not_approving)
- start_no_rebase_on_a_dirty_worktree_prints_no_notice → UNIT — extract `rebase_notice(no_rebase, skip_reason) -> Option<String>` (src/commands/launch.rs); also replaces flaky add_remove_e2e.rs::add_no_rebase_on_a_dirty_worktree_prints_no_notice

#### tests/start_force_integration.rs — 10 tests, 7.34s
- keep 1 (start --from-specs refusal, no tmux), unit 5, merge 4
- untracked_openspec_change_refuses_the_bare_launch → KEEP — start --from-specs guard: exit 2, nothing created. Cheap, no tmux; make it a table test over bare/coordinated/--force/--dry-run
- untracked_openspec_change_refuses_the_coordinated_launch, force_launches_and_says_once_that_it_ignored_the_specs, dry_run_previews_uncommitted_specs_with_a_warning → MERGE — into untracked_openspec_change_refuses_the_bare_launch (table rows)
- force_launches_a_real_session_from_uncommitted_specs → MERGE — into force_launches_and_says_once_that_it_ignored_the_specs (dry-run). This is the file's only tmux test, and the start KEEP tests already cover a real launch
- modified_markdown_spec_refuses_the_launch, committed_specs_launch_without_any_uncommitted_message, openspec_change_is_checked_without_any_specs_dir_entry, speckit_feature_is_checked_in_its_feature_directory, a_spec_outside_the_repository_is_not_checked → UNIT — git::check_uncommitted_specs (src/git.rs:1979); three of these already call it directly, so move them to src/git.rs

#### tests/start_mode_flags_e2e.rs — 5 tests, 1.95s
- unit 5
- an_alias_warns_once_and_matches_the_canonical_flag, the_supervisor_alias_names_its_replacement, no_warning_without_use → UNIT — `deprecation::warn`/`notice` (src/deprecation.rs:284/:189) + clap parse equivalence in src/cli.rs
- help_and_completions_hide_the_deprecated_spellings, unattended_help_escalates_and_approves_nothing → UNIT — `Cli::command()` introspection (hidden args, help text) in src/cli.rs
- flakes: none

#### tests/start_resume_summary_e2e.rs — 3 tests, 9.30s
- unit 1, fake 2
- resuming_a_session_prints_each_agents_resume_mode_and_work → UNIT — `render_resume_summary` (src/commands/resume_summary.rs:129) for modes/missing worktree; ordering before attach hint as a FB recover case
- a_fresh_launch_prints_no_resume_summary → FAKE — start over FB, Output has no summary
- recovering_a_stale_session_keeps_its_work_and_prints_the_resume_summary → FAKE — recover over FB with session alive=false: reuses existing worktrees, prints summary
- flakes: none

#### tests/start_spec_launch_parity_integration.rs — 14 tests, 94.44s
- keep 1 (start --from-specs normal path), unit 3, fake 10
- known flakes: none
- spec_driven_launch_submits_boot_prompt_with_task_prompt → KEEP — start --from-specs normal path (probe log shows submission)
- openspec_launch_submits_the_entry_point_as_a_second_line → FAKE — entry_points::submit_entry_points_with + fake clock; existing tests there (one_idle_capture_is_not_enough_to_type) cover the timing; assert a second SendText + Enter
- a_pane_whose_cli_exited_gets_no_entry_point_typed → FAKE — FakeBackend::script_foreground_process(shell) → no SendText (recover.rs::a_pane_left_at_a_shell_gets_no_prompt_and_keeps_it_held is the template)
- markdown_launch_types_no_second_line → UNIT — build_task_prompt for the Markdown backend declares no entry point (src/commands/launch.rs::task_prompt_markdown_backend_uses_sidecar_pointer + check entry_point None)
- bare_pre_fill_ends_with_the_worktree_rule_and_is_not_submitted → FAKE — bare launch over FakeBackend records PrefillText (not SendText) ending with the rule; compose_launch_prompt ordering is already unit-tested
- spec_driven_launch_applies_resolved_approval_flags, bare_launch_applies_resolved_approval_flags (x2) → UNIT — config::resolve_approval_flags (src/config/supervisor.rs:903) + launch::compose_agent_launch; see launch.rs::attach_agent_appends_session_id_after_approval_flags
- spec_driven_launch_writes_per_repo_discovery_file → FAKE — the start --from-specs path over FakeBackend + temp repo; assert launch::write_repo_discovery_file output
- spec_driven_launch_without_broker_submits_task_prompt_but_no_boot_block → FAKE — FakeBackend SendText content without the boot block (compose_launch_prompt with broker off)
- spec_driven_launch_withholds_injection_until_pane_is_ready → FAKE — script_screens(not-ready, ready) on FakeBackend; no SendText before ready (launch.rs::supervisor_launch_gates_injection_on_readiness pattern)
- spec_driven_launch_fails_loudly_on_stuck_dialog, bare_launch_fails_loudly_on_stuck_dialog (x2) → FAKE — gate_pane_or_fail_on_dialog with a scripted dialog screen; launch.rs::dialog_stuck_result_fails_loudly_only_for_dialog_stuck covers the mapping
- spec_driven_launch_injects_per_pane_for_multiple_specs → FAKE — three specs; each surface 1..3 gets its own SendText (FakeBackend::operations_on)
- spec_driven_launch_survives_a_send_keys_failure → FAKE — FakeBackend send failure; the session is still saved and the discovery file written

#### tests/start_tracked_generated_e2e.rs — 1 test, 7.18s
- fake 1
- tracked_helper_copies_warn_once_without_changing_the_launch → FAKE — start over FB warns once; detection/remedy already UNIT (`tracked_generated_files`/`tracked_generated_remedy` src/init.rs:100/:169, tests :2704+)
- flakes: none

#### tests/status_json_cli_session_id.rs — 3 tests, 1.50s
- keep 1 (status normal path), unit 2
- known flakes: none
- status_json_exposes_assigned_cli_session_id → KEEP — status --json normal path (no tmux)
- status_json_shows_null_for_unassigned_cli_session_id, human_status_output_does_not_mention_cli_session_id (x2) → UNIT — the status JSON/human renderers in src/commands/status.rs over a Session value

#### tests/status_json_usage.rs — 11 tests, 0.83s
- unit 11. No tmux; receipt plus transcript fixtures run through the binary
- a_worker_with_a_usage_report_shows_its_token_totals, a_session_git_paw_did_not_launch_is_excluded, an_unknown_worker_is_null_and_counted_in_the_total, runs_before_the_session_are_excluded → UNIT — status::worker_usage (src/commands/status.rs:204) and usage::aggregate (src/usage.rs:116)
- worker_and_delegate_usage_are_grouped_by_profile, no_profiles_yields_an_empty_object → UNIT — status::usage_by_profile (status.rs:136)
- recorded_invocations_are_summed_apart_from_the_workers, no_invocations_yield_a_null_orchestrator_usage → UNIT — status::orchestrator_usage_json / invocation_usage (status.rs:223, :235)
- existing_worktree_fields_are_unchanged → UNIT — status_json key set (next to status.rs::usage_json_bytes_are_pinned)
- human_status_is_byte_identical_with_and_without_usage, human_status_is_unchanged_by_recorded_invocations → UNIT — status() in-process with CaptureOutput and no live terminal

#### tests/status_wave_e2e.rs — 4 tests, 2.83s
- unit 4. No tmux; in-process broker and the binary
- a_stalled_wave_is_visible_in_status, a_progressing_wave_adds_no_line → UNIT — extract `wave_line(&WaveStatus) -> Option<String>` in src/commands/status.rs
- json_status_carries_the_wave_object → UNIT — status::status_json (src/commands/status.rs:52)
- another_repositorys_broker_does_not_supply_this_sessions_wave → UNIT — broker identity check in status.rs (same rule as status.rs::another_repositorys_broker_is_never_reported_running)

#### tests/stop_confirmation_test.rs — 2 tests, 3.12s
- keep 1 (stop normal path), merge 1. Not in known_flakes.
- stop_kills_session → KEEP — stop kills tmux, keeps state
- stop_never_prompts → MERGE stop_confirmation_test.rs::stop_kills_session (same non-TTY run; no-confirm field already pinned by command_library.rs::stop_options_carry_no_force_or_confirmation_field)

#### tests/supervisor_integration.rs — 8 tests, 2.52s
- keep 1 (start --dry-run normal path), unit 6, merge 1
- test_cmd_supervisor_dry_run_prints_session_plan → KEEP — coordinated `start --dry-run` plan
- test_supervisor_agents_md_written_for_repo_root → UNIT — AGENTS.md section rendering (src/init.rs / src/commands/supervisor.rs)
- test_broker_url_injection_wiring → UNIT — launch-command env build in src/commands/launch.rs
- test_approval_flags_wiring, dry_run_reports_the_agent_approval_level_only, approval_key_leaves_every_planned_command_byte_identical → UNIT — `approval_line` (src/commands/launch.rs:440) / `resolve_for_launch` (src/agent_cli/profile.rs:734)
- dry_run_agent_commands_resolve_from_agent_approval → MERGE — supervisor_integration.rs::test_approval_flags_wiring
- unattended_dry_run_reports_the_headless_hand_off → UNIT — in-process coordinated dry run (src/commands/supervisor.rs:706) with recording Output
- flakes: none

#### tests/supervisor_reattach_integration.rs — 2 tests, 10.52s
- unit 1, fake 1
- known flakes: none
- supervisor_restart_refuses_rather_than_forking_a_parallel_session → FAKE — the cmd_supervisor path through start::handle_existing_session with FakeBackend::script_session(alive) for the existing session (existing_session_action_table already covers the decision)
- a_distinct_repo_sharing_a_project_name_still_gets_its_own_suffixed_session → UNIT — SessionName::with_collision_suffix + tmux resolve_session_name (src/domain.rs:148, src/tmux/tests.rs::resolve_session_name_appends_suffix_on_collision) + the repo_path match in existing_session_for_start (src/commands/start.rs:1476)

#### tests/supervisor_specs_cli_resolution_integration.rs — 3 tests, 2.06s
- unit 3
- supervisor_specs_honours_default_spec_cli_not_the_agent_cli_fallback, supervisor_specs_paw_cli_still_wins_over_default_spec_cli, supervisor_specs_cli_flag_still_overrides_everything → UNIT — interactive::resolve_cli_for_specs (src/interactive/resolver.rs:350); the supervisor path only needs to be shown to call it

#### tests/sweep_sh_answer_advanced_main.rs — 5 tests, 21.81s
- script 4, unit 1
- answer_publishes_an_agent_answer_to_the_recipient, answer_without_re_omits_the_field, advanced_main_with_an_unresolvable_branch_publishes_nothing, a_missing_argument_publishes_nothing → SCRIPT — `sweep.sh answer|advanced-main` against a stub publish server; binary used only for per-test `git paw init` to install the script — drop, install from `git_paw::init::bundled_scripts()`; no tmux
- neither_verb_is_granted_by_setup_cli → UNIT — pure constant check on `SWEEP_GRANTED`/`SWEEP_NEVER_GRANTED`; move next to them (src/commands/setup_cli.rs)
- flakes: answer_publishes_an_agent_answer_to_the_recipient

#### tests/sweep_sh_approve.rs — 8 tests, 45.61s
- script 6, merge 2. Not in known_flakes. Real tmux serves only as the capture source and send-keys sink, so it can be dropped for the recording fake `tmux` from sweep_sh_targets.rs; that also removes `#[serial]`.
- approve_sends_keys_on_live_prompt → MERGE sweep_sh_approve.rs::approve_of_a_roster_agents_pane_proceeds (same live-prompt approve)
- approve_sends_nothing_when_prompt_cleared → MERGE sweep_sh_live_gate_parity.rs::rust_gate_and_sweep_helper_agree_on_shared_fixtures ("cleared before send" path)
- approve_refuses_pane_zero, approve_refuses_the_dashboard_pane_by_roster, approve_refuses_a_pane_no_roster_entry_claims, approve_refuses_a_non_numeric_pane, approve_of_a_roster_agents_pane_proceeds, approve_reaches_the_first_agent_of_a_broker_less_session → SCRIPT — sweep.sh target/role gate; switch to the fake tmux

#### tests/sweep_sh_approve_claim.rs — 5 tests, 9.16s
- script 5
- known flakes: none
- every test → SCRIPT — exercises sweep.sh approve's claim file. tmux is a recording fake on PATH (no real server), so it is fine. The real binary is used only for `git paw __prompt-profile` (the durable-grant marker); a stub on PATH could print the default marker. Keep the real binary in a_claim_taken_at_the_rust_path_blocks_the_shell_approver, because the claim-path contract needs the Rust side (it uses the library claim_path, not the binary).
- a_claim_taken_at_the_rust_path_blocks_the_shell_approver, the_approve_claim_is_shared_between_the_root_and_a_worktree, an_unclaimed_pane_is_approved_and_the_claim_is_released, a_claim_older_than_the_ttl_is_stolen_and_the_pane_is_approved, pane_zero_is_still_refused_and_takes_no_claim (x5) → SCRIPT — as above

#### tests/sweep_sh_approve_options.rs — 6 tests, 8.27s
- script 6. Already uses a fake `tmux` and a recording git shim. The real binary is put first on PATH, but with a numeric pane target `git paw __pane`/`__send` is not called, so the binary can be dropped
- two_option_prompt_sends_digit_one_then_enter, three_option_prompt_answers_once_with_option_one, approve_does_not_judge_the_command, broad_grant_in_option_one_sends_nothing, cleared_prompt_sends_zero_keystrokes, classify_subcommand_is_rejected_as_unknown → SCRIPT — sweep.sh approve key sequence

#### tests/sweep_sh_broker_window.rs — 1 test, 2.25s
- script 1. Not in known_flakes.
- snapshot_finds_the_coding_pane_with_the_broker_window_selected → SCRIPT — pins real tmux `list-panes` current-window semantics. A fake would only restate the assumption, so keep real tmux.

#### tests/sweep_sh_conflict_ack.rs — 3 tests, 17.35s
- script 3. Flaky: `conflict_ack_publishes_a_tagged_feedback_to_both_agents`. No tmux. The binary is used for `git paw init` (replace with `packages::install_helper`) and on PATH for `git paw __authority` (replace with a `git` shim). Both can be dropped, which likely removes the flake (init under load).
- conflict_ack_publishes_a_tagged_feedback_to_both_agents, conflict_ack_note_rides_as_a_separate_error_entry, conflict_ack_without_a_file_is_rejected_and_publishes_nothing → SCRIPT — sweep.sh conflict-ack payload against a stub broker

#### tests/sweep_sh_delivery.rs — 9 tests, 12.26s
- script 9
- feedback_gate_prints_the_seq, verified_prints_the_seq, freeze_prints_the_seq, answer_and_conflict_ack_print_their_seqs, a_worker_publish_prints_no_response_body, delivery_against_a_broker_without_read_cursors_is_unknown, delivery_reports_unread_then_read, delivery_without_a_seq_lists_the_unread_messages, delivery_for_an_unknown_agent_is_not_read → SCRIPT — helper verbs against an in-process `start_broker`; no tmux; binary on PATH only for the helpers' `git paw __broker-url`/profile fallbacks — droppable where the config pins the port. One `python3` old-broker stub (cursor-less) is fine
- flakes: none (sibling tests/sweep_sh_conflict_ack.rs is listed)

#### tests/sweep_sh_live_gate_parity.rs — 3 tests, 77.32s
- unit 1, script 2. No real tmux (a fake `tmux` on PATH). Not in known_flakes.
- sweep_sh_parses_under_bash_n → SCRIPT — `bash -n` only; uses no tmux or binary. Could move into sweep_sh_conventions.rs.
- one_source_is_read_by_both_consumers → UNIT — compare `prompt_profile_field` (src/main.rs:986; move to lib) with `claude_prompt_profile()`. No subprocess needed.
- rust_gate_and_sweep_helper_agree_on_shared_fixtures → SCRIPT — the fake tmux is already used. The cost is N fixtures × (bash + real `git paw __prompt-profile` spawn). Keep the binary (it is the parity contract), but resolve the profile once and reuse it across fixtures, or run fixtures in parallel.

#### tests/sweep_sh_per_pane_profile.rs — 6 tests, 15.20s
- script 5, unit 1
- the_helper_and_the_loop_read_each_pane_approval_markers_the_same_way, a_pane_with_no_recorded_cli_resolves_the_session_cli_in_the_helper, the_helper_and_the_loop_read_each_pane_the_same_way, the_approve_guard_reads_the_pane_own_broad_grant_marker, sweep_approve_honours_an_overridden_cursor_glyph → SCRIPT — `sweep.sh detect-stuck/approve` per-pane profile; "tmux" is a recording shell shim, not a server (nothing to drop); the built binary on PATH serves `git paw __prompt-profile`, which is the thing under test — keep it
- sweep_sh_defines_no_cursor_glyph_outside_the_profile_fallback → UNIT — text check of the embedded sweep.sh asset; move to src/init.rs or src/skills.rs tests, no binary
- flakes: none

#### tests/sweep_sh_roster_resolution.rs — 6 tests, 9.17s
- script 6. Already uses a fake `tmux` shim and a TCP stub; no real tmux and no binary
- pane_path_resolves_to_its_agent_from_the_discovery_file, status_shows_a_roster_agent_on_any_branch_prefix, status_without_a_discovery_file_uses_the_broker_id_rule, status_shows_a_roster_agent_the_broker_has_not_seen, status_without_a_discovery_file_adds_no_not_seen_rows, a_subcommand_needing_the_session_reports_when_none_is_found → SCRIPT — sweep.sh roster and status parsing; nothing to drop

#### tests/sweep_sh_session_discovery.rs — 2 tests, 8.47s
- script 2. Not in known_flakes. No tmux. The binary is used for `git paw init` only, so install via `packages::install_helper` (droppable).
- sweep_sh_discovers_session_name_and_broker_port, sweep_sh_run_inside_an_agents_worktree_finds_the_session → SCRIPT — sweep.sh discovery against a stub broker

#### tests/sweep_sh_startup_cost.rs — 4 tests, 7.88s
- script 4
- the_usage_text_runs_no_git_paw_call, a_profile_reading_verb_makes_one_profile_call, two_broker_calls_resolve_the_url_once → SCRIPT — count `git paw` calls from sweep.sh via a `git` shim; "tmux" is a shim (no server). The real binary behind the shim can be replaced by a canned-answer stub (only call count matters)
- profile_values_equal_the_per_field_lookup → SCRIPT — parity with the real `__prompt-profile`; needs the built binary, keep it
- flakes: none

#### tests/sweep_sh_status_publish.rs — 5 tests, 13.86s
- script 5
- plain_form…, rich_form…, phase_only_form_omits_detail, non_json_detail_is_rejected…, json_array_detail_is_rejected… → SCRIPT — `sweep.sh status-publish` against a stub; binary only for per-test `git paw init` install — drop via `bundled_scripts()`; no tmux. Could collapse to one table test over shared fixture
- flakes: none

#### tests/sweep_sh_stuck_detection.rs — 15 tests, 83.66s
- script 15
- all 15 (permission/fresh/paste/dedup/stream-timeout/context-bloat ×2/no-progress ×3/marker-vs-no-progress/blocked-on-supervisor ×2/each_shape_dedups, marker_source_does_not_change_the_verdict) → SCRIPT — test `sweep.sh stuck-eval`. Binary use: (a) per-test `git paw init` only to install sweep.sh — drop it, write `git_paw::init::bundled_scripts()` (src/init.rs:51) into the temp repo (this init is the 10-18 s setup the flake notes blame); (b) built binary on PATH for `git paw __prompt-profile` — needed only by marker_source_does_not_change_the_verdict; the rest can run on the fallback or keep it (cheap call). No tmux.
- flakes: permission_prompt_with_stale_heartbeat_publishes_stuck, each_shape_dedups_per_agent_and_shape (both blamed on `git paw init` budget, fixed by (a))

#### tests/sweep_sh_targets.rs — 15 tests, 24.10s
- script 15. Not in known_flakes. tmux is already a recording fake. The binary is used only through the PATH fallthrough for `git paw __prompt-profile`. Make the existing `git` shim answer that too to drop the binary, except for the two profile-sensitive tests, which can shim fixed profiles.
- all 15 (approve_/capture_/tell_ by id or index, refusals, lookup failure, stderr trailing line, pane-zero, owner profile) → SCRIPT — sweep.sh target resolution; already cheap per test

#### tests/sweep_sh_tmux_fallback.rs — 3 tests, 4.75s
- script 3
- sweep_sh_reads_documented_fields_and_ignores_unknown_extra → SCRIPT — no tmux
- sweep_sh_prefers_per_repo_json_over_live_tmux_session, sweep_sh_falls_back_to_live_tmux_session_name → SCRIPT — the real tmux server on a dedicated socket only answers `tmux display-message -p '#S'`. A fake `tmux` shim on PATH (as in sweep_sh_approve_options) can replace it

#### tests/sweep_verdict_authority.rs — 15 tests, 27.21s
- script 15
- known flakes: none
- every test → SCRIPT — exercises sweep.sh/broker.sh verbs against an in-process broker. The binary is used only as `git paw __authority`, so the helper can read the session credential, and is real in all 15. Keep one test with the real binary (sweep_verified_sends_the_authority_header). The other 14 can put a stub `git-paw` on PATH that prints the credential, or exits 1 for the no-credential cases. That removes the per-test binary spawn and session-dir plumbing.
- sweep_verified_sends_the_authority_header, sweep_conflict_ack_sends_the_authority_header, sweep_feedback_gate_sends_the_authority_header (x3) → SCRIPT — header carried per verb; table them into one test over the three verbs
- sweep_verified_with_a_wrong_credential_is_refused, sweep_verified_without_a_credential_publishes_nothing (x2) → SCRIPT — stub binary can drop
- a_delegate_cannot_publish_a_verdict_through_the_helper, sweep_sh_publishes_nothing_inside_a_delegate_run, broker_sh_refuses_inside_a_delegate_run_and_publishes_outside_one (x3) → SCRIPT — GIT_PAW_DELEGATE guard in the shell; binary not needed at all (use a stub)
- sweep_verified_carries_the_worktree_tip, sweep_verified_without_a_resolvable_tip_publishes_nothing, sweep_verified_on_a_frozen_branch_uses_the_frozen_tip (x3) → SCRIPT — tip resolution in sweep.sh; binary can be a stub
- sweep_freeze_then_a_verdict_lifts_the_marker, sweep_freeze_refused_by_the_broker_leaves_no_marker, sweep_unfreeze_removes_a_stale_marker_and_freeze_refuses_the_main_checkout (x3) → SCRIPT — freeze-marker logic; binary can be a stub
- sweep_advanced_main_carries_the_merged_tip_with_the_credential → SCRIPT — binary can be a stub

#### tests/terminal_output_guard.rs — 6 tests, 15.30s
- leave 4, merge 2
- known flakes: none
- piped_subcommand_output_carries_no_escape_sequence, no_color_piped_output_carries_no_escape_sequence (x2) → LEAVE — a standing guard over every subcommand's real stdout (binary, no tmux); cost is many spawns, so merge into one loop that runs both env variants per command
- replay_prints_the_recording_without_its_escapes, replay_with_color_passes_the_recording_escapes_through (x2) → MERGE — src/replay.rs::replay_stripped_strips_ansi (+ replay_colored_with_path unit)
- no_color_suppresses_escapes_on_a_terminal → LEAVE — PTY via `script`, no tmux; this is clap/anstream behaviour
- help_enumeration_covers_the_documented_subcommands → LEAVE — guard-of-guard, no binary needed (clap enumeration)

#### tests/terminal_port_audit.rs — 8 tests, 0.86s
- static 8 (no change). Static source audits: they grep `src/` for `Command::new("tmux")` and run no tmux or binary; the tmux flag is a text match. Not in known_flakes.
- all 8 → STATIC — already cheap, leave in place

#### tests/terminal_service_surface.rs — 3 tests, 0.57s
- keep 3 (tmux adapter contract, no binary; not a command test)
- tmux_service_is_a_detached_window, stopping_a_service_closes_its_window, a_gone_session_has_no_running_service → KEEP — real-tmux adapter smoke that argv goldens (src/terminal/tmux_tests.rs) cannot show; natural home for one large-grid smoke from configurable_grid_e2e
- flakes: none

#### tests/test_isolation_e2e.rs — 10 tests, 2.48s
- script 10 (8 tests + 2 `#[ignore]` probe children). Not in known_flakes.
- the_runner_* (5), a_long_caller_tmpdir_keeps_socket_paths_short, an_unisolated_test_binary_refuses_to_spawn_tmux, a_live_paw_session_does_not_block_setup → SCRIPT — they test scripts/test-runner.sh's tmux isolation. Real tmux is the subject, so it cannot be dropped. Cheap; leave as is.
- probe_sets_up_a_repo_then_starts_tmux, probe_starts_tmux_sessions → SCRIPT — ignored children driven by the tests above

#### tests/unattended_drive_e2e.rs — 21 tests, 204.36s
- keep 1 (start --unattended normal path), unit 3, fake 8, merge 9. Flaky: `unattended_reports_escalated_for_review_when_branch_unmerged`, `unattended_reports_completed_when_branch_is_merged`
- unattended_reports_completed_when_branch_is_merged → KEEP — start --unattended runs to completion. Fix the flaky `commit_ahead` fixture by committing before launch.
- unattended_rebinds_a_loop_to_a_live_session_after_heartbeat → FAKE — `revive_for_drive` + `bind_drive_loop` (src/commands/supervisor.rs) over FakeBackend; assert no surface ops. Release semantics are already in loop_binding.rs::a_first_loop_binds_and_releasing_lets_the_next_bind_at_once
- second_unattended_loop_on_a_live_session_is_refused → MERGE src/supervisor/loop_binding.rs::a_fresh_binding_of_the_same_instance_refuses_the_second_loop
- unattended_rebind_uses_the_recorded_broker_endpoint → UNIT `session_broker_config` (src/commands/supervisor.rs:1216)
- unattended_rebind_does_not_attach_the_terminal_on_a_tty → UNIT — extract `attaches_after_launch(mode, stdin_is_tty) -> bool` (src/commands/start.rs); drop the pty-in-tmux-pane harness
- unattended_revives_a_paused_session_then_drives → FAKE — `revive_for_drive` paused branch over FakeBackend
- unattended_recovers_a_stopped_session_then_drives → FAKE — same, stopped branch; plus UNIT `reattach_bind_mode` (supervisor.rs:1202)
- unattended_recovers_a_stale_session_then_drives → FAKE — same, stale branch
- killing_the_tmux_server_ends_the_drive_loop → FAKE — `drive_loop` with a SessionInstanceGuard fake returning `TornDownReason` + FakeClock
- a_stale_rebind_supersedes_the_dead_loop → MERGE src/supervisor/loop_binding.rs::recovery_supersedes_a_leftover_binding
- unattended_refuses_a_bare_session → UNIT `ensure_drivable` (src/commands/supervisor.rs:1185)
- unattended_heartbeat_exits_with_summary → MERGE src/supervisor/drive.rs::loop_exits_on_heartbeat_when_never_completing
- detached_unattended_run_completes_past_the_heartbeat → MERGE src/supervisor/drive.rs::branch_tip_movement_defers_the_heartbeat (FakeClock)
- unattended_escalates_live_prompt_then_completes → MERGE src/supervisor/drive/decide.rs::a_live_prompt_yields_escalation_effects_and_no_keystroke
- unattended_escalates_live_prompt_with_trailing_task_region → MERGE src/supervisor/permission_prompt.rs::live_prompt_with_trailing_task_region_still_fires
- unattended_escalates_live_prompt_without_blocking_other_agent → FAKE — `drive_loop` with two PaneCapture panes; FakeBackend records no keystroke op for alpha
- unattended_records_the_escalation_on_the_broker_and_types_nothing → FAKE — `drive_loop` with StatusFetcher/AlertSink fakes; assert no `is_keystroke()` op
- unattended_reports_escalated_for_review_when_branch_unmerged → MERGE src/supervisor/drive/decide.rs::an_escalated_wave_still_reports_its_unmerged_branches / summary_completes_only_when_every_branch_is_merged
- unattended_escalates_a_rate_limited_worker_and_keeps_going → MERGE src/supervisor/drive/decide.rs::a_cli_unavailable_banner_is_escalated_verbatim
- unattended_hands_an_ambiguous_question_to_a_headless_one_shot → FAKE — `drive_loop` with a fake escalation port; stdin-not-argv is already in escalation.rs unit tests
- a_budget_breach_under_abandon_exits_non_zero_and_leaves_the_worker_running → MERGE src/supervisor/drive/decide.rs::a_spent_budget_applies_the_exhaustion_policy_once + abandon_records_the_branch_without_an_escalation_or_unconsented_learning

#### tests/wire_script_parity.rs — 1 test, 23.70s
- script 1
- every_helper_publishing_verb_decodes_through_the_wire_type → SCRIPT — local recorder listener, no tmux. The binary is only on PATH for `git paw __authority`; a shim can replace it

#### tests/worker_operator_isolation_e2e.rs — 3 tests, 15.34s
- fake 1, unit 2
- start_and_add_launch_claude_workers_with_identical_isolation → FAKE — compare the SpawnSurface command and env from the start and add paths, with a temp HOME in which .claude stays absent
- recovery_through_start_keeps_the_isolation → UNIT — cli_command_for_recovery / compose_agent_launch carry the isolation flag and env
- an_opted_out_worker_keeps_auto_memory_off → UNIT — next to src/worker_tests.rs::a_worker_profile_keeps_its_clis_operator_isolation (inherit_operator_config branch)

#### tests/worker_resume_recovery_e2e.rs — 8 tests, 35.31s
- keep 1 (start recovery of resumed workers), unit 2, fake 5
- each_resumed_worker_gets_the_resume_message_once → KEEP — start, recovery normal path with resume
- a_worker_stopped_before_its_first_prompt_relaunches_fresh_with_a_new_id → UNIT — recover::resume_decision (src/commands/recover.rs:167)
- the_resume_message_can_be_reworded_or_turned_off → UNIT — extract `resume_message_text(&PawConfig) -> Option<String>` in src/commands/recover.rs
- a_refused_resume_falls_back_to_a_fresh_launch_once → FAKE — relaunch_exited_worker (recover.rs:801) with a screen script showing the exited shell
- a_held_prompt_is_submitted_on_recovery_and_cleared, a_blocked_pane_is_warned_about_and_its_prompt_stays_held → FAKE — submit_held_boot_prompts (src/commands/start.rs:1850), which already has a FakeBackend test beside it
- a_paused_restart_sends_no_resume_message → FAKE — restart_from_pause_detached: no SendText
- an_unattended_recovery_nudges_resumed_workers_before_the_loop_runs → FAKE — recover_supervisor_session (recover.rs:1072): the order of operations puts the nudge before the drive loop is bound

#### tests/worktree_command_isolation.rs — 3 tests, 8.80s
- merge 3
- stop_inside_an_agent_worktree_does_not_stop_the_parent_session, purge_force_inside_an_agent_worktree_does_not_purge_the_parent_session, status_inside_an_agent_worktree_does_not_show_the_parent_session → MERGE — into src/session.rs::exact_lookup_does_not_resolve_a_worktree_to_its_owning_repository, plus a git::validate_repo unit test that it returns the worktree root. If a command-level guard is still wanted, one receipt-only stop test needs no tmux

#### tests/worktree_env_provisioning.rs — 6 tests, 3.39s
- fake 1, leave 5
- known flakes: none
- declared_env_file_is_copied_into_a_new_worktree, copied_env_file_is_independent_of_source_and_siblings, missing_declared_file_is_skipped_with_a_warning, absent_configuration_leaves_the_worktree_untouched, empty_vars_list_writes_no_port_lines (x5) → LEAVE — library-level provisioning over real git, no tmux/binary (empty_vars duplicates src/worktree_provision_tests.rs::empty_vars_assigns_no_ports, a MERGE candidate)
- provisioned_files_are_present_before_the_agent_cli_starts → FAKE — ordering: provision_worktree precedes SpawnSurface/SendText in launch::attach_agent; assert it over FakeBackend (files exist when the fake records the spawn)

#### tests/worktree_helper_provisioning.rs — 5 tests, 37.02s
- fake 4, merge 1. Not in known_flakes.
- supervisor_launch_ / add_ / bare_launch_ / spec_driven_launch_provisions_broker_helper_into_each_worktree → FAKE — per launch path, in-process over FakeBackend; assert `.git-paw/skills/coordination/scripts/broker.sh` exists before the first spawn op. Better: route all paths through one `prepare_agent_worktree` and unit-test that once.
- re_attaching_a_surviving_worktree_refreshes_the_helper → MERGE src/init.rs::provision_is_idempotent_and_refreshes_stale_helper

#### tests/worktree_lifecycle_hooks.rs — 11 tests, 4.28s
- fake 3, merge 8. Not in known_flakes.
- on_create_runs_in_the_worktree_after_port_provisioning → FAKE — start over FakeBackend; assert the hook ran before the first spawn op (ordering is the only part not unit-covered)
- placeholders_are_substituted_before_the_hook_runs → MERGE src/worktree_provision_tests.rs::both_placeholders_are_substituted
- hook_output_becomes_environment_in_env_local → MERGE worktree_provision_tests.rs::hook_output_is_merged_into_the_managed_block
- hook_output_coexists_with_allocated_ports → MERGE worktree_provision_tests.rs::ports_and_hook_keys_share_one_managed_block
- non_assignment_output_is_ignored → MERGE worktree_provision_tests.rs::non_assignment_output_is_ignored
- on_create_failure_is_reported_with_status_and_stderr → MERGE worktree_provision_tests.rs::a_failing_on_create_reports_its_status_and_stderr
- a_captured_secret_reaches_env_local_but_not_git_paws_own_output → MERGE worktree_provision_tests.rs::a_secret_value_never_reaches_the_reported_outcome
- absent_hooks_configuration_runs_no_command → MERGE worktree_provision_tests.rs::an_absent_hook_runs_no_command
- only_the_declared_command_runs_and_nothing_is_provisioned_for_it → MERGE worktree_provision_tests.rs::absent_configuration_provisions_nothing
- on_remove_runs_in_the_worktree_before_it_is_deleted → FAKE — remove over FakeBackend; hook-before-delete ordering (hook itself: worktree_provision_tests.rs::the_remove_hook_runs_in_the_worktree_with_placeholders_expanded)
- a_failing_on_remove_warns_but_still_removes_the_worktree → FAKE — remove over FakeBackend; warning surfaced, worktree gone

#### tests/worktree_shared_deps.rs — 10 tests, 4.38s
- fake 2, leave 8
- known flakes: none
- a_declared_gitignored_cache_is_linked_before_on_create, a_missing_main_tree_cache_is_created_empty_and_linked, an_absent_table_creates_no_link_and_leaves_the_worktree_unchanged, only_declared_links_are_shared_and_no_links_shares_nothing, unsafe_entries_are_skipped_with_a_warning_and_nothing_is_replaced, a_directory_only_ignore_pattern_is_refused_and_a_plain_one_is_linked_invisibly, a_main_tree_cache_reached_through_a_symlink_is_refused, links_target_the_main_worktree_when_run_from_a_linked_worktree (x8) → LEAVE — library-level worktree_provision::provision_worktree against real git, no tmux/binary
- git_paw_remove_keeps_the_shared_cache, git_paw_purge_force_keeps_the_shared_cache (x2) → FAKE — start+remove/purge through the binary and tmux only to reach detach_worktree; call purge::detach_worktree (and the unlink step) directly on a provisioned worktree (worktree_provision_tests.rs::unlinking_removes_only_links_into_the_main_tree is the template)

