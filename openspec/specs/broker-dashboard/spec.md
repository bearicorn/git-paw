# broker-dashboard Specification

## Purpose
An opt-in ratatui TUI in pane 0, shown only when the session runs the broker host and the dashboard is enabled (`[dashboard] enabled = true` or `git paw start --dashboard`). It observes the broker as a thin HTTP client, holding no broker state, and shows two panels: a usage panel with each agent's attributed token usage, the orchestrator's headless runs, and progress against the budget caps (a cost cap is judged only when every source reports cost), and a scrolling, filterable broker log newest-first from a bounded ring buffer, with per-type filter chips, compact rows and a JSON details overlay. Tab moves focus between the panels. Its view is a pure function of its model; it degrades to a visible "broker unreachable" state (keeping the last stall warning, marked stale) instead of exiting, survives a failed usage read, restores the terminal on exit, error and panic, and ends cleanly when its session is torn down or it is orphaned. Agent state lives in `git paw status`, and agent questions are answered outside the dashboard.

## Requirements

### Requirement: Dashboard entry point

The system SHALL provide a public function with the signature:

```rust
pub fn run_dashboard(
    client: &BrokerClient,
    usage: UsageReader,
    shutdown: &AtomicBool,
) -> Result<(), PawError>
```

`BrokerClient` is the shared HTTP client (`src/broker/client.rs`) bound to the session's broker URL. `UsageReader` is the read-only query that produces the session's usage snapshot, the same one `git paw status --json` uses. This function SHALL:

1. Enter crossterm alternate screen and raw mode
2. Install a panic hook that restores the terminal before printing the panic
3. Run an event-driven draw loop whose broker data comes only from `client` (`GET /status`, `GET /log?since=`) and whose usage data comes only from `usage`
4. Exit when the user presses `q` OR when `shutdown` is set to `true` by an external signal handler
5. Restore the terminal (raw mode off, leave alternate screen) on exit or error
6. Return `Ok(())` on clean exit

The function SHALL NOT take a `BrokerState` or a `BrokerHandle`, and SHALL NOT write session, configuration or broker state. Exiting the dashboard SHALL have no effect on the broker.

#### Scenario: Dashboard starts and stops cleanly

- **GIVEN** a `BrokerClient` for a live broker, a `UsageReader` for the session, and a `shutdown: &AtomicBool` initialised to `false`
- **WHEN** `run_dashboard` is called and the user presses `q`
- **THEN** the function returns `Ok(())`
- **AND** the terminal is restored to its pre-dashboard state
- **AND** the broker is still serving

#### Scenario: External shutdown flag exits the dashboard

- **GIVEN** a running dashboard
- **WHEN** another thread sets `shutdown.store(true, Ordering::Release)`
- **THEN** the dashboard exits cleanly within one input-poll interval
- **AND** the function returns `Ok(())`

### Requirement: Terminal lifecycle management

The system SHALL manage terminal state transitions for the ratatui TUI. On entry, the system SHALL enable raw mode and enter the alternate screen. On exit — whether from a clean `q` press, an error, or a panic — the system SHALL disable raw mode and leave the alternate screen so the user's terminal is usable.

#### Scenario: Terminal restored after clean exit

- **WHEN** `run_dashboard` returns `Ok(())`
- **THEN** raw mode is disabled
- **AND** the alternate screen is exited

#### Scenario: Terminal restored after error

- **WHEN** `run_dashboard` encounters an error and returns `Err(...)`
- **THEN** raw mode is disabled
- **AND** the alternate screen is exited

#### Scenario: Terminal restored after panic

- **WHEN** a panic occurs inside the draw loop
- **THEN** the installed panic hook disables raw mode and exits the alternate screen before the panic message is printed
- **AND** the panic message is readable in the normal terminal

### Requirement: Periodic state polling

On each wake-up the system SHALL refresh its model by polling the broker over HTTP: `GET /status` for broker reachability and the wave status, and `GET /log?since=<last_seq>` for the broker log. It SHALL request only log entries after the last sequence number it has already seen, and SHALL NOT request the full log again after its first read. It SHALL refresh the usage snapshot every 10 seconds on a thread separate from input handling, and the snapshot SHALL reach the draw loop as a message. It SHALL render a new frame whenever a draw is needed.

The dashboard SHALL wait for input by polling its controlling terminal with a bounded idle timeout rather than busy-polling. The idle timeout SHALL be at least 800 milliseconds and at most 1000 milliseconds, so that an idle dashboard uses negligible CPU and still reflects a broker event within one second. Key input SHALL wake the wait immediately. The wait SHALL be bounded even when the terminal is gone: a hung-up controlling terminal SHALL be detected and SHALL cause the loop to exit rather than trap the wait indefinitely. HTTP requests SHALL have a bounded timeout so a slow broker cannot freeze the draw loop, and a slow usage read SHALL NOT delay input handling.

#### Scenario: Dashboard refreshes within one second of a state change

- **GIVEN** a running dashboard
- **WHEN** an agent publishes a message to the broker, such as an `agent.status` state change
- **THEN** the broker log displays it within 1 second

#### Scenario: The log reads only new entries

- **GIVEN** a running dashboard that holds broker-log entries up to sequence 12
- **WHEN** it next polls the broker log
- **THEN** its request SHALL carry `since=12`

#### Scenario: Usage refreshes on its cadence

- **GIVEN** a running dashboard and a worker whose usage report grows
- **WHEN** 10 seconds pass
- **THEN** the usage panel SHALL show the new figures and a figure age below 10 seconds

#### Scenario: Input is responsive

- **GIVEN** a running dashboard awaiting input
- **WHEN** the user presses `q`
- **THEN** the dashboard reacts immediately — the terminal poll returns on the keypress rather than after the idle timeout

#### Scenario: Idle dashboard does not busy-loop

- **GIVEN** a running dashboard with no pending input and no state changes
- **THEN** it waits on the bounded terminal poll for the idle timeout between wakeups instead of redrawing continuously

#### Scenario: A slow broker does not freeze the loop

- **GIVEN** a broker that stops answering mid-session
- **WHEN** the dashboard polls it
- **THEN** each request SHALL time out within the bounded timeout and the loop SHALL continue to process input

#### Scenario: A slow usage read does not block input

- **GIVEN** a usage read that takes 5 seconds
- **WHEN** the user presses `q` while it runs
- **THEN** the dashboard SHALL quit without waiting for the read to finish

### Requirement: Quit keybind

The system SHALL exit the draw loop when the user presses the `q` key. Every other key SHALL be handled only as the focus rules and the broker log panel define, and any key that neither defines SHALL be ignored. The system SHALL poll for keyboard events with a non-blocking timeout so that key presses are detected promptly without blocking the tick cycle.

#### Scenario: Pressing q exits the dashboard

- **GIVEN** a running dashboard
- **WHEN** the user presses `q`
- **THEN** the draw loop exits
- **AND** `run_dashboard` returns `Ok(())`

#### Scenario: Other keys are ignored

- **GIVEN** a running dashboard
- **WHEN** the user presses a key that neither the focus rules nor the broker log panel define (for example `z`)
- **THEN** the dashboard continues running and its view state is unchanged

### Requirement: Human-readable age formatting

The system SHALL provide a pure function `pub fn format_age(elapsed: Duration) -> String` that converts a duration into a human-readable relative time string:

- Less than 60 seconds → `"Xs ago"` (e.g. `"30s ago"`)
- 1 to 59 minutes → `"Xm ago"` (e.g. `"3m ago"`)
- 60 minutes or more → `"Xh Ym ago"` (e.g. `"1h 15m ago"`)

#### Scenario: Seconds range

- **WHEN** `format_age(Duration::from_secs(30))` is called
- **THEN** the result is `"30s ago"`

#### Scenario: Zero seconds

- **WHEN** `format_age(Duration::from_secs(0))` is called
- **THEN** the result is `"0s ago"`

#### Scenario: Minutes range

- **WHEN** `format_age(Duration::from_secs(180))` is called
- **THEN** the result is `"3m ago"`

#### Scenario: Hours and minutes

- **WHEN** `format_age(Duration::from_secs(4500))` is called
- **THEN** the result is `"1h 15m ago"`

#### Scenario: Exact hour boundary

- **WHEN** `format_age(Duration::from_secs(3600))` is called
- **THEN** the result is `"1h 0m ago"`

### Requirement: Dashboard title

The system SHALL display a title line above the usage panel containing the text `"git-paw dashboard"`. The title SHALL be visible at all times while the dashboard is running.

#### Scenario: Title is displayed

- **WHEN** the dashboard renders a frame
- **THEN** the rendered output includes the text `"git-paw dashboard"`

### Requirement: Dashboard pane layout

When a session has a dashboard (per `session-state`'s "A session has a dashboard when its records say so"), the system SHALL arrange tmux panes with the dashboard in a full-width top row and the coding-agent panes in the agent grid below it (row-major, at most the session's effective `agents_per_row` per row — five by default — each row at equal widths, per `tmux-orchestration`'s "Every pane-less session uses the agent grid" and "Agent grid dimensions are configurable"). This layout SHALL be applied when the session is built, re-applied when an agent is added or removed, and maintained throughout the session. When the session has no dashboard, no top row SHALL be reserved and the agent grid SHALL use the whole window.

#### Scenario: Dashboard takes full width at top

- **GIVEN** a tmux session with a dashboard pane and 3 coding-agent panes
- **WHEN** the session is built
- **THEN** the dashboard pane occupies the full window width as the top row
- **AND** the 3 coding-agent panes form one equal-width row below the dashboard

#### Scenario: Layout is maintained after add and remove

- **GIVEN** a dashboard session with the grid applied
- **WHEN** an agent is added or removed
- **THEN** the dashboard SHALL remain the full-width top row and the agent rows SHALL re-flow to the grid for the new count

#### Scenario: Without a dashboard the grid fills the window

- **GIVEN** a session with the broker running and no dashboard, with 3 coding-agent panes
- **WHEN** the session is built
- **THEN** pane 0 SHALL be the first coding agent and the single agent row SHALL span the full window height

#### Scenario: Configured columns shape the rows below the dashboard

- **GIVEN** `[layout] agents_per_row = 3` and a dashboard session with 5 coding-agent panes
- **WHEN** the session is built
- **THEN** the dashboard SHALL be the full-width top row
- **AND** the agent panes SHALL form a row of 3 and a row of 2 below it

### Requirement: Exit when orphaned

The dashboard SHALL terminate when its session is gone, and SHALL NOT busy-loop after that point regardless of how the session ended. Specifically:

- The dashboard SHALL exit when its parent process is no longer present — on Unix, when it has been reparented to init (`getppid() == 1`) — so it never outlives a session torn down without SIGHUP. On platforms without this signal the SIGHUP-based shutdown behavior is retained.
- The dashboard SHALL additionally exit when its controlling terminal is gone — detected by polling the controlling terminal for hang-up (`POLLHUP`/`POLLERR`/`POLLNVAL`) or by a failed write to the terminal. The terminal wait SHALL be bounded so a hung-up terminal cannot trap the loop before the lifecycle check runs.
- An unreachable broker SHALL NOT be an exit condition: the dashboard renders its degraded state and keeps polling.
- The shutdown / orphan / tty-gone check SHALL be evaluated on every loop path, including any error or degraded path, so no branch can bypass it and busy-loop.

#### Scenario: Orphaned-to-init dashboard exits

- **GIVEN** a running dashboard whose parent process has terminated, so it is reparented to init
- **WHEN** the draw loop next checks its lifecycle
- **THEN** the dashboard exits instead of continuing to render

#### Scenario: Dashboard keeps running while its parent is alive and its pane is present

- **GIVEN** a running dashboard whose parent process is alive and whose controlling terminal is present
- **WHEN** the draw loop checks its lifecycle
- **THEN** the dashboard continues running

#### Scenario: Reparented-to-shell dashboard exits when its pane is gone

- **GIVEN** a dashboard whose tmux pane was killed but whose parent is a lingering shell (not init)
- **WHEN** the draw loop next interacts with the (now-gone) controlling terminal
- **THEN** the tty-gone condition is detected and the dashboard exits rather than busy-looping

#### Scenario: Unreachable broker does not exit the dashboard

- **GIVEN** a running dashboard whose broker has been paused
- **WHEN** the draw loop's next poll fails to connect
- **THEN** the dashboard SHALL keep running and render the broker-unreachable state

#### Scenario: Lifecycle check is not bypassed on error paths

- **GIVEN** a running dashboard that takes an error or degraded branch of its loop
- **WHEN** that branch executes
- **THEN** the same shutdown / orphan / tty-gone check applies, so the dashboard cannot busy-loop on any path

### Requirement: Broker log panel exists in the dashboard

When the broker is enabled, the dashboard SHALL render a Broker log
panel. The panel SHALL display a scrolling list of broker messages,
newest first, below the usage panel and the status line.

The list SHALL scroll its viewport to keep the selected row visible:
when the user moves the selection with `Up`/`k` or `Down`/`j` past the
edge of the visible area, the viewport SHALL scroll so the selected
row stays on screen. Every retained message that passes the active
filter SHALL be reachable by scrolling — the panel SHALL NOT be capped
to only the first screenful of rows.

When visible, the panel's height SHALL be a fixed number of rows whose
default is strictly greater than `12`, and SHALL be configurable via
`[dashboard.broker_log] height_lines`. The usage panel SHALL
keep a positive minimum height and SHALL take up the terminal's spare rows,
so enlarging the panel does not starve the usage panel: on a terminal
too short to grant both their full heights, the panel SHALL yield space
before the usage panel collapses below its minimum. With the panel hidden
the layout SHALL be the three-segment shape: title, usage panel,
status line.

#### Scenario: Panel renders when broker enabled

- **GIVEN** an active dashboard with the panel visible
- **WHEN** broker messages have been observed
- **THEN** the dashboard SHALL render the Broker log panel showing the
  most recent messages newest-first

#### Scenario: Scrolling reaches messages beyond the first screen

- **GIVEN** a visible panel holding more filter-passing messages than
  fit in the panel's row area
- **WHEN** the user presses `Down`/`j` repeatedly past the bottom of
  the visible area
- **THEN** the viewport SHALL scroll so later (older) messages become
  visible and the selected row stays on screen — every retained
  message is reachable, not just the first screenful

#### Scenario: Visible panel gets more than twelve rows by default

- **GIVEN** a dashboard with no `[dashboard.broker_log] height_lines`
  configured and the panel visible
- **WHEN** the dashboard computes its vertical layout
- **THEN** the Broker log panel segment SHALL be a fixed-height segment
  whose row count is strictly greater than `12`

#### Scenario: Configured height_lines sets the panel height

- **GIVEN** `[dashboard.broker_log] height_lines = 24` and the panel
  visible
- **WHEN** the dashboard computes its vertical layout
- **THEN** the Broker log panel segment SHALL be allotted exactly `24`
  rows

#### Scenario: Agent table keeps a positive minimum height

The title is kept from the roster this change removes; the usage panel takes the agent table's segment.

- **GIVEN** a dashboard with the panel visible
- **WHEN** the dashboard computes its vertical layout
- **THEN** the usage-panel segment SHALL be a minimum-height
  segment with a positive lower bound, so the enlarged panel SHALL NOT
  reduce the usage panel below that minimum

### Requirement: Bounded ring buffer with configurable cap

The dashboard SHALL retain at most `max_messages` messages in
the panel's ring buffer. The value SHALL be configurable via
`[dashboard.broker_log] max_messages` (default 500). When the
buffer reaches capacity, the oldest message SHALL drop off as
new messages arrive.

#### Scenario: Default cap is 500 messages

- **GIVEN** a dashboard launched with no
  `[dashboard.broker_log]` configuration
- **WHEN** the panel's buffer is queried at runtime
- **THEN** the configured capacity SHALL be 500

#### Scenario: Configured cap is respected

- **GIVEN** `[dashboard.broker_log] max_messages = 100` in
  `.git-paw/config.toml`
- **WHEN** the dashboard observes more than 100 messages
- **THEN** the panel SHALL retain exactly the most recent 100
  messages and SHALL drop earlier ones

### Requirement: Per-type filter chips

The panel SHALL render a header row of filter chips covering the ten
digit-hotkey message types (toggled with `1`-`9` then `0`), plus an
`All` reset chip. The user SHALL toggle individual chips with hotkeys
without leaving the keyboard. Filtering SHALL be a render-time view
operation; the underlying ring buffer SHALL retain all messages
regardless of active filters.

Message types beyond the tenth (currently `agent.answer`) SHALL carry
their own filter-mask bit, be retained in the ring buffer, and render
under the `All` filter without a dedicated chip — the digit hotkey
scheme is exhausted at ten chips, and a future change MAY extend the
hotkey scheme to give them chips.

#### Scenario: All chip is the default

- **GIVEN** a freshly opened dashboard
- **WHEN** the panel renders
- **THEN** the `All` filter SHALL be active and every retained
  message SHALL be visible

#### Scenario: Toggling a chip narrows the visible set

- **GIVEN** the panel with messages of multiple types in the
  buffer
- **WHEN** the user presses the hotkey for the `status` chip
- **THEN** only `agent.status` messages SHALL be visible while
  the chip is active, and the ring buffer SHALL still contain
  all messages

#### Scenario: Multiple chips combine inclusively

- **GIVEN** the panel
- **WHEN** the user toggles both `status` and `intent` chips
- **THEN** messages of either type SHALL be visible and all
  other types SHALL be hidden

#### Scenario: All chip resets the filter

- **GIVEN** any active filter state
- **WHEN** the user presses the `All` chip hotkey
- **THEN** every retained message SHALL be visible again

#### Scenario: Answer rows are visible under All without a dedicated chip

- **GIVEN** the panel with an `agent.answer` message in the buffer
- **WHEN** the `All` filter is active
- **THEN** the answer row SHALL be visible with type label `answer`
- **AND** the chip row SHALL contain no `answer` chip

### Requirement: Panel toggle hotkey

The dashboard SHALL provide a global hotkey (`l`) that toggles the
Broker log panel's visibility. The hotkey SHALL work in every session
mode (bare and coordinated). When the panel is hidden, the usage panel
SHALL take every row between the title line and the status line, and the
always-present status line SHALL carry a one-line hint that the toggle
hotkey (`l`) shows the panel again, so the hidden state is recoverable.

#### Scenario: Hotkey toggles visibility

- **GIVEN** a dashboard with the panel visible
- **WHEN** the user presses the toggle hotkey (`l`)
- **THEN** the panel SHALL be hidden on the next frame, and
  pressing again SHALL restore it

#### Scenario: Toggle works in supervisor mode

- **GIVEN** a dashboard in a coordinated session
- **WHEN** the user presses the toggle hotkey
- **THEN** the panel SHALL hide and re-show as it does in a bare session

#### Scenario: Hidden state shows a restore hint

- **GIVEN** a dashboard with the panel hidden
- **WHEN** the dashboard renders
- **THEN** the usage panel SHALL span every row between the title line
  and the status line, AND the status line SHALL include a hint
  naming the `l` hotkey as the way to show the panel

### Requirement: Compact row format

Each rendered row in the panel SHALL display, on a single line,
the message timestamp (`HH:MM:SS`), type short form, agent or
publisher identifier, and a one-line summary derived from the
message body. Summaries exceeding the row width SHALL be
truncated with an ellipsis (`…`).

#### Scenario: Row contains the four documented fields

- **WHEN** any broker message is rendered
- **THEN** the rendered row SHALL contain the timestamp in
  `HH:MM:SS` form, the type short form, the agent or publisher
  identifier, and a derived summary

#### Scenario: Long summary truncates with ellipsis

- **WHEN** a message's derived summary exceeds the available
  row width
- **THEN** the rendered row SHALL truncate the summary with
  `…` so the line fits the panel width without wrapping

### Requirement: Details overlay

The dashboard SHALL provide a details overlay accessed by
pressing Enter on a highlighted row. The overlay SHALL display
the message's pretty-printed JSON body in a scrollable view.
Pressing Esc SHALL close the overlay.

#### Scenario: Enter opens the overlay

- **GIVEN** a row highlighted in the panel
- **WHEN** the user presses Enter
- **THEN** the dashboard SHALL render a modal overlay
  containing the message's full JSON, pretty-printed

#### Scenario: Esc closes the overlay

- **GIVEN** an open details overlay
- **WHEN** the user presses Esc
- **THEN** the overlay SHALL close and the dashboard SHALL
  return to its prior view

### Requirement: Watcher restart resilience

The panel SHALL NOT clear its ring buffer when the broker restarts or becomes unreachable. Historical messages SHALL remain visible across a broker outage or pause; when the broker answers again the panel SHALL resume ingesting from its cursor. Because an empty `/log` response holds `last_seq` at the requested cursor, the panel SHALL detect a restarted host from `/status` — an `uptime_seconds` lower than the one it last saw — or from a `/log` `epoch` different from the one it last saw (which also catches a restart within the host's first second), and SHALL then re-read the new log from sequence 0, ingesting it without duplicating entries it already holds.

#### Scenario: Buffer survives a broker outage

- **GIVEN** a panel with N messages in its buffer
- **WHEN** the broker becomes unreachable and later answers again without restarting
- **THEN** the panel SHALL still show the N historical messages and SHALL continue to display new messages as they arrive

#### Scenario: Fresh broker log is ingested without duplicates

- **GIVEN** a panel holding messages up to sequence 40
- **WHEN** a restarted broker host reports a log beginning again at sequence 1
- **THEN** the panel SHALL keep its 40 historical rows and append the new log's entries once each

### Requirement: Dashboard chapter reflects the supervisor-as-pane state

`docs/src/user-guide/dashboard.md` SHALL describe the dashboard as it currently is:

- it is an opt-in view, turned on with `[dashboard] enabled = true` or `git paw start --dashboard`, and it needs the broker;
- when enabled, it is the full-width top row at pane 0 in every session mode;
- it shows the usage panel and the broker log panel;
- it includes no interactive prompt inbox panel and no agent roster.

For agent state the chapter SHALL point to `git paw status`. The chapter SHALL NOT contain forward-looking statements that a release will add features that have since shipped or been removed, and SHALL NOT place the dashboard at pane 1.

#### Scenario: Dashboard chapter does not promise a prompt inbox

- **WHEN** `docs/src/user-guide/dashboard.md` is inspected
- **THEN** it does NOT contain forward-looking text claiming a future version will add an interactive prompt inbox panel

#### Scenario: Dashboard chapter places the dashboard at pane 0 in every mode

- **WHEN** `docs/src/user-guide/dashboard.md` is inspected
- **THEN** any reference to the dashboard's pane location states that it is at pane 0
- **AND** no sentence states that the dashboard is at pane 1

#### Scenario: Dashboard chapter states how to turn the view on

- **WHEN** `docs/src/user-guide/dashboard.md` is inspected
- **THEN** it names `[dashboard] enabled` and `git paw start --dashboard`, states that the dashboard is off by default and needs the broker, and points to `git paw status` for agent state

### Requirement: Broker log surfaces the status activity phrase

The broker-log panel SHALL render a status message's `activity` phrase, when the
payload carries one, as part of that status line, so a heartbeat can convey what the
agent is doing rather than only its bare status. When a status carries no `activity`,
the line SHALL render exactly as it did before this field existed.

#### Scenario: A status with activity shows the phrase

- **GIVEN** an `agent.status` with status `working` and activity `running cargo test`
- **WHEN** the broker-log panel renders that message
- **THEN** the rendered line SHALL include the phrase `running cargo test`

#### Scenario: A status without activity is unchanged

- **GIVEN** an `agent.status` with status `working` and no `activity`
- **WHEN** the broker-log panel renders that message
- **THEN** the rendered line SHALL match the pre-existing bare-status format

### Requirement: Broker log dedups consecutive identical status heartbeats

The broker-log panel SHALL collapse a run of identical status heartbeats from one agent into a single row that shows the latest timestamp and a repeat count. Heartbeats are identical when they have the same agent, status, `activity` and `message`. This keeps frequent bare heartbeats from burying real state transitions. Messages from other agents that arrive between two of an agent's heartbeats SHALL NOT break that agent's run. A status from the same agent that differs in status, activity or message SHALL begin a new row, as SHALL any non-status message from that agent. The collapsed row SHALL be displayed at the position of its latest heartbeat, so the panel stays ordered newest-first by last-seen time. Collapsing is a render-time view operation; the ring buffer SHALL retain every message.

The key spans every field the row renders, so two heartbeats collapse only when the
line a reader sees is identical. Because the panel renders a status's `message`, a
narrower key would fold rows that display differently and lose their text.

#### Scenario: Repeated identical heartbeats collapse to one row

- **GIVEN** three consecutive `agent.status` messages from the same agent, all with status `working` and no activity
- **WHEN** the broker-log panel renders them
- **THEN** they SHALL appear as a single row
- **AND** that row SHALL show a repeat count of `3` and the latest of the three timestamps

#### Scenario: Interleaved agents still collapse per agent

- **GIVEN** heartbeats arriving A `working`, B `working`, A `working`, B `working`, A `working`
- **WHEN** the broker-log panel renders them
- **THEN** there SHALL be one row for A with a repeat count of `3` and one row for B with a repeat count of `2`

#### Scenario: A changed status breaks the run

- **GIVEN** two `working` heartbeats from an agent followed by a `verified` status from the same agent
- **WHEN** the broker-log panel renders them
- **THEN** the two `working` heartbeats SHALL collapse into one row
- **AND** the `verified` status SHALL render as a separate row

#### Scenario: Heartbeats differing only by message do not collapse

- **GIVEN** two consecutive `working` heartbeats from the same agent with no `activity`, whose `message` values differ
- **WHEN** the broker-log panel renders them
- **THEN** they SHALL render as two separate rows, each with a repeat count of `1`

### Requirement: Dashboard shows a stalled-wave indicator

The dashboard SHALL show a stalled-wave indicator in its status line, including how long the wave has been idle, whenever the broker's wave staleness — the `wave` object `GET /status` reports — has `stalled = true`, and SHALL clear it on the first refresh that reports `stalled = false`. While the broker is unreachable the indicator SHALL stay, marked as stale, per "Dashboard degrades when the broker is unreachable".

#### Scenario: Stalled wave is shown

- **GIVEN** a running dashboard whose broker reports `stalled = true` with `idle_seconds = 3600`
- **WHEN** the dashboard renders a frame
- **THEN** the status line SHALL contain a stalled indicator naming 1h of idleness

#### Scenario: Indicator clears on progress

- **GIVEN** a dashboard showing the stalled indicator
- **WHEN** the next refresh reports `stalled = false`
- **THEN** the indicator SHALL no longer be rendered

#### Scenario: An unreachable broker does not clear the indicator

- **GIVEN** a dashboard showing the stalled indicator
- **WHEN** its next poll fails to reach the broker
- **THEN** the stalled indicator SHALL still be rendered, marked as stale

### Requirement: Dashboard degrades when the broker is unreachable

Whenever its last poll failed to reach the broker, the dashboard SHALL show a "broker unreachable" status-line indicator, keep its broker-log history, keep refreshing usage and keep polling on its idle cadence, and SHALL NOT exit or busy-loop. Beside it, the last "wave stalled" warning, if any, SHALL stay shown, marked stale with the time since it was last confirmed. The first successful poll SHALL clear the indicator and the stale mark and show or remove the warning per the fresh wave status.

#### Scenario: Paused broker shows the indicator

- **GIVEN** a running dashboard and `git paw pause` stopping the broker
- **WHEN** the dashboard's next poll fails
- **THEN** the status line SHALL show the broker-unreachable indicator
- **AND** the broker log SHALL still show its earlier rows and the usage panel SHALL still render

#### Scenario: Recovered broker clears the indicator

- **GIVEN** a dashboard showing the broker-unreachable indicator
- **WHEN** `git paw start` restarts the broker and the next poll succeeds
- **THEN** the indicator SHALL disappear and new broker-log rows SHALL render

#### Scenario: A stalled warning stays, marked stale, while the broker is unreachable

- **GIVEN** a dashboard showing the "wave stalled" warning, last confirmed by a poll 2 minutes ago
- **WHEN** every poll since then has failed to reach the broker
- **THEN** the status line SHALL show the broker-unreachable indicator and the "wave stalled" warning together
- **AND** the warning SHALL be marked as stale, naming 2m since it was last confirmed

#### Scenario: The first successful poll refreshes a stale stalled warning

- **GIVEN** a dashboard showing the broker-unreachable indicator and a stale "wave stalled" warning
- **WHEN** the next poll succeeds and reports `stalled = true`
- **THEN** the stale mark and the broker-unreachable indicator SHALL disappear and the warning SHALL show the fresh idle time

#### Scenario: The first successful poll removes a stale stalled warning that no longer holds

- **GIVEN** a dashboard showing the broker-unreachable indicator and a stale "wave stalled" warning
- **WHEN** the next poll succeeds and reports `stalled = false`
- **THEN** the broker-unreachable indicator and the "wave stalled" warning SHALL both disappear

### Requirement: Dashboard state stays visible without colour

The dashboard SHALL mark the selected broker-log row and the active filter chips with text attributes (reverse video, with bold for active chips) so both remain distinguishable when colours are disabled. When colours are disabled (`NO_COLOR` set to a non-empty value) the dashboard SHALL set no foreground or background colour on any style.

#### Scenario: Selection visible under NO_COLOR

- **GIVEN** colours are disabled and the broker log shows several rows
- **WHEN** the user moves the selection
- **THEN** the selected row SHALL render with the reverse attribute and no colour

#### Scenario: Active chip visible under NO_COLOR

- **GIVEN** colours are disabled and the `status` chip is active
- **WHEN** the chip row renders
- **THEN** the `status` chip SHALL carry reverse and bold attributes and the inactive chips SHALL not

### Requirement: Dashboard renders a notice below its minimum size

The dashboard SHALL compute its minimum usable size from its fixed layout constraints: the usage panel's minimum column widths and height, the title and status lines, and the broker-log panel's minimum when it is visible. When the terminal is smaller in either dimension, the dashboard SHALL render a single notice stating the current size and the required minimum instead of the clipped layout, and SHALL keep handling keys. It SHALL render the full layout again on the first frame after the terminal grows past the minimum.

#### Scenario: Tiny terminal shows the notice

- **GIVEN** a 30×8 terminal
- **WHEN** the dashboard renders
- **THEN** the frame SHALL contain the too-small notice with `30×8` and the required minimum, and no usage panel

#### Scenario: Growing the terminal restores the layout

- **GIVEN** the dashboard showing the too-small notice
- **WHEN** the terminal is resized above the minimum
- **THEN** the next frame SHALL render the usage panel and status line

#### Scenario: Quit still works when too small

- **GIVEN** the dashboard showing the too-small notice
- **WHEN** the user presses `q`
- **THEN** the dashboard SHALL quit

### Requirement: Filter chip row fits the panel width

The filter chip row SHALL fit the broker-log panel's width: it SHALL use full chip labels when they fit, otherwise an abbreviated `digit:short-label` form, otherwise the hotkey digits alone, and SHALL NOT be clipped mid-chip.

#### Scenario: Narrow panel abbreviates chips

- **GIVEN** a broker-log panel 60 columns wide
- **WHEN** the chip row renders
- **THEN** every chip SHALL be visible in an abbreviated form and no chip SHALL be cut off

### Requirement: Dashboard shows attributed usage against the budget caps

The dashboard SHALL render, below its title line, a usage panel built from the attributed usage `git paw status --json` reports: each worker's usage from its CLI's usage report, and the session's recorded headless orchestrator invocations. The panel SHALL hold worker rows, tier subtotal, orchestrator and total rows, a progress line per configured budget cap, and a note that the figures exclude the operator's own session. It SHALL NOT show agent status, phase, last-update or pane information.

#### Scenario: The roster is gone

- **GIVEN** a session whose agents publish `agent.status` messages
- **WHEN** the dashboard renders a frame
- **THEN** the frame SHALL contain no `Status` or `Last Update` column and no status symbol

#### Scenario: The operator's own session is excluded

- **GIVEN** a running dashboard with at least one worker
- **WHEN** the usage panel renders
- **THEN** it SHALL carry a note that the figures exclude the operator's own session

### Requirement: Usage panel worker rows

The usage panel SHALL show one row per worker with its agent id, its CLI's provider family, its tier (the CLI id the worker was launched with), its fresh input, cache-read, cache-write and output tokens, and its cost. Cache-read and cache-write tokens SHALL have their own columns and SHALL NOT be folded into fresh input. Cost SHALL be shown only when the CLI reports one; otherwise the cell SHALL show `—`.

#### Scenario: Cache reads are shown apart from fresh tokens

- **GIVEN** worker `feat-a` with 2,000 fresh input, 990,000 cache-read, 6,000 cache-write and 2,000 output tokens
- **WHEN** the usage panel renders
- **THEN** the `feat-a` row SHALL show `2.0k` fresh input, `990k` cache read, `6.0k` cache write and `2.0k` output in separate columns
- **AND** the total row SHALL show a cache-read share of 99%

#### Scenario: Cost appears only when the CLI reports it

- **GIVEN** worker `feat-a` whose report carries a cost of 1.20 and worker `feat-b` whose report carries tokens but no cost
- **WHEN** the usage panel renders
- **THEN** `feat-a` SHALL show cost `1.20`, `feat-b` SHALL show `—`, and the total cost SHALL be `1.20+`, marked partial because `feat-b` reports no cost

### Requirement: Unknown worker usage is not counted as zero

A worker whose usage is unknown SHALL show `unknown` and the reason in its usage-panel row instead of figures, and SHALL NOT be counted as zero in any subtotal or total.

#### Scenario: Unknown usage is not counted as zero

- **GIVEN** worker `feat-a` with known usage of 100 in / 20 out and worker `feat-g` running a `generic`-family CLI
- **WHEN** the usage panel renders
- **THEN** the `feat-g` row SHALL show `unknown` with a reason naming its CLI and no token figures
- **AND** the total SHALL be 100 in / 20 out, labelled as known usage, and SHALL name one worker with unknown usage

### Requirement: Usage panel subtotals and totals cover known usage only

The usage panel SHALL show one subtotal row per tier, summing that tier's known figures, and one row for the orchestrator's headless invocations, giving their count and their summed known figures. It SHALL show a total row over all known figures, labelled as covering known usage only, with the number of workers and invocations whose usage is unknown, and the cache-read share of the known token total as a percentage.

#### Scenario: Workers, tiers and totals

- **GIVEN** workers `feat-a` (tier `sonnet`, 100 in / 20 out), `feat-b` (tier `sonnet`, 50 in / 10 out) and `feat-c` (tier `opus`, 200 in / 40 out), none with cache tokens, and no recorded orchestrator invocation
- **WHEN** the usage panel renders
- **THEN** it SHALL show three worker rows, a `sonnet` subtotal of 150 in / 30 out, an `opus` subtotal of 200 in / 40 out, and a total of 350 in / 70 out

#### Scenario: Orchestrator invocations have their own row

- **GIVEN** a session that records two headless orchestrator invocations with known usage of 30 in / 5 out and 10 in / 5 out
- **WHEN** the usage panel renders
- **THEN** the orchestrator row SHALL show 2 invocations and 40 in / 10 out
- **AND** the total SHALL include those figures

#### Scenario: Unknown invocations are counted in the total row

- **GIVEN** worker `feat-a` with known usage and one recorded orchestrator invocation whose usage is unknown
- **WHEN** the usage panel renders
- **THEN** the total row SHALL be labelled as covering known usage only and SHALL name one invocation with unknown usage

### Requirement: Usage panel shows progress against the budget caps

For each configured budget cap, the usage panel SHALL show the known total beside the cap, the percentage used and a text progress bar, marked as exceeded at or above 100% with a text marker plus a text attribute. `budget_max_tokens` SHALL count all four token kinds, as the cap does. A cost cap SHALL be evaluated only when every source with known usage reports cost, as the drive loop does; otherwise it SHALL be shown as not evaluable, with the number of sources without cost.

#### Scenario: Progress against the token cap

- **GIVEN** `budget_max_tokens = 1000` and known usage of 100 input, 50 output, 400 cache-read and 50 cache-write tokens
- **WHEN** the usage panel renders
- **THEN** it SHALL show 600 of 1000 tokens at 60% without the exceeded mark, counting the cache tokens as the cap does
- **AND** when the known total reaches 1100 it SHALL show 110% with the exceeded mark

#### Scenario: The exceeded mark is visible without colour

- **GIVEN** colours are disabled and the known total is at 100% of `budget_max_tokens`
- **WHEN** the usage panel renders
- **THEN** the cap line SHALL carry the exceeded text marker and a text attribute

#### Scenario: A cost cap without a cost source is not evaluable

- **GIVEN** `budget_max_cost = 25.0` and no worker or invocation reporting cost
- **WHEN** the usage panel renders
- **THEN** the cost cap SHALL be shown as not evaluable rather than as 0%

#### Scenario: A cost cap with a source that reports no cost is not evaluable

- **GIVEN** `budget_max_cost = 10.0`, worker `feat-a` reporting a cost of 12.00 and worker `feat-b` reporting tokens but no cost
- **WHEN** the usage panel renders
- **THEN** the cost cap SHALL be shown as not evaluable with one source without cost
- **AND** it SHALL NOT carry the exceeded mark

#### Scenario: No cap, no progress line

- **GIVEN** neither budget cap configured
- **WHEN** the usage panel renders
- **THEN** it SHALL show no cap progress line

### Requirement: Usage panel figures are compact and dated

The usage panel SHALL show token counts in a compact form (for example `12.3k`, `1.2M`). It SHALL show how old the figures are, and SHALL show that usage is loading until the first read completes.

#### Scenario: Large counts are compact

- **GIVEN** worker `feat-a` with 1,234,567 fresh input tokens and 12,345 output tokens
- **WHEN** the usage panel renders
- **THEN** the `feat-a` row SHALL show `1.2M` fresh input and `12.3k` output

#### Scenario: Figures show their age

- **GIVEN** a usage snapshot read 4 seconds before the frame
- **WHEN** the usage panel renders
- **THEN** it SHALL show that the figures are 4 seconds old

#### Scenario: Usage loads after the first read

- **GIVEN** a dashboard whose first usage read has not completed
- **WHEN** it renders a frame
- **THEN** the usage panel SHALL state that usage is loading

### Requirement: Dashboard view state is a pure function of its model

The dashboard SHALL compute everything it draws with a pure view-model function of its model, and the draw step SHALL only lay out the view state the function returns. The function SHALL perform no I/O, SHALL read no clock, SHALL take no lock, and SHALL return equal view states for equal models. The current time SHALL reach it as a value in the model.

#### Scenario: The view state covers everything drawn

- **GIVEN** any dashboard model
- **WHEN** the view state is computed
- **THEN** it SHALL hold the usage rows, tier subtotals, orchestrator row, totals and cap progress; the visible broker-log rows after filtering and heartbeat collapse; the status line; and the focus and selection markers

#### Scenario: The model holds every input to the view

- **GIVEN** the dashboard's model
- **WHEN** its contents are listed
- **THEN** it SHALL consist of the latest usage snapshot and the time it was read, the configured caps, the retained broker-log entries, the active filter, focus and selection, the broker-reachability and stalled-wave indicators (with the time the stalled-wave status was last confirmed), and the current time

#### Scenario: Equal models yield equal view states

- **GIVEN** two models built from the same usage snapshot, caps, log entries, filter, focus and time
- **WHEN** the view state is computed for each
- **THEN** the two view states SHALL be equal

#### Scenario: The view state is computed without a terminal

- **GIVEN** a model holding a usage snapshot with two workers and three broker-log entries, built in a test with no terminal attached
- **WHEN** the view state is computed
- **THEN** it SHALL contain the two worker rows, their totals and the three log rows

#### Scenario: A stale stalled-wave warning is computed from the model

- **GIVEN** a model whose broker is unreachable, whose stalled-wave status was last confirmed as stalled at time T, and whose current time is T + 90 seconds
- **WHEN** the view state is computed
- **THEN** its status line SHALL hold the broker-unreachable indicator and the "wave stalled" warning marked as stale, 1m30s since it was last confirmed

### Requirement: Tab moves focus between the usage panel and the broker log

The dashboard SHALL keep keyboard focus on either the usage panel or the broker log, starting on the broker log. `Tab` SHALL move focus to the other panel when both are visible. When the broker log is hidden, focus SHALL be on the usage panel. With the broker log focused, every broker-log key SHALL behave as it did before this requirement; with the usage panel focused, the keys SHALL move the worker selection (per "Usage panel keys move the worker selection").

#### Scenario: Default focus keeps the broker-log keys

- **GIVEN** a freshly opened dashboard
- **WHEN** the user presses `Down`
- **THEN** the broker-log selection SHALL move and the usage selection SHALL NOT change

#### Scenario: Tab moves focus to the usage panel

- **GIVEN** a dashboard with the broker log focused
- **WHEN** the user presses `Tab` and then `Down`
- **THEN** the usage selection SHALL move down and the broker-log selection SHALL NOT change

#### Scenario: Hiding the log focuses the usage panel

- **GIVEN** a dashboard with the broker log focused
- **WHEN** the user presses `l`
- **THEN** the broker log SHALL be hidden and `Down` SHALL move the usage selection

### Requirement: Usage panel keys move the worker selection

With the usage panel focused, `Up`/`k` and `Down`/`j` SHALL move the selected worker row by one, `PageUp`/`PageDown` SHALL move it by one screen, and `Home`/`End` SHALL move it to the first and last worker. The worker rows SHALL scroll to keep the selection visible while the orchestrator and total rows stay visible below them. The selected row SHALL be marked with a text attribute, so it is visible without colour.

#### Scenario: Workers beyond the screen are reachable

- **GIVEN** 40 workers and a usage panel that shows 10 worker rows, with the usage panel focused
- **WHEN** the user presses `End`
- **THEN** the last worker SHALL be visible and selected
- **AND** the orchestrator and total rows SHALL still be visible

#### Scenario: Page and Home keys move the selection

- **GIVEN** 40 workers and a usage panel that shows 10 worker rows, with the usage panel focused and the first worker selected
- **WHEN** the user presses `PageDown`
- **THEN** the 11th worker SHALL be visible and selected
- **AND** pressing `Home` SHALL select the first worker again

#### Scenario: Selection is visible without colour

- **GIVEN** colours are disabled and the usage panel focused
- **WHEN** the user presses `Down`
- **THEN** the selected worker row SHALL be marked with a text attribute

### Requirement: Dashboard has no prompt-inbox panel

The dashboard SHALL NOT render a prompt-inbox panel for `agent.question` messages. Its layout SHALL NOT include a "Questions (N pending)" block listing pending `agent.question` messages, an input field for replying to questions, or a focused-question cursor or any keybinding (Enter, Backspace, printable characters) for selecting a question or composing a reply. The dashboard's role is observation only: the usage panel and the broker log.

#### Scenario: Dashboard layout has no Questions panel

- **GIVEN** a running dashboard with at least one `agent.question` in the broker's root inbox
- **WHEN** the dashboard renders a frame
- **THEN** the rendered output does NOT contain the substring `"Questions ("`
- **AND** the rendered output does NOT contain a "Reply to" input prompt

#### Scenario: Printable character keys do not enter an input buffer

- **GIVEN** a running dashboard
- **WHEN** the user presses any printable character (e.g. `a`, `1`, space) other than `q`
- **THEN** the dashboard continues running without buffering the character
- **AND** no input field is updated or rendered

#### Scenario: Tab moves focus, never into a reply field

- **GIVEN** a running dashboard with at least one `agent.question` in the broker's root inbox
- **WHEN** the user presses `Tab`
- **THEN** focus SHALL move only between the usage panel and the broker log (per "Tab moves focus between the usage panel and the broker log")
- **AND** no question SHALL be selected and no input field SHALL be rendered

#### Scenario: Vertical layout collapses to the non-inbox shape

- **GIVEN** a running dashboard with the broker log hidden
- **WHEN** the dashboard renders a frame
- **THEN** the vertical layout contains, in order: a title chunk, the usage panel chunk, and the status line chunk
- **AND** no prompts-section or input-field chunk is allocated

### Requirement: Agent questions are answered outside the dashboard

`agent.question` messages SHALL continue to flow through the broker per the `message-delivery` capability, routed to the root identity's inbox. The orchestrator — the operator's own agent session outside the tmux session, or a person — SHALL read and answer them through the bundled helpers or the MCP tools.

#### Scenario: A question reaches the root inbox, not the dashboard

- **GIVEN** a running dashboard and a worker that publishes an `agent.question`
- **WHEN** the broker routes the message
- **THEN** the question SHALL be in the root identity's inbox, readable and answerable through the bundled helpers or the MCP tools
- **AND** the dashboard SHALL offer no way to read or answer it
