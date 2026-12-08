## MODIFIED Requirements

### Requirement: Drive-loop coordination in the supervisor boot context

When a session runs `--unattended` (an in-process drive loop that escalates every live permission prompt and approves none), git-paw SHALL include in the orchestrator context (the repo-root sidecar `.git-paw/AGENTS.local.md`) a directive stating that:

- a drive loop is running; it sweeps every coding-agent surface and records each live permission prompt, judgment call and merge decision on the broker, where the orchestrator reads them;
- no git-paw component approves permission prompts. The orchestrator SHALL relay each escalated permission prompt to the human and SHALL run `sweep.sh approve <agent|pane>` only when the human explicitly tells it to;
- the orchestrator handles the reasoning-level work the loop cannot: relaying prompts, verification, merge orchestration, and conflict handling;
- the loop publishes a `[drive] heartbeat:` question naming what the wave waits on after about 25 minutes without progress, and keeps running; it publishes a `[drive] loop exited:` question when it stops, after which no loop drives the session until `git paw start --unattended` is re-run.

When the session is NOT unattended (no drive loop), the orchestrator context SHALL NOT contain this directive. The orchestrator then finds stuck-on-prompt agents through its own sweep and relays their prompts to the human in the same way.

#### Scenario: Unattended orchestrator context announces the drive loop

- **GIVEN** a supervised session started with `--unattended`
- **WHEN** the repo-root sidecar is rendered
- **THEN** it SHALL contain the directive that a drive loop records escalations on the broker and that no component approves prompts
- **AND** it SHALL tell the orchestrator to relay each permission prompt to the human

#### Scenario: Unattended orchestrator context names the loop's broker notices

- **GIVEN** a supervised session started with `--unattended`
- **WHEN** the repo-root sidecar is rendered
- **THEN** its drive-loop directive SHALL name the `[drive] heartbeat:` and `[drive] loop exited:` questions
- **AND** SHALL say that after a `[drive] loop exited:` question the orchestrator re-runs `git paw start --unattended` to drive the session again

#### Scenario: Attended orchestrator context omits the drive-loop directive

- **GIVEN** a supervised session started WITHOUT `--unattended`
- **WHEN** the repo-root sidecar is rendered
- **THEN** it SHALL NOT contain the drive-loop coordination directive

#### Scenario: No orchestrator context tells the orchestrator to approve by pattern

- **WHEN** the repo-root sidecar is rendered for an attended or an `--unattended` session
- **THEN** it SHALL NOT instruct the orchestrator to approve prompts it judges safe
- **AND** it SHALL NOT instruct the orchestrator to select a "don't ask again" option

