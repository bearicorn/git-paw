## 1. Spec

- [ ] 1.1 Sync the `broker-runtime`, `broker-agent-helper` and `supervisor-skill-discipline` deltas into `openspec/specs/` when the change is archived

## 2. Broker state and endpoint

- [ ] 2.1 Add per-agent pane-delivered seqs to `BrokerStateInner` (`src/broker/mod.rs`)
- [ ] 2.2 Add `POST /pane-delivered`: check the authority credential (`403`), accept only an orchestrator `agent.feedback` or `orchestrator.freeze` in that agent's inbox (`404` otherwise), record it and answer `204` (`src/broker/server.rs`)
- [ ] 2.3 Leave pane-delivered seqs out of `take_unflagged_unread`, so the `[delivery]` question names only seqs that are neither read nor pane-delivered and is skipped when none remain (`src/broker/delivery.rs`)
- [ ] 2.4 Leave pane-delivered seqs out of the `/status` unread summary and report them as `pane_delivered` (`src/broker/delivery.rs`, `src/broker/wire.rs`)

## 3. Helper

- [ ] 3.1 `sweep.sh feedback-gate --tell`: publish, type the same gate-prefixed text through the `tell` path, and on `delivered` POST the seq to `/pane-delivered` with the credential from `git paw __authority`
- [ ] 3.2 On a failed publish type nothing; on `wedged`, `refused` or a failed `__send` record nothing and exit with the status `tell` gives
- [ ] 3.3 `sweep.sh delivery` prints `delivered (pane)` and exits `0` for a pane-delivered seq, and lists pane-delivered seqs without a seq argument
- [ ] 3.4 Usage text in the header and `help` names `--tell`

## 4. Tests

- [ ] 4.1 (a) Feedback `seq` N recorded as pane-delivered, then a commit: no `[delivery]` question
- [ ] 4.2 (b) N pane-delivered and N+1 unread, then a commit: the question names only N+1
- [ ] 4.3 (c) A commit before the pane-delivered record still raises the question
- [ ] 4.4 (d) `/status` leaves N out of the unread summary and lists it in `pane_delivered`; `/pane-delivered` answers `403` without the credential and `404` for a seq that is not an orchestrator instruction for that agent
- [ ] 4.5 (e) Helper: `feedback-gate --tell` POSTs to `/pane-delivered` only when typing reports `delivered`; a plain `tell` never does; `delivery` prints `delivered (pane)`

## 5. Skill

- [ ] 5.1 Orchestrator `SKILL.md`: type feedback with `feedback-gate --tell` and never as `feedback-gate` followed by a separate `tell` of the same text
- [ ] 5.2 Orchestrator `SKILL.md`: the `[delivery]` and "check delivery" paragraphs explain `delivered (pane)` and that a plain `tell` marks nothing

## 6. Docs

- [ ] 6.1 `docs/src/user-guide/supervisor.md`: `feedback-gate --tell`, `delivered (pane)` and the `/pane-delivered` endpoint
- [ ] 6.2 `CHANGELOG.md`: entry under the 0.23.0 section
