## MODIFIED Requirements

### Requirement: Orchestrator skill reads the session through the event surface

The orchestrator skill SHALL instruct the orchestrator to follow the session by blocking on the broker's event cursor — the MCP `wait_for_events` tool or the bundled `sweep.sh events` helper, carrying the returned `last_seq` forward — rather than by periodically capturing and diffing pane contents, and SHALL explain why: a sampled capture can miss a prompt that is answered and replaced between two samples. It SHALL instruct the orchestrator to treat a `stalled` wave reported by those reads (or by `git paw status`) as a signal to inspect the session. It SHALL state that the in-process drive loop, when running, escalates every live permission prompt to the broker and approves none, and that the orchestrator relays each escalated prompt to the human and runs `sweep.sh approve <pane>` only on the human's explicit instruction. It SHALL state that the drive loop publishes a `[drive] heartbeat:` question after about 25 minutes without wave progress, naming the unmerged agents, their tips and phases and any unanswered verify-now, and SHALL instruct the orchestrator to act on the named agents (verify, give feedback or inspect them) without replying to the notice. It SHALL instruct the orchestrator, on a `[drive] loop exited:` question whose outcome is not `completed` while the session is still live, to re-run `git paw start --unattended` at the repository root, which re-attaches a drive loop to the live session without relaunching it.

#### Scenario: Skill teaches re-attaching the drive loop after a heartbeat exit

- **WHEN** the orchestrator skill's monitoring section is inspected
- **THEN** it SHALL instruct re-running `git paw start --unattended` after a `[drive] loop exited:` question whose outcome is not `completed`, to re-attach a drive loop to the live session
- **AND** it SHALL NOT say that the drive loop exits on its heartbeat

#### Scenario: Skill acts on a heartbeat notice

- **WHEN** the orchestrator skill's monitoring section is inspected
- **THEN** it SHALL name the `[drive] heartbeat:` question and say it lists unmerged agents and unanswered verify-now nudges
- **AND** SHALL instruct the orchestrator to verify, give feedback to or inspect each named agent, and SHALL say the notice needs no reply

#### Scenario: Skill teaches the cursor read

- **WHEN** the orchestrator skill's monitoring section is inspected
- **THEN** it SHALL name `wait_for_events` or `sweep.sh events` and the carried-forward cursor
- **AND** SHALL NOT instruct a fixed-interval pane-capture diff as the primary way to detect events

#### Scenario: Skill acts on a stalled wave

- **WHEN** the monitoring section is inspected
- **THEN** it SHALL instruct the orchestrator to investigate when the wave is reported stalled

#### Scenario: Skill relays escalated prompts read from events

- **WHEN** the monitoring section is inspected
- **THEN** it SHALL state that the drive loop escalates permission prompts and approves none
- **AND** SHALL instruct the orchestrator to relay each escalated prompt to the human and to run `sweep.sh approve` only on the human's explicit instruction

