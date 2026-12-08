## Why

The unattended drive loop ends itself on its heartbeat: after about 25 minutes without a branch tip move or a phase advance it exits with outcome `heartbeat`. Mid-wave, that leaves a live session with nothing driving it. The exit is printed only to the loop's own stdout, so an orchestrator that follows the broker is not told.

Dogfooding in peer-4-poker hit this on 0.21 and again on 0.22. In the 0.22 run, both workers committed by 20:36:44 and then waited for the orchestrator to answer their `verify-now (commit)` nudges. No broker event arrived until 21:00:59. The loop exited at about 21:02 with `0/2 branches merged`, 25 minutes after the last tip move. The orchestrator learned of the exit only because the background process ended. The wave was waiting on the orchestrator, but the loop measures progress on workers only.

## What Changes

- The heartbeat no longer ends the loop. When it falls due, the loop publishes one `[drive] heartbeat:` notice to the orchestrator and keeps running. The notice names each unmerged agent with its phase and tip, and each unanswered verify-now. There is at most one notice per idle interval.
- The `heartbeat` exit outcome is removed.
- Every loop exit first publishes one `[drive] loop exited: <outcome>` notice with the `N/M branches merged` line, then prints the summary.
- `SIGINT`, `SIGTERM` and `SIGHUP` end the loop through its summary with a new outcome, `interrupted`. The loop announces the exit and releases its binding, so a re-bind is immediate.
- Both notices reuse `agent.question` from the root identity `orchestrator`, the route the loop's escalations already take. The broker does not count a question as progress, so the wave-stall clock is unaffected. The notices are not escalations: they do not change the outcome, the summary's escalation list, the manual-decision log or the learnings.
- The orchestrator skill and the `AGENTS.local.md` drive-loop directive say what to do with each notice.

## Impact

- Code: `src/supervisor/drive.rs` (heartbeat branch, `DriveOutcome`, exit path, signal handling), `src/supervisor/drive/decide.rs` (notice and announcement text), `src/commands/supervisor.rs` (exit status for `interrupted`, comments), `src/cli.rs` (`start --unattended` help), `src/config/broker.rs` (`DEFAULT_WAVE_STALL_MINUTES` reasoning).
- Skill: `assets/agent-skills/orchestrator/SKILL.md` (monitoring section and drive-loop directive), with the matching tests in `src/skills.rs`.
- Tests: unit tests with the fake clock in `src/supervisor/drive.rs`. In `tests/unattended_drive_e2e.rs`, runs that ended on the heartbeat now end with `SIGTERM`.
- Docs: `docs/src/user-guide/supervisor.md`, `docs/src/cli-reference.md`, `docs/src/configuration/README.md`, `docs/src/user-guide/coordination.md`, `docs/src/user-guide/tiered-model-workflow.md`.
- Specs: `supervisor-unattended-operation`, `supervisor-launch`, `skill-agent`, `boot-block`, `tmux-orchestration`. No wire change: `broker-protocol` is untouched.
- Behaviour change for scripts: `git paw start --unattended` no longer returns after an idle interval. A script that relied on the heartbeat exit must stop the loop with `SIGTERM`.
