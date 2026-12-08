## Why

When we dogfooded git-paw 0.22.0 in another repository, `sweep.sh detect-stuck` reported two finished workers as `no-progress` on every
5-second poll. Both had committed (broker seq 29 and 38), written a final report and gone idle without
publishing `done`. The repeats were deduplicated but still printed.

- `cmd_detect_stuck` reads broker `/status` only for `last_seen`, never for the agent's status. A
  `committed`, `done` or `verified` worker has counters that no longer move, so it reaches the
  no-progress check and is flagged once the window passes.
- A deduplicated detection still prints `stuck: <agent> (no-progress, deduped)` on every sweep. It
  publishes again after each 300-second dedup window.
- The synthetic publish carries status `working`, which is wrong for a worker that has committed.
- `.git-paw/.sweep-progress` keeps entries for agents from earlier sessions.

## What Changes

- A worker at `done` or `verified` is never `no-progress`. The detector prints
  `not-stuck: <agent> (finished)` and publishes nothing.
- A worker at `committed` whose pane ends at an idle input box, with counters unchanged across the
  window, is classified `finished-idle`. It is published once per state change, with status `committed`.
  Pane-marker shapes still win. A committed worker that is still busy can still be `no-progress`.
- A deduplicated detection prints nothing on stdout. `--verbose` prints one line on stderr.
- `detect-stuck` drops `.sweep-progress` entries for agents not in the current session's roster. With
  no readable roster it changes nothing.
- The broker treats `finished-idle` like the other stall-alert phases: it is not wave progress.
- The orchestrator skill explains `finished-idle`: read the pane, then verify the work or ask the worker.

## Impact

- `assets/agent-skills/orchestrator/scripts/sweep.sh`: `stuck_eval` takes the broker status as a new
  sixth argument, plus the finished-idle rule, the silent dedup, `--verbose` and progress pruning.
- `assets/agent-skills/orchestrator/SKILL.md`: "Detecting stuck agents".
- `src/broker/delivery.rs`: `finished-idle` added to `STALL_ALERT_PHASES`.
- Specs: `broker-agent-helper`, `broker-runtime`.
- It complements `worker-done-signal`: that change stops workers from skipping `done`, and this one keeps
  the orchestrator from treating the ones that still skip it as stalled.
