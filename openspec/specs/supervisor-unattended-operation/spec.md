# supervisor-unattended-operation Specification

## Purpose
Runs an in-process drive loop under `git paw start --unattended` that keeps a supervisor wave moving with no human present — polling every ~15 seconds to sweep all panes, auto-approving classifier-safe prompts (and acting as the sole approver), detecting completion, and exiting with a per-agent summary.

## Requirements

### Requirement: Unattended drive loop runs a supervisor wave to completion

When `git paw start --unattended` is invoked (supervised mode active), the system SHALL run an in-process **drive loop** that keeps the multi-agent wave moving with no human in the seat. It SHALL poll on an approximately 15-second cadence, sweep every coding-agent surface, escalate live permission prompts for a human decision, detect completion, and then exit with a summary. The loop SHALL NOT sweep, capture for a decision, or type into any surface that is not a coding agent (the dashboard, or a surface whose owner matches no agent worktree); no orchestrator runs inside the session.

The drive loop SHALL run in the foreground `git paw start --unattended` process (NOT inside the `__dashboard` subprocess) so that the process's exit status and summary belong to the `--unattended` invocation. The loop SHALL block until an exit condition is reached and SHALL NOT require an attached interactive terminal.

When `--unattended` is absent, the launch SHALL return immediately with the attach hint and run no drive loop.

#### Scenario: --unattended runs a session to completion and exits with a summary

- **GIVEN** an isolated supervised session (private tmux socket, ephemeral broker port, throwaway repo, dummy CLI) launched with `git paw start --unattended`
- **WHEN** the agents reach a completion signal
- **THEN** the drive loop SHALL exit
- **AND** the process SHALL print a summary describing the outcome and per-agent final state
- **AND** the process SHALL exit with status `0` on a clean completion

#### Scenario: Drive loop polls on an approximately 15-second cadence

- **GIVEN** a running unattended drive loop
- **WHEN** the loop has not reached any exit condition
- **THEN** the loop SHALL re-sweep all coding-agent surfaces on an approximately 15-second interval
- **AND** SHALL continue polling until an exit condition is reached

#### Scenario: The dashboard surface is never swept for a decision

- **GIVEN** a running unattended drive loop whose dashboard surface shows text resembling a live permission prompt
- **WHEN** the loop sweeps the session
- **THEN** it SHALL NOT escalate, nudge or submit input on the dashboard surface

#### Scenario: Without --unattended the launch returns immediately

- **GIVEN** `git paw start --supervisor` is invoked WITHOUT `--unattended`
- **WHEN** the launch completes its session-build steps
- **THEN** no drive loop SHALL run
- **AND** the launch SHALL return with the standard attach hint

### Requirement: Act only on a live prompt in the capture tail

The drive loop SHALL treat a pane as showing an actionable prompt ONLY when a recognized prompt footer appears within the last approximately 4 non-blank lines of the pane capture. Prompt-like text that appears earlier in the scrollback (already-resolved history) SHALL NOT trigger any action.

#### Scenario: Prompt footer in the capture tail triggers action

- **GIVEN** a pane capture whose last non-blank lines contain a recognized permission-prompt footer
- **WHEN** the drive loop evaluates the capture
- **THEN** the loop SHALL treat the pane as showing a live prompt and act on it

#### Scenario: Prompt-like text in scrollback is ignored

- **GIVEN** a pane capture containing a recognized prompt footer earlier in the scrollback but whose last approximately 4 non-blank lines show ordinary CLI output (no footer)
- **WHEN** the drive loop evaluates the capture
- **THEN** the loop SHALL NOT treat the pane as showing a live prompt
- **AND** SHALL send no keystrokes to that pane

### Requirement: Each pane is captured explicitly, never via a shell for-loop

The drive loop SHALL capture each pane with an explicit per-pane `tmux capture-pane` invocation. The loop SHALL NOT capture panes via a single shell `for p in …` loop, because shell variable expansion over pane lists trips approval gates and obscures which pane produced which capture.

#### Scenario: Per-pane explicit capture

- **GIVEN** a session with N panes
- **WHEN** the drive loop sweeps the panes in one poll iteration
- **THEN** the loop SHALL issue one explicit `tmux capture-pane` per pane
- **AND** SHALL NOT issue a single `for p in …` shell loop to capture all panes

### Requirement: Pane-to-agent resolution via pane_current_path

The drive loop SHALL resolve each surface to its agent by asking the terminal backend which working tree owns the surface and matching that path against the session's per-agent `worktree_path` by exact canonical-path equality, through the single core owner-resolution function that the `remove`, `add` reconciliation and restart-from-pause paths also use. The loop SHALL NOT resolve coding agents by index or by CLI-argument order, because indices are neither alphabetical nor argument-ordered and drift on layout changes, and SHALL NOT match on a path's basename or on a path prefix. A surface whose owner matches no agent worktree is never a coding agent: the dashboard is identified by the session's layout record (the recorded dashboard position, converted to a surface by the backend), not by its owner path, and any other unmatched surface resolves as unknown. The tmux backend SHALL answer the owner query from `pane_current_path`; no module outside the tmux backend SHALL read `pane_current_path` directly.

#### Scenario: Agent resolved by working directory, not index

- **GIVEN** a session whose surface indices do not match the alphabetical or CLI-argument order of agents, and an agent on worktree `/path/to/repo-feat-b`
- **WHEN** the drive loop resolves the surface whose owner the backend reports as `/path/to/repo-feat-b`
- **THEN** the loop SHALL attribute that surface to the `feat/b` agent
- **AND** SHALL NOT rely on the surface index to make the attribution

#### Scenario: A captured prompt is attributed to the correct agent

- **GIVEN** two coding-agent surfaces in different worktrees, one showing a live prompt
- **WHEN** the drive loop captures both and asks the backend for each owner
- **THEN** the prompt SHALL be attributed to the agent whose `worktree_path` equals the prompting surface's owner

#### Scenario: A basename collision does not misattribute

- **GIVEN** agent `feat-a` in worktree `/work/repo/.git-paw/worktrees/feat-a` and an unrelated surface owned by `/elsewhere/other-feat-a`
- **WHEN** both surfaces are resolved
- **THEN** only the first SHALL resolve to `feat-a`

#### Scenario: A path below a worktree root is not an owner match

- **GIVEN** agent `feat-a` in worktree `/work/repo/.git-paw/worktrees/feat-a` and a surface whose owner the backend reports as `/work/repo/.git-paw/worktrees/feat-a/src`
- **WHEN** the drive loop resolves that surface
- **THEN** it SHALL NOT resolve to `feat-a`

#### Scenario: The dashboard is found by the layout record, not by its owner

- **GIVEN** a broker-enabled session whose dashboard surface and an unrelated surface are both owned by the repository root
- **WHEN** the drive loop resolves the session's surfaces
- **THEN** only the surface at the layout record's dashboard position SHALL resolve as the dashboard
- **AND** the other repository-root surface SHALL resolve as unknown, never as a coding agent

#### Scenario: tmux backend answers the owner query from pane_current_path

- **GIVEN** the tmux backend and a surface whose tmux pane reports `pane_current_path` `/path/to/repo-feat-b`
- **WHEN** the drive loop asks the backend for that surface's owner
- **THEN** the backend SHALL return `/path/to/repo-feat-b`
- **AND** the drive loop's own non-test source SHALL contain no reference to `pane_current_path`

### Requirement: send-keys nudges send a follow-up Enter

When the drive loop sends a nudge to a pane (any text intended to be submitted), it SHALL submit it reliably rather than relying on a single combined text+Enter or a single follow-up `Enter` — because on paste-aware CLIs the text frequently lands in a paste buffer or on a stale input line that a bare `Enter` / `C-m` does not submit. The nudge path SHALL:

1. Send the text, then apply the per-CLI settle delay (`[clis.<name>].submit_delay_ms`, the same resolver the boot prompt uses, falling back to the agnostic default), then send a separate `Enter`.
2. Verify submission by capturing the pane after the `Enter`, allowing the pane to redraw first (the same settle delay), and judging by the **input box's content, never by exact equality with the sent text**: the nudge counts as still present when the input box is non-empty and shows the nudge's leading text (a wrapped rendering shows only its first visual row on the sigil line; continuation rows carry no sigil) or a paste-buffer placeholder matching the profile's `paste_buffer_pattern`; it counts as submitted only when the input box is empty or the pane has left its idle state (a mid-response marker is showing).
3. When the nudge is still present, perform a robust recovery — clear the input line (`C-u`), re-send the text, wait the settle delay, then `Enter` — up to a bounded number of attempts.
4. Never assume a single combined text+Enter, or a lone follow-up `Enter` against a stale line, submits the nudge.
5. Report a nudge still present after every recovery attempt as wedged: escalate it to the broker with verdict `nudge-wedged` AND include that escalation in the exit summary's escalation list, deduped per pane so one stuck line is reported once.

#### Scenario: Nudge applies the per-CLI settle delay between text and Enter

- **GIVEN** the drive loop nudges a pane with submittable text
- **WHEN** the keystrokes are dispatched
- **THEN** the loop SHALL send the text, wait the per-CLI settle delay, then send a separate `Enter`
- **AND** SHALL NOT rely on a single combined text+Enter to submit the nudge

#### Scenario: A stale input line is recovered with clear + re-type + Enter

- **GIVEN** a nudge whose text remains on the pane's input line after the follow-up `Enter`
- **WHEN** the loop verifies submission via `capture-pane` and finds the text still present
- **THEN** it SHALL clear the input line (`C-u`), re-send the text, and send `Enter`, up to a bounded number of attempts
- **AND** a bare `Enter` / `C-m` alone SHALL NOT be treated as sufficient recovery

#### Scenario: A wrapped nudge still on the input line is recognised as unsubmitted

- **GIVEN** a nudge longer than one input-box row, and a post-`Enter` capture whose input box shows the nudge's first row on the sigil line followed by continuation rows without a sigil
- **WHEN** the loop verifies submission
- **THEN** it SHALL judge the nudge still present and run the clear + re-type + `Enter` recovery
- **AND** SHALL NOT report the nudge delivered merely because the sigil row differs from the full text

#### Scenario: A paste-buffer placeholder is recognised as unsubmitted

- **GIVEN** a post-`Enter` capture whose input box shows a paste-buffer placeholder (matching `paste_buffer_pattern`) instead of the nudge text
- **WHEN** the loop verifies submission
- **THEN** it SHALL judge the nudge still present and run the recovery

#### Scenario: An empty input box means the nudge was submitted

- **GIVEN** a post-`Enter` capture whose input box is empty, or whose pane now shows a mid-response marker
- **WHEN** the loop verifies submission
- **THEN** it SHALL report the nudge delivered and send no further keystrokes

#### Scenario: Verification waits for the pane to redraw

- **GIVEN** a nudge dispatched with a non-zero per-CLI settle delay
- **WHEN** the loop verifies submission
- **THEN** the verification capture SHALL be taken after waiting the settle delay following the `Enter`, not immediately

#### Scenario: A wedged nudge appears in the exit summary

- **GIVEN** a nudge still present on the input line after every recovery attempt
- **WHEN** the loop exits and prints its summary
- **THEN** the escalation list SHALL contain a `nudge-wedged` entry naming that pane's agent
- **AND** the same wedged line SHALL NOT produce more than one entry across successive sweeps

### Requirement: Alert dedup keys on command/agent identity, never on boilerplate text

When the drive loop escalates or records an alert, it SHALL dedup repeated alerts on the tuple `(agent_id, shape)` within an approximately 5-minute window, where `shape` is derived from the command/agent identity of the prompt (or a wait-for-clear token) and NOT from the prompt's boilerplate sentence text. The same prompt re-observed every poll SHALL produce ONE alert per window. Two genuinely-distinct prompts from the same agent SHALL NOT be collapsed merely because they share boilerplate text (v0.6.0 finding W15-19).

#### Scenario: Repeated identical alert is deduped within the window

- **GIVEN** an agent whose pane shows the same escalating prompt across several consecutive poll iterations within 5 minutes
- **WHEN** the drive loop observes the prompt on each iteration
- **THEN** the loop SHALL emit exactly one alert for that `(agent_id, shape)` within the window
- **AND** SHALL NOT emit a duplicate alert on each repeat observation

#### Scenario: Two distinct prompts sharing boilerplate are not collapsed

- **GIVEN** the same agent showing two different prompts (different commands/identities) that share the same boilerplate header text within the dedup window
- **WHEN** the drive loop derives the dedup key for each
- **THEN** the keys SHALL differ because `shape` is derived from command/agent identity, not boilerplate
- **AND** the loop SHALL emit a separate alert for each distinct prompt

### Requirement: Stall detection is pane-keyed, not agent-record-keyed

The drive loop's stall/stuck iteration SHALL be keyed on the tmux pane, not on a broker agent record. A pane that has booted but has not yet published any `agent.status` (the boot chicken-and-egg) SHALL still be swept and evaluated for a stall (v0.6.0 finding W15-7). The stuck/bloat determination itself is supplied by the `supervisor-stuck-bloat-detection` capability; this requirement governs that the drive loop feeds it every pane regardless of broker presence.

#### Scenario: Pane with no broker presence is still watched

- **GIVEN** a coding-agent pane that has booted but has not yet published an `agent.status` to the broker
- **WHEN** the drive loop runs a poll iteration
- **THEN** the loop SHALL capture and evaluate that pane for a stall
- **AND** SHALL NOT skip the pane merely because no broker agent record exists for it yet

### Requirement: Multiple feedback-fix-reverify cycles are tolerated

The drive loop SHALL tolerate multiple feedback→fix→re-verify cycles per agent. An agent that has received feedback and is iterating SHALL NOT be treated as stuck. The loop SHALL NOT treat "not yet verified after N cycles" as a stuck or exit signal. Only the explicit stuck/bloat signal, a live permission prompt (which is escalated), a completion signal, or the heartbeat are exit/re-engage conditions.

#### Scenario: An agent iterating through N feedback cycles is not flagged stuck

- **GIVEN** an agent that has gone through N feedback→fix→re-verify cycles and is still iterating (making progress between cycles)
- **WHEN** the drive loop evaluates the agent
- **THEN** the loop SHALL NOT classify the agent as stuck on the basis of cycle count
- **AND** SHALL continue letting the agent iterate

### Requirement: Completion detection

The drive loop SHALL detect wave completion and exit. Completion SHALL be recognized when either a terminal PASS/FAIL verdict is signalled (e.g. the supervisor publishes a terminal verdict) OR all agents' tasks are checked complete. On completion the loop SHALL stop polling and proceed to the summary.

#### Scenario: PASS/FAIL verdict ends the loop

- **GIVEN** a running unattended drive loop
- **WHEN** a terminal PASS or FAIL verdict is signalled for the wave
- **THEN** the loop SHALL stop polling
- **AND** SHALL proceed to render the exit summary

#### Scenario: All-tasks-checked ends the loop

- **GIVEN** a running unattended drive loop where every agent's assigned tasks are checked complete
- **WHEN** the loop next evaluates completion
- **THEN** the loop SHALL stop polling and proceed to the summary

### Requirement: Exit summary

On exit the drive loop SHALL print a human-readable summary that states the overall outcome (completed / escalated-for-review / stuck / session-torn-down / budget-exhausted / interrupted), each agent's RESOLVED final state, the deduped list of escalated prompts awaiting human review, a usage section, and a pointer to the broker log and captured learnings. Each agent's final state SHALL be resolved from terminal artifacts — the most-progressed `WorkerPhase` ever observed for it — rather than the agent's last broker-recorded `agent.status`, so a wave whose workers all finished is not reported as still "working."

The usage section SHALL report attributed token usage (and cost where the CLI reports it) by role — workers grouped by CLI id, and the loop's headless orchestrator invocations — SHALL state how many workers' usage is unknown, and SHALL state that it excludes the operator's own session. When a budget cap is configured it SHALL show each cap beside the known total.

Whether a branch is **merged** SHALL be derived from git refs, never from loop state or broker status alone: a coding agent's branch counts as merged when its tip is an ancestor of the default branch (`git merge-base --is-ancestor <branch> <default>` exits `0`, the default branch resolved through the single default-branch resolver), OR when a merged tip the loop recorded for that branch from an `agent.advanced-main` `merged_sha` is an ancestor of the default branch. In the second case the branch's commits that are not in the default branch SHALL be reported as commits after the merge, not as unmerged work. A `verified` or `done` status SHALL NOT by itself count as merged. A comparison git cannot make (a missing branch, an unresolvable ref, a failed spawn) SHALL count as unmerged.

The summary SHALL print a wave-level line `N/M branches merged` using the ref-derived count, SHALL list every unmerged branch with its count of commits not in the default branch and its tip SHA, SHALL list every merged branch with commits after its merge with that count and its tip SHA, and SHALL annotate each agent's line with its merged / unmerged state alongside its resolved phase. A wave with one or more unmerged branches at exit SHALL NOT be reported `completed`: its outcome SHALL be `escalated-for-review`, with one escalation entry per unmerged branch (verdict `unmerged`, naming the branch, its unmerged-commit count, and its tip). These entries SHALL be added to the summary directly and SHALL NOT be typed into any surface.

#### Scenario: Summary reports outcome and escalations

- **GIVEN** a drive loop that exits after escalating one permission prompt and completing the rest of the wave
- **WHEN** the summary is printed
- **THEN** the summary SHALL state the overall outcome
- **AND** SHALL list the per-agent final state
- **AND** SHALL include the escalated prompt awaiting human review

#### Scenario: A completed wave is not reported as working

- **GIVEN** a drive loop exiting after every branch was verified and every branch tip is an ancestor of the default branch
- **WHEN** the summary is printed
- **THEN** no agent's final state SHALL read `working`
- **AND** the summary SHALL report the wave as `completed` with an `N/N branches merged` line

#### Scenario: Finished workers with unmerged branches are not reported as merged

- **GIVEN** a drive loop whose two coding agents both published `done`, while neither branch tip is an ancestor of the default branch and no merged tip was recorded for either
- **WHEN** the loop exits and prints the summary
- **THEN** the wave-level line SHALL read `0/2 branches merged`
- **AND** each agent's line SHALL show its resolved phase together with `unmerged` and its count of commits not in the default branch
- **AND** the outcome SHALL be `escalated-for-review`, not `completed`
- **AND** the escalation list SHALL contain one `unmerged` entry per branch naming its tip SHA

#### Scenario: A commit after the merge does not unmerge the branch

- **GIVEN** a drive loop that recorded `merged_sha = aaa111` for `feat/x` from an `agent.advanced-main`, `aaa111` is an ancestor of the default branch, and the worker then committed once more on `feat/x`
- **WHEN** the loop exits and prints the summary
- **THEN** `feat/x` SHALL count as merged in the `N/M branches merged` line
- **AND** its line SHALL report one commit after the merge with its tip SHA
- **AND** no `unmerged` escalation entry SHALL be added for `feat/x`

#### Scenario: An undeterminable merge comparison counts as unmerged

- **GIVEN** a coding agent whose branch cannot be compared against the default branch (the ref no longer exists, or `git merge-base` fails)
- **WHEN** the summary is derived
- **THEN** that branch SHALL be counted as unmerged
- **AND** its entry SHALL state that the comparison could not be made rather than reporting it merged

#### Scenario: Unmerged entries never reach a surface

- **GIVEN** a drive loop exiting with at least one unmerged branch
- **WHEN** the `unmerged` escalation entries are added to the summary
- **THEN** no keystroke SHALL be dispatched to any surface for them

#### Scenario: The usage section separates roles and names unknowns

- **GIVEN** a drive loop whose run had two workers on CLI `sonnet` with known usage, one worker with unknown usage, and one headless orchestrator invocation with known usage
- **WHEN** the summary is printed
- **THEN** its usage section SHALL show a `sonnet` worker total, an orchestrator-invocation total, and one worker with unknown usage
- **AND** it SHALL state that the operator's own session is excluded

### Requirement: The drive loop self-captures qualitative learnings

Because an unattended wave has no human to hand-write findings, the drive loop SHALL self-capture qualitative learnings via the bundled `sweep.sh learn` subcommand (per `learnings-supervisor-observation-channel`). It SHALL do so opportunistically when it escalates a prompt or absorbs other friction during the run, and once at wind-down as a synthesis pass. The loop SHALL NOT hand-roll raw curl to publish `agent.learning`.

#### Scenario: An escalated prompt is recorded as a learning

- **GIVEN** an unattended drive loop that escalates a live permission prompt
- **WHEN** the loop records that friction
- **THEN** the loop SHALL record a qualitative learning via `sweep.sh learn`
- **AND** SHALL NOT publish the learning via raw curl

#### Scenario: Wind-down synthesis records durable learnings

- **GIVEN** an unattended drive loop reaching an exit condition
- **WHEN** the loop performs its wind-down summary
- **THEN** the loop SHALL run a session-end synthesis pass that records durable qualitative learnings via `sweep.sh learn`
- **AND** SHALL dedup them against learnings already recorded in-session

### Requirement: The in-tool loop replaces external pane-scraping monitor scripts

The `--unattended` drive loop SHALL be the supported mechanism for running a wave to completion without a human, replacing the external `.git-paw/scripts/wave*-monitor.sh` pane-scraping monitors. The in-tool loop SHALL be testable end-to-end via the `selftest` harness (dummy CLI, private tmux socket, ephemeral broker port, throwaway repo) with no real LLM backend and no interactive terminal.

#### Scenario: Drive loop is exercised end-to-end without a real LLM

- **GIVEN** the `selftest` isolation harness with a dummy CLI scripted to emit a permission prompt and a completion signal
- **WHEN** an `--unattended` drive loop runs against the isolated session
- **THEN** the loop SHALL escalate the dummy prompt without sending it any keystroke, detect the completion signal, and exit with a summary
- **AND** the test SHALL require no real LLM backend and no interactive terminal

### Requirement: Idle pane with buffered input is submitted

The drive loop SHALL detect a pane that is idle — showing no live-prompt marker and
no mid-response marker — while its input box holds non-empty unsubmitted text, and
SHALL submit that text: first with a follow-up `Enter` (the keystroke that flushes a
swallowed-`Enter` paste), then — when a fresh capture shows the text still present — with
the same bounded clear (`C-u`) + re-type + `Enter` recovery the nudge path uses, re-typing
the text read from the whole input box (the sigil row and its continuation rows). The loop
SHALL NOT clear text it cannot re-type verbatim: for a paste-buffer placeholder it SHALL send
the `Enter` and, if the placeholder remains, escalate rather than send `C-u`. A line still
present after every attempt SHALL be escalated as `nudge-wedged`, deduped per pane, and
SHALL appear in the exit summary. A lone `Enter` SHALL NOT be the only remedy. This recovers
a directive left buffered when the CLI swallowed the first `Enter`, which neither the
live-prompt scan nor the long stuck-detector would otherwise surface.

#### Scenario: A buffered directive on an idle pane is submitted

- **GIVEN** a pane with no live-prompt marker and no mid-response marker whose input box holds non-empty text
- **WHEN** the drive loop sweeps that pane
- **THEN** it SHALL send a follow-up `Enter` to submit the buffered text
- **AND** if a fresh capture then shows the input box empty, it SHALL send nothing further

#### Scenario: A stale line that survives the Enter is cleared, re-typed, and submitted

- **GIVEN** an idle pane whose input box still shows the same text after the follow-up `Enter`
- **WHEN** the drive loop verifies the pane
- **THEN** it SHALL send `C-u`, re-type the text read from the whole input box, and send `Enter`, up to a bounded number of attempts
- **AND** the re-typed text SHALL include every row of the input box, not only the sigil row

#### Scenario: A paste-buffer placeholder is never cleared

- **GIVEN** an idle pane whose input box shows a paste-buffer placeholder matching `paste_buffer_pattern`
- **WHEN** the drive loop sweeps that pane and the placeholder survives the follow-up `Enter`
- **THEN** it SHALL NOT send `C-u`
- **AND** it SHALL escalate the pane as `nudge-wedged`

#### Scenario: A mid-response pane is left alone

- **GIVEN** a pane showing a mid-response marker (the agent is actively generating)
- **WHEN** the drive loop sweeps it
- **THEN** it SHALL NOT send an `Enter` — the buffered-input detector applies only to an idle pane

#### Scenario: A persistently stranded line is escalated once

- **GIVEN** an idle pane whose stranded text survives the `Enter` and every recovery attempt
- **WHEN** the loop sweeps that pane on this and later ticks
- **THEN** it SHALL record one `nudge-wedged` escalation for that pane
- **AND** the exit summary SHALL list it
- **AND** later sweeps SHALL NOT add duplicate entries for the same line

### Requirement: Approval on a pane is guarded by an exclusive per-pane claim

Before any component sends keystrokes that answer a prompt or submit input in an agent pane, it SHALL acquire an **exclusive per-pane claim**, and SHALL release it once those keystrokes are sent. This covers the explicit `sweep.sh approve <pane>` action and the drive loop's nudge, stale-input recovery and buffered-input submit. The claim SHALL be an atomic filesystem claim, created via an atomic create-if-absent so two concurrent acquirers cannot both succeed, keyed by pane and located under a gitignored runtime directory. The in-process drive loop (Rust) and the bundled `sweep.sh` helper (shell) SHALL honour the claim identically, so senders in DIFFERENT processes cannot both type into the same pane. Acquisition SHALL be **non-blocking**: if the claim is already held, the sender SHALL skip that pane for this attempt (it SHALL NOT wait) and rely on a later tick or a re-run, preserving the non-blocking escalation guarantee. The claim SHALL be released even on error (RAII in Rust, `trap` in shell), so a crashed or interrupted sender does not permanently wedge a pane.

#### Scenario: An approver holds the pane's claim before sending

- **GIVEN** `sweep.sh approve N` about to approve the live prompt on pane N
- **WHEN** it dispatches the approval keystroke(s)
- **THEN** it SHALL hold pane N's exclusive claim for the duration of the send

#### Scenario: Two senders race on one pane — exactly one sends

- **GIVEN** two senders concurrently attempting to type into the same pane N
- **WHEN** both try to acquire pane N's claim
- **THEN** exactly one SHALL acquire the claim and send its keystrokes
- **AND** the other SHALL fail to acquire and SHALL NOT send any keystroke

#### Scenario: Acquisition is non-blocking when the claim is held

- **GIVEN** pane N's claim is currently held by another sender
- **WHEN** an approver attempts to approve pane N
- **THEN** it SHALL skip pane N for this attempt rather than block

#### Scenario: The Rust loop and the shell helper are mutually exclusive

- **GIVEN** the in-process drive loop holds pane N's claim while it submits buffered input or recovers a nudge
- **WHEN** `sweep.sh approve N` runs in a separate process
- **THEN** it SHALL observe the claim as held and SHALL NOT send an approval keystroke
- **AND** the same exclusion SHALL hold in the reverse direction (shell holds it, Rust skips its send)

#### Scenario: The claim is released after the send and on error

- **GIVEN** a sender that acquired pane N's claim and then finished sending (or hit an error)
- **WHEN** the attempt returns
- **THEN** pane N's claim SHALL be released so a later sender can acquire it
- **AND** a sender that panics/errors mid-send SHALL NOT leave pane N permanently claimed

### Requirement: The drive loop is bound to a specific session instance

The drive loop SHALL bind to the session instance it began driving, identified by a stable instance token, not only the session name. It SHALL exit, without acting, once that instance is purged, stopped, replaced by a newer session of the same name, or its terminal session is observed gone on two consecutive ticks. An indeterminate liveness probe SHALL NOT end the loop. The exit summary SHALL state why the loop exited.

#### Scenario: A purged session's drive loop does not drive the next same-named session

- **GIVEN** a running unattended drive loop bound to session `paw-x`
- **WHEN** `paw-x` is purged (or stopped) and a new `paw-x` session is later started
- **THEN** the original drive loop SHALL NOT send approvals or nudges to the new session's panes
- **AND** the original drive loop SHALL exit once its bound session instance is gone

#### Scenario: The loop keeps driving its own live session

- **GIVEN** a running drive loop bound to session `paw-x` that is still alive
- **WHEN** the loop ticks
- **THEN** it SHALL continue driving `paw-x` normally

#### Scenario: A loop whose terminal session died exits with the reason

- **GIVEN** a running drive loop bound to `paw-x` whose receipt still says `active`
- **WHEN** the tmux server hosting `paw-x` dies and the loop ticks twice
- **THEN** the loop SHALL exit with outcome `session-torn-down`
- **AND** the summary SHALL state that the tmux session `paw-x` no longer exists and name `git paw start --unattended` as the remedy
- **AND** the loop SHALL release its drive-loop binding
- **AND** the session receipt SHALL be unchanged

Test: `supervisor::drive::tests::a_gone_terminal_session_ends_the_loop_with_its_reason`; `tests/unattended_drive_e2e.rs::killing_the_tmux_server_ends_the_drive_loop`

#### Scenario: One gone reading does not end the loop

- **GIVEN** a running drive loop whose terminal probe reports the session gone on one tick and alive on the next
- **WHEN** the loop ticks
- **THEN** it SHALL keep driving the session

Test: `supervisor::drive::tests::a_single_gone_reading_does_not_end_the_loop`

#### Scenario: An indeterminate probe does not end the loop

- **GIVEN** a running drive loop whose terminal probe cannot run on several consecutive ticks
- **WHEN** the loop ticks
- **THEN** it SHALL NOT exit for that reason

Test: `supervisor::drive::tests::an_indeterminate_terminal_probe_does_not_end_the_loop`

### Requirement: The drive loop stops nudging panes during wind-down

The drive loop SHALL stop sending pane nudges once it has entered its exit / wind-down state (wave complete, stopped, or bound session gone) — it SHALL NOT continue typing nudge text into idle agent panes during or after wind-down. No nudge SHALL be dispatched on a sweep after the loop has decided to exit, so agents are not left with unsubmitted nudge text re-accumulating in their input lines after the loop is gone.

#### Scenario: No nudge is sent after wind-down begins

- **GIVEN** a drive loop that has entered its exit / wind-down state
- **WHEN** a subsequent sweep would otherwise nudge an idle pane
- **THEN** no nudge keystrokes SHALL be dispatched to any pane

#### Scenario: Wind-down does not re-accumulate unsubmitted text

- **GIVEN** idle agent panes at the moment the drive loop winds down
- **WHEN** the loop completes its exit
- **THEN** it SHALL NOT have appended further nudge text to any idle pane's input line during wind-down

### Requirement: CLI unavailability is an explicit non-success exit

The drive loop SHALL recognise a coding agent's CLI that has stopped serving its pane — a usage or rate limit reached, or authentication lost — by matching `cli_unavailable_markers` against that agent's capture **tail**, and SHALL surface it as an explicit non-success outcome instead of letting the wave run on to a `completed` exit. The tail SHALL tolerate the same bounded trailing region of non-prompt content (a task list, a status strip) that the live-prompt gate tolerates, so content a CLI draws beneath its banner does not hide the banner; a marker separated from the end of the capture by more than that bounded region SHALL still count as scrolled away.

The markers SHALL be resolved for the CLI running in that pane: a `[clis.<name>]` override of `cli_unavailable_markers` SHALL apply, falling back to the embedded default when the CLI has no override. The drive loop and the bundled helper script SHALL therefore classify the same pane identically for this field.

When a coding agent's pane shows a marker, the loop SHALL record a `cli-unavailable` escalation for that agent and SHALL continue driving the remaining agents; a wave carrying such an escalation SHALL NOT be reported `completed`. A `cli-unavailable` escalation SHALL be deduplicated on the agent and the matched marker, and SHALL NOT be keyed on any other content of the capture — so the same banner seen across sweeps is one escalation, and two different banners on one agent are two. Text on a surface that is not a coding agent (the dashboard, whose broker log can quote a worker's banner) SHALL NOT be scanned for markers. The orchestrator runs outside the session, so the exit summary SHALL state that the orchestrator's own CLI is not monitored by the loop.

#### Scenario: A rate-limited worker is escalated while the wave keeps moving

- **GIVEN** an unattended drive loop with two coding agents, one of whose pane tails shows a CLI-unavailability marker
- **WHEN** the loop sweeps the panes
- **THEN** it SHALL record a `cli-unavailable` escalation naming that agent
- **AND** it SHALL keep sweeping the other agent's pane and escalating its prompts
- **AND** the eventual summary SHALL NOT report the wave `completed`

#### Scenario: A banner above a task-list footer is still detected

- **GIVEN** a coding agent's capture ending with `You've hit your session limit` followed by a six-line task-list region
- **WHEN** the loop sweeps that pane
- **THEN** it SHALL record a `cli-unavailable` escalation for that agent

#### Scenario: A marker outside the capture tail is ignored

- **GIVEN** a pane whose scrolled-away history contains a CLI-unavailability marker, separated from the end of the capture by more than the bounded trailing region, while its tail shows a normal idle input box
- **WHEN** the loop sweeps that pane
- **THEN** no `cli-unavailable` escalation SHALL be recorded

#### Scenario: A per-CLI marker override is honoured by the loop

- **GIVEN** a coding agent running a CLI whose `[clis.<name>]` profile overrides `cli_unavailable_markers` with `out of tokens`
- **AND** that agent's capture tail shows `out of tokens`
- **WHEN** the loop sweeps that pane
- **THEN** it SHALL record a `cli-unavailable` escalation for that agent
- **AND** the bundled helper SHALL classify the same capture identically

#### Scenario: The same banner across sweeps is one escalation

- **GIVEN** a coding agent whose tail shows a session-limit banner on consecutive sweeps, while earlier transcript lines in the capture change between those sweeps
- **WHEN** the loop sweeps the pane repeatedly
- **THEN** exactly one `cli-unavailable` escalation SHALL be recorded for that agent and marker

#### Scenario: Two different banners on one agent are two escalations

- **GIVEN** a coding agent whose tail first shows a session-limit banner and later an authentication-failure banner
- **WHEN** the loop sweeps the pane across both
- **THEN** two distinct `cli-unavailable` escalations SHALL be recorded

#### Scenario: A banner quoted by the dashboard does not trigger

- **GIVEN** a dashboard surface whose broker-log panel displays a worker's `You've hit your session limit` line at the tail of its capture
- **WHEN** the loop sweeps the session
- **THEN** no `cli-unavailable` escalation or exit SHALL be attributed to the dashboard

#### Scenario: The summary does not claim orchestrator coverage

- **GIVEN** an unattended drive loop whose coding agents show no marker
- **WHEN** the loop exits and prints its summary
- **THEN** the summary SHALL state that the orchestrator's CLI is not monitored by the loop

#### Scenario: Without a marker the loop behaves as before

- **GIVEN** panes whose captures contain no `cli_unavailable_markers` text
- **WHEN** the loop runs to a completion or another exit
- **THEN** the outcome and exit status SHALL be identical to the behaviour before this requirement

### Requirement: Every live permission prompt is escalated without blocking the wave

When a swept coding-agent surface shows a live permission prompt, the drive loop SHALL escalate it for a human decision and SHALL NOT answer it. The loop SHALL NOT block the wave waiting on that decision. It SHALL keep sweeping and progressing the remaining agents. The escalation SHALL carry the verdict label `permission-prompt`, the originating agent, and the prompted command: the command slice, or the file-prompt target path when the prompt has no command header. It SHALL be deduplicated per *Alert dedup keys on command/agent identity, never on boilerplate text*, so one unanswered prompt produces one escalation per dedup window. A surface that is not a coding agent (the dashboard, or a surface whose owner matches no agent worktree) SHALL NOT be scanned for a permission prompt.

Each emitted escalation SHALL be recorded on the broker as a drainable review item. It SHALL appear in the exit summary's escalation list and SHALL be recorded in the manual-decision log (`approval-pattern-surfacing`). It SHALL also produce a `tooling_friction` learning through `sweep.sh learn`. No orchestrator runs inside the session, so the loop SHALL NOT type the escalation into any surface: the broker record, the exit summary and the manual-decision log are the whole escalation, and an orchestrator outside the session (the operator's own agent session, or a person) reads it from the broker and relays it to the human. A wave whose loop recorded any escalation SHALL be reported `escalated-for-review`, not `completed`, except the start-of-run notice that a cost cap cannot be evaluated (*A budget the loop cannot evaluate is reported*), which alone SHALL NOT change a finished wave's outcome.

This requirement adds no exit condition. The loop keeps running until completion or another existing exit reason, even when every remaining agent is waiting on a prompt; the heartbeat publishes a notice and does not end it.

#### Scenario: A live prompt is escalated without blocking the other agent

- **GIVEN** an `--unattended` session with two agents, one of which shows a live permission prompt for `ls -la`
- **WHEN** the drive loop sweeps the panes and the other agent finishes its work
- **THEN** the loop SHALL record a `permission-prompt` escalation naming the prompting agent and `ls -la`
- **AND** SHALL send no keystroke to the prompting pane
- **AND** the other agent's work SHALL complete and the wave SHALL be reported `escalated-for-review`

Test: `tests/unattended_drive_e2e.rs::unattended_escalates_live_prompt_without_blocking_other_agent`, `src/supervisor/drive.rs::loop_escalates_live_prompts_without_blocking_either_agent`

#### Scenario: The escalation reaches the broker, the summary and the decision log

- **GIVEN** an `--unattended` session whose agent `feat-a` shows a live permission prompt
- **WHEN** the drive loop escalates it
- **THEN** the broker SHALL receive an `agent.question` naming `feat-a` and the prompted command
- **AND** the exit summary's escalation list SHALL contain the prompt
- **AND** the session's manual-decision log SHALL gain one entry for it

Test: `tests/unattended_drive_e2e.rs::unattended_escalates_live_prompt_without_blocking_other_agent`

#### Scenario: A permission-prompt escalation is never typed into a surface

- **GIVEN** an `--unattended` session whose agent `feat-a` shows a live permission prompt
- **WHEN** the drive loop escalates it
- **THEN** no keystroke carrying the escalation SHALL be sent to any surface

Test: `src/supervisor/drive.rs::escalation_is_recorded_as_a_broker_review_item_only`, `tests/unattended_drive_e2e.rs::unattended_records_the_escalation_on_the_broker_and_types_nothing`

#### Scenario: A prompt drawn on the dashboard is not escalated

- **GIVEN** a dashboard surface whose broker-log panel quotes a worker's permission prompt at the tail of its capture
- **WHEN** the drive loop sweeps the session
- **THEN** no `permission-prompt` escalation SHALL be attributed to the dashboard

Test: `src/supervisor/drive.rs::a_prompt_drawn_on_the_dashboard_is_not_escalated`

#### Scenario: A file-edit prompt is escalated by its target path

- **GIVEN** a live write-permission prompt with no command header, whose target is `src/lib.rs`
- **WHEN** the drive loop escalates it
- **THEN** the escalation's command SHALL be the target path `src/lib.rs`

Test: `src/supervisor/drive.rs::file_edit_prompt_is_escalated_by_its_target_path`

#### Scenario: A prompt nobody answers does not end the run

- **GIVEN** an `--unattended` session whose only coding agent sits on an unanswered live prompt
- **WHEN** the drive loop keeps sweeping
- **THEN** the loop SHALL NOT exit for that reason alone
- **AND** it SHALL exit only on completion or another existing exit reason, never on the heartbeat

Test: `src/supervisor/drive.rs::a_prompt_nobody_answers_does_not_end_the_run`

#### Scenario: An unevaluable cost cap alone leaves a finished wave completed

- **GIVEN** `budget_max_cost` set, no worker CLI reporting cost, and agents that all finish with no other escalation
- **WHEN** the drive loop ends the run
- **THEN** the wave SHALL be reported `completed`, not `escalated-for-review`

Test: `src/supervisor/drive.rs::an_unevaluable_cost_cap_leaves_a_clean_wave_completed`

### Requirement: The drive loop follows the live agent roster

The drive loop SHALL re-read its session's coding-agent roster (branch, agent id, worktree path) from the persisted session state at the start of every sweep, rather than fixing it at loop start, so an agent attached with `git paw add` while the loop runs is resolved as a coding agent and driven, and an agent detached with `git paw remove` stops being driven. A sweep whose roster read fails SHALL keep the previous roster and continue. The completion and exit-summary decisions SHALL use the roster as last read.

#### Scenario: An added agent is driven by a running loop

- **GIVEN** an `--unattended` session whose drive loop started with two agents
- **WHEN** `git paw add feat/third` attaches a third agent that then shows a live permission prompt
- **THEN** a subsequent sweep SHALL resolve that surface as a coding agent and escalate the prompt as a `permission-prompt` naming `feat-third`
- **AND** SHALL send no keystroke answering it

#### Scenario: A removed agent is no longer driven

- **GIVEN** an `--unattended` session whose drive loop is driving `feat/x`
- **WHEN** `git paw remove feat/x` completes
- **THEN** no later sweep SHALL send keystrokes attributed to `feat/x`
- **AND** the exit summary SHALL NOT list `feat/x` as an agent of the wave

#### Scenario: An unreadable roster keeps the previous one

- **GIVEN** a running drive loop whose session file cannot be read on one sweep
- **WHEN** that sweep runs
- **THEN** the loop SHALL continue with the roster it last read

### Requirement: At most one drive loop drives a session instance

Every drive loop, whether started by a fresh `--unattended` launch or bound to a live session, SHALL hold a drive-loop binding naming its session instance (the session name and the instance token of *The drive loop is bound to a specific session instance*) and itself, SHALL refresh that binding every tick, and SHALL release it when it exits. At most one drive loop SHALL hold the binding of a session instance at a time:

- A `start --unattended` that finds an Active or Paused session's binding held by another loop that refreshed it within the staleness window SHALL refuse before changing any session, pane or worktree state and before running a loop. The error SHALL name the session and the holding process, state that only one drive loop may drive a session, and tell the user to wait for that loop to exit (or stop that process) and re-run the command.
- A binding not refreshed within the staleness window (its loop was killed without releasing it) SHALL NOT block a new loop. The window SHALL be the larger of four poll intervals and two minutes.
- A binding that does not name this session instance (left by a loop of a purged or replaced session, or unreadable) SHALL NOT block a new loop.
- When `start --unattended` recovers a Stopped session, the new loop SHALL supersede any binding left for that instance: the loop of a stopped instance is already required to stop acting.
- `git paw stop` SHALL revoke the session's binding.

At the start of every tick, before sweeping or sending anything, a loop SHALL confirm that it still holds the binding. A loop whose binding was revoked or taken over SHALL exit with outcome `session-torn-down` without acting on that tick, even when the session record still carries its instance token (recovery keeps the session's creation timestamp, so a session stopped and recovered within one poll interval looks unchanged to the record check alone).

#### Scenario: A second loop on a live session is refused

- **GIVEN** an Active supervised session `paw-x` driven by a running drive loop in process P
- **WHEN** `git paw start --unattended` runs again in its repository
- **THEN** the command SHALL exit non-zero with an error naming `paw-x` and P and saying only one drive loop may drive a session
- **AND** no second loop SHALL run and the session SHALL be unchanged
- **AND** the first loop SHALL keep driving `paw-x`

Test: `tests/unattended_drive_e2e.rs::second_unattended_loop_on_a_live_session_is_refused`.

#### Scenario: A released binding lets the next loop bind at once

- **GIVEN** a drive loop bound to `paw-x` that exited with outcome `interrupted`
- **WHEN** `git paw start --unattended` runs immediately afterwards
- **THEN** a new loop SHALL bind to `paw-x` without waiting for the staleness window

Test: `tests/unattended_drive_e2e.rs::unattended_rebinds_a_loop_to_a_live_session_after_an_interrupt`.

#### Scenario: A killed loop's binding lapses

- **GIVEN** a binding for the live instance of `paw-x` last refreshed longer than the staleness window ago
- **WHEN** a new loop tries to bind to `paw-x`
- **THEN** it SHALL bind

Test: `supervisor::loop_binding::tests::a_binding_not_refreshed_within_the_window_lapses` (backdated mtime).

#### Scenario: A binding from another session instance does not block

- **GIVEN** a fresh binding that names an earlier, purged instance of `paw-x`
- **WHEN** a loop binds to the new live instance of `paw-x`
- **THEN** it SHALL bind

Test: `supervisor::loop_binding::tests::a_binding_for_another_instance_does_not_block`.

#### Scenario: Stop revokes the binding before a quick recovery

- **GIVEN** a running drive loop bound to `paw-x`
- **WHEN** `git paw stop` runs and `git paw start` recovers `paw-x` before the loop's next tick
- **THEN** the loop SHALL exit with outcome `session-torn-down` on its next tick
- **AND** it SHALL send no keystroke to the recovered session

Test: `tests/e2e_supervisor_stop.rs::stop_revokes_the_drive_loop_binding`; `supervisor::drive::tests::lost_binding_ends_the_loop_before_it_acts`.

#### Scenario: Recovering a stopped session supersedes a leftover binding

- **GIVEN** a stopped session `paw-x` whose binding is still held by a loop that has not yet observed the stop
- **WHEN** `git paw start --unattended` recovers `paw-x` and binds a new loop
- **THEN** the new loop SHALL drive `paw-x`
- **AND** the earlier loop SHALL exit with outcome `session-torn-down` on its next tick without acting

Test: `supervisor::loop_binding::tests::recovery_supersedes_a_leftover_binding`; `supervisor::drive::tests::lost_binding_ends_the_loop_before_it_acts`.

### Requirement: Exit summary reports headless invocation outcomes

When the drive loop handed any judgment call to a headless orchestrator invocation during the run, its exit summary SHALL additionally state the number of invocations attempted with a per-outcome count (completed, non-zero exit, timed out), the number still queued when the loop stopped dequeuing, and the path of the escalation log. When no invocation was attempted, the summary SHALL state that headless hand-off was unavailable or disabled, with the reason resolved at loop start. Escalations handed off SHALL still be listed among the escalations awaiting review.

#### Scenario: Summary reports invocation outcomes

- **GIVEN** a drive loop that ran two headless invocations, one completed and one timed out
- **WHEN** the summary is printed
- **THEN** it SHALL state 2 invocations, 1 completed, 1 timed out
- **AND** SHALL name the escalation log path

#### Scenario: Summary explains an unavailable hand-off

- **GIVEN** a drive loop started with no resolvable orchestrator CLI
- **WHEN** the summary is printed
- **THEN** it SHALL state that headless hand-off was unavailable and why

#### Scenario: Handed-off escalations remain listed

- **GIVEN** a correction-exhausted branch that was escalated and handed to a one-shot that exited 0
- **WHEN** the summary is printed
- **THEN** the escalation SHALL still appear in the list awaiting review

### Requirement: The drive loop detects a budget breach

When a budget cap is configured, the drive loop SHALL re-read attributed usage — every worker's, plus
that of each headless orchestrator invocation it started in this run — on a cadence no faster than
its sweep, and SHALL compare the known total against each cap. On the first breach it SHALL record
one `budget-exhausted` escalation naming the cap and the total.

#### Scenario: A breach is escalated once

- **GIVEN** `budget_max_tokens = 1000` and workers whose known usage totals 1200 tokens
- **WHEN** the loop reads usage on several sweeps
- **THEN** it SHALL record exactly one `budget-exhausted` escalation naming the cap and the total

Test: `src/supervisor/drive.rs::a_breach_under_escalate_escalates_once_and_sends_nothing`, `src/supervisor/drive.rs::usage_is_read_only_every_n_sweeps_and_breaches_once`

#### Scenario: The token cap counts every token kind

- **GIVEN** `budget_max_tokens = 1000` and one worker with 1 input, 1 output, 900 cache-read and 98
  cache-write tokens
- **WHEN** the loop compares usage with the cap
- **THEN** the cap SHALL be reached

Test: `src/supervisor/drive.rs::the_token_cap_counts_cache_tokens_too`

#### Scenario: Headless orchestrator spend counts toward the breach

- **GIVEN** `budget_max_tokens = 1000`, workers whose known usage totals 700 tokens, and a headless orchestrator invocation the loop started this run that used 400 tokens
- **WHEN** the loop next reads usage
- **THEN** it SHALL record one `budget-exhausted` escalation naming a total of 1100 tokens

Test: `src/supervisor/drive.rs::headless_orchestrator_spend_counts_toward_the_breach`

#### Scenario: A cost cap is breached by reported cost alone

- **GIVEN** `budget_max_cost = 5.0`, `budget_max_tokens` absent, and workers whose CLIs report a total cost of 6.0
- **WHEN** the loop next reads usage
- **THEN** it SHALL record one `budget-exhausted` escalation naming `budget_max_cost` and the cost total

Test: `src/supervisor/drive.rs::a_cost_cap_is_breached_only_by_a_reported_cost`

### Requirement: Spend already seen is never subtracted

For the rest of a run the drive loop SHALL keep the last known figures of every session it has
seen, keyed by role, branch and session id, and SHALL count them even after the worker is removed,
swaps CLI or turns unknown. A worker whose known usage turns unknown SHALL be counted once, by its
kept figures and not also as unknown, and warned about once on stderr and in the exit summary.

#### Scenario: A removed, swapped or unknown worker keeps its spend

- **GIVEN** three workers with known usage of 100, 200 and 300 tokens
- **WHEN** the first is removed, the second relaunches on another CLI and the third's usage turns
  unknown
- **THEN** the total SHALL stay at least 600 tokens
- **AND** one warning SHALL name the third worker
- **AND** the third worker SHALL NOT be counted as a worker with unknown usage

Test: `src/supervisor/drive.rs::the_total_never_goes_down_when_a_worker_leaves_swaps_or_turns_unknown`

### Requirement: Re-reads parse only appended report records

When the loop re-reads a usage report it has read before in the run, it SHALL parse only the
records appended since that read, keeping running totals and each response counted once. A report
that shrank, or whose modification time changed while it did not grow, SHALL be read again from
its start.

#### Scenario: A re-read parses only appended records

- **GIVEN** a usage report already read once in the run
- **WHEN** records are appended and the report is read again
- **THEN** only the appended records SHALL be parsed and the totals SHALL include them

Test: `src/agent_cli/usage.rs::a_cached_re_read_parses_only_the_appended_lines`

#### Scenario: A rewritten report is read again from its start

- **GIVEN** a usage report already read once in the run
- **WHEN** it is rewritten at the same length with a new modification time
- **THEN** the totals SHALL be those of the rewritten report

Test: `src/agent_cli/usage.rs::a_report_rewritten_at_the_same_length_is_read_again_from_its_start`

### Requirement: A budget breach stops the spend the loop initiates

After a budget breach the drive loop SHALL NOT send re-engagement or correction text, SHALL NOT
start headless orchestrator invocations and SHALL NOT refresh branches or send their notifications
for the rest of the run. It SHALL still submit text a human left in a pane. It SHALL NOT interrupt,
signal or kill any worker on account of the budget.

#### Scenario: A breach under escalate stops initiated spend

- **GIVEN** `budget_max_tokens = 1000`, `budget_on_exhausted = "escalate"` and workers whose known
  usage totals 1200 tokens
- **WHEN** the loop next reads usage
- **THEN** it SHALL record one `budget-exhausted` escalation
- **AND** no re-engagement text SHALL be sent

Test: `src/supervisor/drive.rs::a_breach_under_escalate_escalates_once_and_sends_nothing`

#### Scenario: A breach still submits a human's buffered text but refreshes no branch

- **GIVEN** a budget breach recorded this run
- **WHEN** a pane holds text a human typed and a merge would refresh a clean branch
- **THEN** the typed text SHALL be submitted
- **AND** no branch SHALL be rebased and no worker notified of a refresh

Test: `src/supervisor/drive.rs::after_a_breach_buffered_input_is_submitted_but_no_branch_is_refreshed`

#### Scenario: A breach starts no orchestrator invocation and touches no worker

- **GIVEN** a budget breach recorded while a judgment call is still waiting for a headless orchestrator invocation
- **WHEN** the loop keeps sweeping
- **THEN** no headless orchestrator invocation SHALL start
- **AND** no keystroke or signal SHALL reach any worker on account of the budget

Test: `src/supervisor/drive.rs::a_breach_under_escalate_escalates_once_and_sends_nothing`, `src/supervisor/drive.rs::a_breach_under_abandon_exits_budget_exhausted_without_touching_a_pane`

#### Scenario: No cap leaves the loop unchanged

- **GIVEN** no budget field configured
- **WHEN** the loop runs to completion
- **THEN** its actions, outcome and exit status SHALL be identical to the behaviour before this
  requirement

Test: `src/supervisor/drive.rs::no_cap_leaves_actions_and_outcome_unchanged`

### Requirement: The exhaustion policy decides whether a budget breach ends the run

With `[supervisor] budget_on_exhausted = "escalate"` (or absent) the drive loop SHALL keep sweeping
after a budget breach until another exit condition. With `"abandon"` it SHALL exit with outcome
`budget-exhausted` and a non-zero status, leaving every worker running.
`[supervisor.correction] on_exhausted` SHALL NOT affect this.

#### Scenario: A breach under abandon ends the run

- **GIVEN** `budget_max_tokens = 1000`, `budget_on_exhausted = "abandon"`,
  `[supervisor.correction] on_exhausted = "escalate"` and known usage of 1200 tokens
- **WHEN** the loop next reads usage
- **THEN** it SHALL exit with outcome `budget-exhausted` and a non-zero status
- **AND** every worker pane SHALL still be running

Test: `src/supervisor/drive.rs::a_breach_under_abandon_exits_budget_exhausted_without_touching_a_pane`, `tests/unattended_drive_e2e.rs::a_budget_breach_under_abandon_exits_non_zero_and_leaves_the_worker_running`

### Requirement: A budget the loop cannot evaluate is reported

When a budget cap is configured, the drive loop SHALL report at start which workers' usage is
unknown. When `budget_max_cost` is set and not every worker CLI reports cost, it SHALL also record
one escalation at start saying the cost cap cannot be evaluated; that escalation SHALL NOT make a
finished wave `escalated-for-review`. It SHALL evaluate a cap only against known figures and SHALL
NOT treat unknown usage as zero.

#### Scenario: Unknown workers are named at start

- **GIVEN** `budget_max_tokens` set and one worker running a `generic`-family CLI
- **WHEN** the drive loop starts
- **THEN** its start output SHALL name that worker as having unknown usage

Test: `src/supervisor/drive.rs::the_start_report_names_a_worker_with_unknown_usage`

#### Scenario: An unenforceable cost cap is reported and escalated once

- **GIVEN** `budget_max_cost` set and no worker CLI reporting cost
- **WHEN** the drive loop starts
- **THEN** its start output SHALL state that the cost cap cannot be evaluated
- **AND** it SHALL record exactly one escalation saying so

Test: `src/supervisor/drive.rs::the_start_report_says_a_cost_cap_cannot_be_evaluated`

#### Scenario: An unevaluable cost cap does not change the outcome

- **GIVEN** `budget_max_cost` set, no worker CLI reporting cost, and a wave whose branches all merge
- **WHEN** the loop exits
- **THEN** the outcome SHALL be `completed`
- **AND** the cost-cap escalation SHALL have been published once

Test: `src/supervisor/drive.rs::an_unevaluable_cost_cap_leaves_a_clean_wave_completed`

### Requirement: Recording a learning never holds the drive loop

The drive loop SHALL bound each `sweep.sh learn` it runs: a run still going after the bound (longer than the helper's own broker-call bound) SHALL be killed, a warning printed and the loop SHALL continue. It SHALL pass the session's recorded broker as `GIT_PAW_BROKER_URL`, so a learning never goes to a `[broker]` port edited after launch.

#### Scenario: A learning that never finishes does not hold the loop

- **GIVEN** a `sweep.sh learn` that never exits
- **WHEN** the loop records a learning with a 300 ms bound
- **THEN** the call SHALL return within 5 seconds

Test: `src/supervisor/drive.rs::a_hung_learning_is_dropped_at_the_bound`

#### Scenario: A learning carries the session's recorded broker

- **GIVEN** a loop whose session recorded broker `http://127.0.0.1:4242`
- **WHEN** it records a learning that finishes inside the bound
- **THEN** `sweep.sh learn` SHALL run to completion with `GIT_PAW_BROKER_URL` set to that address

Test: `src/supervisor/drive.rs::a_fast_learning_runs_with_the_session_broker_url`

#### Scenario: A re-bound loop records learnings to the recorded broker

- **GIVEN** a live session with the root helpers installed whose `[broker] port` was edited after launch to a port that accepts and never answers
- **WHEN** `git paw start --unattended` binds a loop that escalates a prompt
- **THEN** the loop SHALL publish its heartbeat notice on schedule, to the recorded broker
- **AND** nothing SHALL reach the edited port

Test: unit-only — `src/supervisor/drive.rs::a_fast_learning_runs_with_the_session_broker_url` covers the recorded broker; no e2e test edits the port after launch.

### Requirement: The exit summary attributes usage per profile

When any worker of the run was launched with a profile, or any delegate run started during the drive loop's run, the exit summary's usage section SHALL add one line per profile with its known usage and its count of workers or runs with unknown usage, labelled worker profile or delegate profile. The existing lines, totals and budget comparison SHALL be unchanged; profiled workers SHALL still count in their CLI's line.

#### Scenario: Profiles appear in the usage section

- **GIVEN** a drive loop whose run had two workers on profile `routine` (CLI `beta`) and one worker on plain CLI `alpha`, and during which one `spec-audit` delegate run completed
- **WHEN** the summary is printed
- **THEN** its usage section SHALL show the `beta` and `alpha` CLI totals as before, a `routine` worker-profile total, and a `spec-audit` delegate-profile total

#### Scenario: No profile leaves the usage section unchanged

- **GIVEN** a drive loop whose workers all used plain CLIs and during which no delegate ran
- **WHEN** the summary is printed
- **THEN** the usage section SHALL be byte-identical to the section printed before this requirement for the same figures

### Requirement: A stale supervised session is recovered, then driven

When `git paw start --unattended` finds a supervised session whose receipt says `active` but whose terminal session is gone, it SHALL treat the session as stopped: recover it, take its drive-loop binding in supersede mode, and run a new loop. It SHALL NOT remove any worktree or branch. A loop still bound to the dead instance SHALL exit with outcome `session-torn-down` on its next tick without acting.

#### Scenario: Unattended start recovers and drives a stale session

- **GIVEN** a supervised session `paw-x` launched with `git paw start --unattended --specs a,b`, whose tmux server was then killed while agent `a`'s worktree had uncommitted changes
- **WHEN** `git paw start --unattended --specs a,b,c` runs in its repository
- **THEN** `paw-x` SHALL be recovered with one agent surface per recorded worktree, and no worktree for `c` SHALL be created
- **AND** agent `a`'s uncommitted files SHALL be byte-identical to before
- **AND** a drive loop SHALL run against `paw-x`

Test: `tests/unattended_drive_e2e.rs::unattended_recovers_a_stale_session_then_drives`

#### Scenario: The dead instance's loop yields to the recovered one

- **GIVEN** a drive loop L1 bound to `paw-x` that is still running after `paw-x`'s tmux server died
- **WHEN** `git paw start --unattended` recovers `paw-x` and binds a new loop L2
- **THEN** L1 SHALL exit with outcome `session-torn-down` on its next tick
- **AND** L1 SHALL send no keystroke to the recovered session
- **AND** L2 SHALL drive `paw-x`

Test: `tests/unattended_drive_e2e.rs::a_stale_rebind_supersedes_the_dead_loop`

### Requirement: The per-pane claim TTL has one canonical definition mirrored by the helper

The time after which an untouched per-pane claim is treated as abandoned SHALL be defined once, by the binary's claim module, and the bundled `sweep.sh` helper's value SHALL be a declared mirror of it. This is the claim that guards the explicit `sweep.sh approve` action and the drive loop's nudge, stale-input recovery and buffered-input submit keystrokes. A standing behavioral test SHALL verify the mirror on either side of the TTL.

#### Scenario: A fresh claim is held for both senders

- **GIVEN** a claim file for pane 3 aged two seconds less than the TTL
- **WHEN** the binary's acquirer and the helper's abandonment check evaluate it
- **THEN** both SHALL treat the claim as held

#### Scenario: An expired claim is abandoned for both senders

- **GIVEN** a claim file for pane 3 aged two seconds more than the TTL
- **WHEN** the binary's acquirer and the helper's abandonment check evaluate it
- **THEN** both SHALL treat the claim as abandoned

### Requirement: The helper computes the same per-pane claim path as the binary

The bundled `sweep.sh` helper's claim path for a pane SHALL equal the binary's claim path for that pane, verified by the same standing test.

#### Scenario: Both compute the same claim path

- **WHEN** the binary and the helper compute the claim path for pane 3 in the same repository
- **THEN** the two paths SHALL be equal

### Requirement: The drive loop detects a host sleep from a wall-clock gap

Each tick the drive loop SHALL record both a monotonic and a wall-clock reading. When the wall clock advanced more than the monotonic clock by over `[drive] wake_gap_seconds` (default 120) since the previous tick, it SHALL treat the host as woken from sleep and print one line naming the gap. `wake_gap_seconds = 0` SHALL disable the check. A slow tick SHALL NOT count as a sleep.

#### Scenario: A sleep between ticks is detected

- **GIVEN** a drive loop whose clock advances 15 s monotonic and 6 h wall-clock between two ticks
- **WHEN** the second tick runs
- **THEN** the loop SHALL report a wake after about 6 h and run the wake re-engagement

#### Scenario: A slow tick is not a sleep

- **GIVEN** a tick that took 10 minutes on both clocks
- **WHEN** the next tick runs
- **THEN** no wake SHALL be reported

#### Scenario: Disabled check

- **GIVEN** `[drive] wake_gap_seconds = 0` and a 6 h wall-clock gap
- **WHEN** the next tick runs
- **THEN** no wake SHALL be reported

### Requirement: After a wake the drive loop re-engages idle and exited workers

On the tick a wake is detected, the drive loop SHALL relaunch each worker pane whose CLI exited, using recovery's resume decision and fallback, and send it the matching message once ready. It SHALL submit the wake message once to each worker idle at its prompt, unless `[workers] resume_nudge = false`. A finished worker SHALL NOT be nudged.

#### Scenario: Idle worker is nudged once

- **GIVEN** a wake detected and worker `feat/a` idle at its CLI prompt
- **WHEN** the tick re-engages workers
- **THEN** `feat/a` SHALL receive the wake message exactly once

#### Scenario: Exited worker is relaunched

- **GIVEN** a wake detected and worker `feat/b`'s pane at a bare shell, its conversation present
- **WHEN** the tick re-engages workers
- **THEN** the pane SHALL be relaunched with its resume arguments and receive the resume message once ready

### Requirement: A wake relaunches only a pane that is positively a shell

The drive loop SHALL treat a worker's CLI as exited only when the pane's foreground process is a shell and its screen shows a shell prompt and nothing of the CLI, and SHALL check this again just before typing the relaunch.

#### Scenario: A live CLI whose footer ends in a sigil is not relaunched

- **GIVEN** a wake detected and worker `feat/d` idle in auto mode, its footer ending in `Context left until auto-compact: 8%`
- **WHEN** the tick re-engages workers
- **THEN** no relaunch command SHALL be typed into `feat/d`

### Requirement: After a wake the drive loop reports busy workers instead of interrupting them

On the tick a wake is detected, a worker pane that is busy SHALL NOT be typed into or interrupted. The drive loop SHALL publish one escalation to the orchestrator naming each such worker and the length of the sleep, so a command hung by the sleep can be judged by the orchestrator.

#### Scenario: Busy worker is escalated, not touched

- **GIVEN** a wake detected and worker `feat/c` busy running a test command
- **WHEN** the tick re-engages workers
- **THEN** no keystroke SHALL be sent to `feat/c`
- **AND** one escalation addressed to the orchestrator SHALL name `feat/c` and the sleep length

### Requirement: Unattended launch announces broker readiness before provisioning

`git paw start --unattended` with the broker enabled SHALL print one line `broker ready: <url>` on stderr as soon as the broker host answers, before any worktree's `on_create` runs. When `--unattended` re-attaches to a live session, restarts a paused one or recovers a stopped one, it SHALL print the same line once the session's broker answers. An orchestrator that runs the blocking launch in the background SHALL be able to wait for that line before publishing.

#### Scenario: The ready line precedes hook output

- **GIVEN** an unattended launch whose `on_create` prints `hook running`
- **WHEN** stderr and stdout are captured in order
- **THEN** `broker ready: http://127.0.0.1:<port>` SHALL appear before the first `hook running`

#### Scenario: A publish after the ready line succeeds

- **GIVEN** an unattended launch running in the background with a slow `on_create`
- **WHEN** the orchestrator publishes through the broker helper right after `broker ready` appears
- **THEN** the publish SHALL succeed

#### Scenario: A re-attach prints the ready line

- **GIVEN** a live coordinated session with the broker enabled
- **WHEN** `git paw start --unattended` runs against it
- **THEN** stderr SHALL carry `broker ready: http://127.0.0.1:<port>` once the broker answers

### Requirement: The heartbeat notifies the orchestrator and the loop keeps driving

When the drive loop has observed no wave progress for about 25 minutes and the wave has not completed, it SHALL publish one heartbeat notice on the broker and SHALL keep driving the wave. The heartbeat SHALL NOT end the loop, and there SHALL be no `heartbeat` exit outcome. The interval SHALL run from the later of the last observed progress and the previous notice, or from the loop's start. Whether a notice is due SHALL be a pure function of that instant, the current instant and the interval.

#### Scenario: The heartbeat publishes a notice and the loop keeps driving

- **GIVEN** an unattended drive loop whose agents have made no progress for one heartbeat interval and have not completed
- **WHEN** the heartbeat interval elapses
- **THEN** the loop SHALL publish exactly one `agent.question` from `orchestrator` whose text begins `[drive] heartbeat:`
- **AND** SHALL keep sweeping on its poll cadence
- **AND** when the agents later complete, the loop SHALL exit with outcome `completed`

Test: `supervisor::drive::tests::heartbeat_publishes_a_notice_and_keeps_driving` (fake clock); `supervisor::drive::tests::heartbeat_due_is_a_pure_interval_check` (pure).

#### Scenario: An idle wave gets one notice per interval

- **GIVEN** an unattended drive loop with a 5-second heartbeat whose agents make no progress for 17 seconds
- **WHEN** the loop runs through that time
- **THEN** it SHALL publish exactly three heartbeat notices, at about 5, 10 and 15 seconds
- **AND** SHALL NOT exit

Test: `supervisor::drive::tests::an_idle_wave_gets_one_notice_per_interval` (fake clock).

#### Scenario: A progressing wave is not notified

- **GIVEN** an unattended drive loop that has run longer than the heartbeat interval
- **AND** a coding agent's branch tip moved less than one interval ago
- **WHEN** the loop evaluates the heartbeat
- **THEN** the loop SHALL publish no heartbeat notice
- **AND** SHALL publish one only once a full interval passes with no further progress

Test: `supervisor::drive::tests::branch_tip_movement_defers_the_heartbeat` (fake clock); `supervisor::drive::tests::a_phase_advance_defers_the_heartbeat` (fake clock).

#### Scenario: A detached run is notified and keeps running

- **GIVEN** `git paw start --unattended` launched with no controlling terminal and stdin not a TTY, with the heartbeat interval shortened for the test
- **AND** coding agents that make no progress
- **WHEN** two heartbeat intervals pass
- **THEN** the broker log SHALL hold a `[drive] heartbeat` question from `orchestrator`
- **AND** the process SHALL still be running

Test: `tests/unattended_drive_e2e.rs::unattended_heartbeat_notifies_and_keeps_running`.

### Requirement: Only a coding agent's tip move or phase advance is wave progress

Wave progress SHALL be either a coding agent's branch tip moving between two ticks (tips compared as full commit SHAs) or a coding agent's resolved `WorkerPhase` rising. Nothing the loop does itself SHALL count: not an escalation, a re-escalation of an unanswered prompt, a learning or a heartbeat notice. Changed pane output, and a broker message that does not advance the agent's phase, SHALL NOT count.

#### Scenario: Only a tip move or a phase advance resets the interval

- **GIVEN** the heartbeat decision with a last-progress instant and the current instant
- **WHEN** the tick observes a branch tip move or a phase advance
- **THEN** the last-progress instant SHALL become the current instant
- **AND** a tick that observes only changed pane output, a repeated `working` status, the loop's re-escalation of an unanswered prompt, a learning the loop recorded or a heartbeat notice the loop published SHALL leave it unchanged

Test: `supervisor::drive::tests::progress_kinds_reset_the_heartbeat` (table-driven, pure).

#### Scenario: Re-escalating an unanswered prompt does not defer the notice

- **GIVEN** an unattended drive loop whose only coding agent sits on an unanswered live permission prompt
- **AND** the loop re-escalates that prompt each dedup window and records a learning for it
- **WHEN** a full heartbeat interval passes with no branch tip move and no phase advance
- **THEN** the loop SHALL publish a heartbeat notice
- **AND** SHALL keep running

Test: `supervisor::drive::tests::re_escalations_do_not_defer_the_heartbeat` (fake clock).

### Requirement: Stall phases, the loop's own rebases and failed tip reads are not progress

A phase advance SHALL be read from the `WorkerPhase` resolved from the agent's `status`, never from the free-form `phase` label, so the stuck-detection phases SHALL NOT count. A tip moved by the loop's own branch refresh SHALL NOT count: the loop SHALL take that branch's next tip read as a fresh baseline. A failed tip read SHALL be no observation, never progress and never a reason to abort the loop.

#### Scenario: Stuck-detection phases are not a phase advance

- **GIVEN** a coding agent whose broker rows carry `status` `working` with a synthetic stuck-detection `phase` such as `stuck-on-prompt`, `context-bloat` or `blocked-on-supervisor`
- **WHEN** the loop resolves the agent's phase
- **THEN** the resolved `WorkerPhase` SHALL NOT rise
- **AND** the tick SHALL NOT count as progress

Test: `supervisor::drive::tests::stuck_detection_statuses_are_not_a_phase_advance`.

#### Scenario: A tip moved by the loop's own branch refresh is not progress

- **GIVEN** an unattended drive loop that rebases a coding branch onto the default branch after another branch merges
- **AND** no agent commits or advances its phase afterwards
- **WHEN** a full heartbeat interval passes after the last real progress
- **THEN** the loop SHALL publish a heartbeat notice
- **AND** the rebased tip SHALL have been taken as a fresh baseline, not counted as progress

Test: `supervisor::drive::tests::a_tip_moved_by_the_loops_own_branch_refresh_is_not_progress` (fake clock).

#### Scenario: A failing tip read is no observation

- **GIVEN** an unattended drive loop whose tip query fails for every coding branch
- **WHEN** a full heartbeat interval passes with no phase advance
- **THEN** the loop SHALL keep running without aborting
- **AND** SHALL publish a heartbeat notice

Test: `supervisor::drive::tests::a_failing_tip_read_is_no_observation` (fake clock).

### Requirement: The heartbeat takes a fresh look before notifying

When a notice is due, the loop SHALL take one fresh status observation first. A coding agent's phase advance in it SHALL count as progress and no notice SHALL be published. A completion condition in it SHALL defer the notice to the next tick, so a terminal status published during a long tick ends the wave instead, but at most once until the loop observes progress again.

#### Scenario: A completion published during a long tick is not lost to the heartbeat

- **GIVEN** an unattended drive loop whose heartbeat falls due at the end of a tick
- **AND** the tick's status was fetched before a coding agent published `done` with its branch merged
- **WHEN** the loop evaluates the heartbeat
- **THEN** it SHALL take one fresh status observation
- **AND** SHALL publish no heartbeat notice
- **AND** SHALL end with outcome `completed`

Test: `supervisor::drive::tests::a_heartbeat_takes_a_fresh_look_before_notifying` (fake clock).

#### Scenario: The fresh look defers the notice at most once without progress

- **GIVEN** an unattended drive loop whose heartbeat is due
- **AND** every fresh look shows a completion condition that no tick's own status fetch shows
- **WHEN** the heartbeat falls due on the next tick with no progress in between
- **THEN** the loop SHALL publish a heartbeat notice
- **AND** SHALL NOT defer it a second time

Test: `supervisor::drive::tests::a_fresh_look_defers_the_heartbeat_at_most_once_without_progress` (fake clock).

### Requirement: The heartbeat notice names what the wave is waiting on

The notice SHALL be one `agent.question` from the root identity `orchestrator`, sent to the session's recorded broker the way the loop's escalations are. Its text SHALL begin `[drive] heartbeat:`, state the minutes since the last progress, and name each unmerged coding agent with its resolved phase and short branch tip, and each coding agent with an unanswered verify-now with that nudge's `trigger` and `sha`.

#### Scenario: The notice names what the wave is waiting on

- **GIVEN** an unattended drive loop with coding agents `feat-a` and `feat-b`, each of which committed once (tips `7e50d85` and `a217d4b`) and drew an `orchestrator.verify-now` with `trigger` `commit`
- **AND** no `agent.verified`, `agent.feedback` or `agent.advanced-main` followed for either
- **WHEN** a heartbeat interval passes with no further progress
- **THEN** the notice SHALL name `feat-a` with tip `7e50d85` and `feat-b` with tip `a217d4b`, each with its resolved phase and as unmerged
- **AND** SHALL name both agents' unanswered verify-now with `trigger` `commit` and its SHA

Test: `supervisor::drive::tests::heartbeat_notice_names_idle_agents_and_unanswered_verify_now` (fake clock).

### Requirement: A verify-now stays unanswered until a verdict or a merge

A verify-now SHALL count as unanswered when the loop observed an `orchestrator.verify-now` for the agent's branch and has observed no later `agent.verified` or `agent.feedback` for that agent and no `agent.advanced-main` merging its branch. Whether a branch is unmerged SHALL follow the ref-derived rule of *Exit summary*.

#### Scenario: An answered verify-now is not listed

- **GIVEN** an unattended drive loop that observed an `orchestrator.verify-now` for `feat-a` followed by an `agent.feedback` for `feat-a`
- **WHEN** the loop publishes a heartbeat notice
- **THEN** the notice SHALL NOT list a verify-now for `feat-a` as unanswered

Test: `supervisor::drive::tests::a_verdict_answers_the_verify_now` (table-driven over `agent.verified`, `agent.feedback` and `agent.advanced-main`).

### Requirement: A heartbeat notice is not an escalation

A heartbeat notice SHALL NOT enter the exit summary's escalation list, SHALL NOT change the wave's outcome, SHALL NOT be recorded in the manual-decision log and SHALL NOT produce a learning. A notice whose publish fails SHALL print a warning on stderr and the loop SHALL continue. The behaviour SHALL NOT depend on whether the process has a controlling terminal.

#### Scenario: A heartbeat notice is not an escalation

- **GIVEN** an unattended drive loop that published two heartbeat notices and escalated nothing
- **WHEN** its agents complete with every branch merged
- **THEN** the outcome SHALL be `completed`
- **AND** the exit summary's escalation list SHALL be empty
- **AND** no learning and no manual-decision entry SHALL have been recorded for the notices

Test: `supervisor::drive::tests::a_heartbeat_notice_is_not_an_escalation` (fake clock).

#### Scenario: A failed notice does not stop the loop

- **GIVEN** an unattended drive loop whose broker refuses every publish
- **WHEN** a heartbeat notice falls due
- **THEN** the loop SHALL print a warning on stderr
- **AND** SHALL keep running

Test: `supervisor::drive::tests::a_failed_heartbeat_notice_does_not_stop_the_loop` (fake clock).

### Requirement: A new drive loop can be bound to a live supervised session

When `git paw start --unattended` (not a dry run) finds a session of the current repository (per `session-state` find-by-repository) that was launched in supervised mode, the system SHALL bind a new drive loop to that session instance instead of refusing, attaching, or launching a new session, and SHALL run it exactly as a fresh `--unattended` launch runs it, approving nothing. A dry run SHALL bind nothing.

#### Scenario: Re-running the launch command after the loop ended re-binds the loop

- **GIVEN** a supervised session `paw-x` launched with `git paw start --unattended --branches feat/a`, whose drive loop exited with outcome `interrupted` (it was sent `SIGTERM`) while the session stayed Active
- **WHEN** the same command runs again with no controlling terminal
- **THEN** a new drive loop SHALL run against `paw-x` and exit with a summary
- **AND** the session's pane count and pane titles SHALL be unchanged and no worktree SHALL be created
- **AND** no `paw-x-2` session SHALL exist

Test: `tests/unattended_drive_e2e.rs::unattended_rebinds_a_loop_to_a_live_session_after_an_interrupt`.

### Requirement: Binding a loop follows the session's status

Binding SHALL follow the session's effective status. Active: the loop SHALL run against the session as it stands, creating or re-titling no pane, touching no worktree and injecting nothing. Paused: the system SHALL first revive the session as `git paw start` does. Stopped: it SHALL first recover the session as `git paw start` does. A revival or recovery that fails SHALL fail the command without running a loop.

#### Scenario: A paused session is revived, then driven

- **GIVEN** a paused supervised session `paw-x` with no drive loop running
- **WHEN** `git paw start --unattended` runs in its repository
- **THEN** the session SHALL be revived as `git paw start` revives it (status `active`)
- **AND** a drive loop SHALL then run against `paw-x`
- **AND** the terminal SHALL NOT be attached

Test: `tests/unattended_drive_e2e.rs::unattended_revives_a_paused_session_then_drives`.

#### Scenario: A stopped session is recovered, then driven

- **GIVEN** a stopped supervised session `paw-x`
- **WHEN** `git paw start --unattended` runs in its repository
- **THEN** the session SHALL be recovered as `git paw start` recovers it
- **AND** a drive loop SHALL then run against the recovered `paw-x`

Test: `tests/unattended_drive_e2e.rs::unattended_recovers_a_stopped_session_then_drives`.

### Requirement: A bound loop never attaches and drives the session as recorded

A bound loop SHALL NOT attach the terminal, even when stdin is interactive, and SHALL print the session name and how to attach from another terminal. It SHALL drive the session's own coding-agent roster and reach the broker recorded for the session, not the one in the current configuration. Launch-selection flags (`--branches`, `--specs`, `--from-all-specs`, `--cli`) SHALL NOT be applied to the live session.

#### Scenario: The re-bound loop uses the session's recorded broker

- **GIVEN** an Active supervised session `paw-x` whose recorded broker port is P
- **AND** `[broker] port` in the configuration changed to Q after launch
- **WHEN** `git paw start --unattended` binds a loop to `paw-x` and an agent shows a live permission prompt
- **THEN** the loop SHALL publish the escalation to the broker on port P

Test: unit-only — `src/supervisor/drive.rs::a_fast_learning_runs_with_the_session_broker_url` covers the recorded broker; no e2e test edits the port after launch.

### Requirement: A bare session cannot be driven unattended

For a session launched without supervised mode, `start --unattended` SHALL refuse before changing any session, pane or worktree state, with an error that names the session, states that only a session launched in supervised mode can be driven unattended, and names `git paw attach` for driving it by hand.

#### Scenario: A bare session is refused without being changed

- **GIVEN** an Active, Paused or Stopped session `paw-x` launched without supervised mode
- **WHEN** `git paw start --unattended` runs in its repository
- **THEN** the command SHALL exit non-zero with an error naming `paw-x`, saying only supervised sessions can be driven unattended, and naming `git paw attach`
- **AND** the session record, its panes and its worktrees SHALL be unchanged and no drive loop SHALL run

Test: `tests/unattended_drive_e2e.rs::unattended_refuses_a_bare_session`.

### Requirement: Every drive-loop exit is announced on the broker

Whenever the drive loop exits, whatever its outcome, it SHALL publish one `agent.question` from `orchestrator` to the session's recorded broker before printing its exit summary. Its text SHALL begin `[drive] loop exited: <outcome>` with the summary's outcome label, and SHALL carry the `N/M branches merged` line when there are coding agents and the teardown reason for `session-torn-down`.

#### Scenario: A completed wave announces its exit

- **GIVEN** an unattended drive loop with two coding agents whose branches both merge
- **WHEN** the loop exits
- **THEN** before the summary is printed it SHALL have published one `agent.question` from `orchestrator` whose text begins `[drive] loop exited: completed` and contains `2/2 branches merged`

Test: `supervisor::drive::tests::the_exit_is_announced_before_the_summary`.

#### Scenario: Every outcome is announced

- **GIVEN** an unattended drive loop
- **WHEN** it exits with outcome `completed`, `escalated-for-review`, `session-torn-down`, `budget-exhausted` or `interrupted`
- **THEN** it SHALL publish exactly one `[drive] loop exited: <outcome>` question naming that outcome

Test: `supervisor::drive::tests::every_outcome_is_announced_once` (table-driven, fake clock).

### Requirement: The exit announcement never changes the exit

The exit announcement SHALL NOT be an escalation: it SHALL NOT enter the escalation list, change the outcome, enter the manual-decision log or produce a learning. Its publish SHALL hold the exit for no more than about 5 seconds. A publish that fails or runs past that bound SHALL print a warning on stderr, and the summary and exit status SHALL be the same as after a successful publish.

#### Scenario: A failed announcement does not change the exit

- **GIVEN** an unattended drive loop whose session was torn down together with its broker
- **WHEN** the loop exits with outcome `session-torn-down`
- **THEN** the failed publish SHALL print a warning on stderr
- **AND** the summary SHALL be printed and the exit status SHALL be unchanged

Test: `supervisor::drive::tests::a_failed_exit_announcement_does_not_change_the_exit`.

#### Scenario: The announcement is not an escalation

- **GIVEN** an unattended drive loop that escalated nothing and whose branches all merged
- **WHEN** it announces its exit
- **THEN** the outcome SHALL be `completed` and the summary's escalation list SHALL be empty

Test: `supervisor::drive::tests::the_exit_announcement_is_not_an_escalation`.

### Requirement: An interrupted drive loop exits through its summary

On `SIGINT`, `SIGTERM` or `SIGHUP` the drive loop SHALL stop at its next tick boundary, within one poll interval when it is sleeping, and SHALL send no further keystroke to any surface. It SHALL exit with outcome `interrupted`: announce the exit, print the summary, release its binding and end the process with a non-zero status, leaving the session, agents and broker running.

#### Scenario: SIGTERM ends the loop with a summary

- **GIVEN** a running unattended drive loop
- **WHEN** the process receives `SIGTERM` while the loop sleeps between ticks
- **THEN** the loop SHALL exit within one poll interval with outcome `interrupted`
- **AND** it SHALL have published a `[drive] loop exited: interrupted` question and printed the summary
- **AND** the process SHALL exit non-zero

Test: `supervisor::drive::tests::an_interrupt_ends_the_loop_at_the_next_tick` (fake clock, injected interrupt flag); `tests/unattended_drive_e2e.rs::unattended_rebinds_a_loop_to_a_live_session_after_an_interrupt`.

#### Scenario: An interrupted loop types nothing more

- **GIVEN** a running unattended drive loop with an idle pane that holds stranded input
- **WHEN** the interrupt arrives before the tick that would submit it
- **THEN** no keystroke SHALL be sent to that pane

Test: `supervisor::drive::tests::an_interrupted_loop_types_nothing_more` (fake clock).

#### Scenario: An interrupted loop releases its binding

- **GIVEN** an unattended drive loop bound to `paw-x`
- **WHEN** it exits with outcome `interrupted`
- **THEN** a new `git paw start --unattended` SHALL bind to `paw-x` at once, without waiting for the staleness window

Test: `tests/unattended_drive_e2e.rs::unattended_rebinds_a_loop_to_a_live_session_after_an_interrupt`.

### Requirement: A second signal or an uncatchable kill ends the loop at once

A second `SIGINT`, `SIGTERM` or `SIGHUP` received while an interrupted loop winds down SHALL end the process at once. A loop ended by `SIGKILL` publishes nothing; its binding SHALL lapse after the staleness window of *At most one drive loop drives a session instance*.

#### Scenario: A second signal ends the wind-down

- **GIVEN** an interrupted drive loop whose exit announcement is still waiting on an unresponsive broker
- **WHEN** the process receives a second `SIGINT`
- **THEN** the process SHALL end at once

Test: `supervisor::drive::tests::a_second_interrupt_ends_the_wind_down`.

### Requirement: The drive loop recognises a committed-idle worker

The drive loop SHALL treat a coding agent as committed-idle when, on one tick, its broker status is `committed`, its broker record lists no modified files, its pane shows an empty idle input box with no live prompt or turn in progress, no correction for it is pending, and its branch tip has not changed for `[drive] committed_idle_seconds`, counted from the later of its last `committed` artifact and its last observed tip change.

#### Scenario: A worker that is not committed-idle gets no nudge

- **GIVEN** each of: an agent at `committed` with modified files; an agent at `committed` whose pane shows a live prompt; an agent at `committed` for 120 seconds with the default window; an agent at `committed` with a pending correction; and an agent at `done`
- **WHEN** the drive loop evaluates them
- **THEN** none SHALL receive a committed-idle nudge or a `committed-idle` escalation

Test: `supervisor::drive::decide::tests::committed_idle_requires_every_condition`

### Requirement: A committed-idle worker is nudged once and escalated once

For each committed-idle agent, once per (agent, branch tip), the drive loop SHALL send one nudge through the usual submit-and-verify path asking it to run `broker.sh --agent <id> artifact` if its work is finished, and SHALL record one `committed-idle` escalation on the broker and in the exit summary. A new commit SHALL re-arm both. The escalation SHALL NOT spawn a headless orchestrator invocation and SHALL NOT count as progress.

#### Scenario: A committed, clean, idle worker is nudged once and escalated once

- **GIVEN** an agent whose broker status is `committed`, whose record lists no modified files, whose pane shows an empty idle input box, and whose tip has not moved for 301 seconds, with the default window
- **WHEN** the drive loop runs three more ticks with nothing changing
- **THEN** it SHALL send exactly one nudge to that agent's pane naming the `broker.sh --agent <id> artifact` invocation
- **AND** it SHALL record exactly one `committed-idle` escalation for that agent and tip

Test: `supervisor::drive::decide::tests::committed_idle_worker_is_nudged_and_escalated_once`

#### Scenario: A new commit re-arms the check

- **GIVEN** a committed-idle agent that was nudged at tip `A`
- **WHEN** it commits tip `B` and is then idle for the window again without publishing `done`
- **THEN** the loop SHALL send one more nudge and record one more escalation, for tip `B`

Test: `supervisor::drive::decide::tests::committed_idle_rearms_on_new_tip`

### Requirement: The drive loop never publishes done for a worker

The drive loop SHALL NOT publish `agent.artifact { status: "done" }`, `agent.verified` or any `agent.status` on a committed-idle agent's behalf. Only the worker itself signals that its change is complete.

#### Scenario: The loop never infers done

- **GIVEN** a committed-idle agent that has been nudged
- **WHEN** the agent stays idle for any number of further ticks
- **THEN** the drive loop SHALL NOT publish `agent.artifact { status: "done" }`, `agent.verified` or any `agent.status` for that agent
- **AND** the agent's broker status SHALL stay `committed`

Test: `supervisor::drive::decide::tests::committed_idle_never_publishes_on_the_workers_behalf`

### Requirement: The committed-idle window is configurable

`[drive] committed_idle_seconds` SHALL be an optional non-negative integer with a default of 300 seconds. `0` SHALL turn the committed-idle check off. A negative or non-integer value SHALL fail config validation with an error naming the key.

#### Scenario: A zero window turns the check off

- **GIVEN** `[drive] committed_idle_seconds = 0`
- **WHEN** an agent has been committed and idle for an hour
- **THEN** the loop SHALL send no committed-idle nudge and record no `committed-idle` escalation

Test: `supervisor::drive::decide::tests::committed_idle_zero_window_disables`

#### Scenario: An invalid window fails validation

- **GIVEN** `[drive] committed_idle_seconds = -5`
- **WHEN** the config is loaded
- **THEN** loading SHALL fail with an error naming `committed_idle_seconds`

Test: `config::tests::committed_idle_seconds_rejects_negative`
