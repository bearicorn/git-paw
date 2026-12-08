## 1. Detector

- [ ] 1.1 `cmd_detect_stuck` reads each agent's broker status from the `/status` JSON it already fetches and passes it to `stuck_eval` as a sixth argument; `stuck-eval` accepts the same argument for fixtures
- [ ] 1.2 `done`/`verified` → `not-stuck: <agent> (finished)`, no publish, after the pane-marker shapes
- [ ] 1.3 `committed` + idle input box at the pane's end (reuse `is_idle_input_box_line`) + counters unchanged across the window → publish status `committed`, phase `finished-idle`; a committed busy pane still falls through to `no-progress`
- [ ] 1.4 `finished-idle` dedup entry has no time expiry; it clears when a counter moves or the status changes
- [ ] 1.5 A deduped detection prints nothing on stdout; `--verbose` prints one stderr line
- [ ] 1.6 `detect-stuck` prunes `.sweep-progress` entries for agents not in the discovery roster; it leaves the file unchanged when the roster is unreadable or empty
- [ ] 1.7 Usage text names `--verbose` and `finished-idle`

## 2. Broker

- [ ] 2.1 Add `finished-idle` to `STALL_ALERT_PHASES` in `src/broker/delivery.rs`
- [ ] 2.2 Test: `broker::delivery::tests::a_finished_idle_alert_is_not_progress` (also asserts the recorded status stays `committed`); extend `a_stuck_detection_alert_is_not_progress` with the new phase

## 3. Tests (`tests/sweep_sh_stuck_detection.rs`, fixture-driven through `stuck-eval`, no tmux)

- [ ] 3.1 `finished_agent_is_not_no_progress` (table over `done` and `verified`)
- [ ] 3.2 `committed_idle_agent_is_finished_idle`, `prompt_marker_wins_over_finished_idle`, `committed_busy_agent_is_not_finished_idle`
- [ ] 3.3 `finished_idle_is_published_once`, `finished_idle_rearms_after_counter_moves`
- [ ] 3.4 `deduped_detection_prints_nothing`, `verbose_reports_deduped_detection_on_stderr`
- [ ] 3.5 `detect_stuck_prunes_progress_of_agents_not_in_roster`, `detect_stuck_keeps_progress_without_roster` (drive the prune step with a fixture roster file)
- [ ] 3.6 Existing no-progress tests keep passing with the extra argument omitted (empty status behaves as before)

## 4. Skill and docs

- [ ] 4.1 Orchestrator `SKILL.md` "Detecting stuck agents": `finished-idle` is not a stall; read the pane, then verify or ask the worker
- [ ] 4.2 Test: `tests/skill_stuck_shapes_prose.rs::skill_explains_finished_idle`
- [ ] 4.3 User guide coordination chapter and CHANGELOG entry
- [ ] 4.4 `openspec validate stuck-detection-finished-idle --strict` passes
