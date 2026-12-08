## Why

When the orchestrator sends feedback, it publishes the feedback to the worker's broker inbox with
`sweep.sh feedback-gate`, then types the same text into the worker's pane with `sweep.sh tell`.
The two steps are not linked. The broker counts a message as read only when the worker polls its
inbox past it, so typing the text into the pane marks nothing read.

In a dogfood run of git-paw 0.22.0, workers read the feedback in their panes, fixed the problem and
committed within seconds. They did not poll first. Each commit raised a `[delivery]` question asking
whether it had followed the feedback. It had every time:

- feedback seq 34, commit seq 38, question seq 39
- feedback seqs 48 and 51, commit seq 52, question seq 53
- feedback seq 62, commit seq 65, question seq 66

Three false alarms in one session train the orchestrator to ignore `[delivery]` questions. Then a
real miss gets ignored too.

## What Changes

- `sweep.sh feedback-gate --tell` publishes the feedback, then types the same text into the agent's
  pane. When the typing reports `delivered`, the helper records that seq as pane-delivered at the
  broker.
- The broker gets a new root-only endpoint, `POST /pane-delivered`, which records a seq as
  pane-delivered for an agent. It needs the session authority credential.
- A committed artifact raises no `[delivery]` question for an instruction that was pane-delivered
  before the commit. Unread instructions that were not pane-delivered are still flagged.
- `GET /status` lists pane-delivered seqs apart from unread ones. `sweep.sh delivery` prints
  `delivered (pane)` for them.
- A plain `sweep.sh tell` records nothing. The typed text might be only a nudge such as
  "poll your inbox", so it does not prove that the feedback arrived.
- The orchestrator skill uses `feedback-gate --tell` whenever it wants feedback typed into a pane.

## Impact

- `src/broker/mod.rs`: per-agent pane-delivered seqs in broker state.
- `src/broker/delivery.rs`: the `[delivery]` check skips pane-delivered seqs. The `/status` unread
  summary leaves them out.
- `src/broker/server.rs`, `src/broker/wire.rs`: the `POST /pane-delivered` route and the
  `pane_delivered` field in `/status`.
- `assets/agent-skills/orchestrator/scripts/sweep.sh`: `feedback-gate --tell` and
  `delivered (pane)` in `delivery`.
- `assets/agent-skills/orchestrator/SKILL.md`: feedback typed with `feedback-gate --tell`, and the
  `[delivery]` guidance.
- Docs: `docs/src/user-guide/supervisor.md`, `CHANGELOG.md`.
- Specs: `broker-runtime`, `broker-agent-helper`, `supervisor-skill-discipline`.
- No wire message type changes. Pane-delivered records live in broker memory and are lost on a
  broker restart, like read cursors.
