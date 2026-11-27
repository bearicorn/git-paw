# Dashboard

The dashboard is an optional view of a session's **usage and events**: token
and cost usage per worker, per tier and for the drive loop's headless
orchestrator invocations, measured against the budget caps, next to the live
broker log. It is observation only. It shows no agent roster and has no prompt
inbox; **for agent state, run `git paw status`** (see
[Agent state lives in `git paw status`](#agent-state-lives-in-git-paw-status)).

## Turning it on

The dashboard is **off by default**. Turn it on for every launch in
`.git-paw/config.toml` (or the global config):

```toml
[dashboard]
enabled = true
```

or for one launch with the flag:

```bash
git paw start --coordinated --dashboard
```

`git paw start --dashboard` opens it whatever `[dashboard] enabled` says.

**It needs the broker.** The dashboard is a client of the session's broker, so
a session gets one only when it runs the broker (coordinated mode, or
`[broker] enabled = true`). `--dashboard` on a launch without the broker fails
before any worktree is created, with an error naming `[broker] enabled` and
coordinated mode. `[dashboard] enabled = true` in config without the broker
adds no pane and does not fail the launch.

**Version-1 configs keep their dashboard.** Before the dashboard was opt-in,
every broker session had one. A config with no `version` key (version 1) that
sets `[broker] enabled = true` or has any `[dashboard]` table is read as if it
also set `[dashboard] enabled = true`, unless it sets `enabled` itself. When
`git paw init` stamps `version = 2` on such a file, or `git paw add-cli` /
`remove-cli` rewrite it, git-paw writes `[dashboard] enabled = true` into it so
it keeps its meaning. A version-2 file is read as written. See the
[configuration reference](../configuration/README.md#dashboard).

## Where it sits

When a session has a dashboard, the dashboard is **pane 0 in every mode**: the
full-width top row of the window, in coordinated, bare and spec-driven sessions
alike. The coding agents fill the agent grid below it.

Without a dashboard there is no top row: the agents start at pane 0 and the
agent grid uses the whole window. That is also the layout of a broker session
without a dashboard, because the broker host runs in its own detached `broker`
window, outside the pane grid, either way.

A session keeps the dashboard it was started with. Restarting it from
`git paw pause` and recovering it after a crash or `git paw stop` rebuild the
dashboard pane the session recorded, never the one the current flag or config
would select. To add or drop the dashboard, start a new session.

## The usage panel

Below the title line, the usage panel shows the attributed usage that
`git paw status --json` reports, refreshed about every 10 seconds:

```text
 git-paw dashboard
 Agent     Provider  Tier     Fresh in  Cache read  Cache write  Output  Cost
 feat-a    claude    sonnet       2.0k        990k         6.0k    2.0k     —
 feat-b    claude    sonnet       1.2k        410k         3.1k    1.5k     —
 feat-c    claude    opus         3.0k        1.1M         8.0k    4.0k     —
 sonnet subtotal                  3.2k        1.4M         9.1k    3.5k     —
 opus subtotal                    3.0k        1.1M         8.0k    4.0k     —
 orchestrator (2 invocations)     1.1k         88k         1.0k     900     —
 total, known usage only          7.3k        2.6M        18.1k    8.4k     —
   no unknown usage · cache reads 99%
 budget_max_tokens  2.6M / 5.0M  52%  [##########----------]
 Figures exclude your own session · updated 4s ago
```

(The layout is simplified; column widths follow the pane.)

- **One row per worker** with its agent id, its CLI's provider family, its
  tier (the CLI id the worker was launched with), and its fresh input,
  cache-read, cache-write and output tokens in separate columns. Cache tokens
  are never folded into fresh input: a long-running agent's usage is mostly
  cache reads, which a single "tokens in" figure would hide. Counts are compact
  (`12.3k`, `1.2M`).
- **Cost only when the CLI reports it.** A worker whose CLI reports no cost
  shows `—` in the cost column. A subtotal or total that adds costs from
  only some of its sources ends in `+` (for example `1.20+`) to mark it
  partial. git-paw keeps no price table.
- **Unknown is not zero.** A worker whose usage cannot be read (its CLI
  declares no usage source, it has no assigned session id, or its report
  cannot be read) shows `unknown` and the reason instead of figures, and is not
  counted in any subtotal or total.
- **A subtotal per tier**, summing that tier's known figures.
- **An orchestrator row** for the drive loop's headless orchestrator
  invocations: how many the session recorded and their summed known figures.
  An invocation whose CLI assigns no session id counts as unknown.
- **A total row** over all known figures, labelled as covering known usage
  only, with the number of workers and invocations whose usage is unknown and
  the share of the known tokens that were cache reads.
- **One progress line per configured budget cap**: the known total beside the
  cap, the percentage used and a text bar. `budget_max_tokens` counts all four
  token kinds (fresh input, output, cache read, cache write), as the cap does;
  `budget_max_cost` counts cost. At or above 100% the line carries an
  exceeded marker in text and a text attribute, so it shows without colour. A
  cost cap is checked only when every source with known usage reports cost,
  as the drive loop does; otherwise it is shown as **not evaluable**, with the
  number of sources without cost, never as 0% or as exceeded on a partial
  sum. With no cap configured there is no progress line.
- **A note that the figures exclude your own session.** Your interactive
  orchestrator session was not launched by git-paw, so it is never counted.
- **The age of the figures**, and "loading" until the first read completes.

**The dashboard only displays the caps.** They are enforced by the unattended
drive loop (`git paw start --unattended`), which stops starting work when a cap
is reached; see
[Usage and the budget guardrail](supervisor.md#usage-and-the-budget-guardrail).
An attended session with a cap configured shows the progress line, and nothing
stops when it passes 100%.

## Agent state lives in `git paw status`

The dashboard no longer lists agents, their status or their panes. Run
`git paw status`: when the broker answers, each worktree line ends with the
agent's phase (or its status when it reports no phase), how long ago it last
reported, and its pane:

```text
  feat/a → claude (/path/to/repo-feat-a) — running tests, 40s ago, pane 1
```

`git paw status --json` carries the same in each worktree's `agent` object,
and the orchestrator's usage in `orchestrator_usage`. See
[`git paw status`](../cli-reference.md#git-paw-status).

## Controls

Keyboard focus is on either the usage panel or the broker log. It starts on
the broker log.

| Key | Action |
|-----|--------|
| `Tab` | Move focus between the usage panel and the broker log |
| `↑`/`k`, `↓`/`j` | Move the selection up or down one row in the focused panel |
| `PageUp`, `PageDown` | Move the usage-panel selection by one screen |
| `Home`, `End` | Move the usage-panel selection to the first or last worker |
| `l` | Hide or show the [broker log](#broker-log-panel); hiding it moves focus to the usage panel |
| `a` | Reset the broker-log filter to `All` |
| `1`–`9`, `0` | Toggle the broker-log [filter chips](#filter-chips) |
| `Enter` | Open the [details overlay](#details-overlay) for the selected broker-log row |
| `Esc` | Close the details overlay |
| `q` | Quit the dashboard |

With the broker log focused, the arrow keys and `j`/`k` move its selection.
With the usage panel focused, they move the selected worker row; the worker
rows scroll to keep it visible while the orchestrator and total rows stay
below them. Any other key is ignored.

Quitting the dashboard has no effect on the broker or the agents.

## Status line

The last line of the dashboard carries the indicators below, and
`broker log hidden — press l to show` while the broker log is hidden.

### Broker unreachable

**⚠ broker unreachable** shows whenever the last poll failed to reach the
broker: `git paw pause` stopped it, the host is restarting, or a fresh launch
has not brought it up yet. The broker log keeps its history, the usage panel
keeps refreshing, and the dashboard keeps polling. The first successful poll
clears the indicator. An unreachable broker never makes the dashboard exit.

### Stalled-wave indicator

Whenever the broker reports the wave as stalled (see
[wave staleness](coordination.md#wave-staleness)), the status line names how
long the wave has been idle:

```text
wave stalled 1h
```

It clears on the first poll that reports the wave moving again: a wave phase
advancing or a branch tip moving. While the broker is unreachable, the last
stalled warning stays, marked as stale with the time since a poll last
confirmed it. Tune the threshold with `[broker] wave_stall_minutes` (see the
[configuration reference](../configuration/README.md#broker)).

## Small terminals

The dashboard needs a minimum size, computed from the usage panel's columns
and minimum height, the title and status lines, and the broker log's minimum
height while it is shown. In a smaller pane it shows one line instead of a
clipped layout:

```text
terminal too small: 30×8 (need ≥ …)
```

The keys keep working meanwhile (`q` still quits, `l` hides the broker log,
which lowers the minimum height), and the full layout returns on the first
redraw after the pane grows.

## Without colour (`NO_COLOR`)

Set `NO_COLOR` to any non-empty value before launching git-paw and the
dashboard sets no colour at all. Every state stays visible through text
attributes: the selected rows and the active filter chips render in reverse
video (chips also bold), inactive chips dim, and an exceeded cap carries its
text marker. git-paw copies `NO_COLOR` into the session environment at launch,
so the dashboard pane sees it even though tmux starts it. With colour on, the
dashboard uses only the 16 named ANSI colours, so a terminal with a limited
palette maps them through its own palette.

## Broker log panel

The **Broker log** panel shows the broker messages seen during the current
dashboard session, newest at the top, so you can watch the session's activity
without tailing the broker over `curl`. It reads the broker's log through its
event cursor (`GET /log?since=<seq>`), asking only for entries it has not seen.

The log is **in-memory only** (closing the dashboard drops it) and bounded by
`[dashboard.broker_log] max_messages` (default 500); older messages fall off as
new ones arrive. The panel is read-only: replying to a question or directing
an agent happens in the orchestrator's own session.

When visible, the panel takes a fixed **20 rows** by default. Tune it with
`[dashboard.broker_log] height_lines`. The usage panel keeps a positive minimum
height and takes the terminal's spare rows; on a terminal too short for both,
the broker log yields space first.

### Showing and hiding the panel

The panel is visible by default. Toggle it with `l`, or set the launch default
and height in `.git-paw/config.toml`:

```toml
[dashboard.broker_log]
max_messages = 500
default_visible = true
height_lines = 20
```

With the panel hidden the layout is title, usage panel, status line, and the
status line carries the `press l to show` hint. See the
[configuration reference](../configuration/README.md#broker-log-panel) for the
table's fields.

### Filter chips

A header row of chips sits above the message list, one per broker message type
plus an `All` reset. `All` is active by default (every message shows). Pressing
a digit hotkey (`1`–`9`, then `0` for the tenth chip) narrows the view to that
type; pressing more digits adds types; pressing an active chip again removes it
(emptying the selection returns to `All`). Press `a` to reset to `All` at any
time. Filtering is a view operation: the buffer keeps every message.

| Hotkey | Chip | Matches |
|--------|------|---------|
| `1` | status | `agent.status` |
| `2` | artifact | `agent.artifact` |
| `3` | blocked | `agent.blocked` |
| `4` | verified | `agent.verified` |
| `5` | feedback | `agent.feedback` |
| `6` | question | `agent.question` |
| `7` | intent | `agent.intent` |
| `8` | verify-now | `orchestrator.verify-now` |
| `9` | advanced-main | `agent.advanced-main` |
| `0` | learning | `agent.learning` |

`agent.answer` messages have no chip of their own; they show in the default
`All` view.

When the panel is too narrow for the full labels, the chips shorten to
`digit:short` (`1:st 2:ar 3:bl 4:ve 5:fb 6:qu 7:in 8:vn 9:am 0:le`), and on an
even narrower panel to the hotkey digits alone; a chip is never cut in half.

### Row format

Each row is a single line: `HH:MM:SS · type · agent · summary`, where the
summary is a one-liner derived from the message body (the status message, the
first modified file of an artifact, the blocking need, the intent summary, and
so on). Summaries that overflow the panel width end in `…`; the full body is in
the details overlay.

```text
14:35:09 · status   · feat-auth · working: rebasing onto main
14:34:58 · intent   · feat-auth · wire AuthClient
14:34:12 · blocked  · feat-api  · needs auth token format from feat-auth
14:33:40 · artifact · fix-typo  · done: src/typos.rs
```

#### Status activity phrases

An `agent.status` payload may carry an optional `activity` phrase naming what
the agent is doing. When present it is appended to the summary in parentheses:

```text
14:35:09 · status   · feat-auth · working (running the test suite)
```

### Heartbeat collapsing

Agents heartbeat often, and a wall of identical `working` lines buries the real
state changes. The panel therefore collapses each agent's run of identical
status heartbeats (same agent, status, activity and message) into one row
carrying the latest timestamp and a `×N` repeat count:

```text
14:35:09 · status   · feat-auth · working ×12
14:35:02 · status   · feat-api  · working ×7
14:33:40 · artifact · fix-typo  · done: src/typos.rs
```

The collapse is **per agent**: heartbeats from other agents arriving in between
do not break an agent's run. A heartbeat from the same agent that differs in
status, activity or message starts a new row, as does any other message from
that agent, so a change such as `working` → `verified` always gets its own row.
A collapsed row sits at the position of its latest heartbeat, so the panel stays
ordered by last-seen time.

Like filtering, the collapse is a view operation: the buffer keeps every
message, and opening the details overlay on a collapsed row shows the newest
message of that run.

### Details overlay

Select a row and press `Enter` to open an overlay with that message's full,
pretty-printed JSON in a scrollable view. Press `Esc` to close it. While the
overlay is open, `q` still quits the dashboard.

### Across broker restarts

The panel never clears its buffer when the broker is unreachable, paused or
restarted. Earlier messages stay visible across the outage, and new ones appear
at the top once the broker answers again. A restarted broker host numbers its
log from 1 again; the dashboard notices from the host's uptime going down,
re-reads the new log from the start, and appends each new entry once. A gap in
the timestamps is the only visible sign that messages stopped for a while.

`[dashboard] show_message_log` is still accepted and has no effect.

## Relationship to the broker

The dashboard is a thin client of the broker. The broker runs in its own
process, `git paw __broker`, in a detached tmux window named `broker`, outside
the pane grid. The dashboard (`git paw __dashboard`, pane 0) holds no broker
state: it reads the broker URL from the saved session and polls `GET /status`
and `GET /log?since=<seq>` on its idle cadence, and reads usage with the same
query as `git paw status --json`. It writes no session, configuration or broker
state, sends no keystrokes to any pane, and no git-paw keystroke sender types
into it.

## Lifecycle and exit conditions

The dashboard process is bound to its session: when the session ends, the
dashboard exits on its own rather than lingering and rendering to a dead
terminal. Its draw loop checks one exit gate on every iteration, including any
degraded path, and exits when any of these holds:

- **Clean shutdown.** tmux delivers `SIGHUP` when it kills the session or pane.
- **Orphaned to init.** On Unix, a parent process of init (`getppid() == 1`)
  means the session was torn down without `SIGHUP` (an abrupt
  `tmux kill-server`, a crash, or the machine sleeping). On other platforms
  this check is inert and only `SIGHUP` applies.
- **Controlling terminal gone.** If the pane's terminal hangs up, reading input
  errors, or a write to the terminal fails, the dashboard exits. This catches a
  killed pane whose dashboard was reparented to a lingering shell.

An unreachable broker is deliberately not on this list (see
[Broker unreachable](#broker-unreachable)). The broker host has its own lifecycle: it flushes
the broker log and exits on `SIGHUP` (when `pause` closes its window or `stop`
kills the session), when orphaned to init, or when its terminal hangs up, and
it exits non-zero with a message naming the port if it cannot bind.

## Agent questions

The dashboard has no questions panel and no reply field. `agent.question`
messages still flow through the broker to the orchestrator's inbox. The
orchestrator (your own agent session, outside tmux) reads them through
`sweep.sh`, the broker helper or the MCP server, and replies with
`sweep.sh answer` plus [`sweep.sh tell`](supervisor.md#sending-a-message-to-a-worker--sweepsh-tell)
into the asking agent's input. See [Orchestrator mode](../quick-start-orchestrator.md)
and the exported orchestrator skill (`.git-paw/skills/orchestrator/SKILL.md`).
