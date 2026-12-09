## Purpose

Persist session state to disk for recovery after crashes, reboots, or manual stops. Stores one JSON file per session under the XDG data directory, with atomic writes and tmux liveness checks. It also has `git paw start` write (and `purge` remove) a per-repo session JSON at `.git-paw/sessions/paw-<project>.json` — carrying the session name and each agent's branch_id, worktree path, CLI, and pane index — as the discovery surface the bundled `sweep.sh` helper reads, with a live-tmux fallback when the file is absent; distinguishes stale session receipts from live ones via a single cheap `tmux has-session` probe (`status` reports `🔴 stale`, `start` recovers stale sessions on their existing worktrees, and `purge --stale` prunes only stale entries); and guarantees session recovery rebuilds exactly the panes a session defines (`N + 2` in supervisor mode) on a headless canvas sized to tile them without overflow, preserving the persisted session JSON when a `git paw start` errors mid-launch. It also renders a Markdown session summary from `BrokerState` and `PawSession` — metadata, per-agent details (status, modified files, exports, blocked time), merge order, and totals — which the supervisor writes to a timestamped, filesystem-safe file under `.git-paw/sessions/` so multiple runs coexist without overwriting.

## Requirements

### Requirement: Save session state atomically

The system SHALL serialize session data to JSON and write it atomically using a temp file and rename to prevent corruption.

The session data SHALL include optional broker fields: `broker_port` (`Option<u16>`), `broker_bind` (`Option<String>`), and `broker_log_path` (`Option<PathBuf>`). These fields SHALL be omitted from the JSON when `None` and SHALL default to `None` when absent during deserialization.

`broker_log_path` names one log per session — `<session_state_dir>/<session_name>.broker.log` — so two repositories on one machine never write to, or purge, the same file. A session saved by an earlier git-paw records the shared `<session_state_dir>/broker.log` instead; that value SHALL continue to load and remain authoritative for both the broker and `purge` until a resume or recovery re-stamps it.

#### Scenario: Saved session round-trips with all fields intact
- **GIVEN** an active session with 3 worktrees
- **WHEN** `save_session()` is called and the session is loaded back
- **THEN** all fields (session_name, repo_path, project_name, created_at, status, worktrees) SHALL match the original

#### Scenario: Saved session with broker fields round-trips
- **GIVEN** an active session with `broker_port = Some(9119)`, `broker_bind = Some("127.0.0.1")`, `broker_log_path = Some("/path/to/paw-my-project.broker.log")`
- **WHEN** `save_session()` is called and the session is loaded back
- **THEN** all broker fields SHALL match the original

#### Scenario: Session without broker fields loads successfully
- **GIVEN** a session JSON file saved by v0.2.0 (no broker fields)
- **WHEN** the session is loaded
- **THEN** `broker_port`, `broker_bind`, and `broker_log_path` SHALL all be `None`
- **AND** all existing fields SHALL load correctly

#### Scenario: A session recording the old shared log name still loads
- **GIVEN** a session JSON saved by an earlier git-paw with `broker_log_path = Some("<session_state_dir>/broker.log")`
- **WHEN** the session is loaded
- **THEN** `broker_log_path` SHALL be that recorded path
- **AND** it SHALL be the path both the broker writes and `purge` deletes

#### Scenario: Saving again replaces previous state
- **GIVEN** a previously saved session
- **WHEN** `save_session()` is called with updated fields
- **THEN** the new state SHALL overwrite the old state

### Requirement: Load session by name

The system SHALL load a session from disk by name, returning `None` if the file does not exist.

#### Scenario: Loading a nonexistent session returns None
- **GIVEN** no session file exists with the given name
- **WHEN** `load_session()` is called
- **THEN** it SHALL return `Ok(None)`

Test: `session::tests::loading_nonexistent_session_returns_none`

### Requirement: Find session by repository path

The system SHALL scan all session files and return the session matching a given repository path.

The default lookup SHALL match a session's repository path EXACTLY: a path that is the root of — or lies inside — a linked worktree SHALL NOT resolve to the owning repository's session. This exactness is a safety boundary. Every command that MUTATES session state (`stop`, `purge`, `add`, `remove`, `pause`, and `start`'s recover/resume dispatch) resolves its repository to the root of the checkout it is run from, which inside an agent worktree is that WORKTREE's root; were the default lookup to resolve the owner, such a command run by an agent in its own worktree would act on the whole session — deleting sibling worktrees and branches, or killing the session.

The system SHALL additionally provide a SEPARATE, read-only owner-resolving lookup that returns the session of the repository that OWNS a given path, by resolving a linked worktree to that repository. It SHALL try the exact match first and resolve the owner only on a miss. It SHALL be used ONLY by the MCP server's repository context and its read-only session view, so a `git paw mcp` spawned by an agent's CLI from inside the agent's worktree with no `--repo` finds the session and its broker. No mutating command SHALL use it.

#### Scenario: Finds correct session among multiple
- **GIVEN** two sessions for different repositories
- **WHEN** `find_session_for_repo()` is called with one repo path
- **THEN** it SHALL return the matching session

Test: `session::tests::finds_correct_session_among_multiple_by_repo_path`

#### Scenario: No matching session
- **GIVEN** saved sessions for other repositories
- **WHEN** `find_session_for_repo()` is called with a different path
- **THEN** it SHALL return `None`

Test: `session::tests::find_returns_none_when_no_repo_matches`

#### Scenario: No sessions directory
- **GIVEN** no sessions directory exists
- **WHEN** `find_session_for_repo()` is called
- **THEN** it SHALL return `None`

Test: `session::tests::find_returns_none_when_no_sessions_exist`

#### Scenario: A worktree root resolves to its repository's session

- **GIVEN** an active session for a repository and one of that session's agent worktrees
- **WHEN** `find_session_for_repo_or_owner()` is called with the worktree's root
- **THEN** it SHALL return the repository's session

#### Scenario: The owner-resolving lookup prefers an exact match

- **GIVEN** a session recorded for an agent worktree's own root and another for the repository that owns it
- **WHEN** `find_session_for_repo_or_owner()` is called with the worktree's root
- **THEN** it SHALL return the worktree's own session, not the owner's

#### Scenario: The default lookup does not cross the worktree boundary

- **GIVEN** an active session for a repository and one of that session's agent worktrees
- **WHEN** `find_session_for_repo()` is called with the worktree's root
- **THEN** it SHALL return `None`

#### Scenario: A mutating command run inside an agent worktree does not act on the session

- **GIVEN** an active session and one of its agent worktrees
- **WHEN** `git paw stop` or `git paw purge --force` is run with that worktree as the working directory
- **THEN** the session SHALL remain alive, its branches and its sibling agents' worktrees SHALL remain, and the command SHALL report that there is no session for this repository

#### Scenario: The MCP server started in a worktree finds the broker

- **GIVEN** an active broker-enabled session and `git paw mcp` started with its working directory inside an agent worktree and no `--repo`
- **WHEN** the server resolves its repository context
- **THEN** its broker URL SHALL be the session's broker URL, not absent

### Requirement: Delete session by name

The system SHALL delete a session file, succeeding even if the file does not exist (idempotent).

#### Scenario: Deleted session is no longer loadable
- **GIVEN** a saved session
- **WHEN** `delete_session()` is called
- **THEN** `load_session()` SHALL return `None`

Test: `session::tests::deleted_session_is_no_longer_loadable`

#### Scenario: Deleting nonexistent session succeeds
- **GIVEN** no session file with the given name
- **WHEN** `delete_session()` is called
- **THEN** it SHALL return `Ok(())`

Test: `session::tests::deleting_nonexistent_session_succeeds`

### Requirement: Effective status combines file state with tmux liveness

`Session::effective_status(is_tmux_alive)` SHALL combine the persisted `status` field with the result of `is_tmux_alive` to produce the runtime-effective status:

| Recorded status | tmux alive? | Effective status |
|-----------------|-------------|------------------|
| `Active`        | yes         | `Active`         |
| `Active`        | no          | `Stopped`        |
| `Paused`        | yes         | `Paused`         |
| `Paused`        | no          | `Stopped`        |
| `Stopped`       | any         | `Stopped`        |

The rule for `Paused`: tmux must still be alive for the `Paused` state to be valid — pause's whole purpose is to keep tmux + CLI panes running while the client is detached. If tmux died despite a recorded `Paused` state (e.g. tmux server crash), `effective_status` SHALL downgrade to `Stopped`, and `cmd_start` SHALL run the cold-recovery path (fresh CLI spawn) rather than the restart-from-pause path.

#### Scenario: Active + alive remains Active

- **GIVEN** a session with `status = Active`
- **WHEN** `effective_status(|_| true)` is called
- **THEN** it SHALL return `Active`

#### Scenario: Active + dead downgrades to Stopped

- **GIVEN** a session with `status = Active`
- **WHEN** `effective_status(|_| false)` is called
- **THEN** it SHALL return `Stopped`

#### Scenario: Paused + alive remains Paused

- **GIVEN** a session with `status = Paused`
- **WHEN** `effective_status(|_| true)` is called
- **THEN** it SHALL return `Paused`

#### Scenario: Paused + dead downgrades to Stopped

- **GIVEN** a session with `status = Paused`
- **WHEN** `effective_status(|_| false)` is called
- **THEN** it SHALL return `Stopped`

#### Scenario: Stopped remains Stopped regardless of tmux liveness

- **GIVEN** a session with `status = Stopped`
- **WHEN** `effective_status` is called with either liveness result
- **THEN** it SHALL return `Stopped`

### Requirement: SessionStatus display format

The `SessionStatus` enum SHALL display as lowercase strings.

#### Scenario: SessionStatus display strings
- **GIVEN** `SessionStatus::Active` and `SessionStatus::Stopped`
- **WHEN** formatted with `Display`
- **THEN** they SHALL render as `"active"` and `"stopped"`

Test: `session::tests::session_status_displays_as_lowercase_string`

### Requirement: Recovery data survives tmux crashes

After a tmux crash, the persisted session SHALL contain all data needed to reconstruct the session, including whether it has a dashboard.

#### Scenario: Crashed session has all recovery data including broker fields
- **GIVEN** a saved session with worktrees and broker enabled
- **WHEN** tmux crashes and the session is loaded from disk
- **THEN** it SHALL have the session name, repo path, all worktree details, AND broker_port, broker_bind, broker_log_path, and `dashboard_pane` when it had a dashboard

#### Scenario: Session recovery recreates the broker host and dashboard pane when broker was enabled
- **GIVEN** a saved session with `broker_port = Some(9119)` and `broker_bind = Some("127.0.0.1")`, saved before the layout record existed (no `dashboard_pane`, no layout record), so it has a dashboard
- **WHEN** `recover_session()` is called
- **THEN** the rebuilt tmux session SHALL have:
  - A detached `broker` window running `git-paw __broker`
  - Dashboard pane in pane 0 running `git-paw __dashboard`
  - `GIT_PAW_BROKER_URL` environment variable set to `http://127.0.0.1:9119`
  - All original worktree panes in subsequent indices

#### Scenario: Session recovery recreates the broker host and the recorded dashboard pane
- **GIVEN** a saved session with `broker_port = Some(9119)`, `broker_bind = Some("127.0.0.1")` and `dashboard_pane = Some(0)`
- **WHEN** `recover_session()` is called
- **THEN** the rebuilt tmux session SHALL have:
  - A detached `broker` window running `git-paw __broker`
  - Dashboard pane in pane 0 running `git-paw __dashboard`
  - `GIT_PAW_BROKER_URL` environment variable set to `http://127.0.0.1:9119`
  - All original worktree panes in subsequent indices

#### Scenario: Session recovery of a broker session without a dashboard
- **GIVEN** a saved session with `broker_port = Some(9119)`, a recorded pane layout and no `dashboard_pane`
- **WHEN** `recover_session()` is called
- **THEN** the rebuilt tmux session SHALL have the `broker` window and `GIT_PAW_BROKER_URL`
- **AND** no pane SHALL run `git-paw __dashboard` and the worktree panes SHALL start at pane 0

#### Scenario: Session recovery uses original broker config, not current config
- **GIVEN** a saved session with `broker_port = Some(9119)` and `dashboard_pane = Some(0)`
- **AND** current repo config has `broker.enabled = false` and `[dashboard] enabled = false`
- **WHEN** `recover_session()` is called
- **THEN** the broker host and dashboard pane SHALL still be created with the original broker URL

#### Scenario: Session recovery without original broker creates no dashboard
- **GIVEN** a saved session with `broker_port = None`
- **WHEN** `recover_session()` is called
- **THEN** no broker host and no dashboard pane SHALL be created

### Requirement: Session persistence SHALL work through the public API

Session state SHALL be saved and loaded through the crate's public session API.

#### Scenario: Save and load round-trip
- **GIVEN** a session with 2 worktrees
- **WHEN** `save_session_in()` and `load_session_from()` are called
- **THEN** all fields SHALL match

Test: `session_integration::save_and_load_round_trip`

#### Scenario: Find session by repo path
- **GIVEN** a saved session
- **WHEN** `find_session_for_repo_in()` is called with the matching repo path
- **THEN** the correct session SHALL be returned

Test: `session_integration::find_session_by_repo_path`

#### Scenario: Find returns None for unknown repo
- **GIVEN** no matching session
- **WHEN** `find_session_for_repo_in()` is called
- **THEN** it SHALL return `None`

Test: `session_integration::find_session_returns_none_for_unknown_repo`

#### Scenario: Find correct session among multiple
- **GIVEN** two sessions for different repos
- **WHEN** `find_session_for_repo_in()` is called for one
- **THEN** the correct session SHALL be returned

Test: `session_integration::find_correct_session_among_multiple`

#### Scenario: Delete removes session
- **GIVEN** a saved session
- **WHEN** `delete_session_in()` is called
- **THEN** `load_session_from()` SHALL return `None`

Test: `session_integration::delete_removes_session`

#### Scenario: Delete nonexistent is idempotent
- **GIVEN** no session file
- **WHEN** `delete_session_in()` is called
- **THEN** it SHALL succeed

Test: `session_integration::delete_nonexistent_is_idempotent`

#### Scenario: Load nonexistent returns None
- **GIVEN** no session file
- **WHEN** `load_session_from()` is called
- **THEN** it SHALL return `None`

Test: `session_integration::load_nonexistent_returns_none`

#### Scenario: Saving again replaces previous state
- **GIVEN** a saved session
- **WHEN** the status is changed and saved again
- **THEN** the loaded session SHALL have the new status

Test: `session_integration::saving_again_replaces_previous_state`

#### Scenario: Effective status active when tmux alive
- **GIVEN** a session with `Active` status and tmux alive
- **WHEN** `effective_status()` is called
- **THEN** it SHALL return `Active`

Test: `session_integration::effective_status_active_when_tmux_alive`

#### Scenario: Effective status stopped when tmux dead
- **GIVEN** a session with `Active` status and tmux dead
- **WHEN** `effective_status()` is called
- **THEN** it SHALL return `Stopped`

Test: `session_integration::effective_status_stopped_when_tmux_dead`

#### Scenario: Effective status stopped stays stopped
- **GIVEN** a session with `Stopped` status
- **WHEN** `effective_status()` is called
- **THEN** it SHALL return `Stopped` regardless of tmux

Test: `session_integration::effective_status_stopped_stays_stopped`

#### Scenario: Saved session has all recovery fields
- **GIVEN** a saved and reloaded session
- **WHEN** recovery fields are checked
- **THEN** session_name, repo_path, project_name, and all worktree entries SHALL be non-empty

Test: `session_integration::saved_session_has_all_recovery_fields`

### Requirement: Paused session status variant

The `SessionStatus` enum SHALL include a third variant `Paused` (alongside `Active` and `Stopped`). The serde representation SHALL serialize as the lowercase string `"paused"` and SHALL deserialize from the same string. The `Display` implementation SHALL render `Paused` as `"paused"`.

The `Paused` state means: the tmux session is intended to remain alive, all coding-agent CLI panes are intended to remain running, the user's tmux client is detached, and the broker is stopped. Session state files saved by v0.4.0 binaries (which only know `Active` and `Stopped`) SHALL continue to load successfully under v0.5+ binaries — the new variant only appears in files saved by v0.5+.

#### Scenario: Paused status serializes lowercase

- **GIVEN** a `Session` with `status = SessionStatus::Paused`
- **WHEN** `save_session()` is called and the JSON file is inspected
- **THEN** the `"status"` field SHALL be `"paused"`

#### Scenario: Paused status round-trips

- **GIVEN** a `Session` with `status = SessionStatus::Paused` saved to disk
- **WHEN** the session is loaded back via `load_session()`
- **THEN** `status` SHALL be `SessionStatus::Paused`

#### Scenario: v0.4-saved sessions load under v0.5

- **GIVEN** a session JSON file saved by v0.4.0 (only `"active"` or `"stopped"` in the status field)
- **WHEN** the file is loaded by a v0.5+ binary
- **THEN** the load SHALL succeed
- **AND** the `status` field SHALL match the original (`Active` or `Stopped`)

#### Scenario: Paused Display renders lowercase

- **WHEN** `format!("{}", SessionStatus::Paused)` is evaluated
- **THEN** the result SHALL be `"paused"`

### Requirement: start writes a per-repo session JSON

`git paw start` SHALL write a per-repo session JSON to
`.git-paw/sessions/paw-<project>.json` describing the launched
session. This is the discovery surface the bundled
`sweep.sh` helper reads. The file SHALL be written on launch
and removed on `purge`. Every path through which `git paw start`
creates or rebuilds the session's panes SHALL (re)write it — the
bare launch, the spec-driven launch with or without supervisor
mode, the supervisor launch, recovery of a stopped session, and
restart of a paused session — and each agent entry's `pane_index`
SHALL identify the pane that agent occupies in the resulting
session.

#### Scenario: start writes the per-repo JSON

- **WHEN** `git paw start` (any flags) succeeds
- **THEN** `.git-paw/sessions/paw-<project>.json` SHALL exist
  describing the session (name + agent list)

#### Scenario: A spec-driven launch without supervisor mode writes the per-repo JSON

- **WHEN** `git paw start --specs <names>` succeeds without supervisor mode
- **THEN** `.git-paw/sessions/paw-<project>.json` SHALL exist with one
  `agents` entry per launched spec branch
- **AND** the bundled helper SHALL discover the session from it without relying on running inside the session

#### Scenario: Recovery rewrites the per-repo JSON

- **GIVEN** a stopped session whose per-repo JSON is missing
- **WHEN** `git paw start` recovers it
- **THEN** `.git-paw/sessions/paw-<project>.json` SHALL exist and list
  every recovered agent with the pane index it occupies in the rebuilt
  session

#### Scenario: Restart from pause rewrites the per-repo JSON

- **GIVEN** a paused session
- **WHEN** `git paw start` resumes it
- **THEN** `.git-paw/sessions/paw-<project>.json` SHALL list every agent
  with the pane index it occupies in the resumed session

#### Scenario: purge removes the per-repo JSON

- **GIVEN** an active session with the per-repo JSON present
- **WHEN** the user runs `git paw purge --force`
- **THEN** the per-repo JSON SHALL be removed

### Requirement: Per-repo JSON shape matches sweep.sh expectations

The per-repo `paw-<project>.json` SHALL include the session name plus an agent list, each entry carrying `branch_id`, `worktree_path`, `cli`, and `pane_index`. The shape SHALL match what the bundled `assets/scripts/sweep.sh` helper reads — invoked from the orchestrator's own session at the repository root, outside the tmux session — so the helper works against the file without modification. The agent list SHALL list coding agents only.

#### Scenario: sweep.sh discovers agents via the per-repo JSON

- **GIVEN** a freshly-started session and the bundled `sweep.sh` helper invoked from a shell at the repository root that is not attached to the tmux session
- **WHEN** sweep.sh reads `.git-paw/sessions/paw-<project>.json`
- **THEN** the helper SHALL enumerate the full agent list with branch_id, worktree path, CLI, and pane index — no fields missing or renamed relative to its expectations

#### Scenario: Adding a field is backwards-compatible

- **WHEN** a future change adds a new field to the per-repo JSON
- **THEN** the current `sweep.sh` SHALL still find every documented field; unknown extra fields SHALL be ignored

### Requirement: sweep.sh falls back to live tmux when the file is absent

The bundled `sweep.sh` SHALL fall back to discovering the
session name from the `$TMUX` environment variable, or
`tmux display-message -p '#S'`, when
`.git-paw/sessions/paw-<project>.json` is absent (e.g. the
supervisor attached to a pre-existing `paw-*` session created
outside the normal `git paw start` flow). The helper SHALL
NOT require manual authoring of the session JSON.

#### Scenario: Helper discovers the session with no JSON present

- **GIVEN** a `paw-myproj` tmux session is active but
  `.git-paw/sessions/paw-myproj.json` does not exist
- **WHEN** `sweep.sh` runs inside the session
- **THEN** the helper SHALL resolve the session name via
  `$TMUX` / `tmux display-message -p '#S'` and operate
  without error, instead of failing to discover the session

#### Scenario: Per-repo JSON takes precedence when present

- **GIVEN** both the per-repo JSON and a live tmux session
  exist
- **WHEN** `sweep.sh` runs
- **THEN** the helper SHALL prefer the per-repo JSON's agent
  list (richer — it carries worktree paths + pane indices)
  over the bare session-name fallback

### Requirement: Status distinguishes stale receipts from active sessions

`git paw status` SHALL probe `tmux has-session -t paw-<project>`
when the receipt claims `active`. When the probe shows the tmux
session is absent, status SHALL report `🔴 stale` instead of
`🟢 active`. The system SHALL preserve the existing `🟢 active`
and `🟡 stopped` displays unchanged.

#### Scenario: Active session reports active

- **GIVEN** a session whose receipt says `active` AND
  whose tmux session exists
- **WHEN** the user runs `git paw status`
- **THEN** the output SHALL display `🟢 active`

#### Scenario: Stale receipt reports stale

- **GIVEN** a session whose receipt says `active` AND whose
  tmux session does NOT exist (crash or release-boundary
  carry-over)
- **WHEN** the user runs `git paw status`
- **THEN** the output SHALL display `🔴 stale` (not
  `🟢 active`)

#### Scenario: Stopped session reports stopped

- **GIVEN** a session whose receipt says `stopped`
- **WHEN** the user runs `git paw status`
- **THEN** the output SHALL display `🟡 stopped` regardless
  of tmux liveness

### Requirement: JSON status output adds stale value

The system SHALL extend the JSON output of `git paw status`
with a new `"stale"` value for the `status` field whenever the
liveness probe identifies a stale receipt. The system SHALL
preserve the existing `"active"` and `"stopped"` values from
v0.5.0 without semantic change.

#### Scenario: JSON output reports stale

- **GIVEN** a stale-receipt session
- **WHEN** the user runs `git paw status --json`
- **THEN** the response object SHALL contain
  `"status": "stale"`

### Requirement: purge --stale flag

`git paw purge` SHALL accept a `--stale` flag that purges only sessions whose receipt is stale per the liveness probe. It SHALL scope the sweep to the current repository unless `--all-repos` is given. A session that is live, or whose liveness cannot be positively confirmed, SHALL never be purged. A stale session with a worktree that has uncommitted changes SHALL be skipped and listed unless `--force` is given.

#### Scenario: --stale is scoped to the current repository by default

- **GIVEN** a stale session belonging to the current repository AND a stale session belonging to a different repository
- **WHEN** the user runs `git paw purge --stale` (without `--all-repos`)
- **THEN** only the current repository's stale session's worktrees + branches + receipt SHALL be purged
- **AND** the other repository's session SHALL NOT be touched

#### Scenario: --stale never purges a live or liveness-indeterminate session

- **GIVEN** a live session (in the current or another repository), or a session whose liveness cannot be positively confirmed
- **WHEN** the user runs `git paw purge --stale` (with or without `--all-repos`)
- **THEN** that session SHALL NOT be purged

#### Scenario: --all-repos sweeps stale receipts across repositories

- **GIVEN** stale sessions belonging to multiple repositories
- **WHEN** the user runs `git paw purge --stale --all-repos`
- **THEN** every repository's stale session SHALL be purged
- **AND** every live session SHALL remain intact

#### Scenario: --stale with nothing stale exits cleanly

- **GIVEN** no stale receipts in scope
- **WHEN** the user runs `git paw purge --stale`
- **THEN** the command SHALL exit 0 with a "nothing to purge" message, and SHALL NOT touch any active session

#### Scenario: --stale + --force is well-defined

- **GIVEN** a stale receipt in the current repository whose worktree has uncommitted changes
- **WHEN** the user runs `git paw purge --stale --force`
- **THEN** the system SHALL purge it as `--stale` purges a clean stale session, uncommitted changes included
- **AND** a live or liveness-indeterminate session SHALL still not be purged

Test: `tests/session_stale_hygiene.rs::purge_stale_with_force_is_well_defined`

#### Scenario: --stale skips a stale session with uncommitted work

- **GIVEN** a stale session `paw-x` in the current repository whose `feat/a` worktree has an uncommitted file
- **WHEN** the user runs `git paw purge --stale`
- **THEN** `paw-x`'s worktrees, branches and receipt SHALL be unchanged
- **AND** the output SHALL name `paw-x`, `feat/a` and its changed-file count, and name `git paw start` and `git paw purge --stale --force`
- **AND** the command SHALL exit 0

Test: `tests/session_stale_hygiene.rs::purge_stale_skips_a_session_with_uncommitted_work`

### Requirement: Liveness probe is cheap

The staleness check SHALL be a single `tmux has-session -t
paw-<project>` invocation. The system SHALL NOT probe the
broker, agent processes, or any other liveness signal as part
of the receipt-staleness check.

#### Scenario: Probe runs only one tmux call

- **WHEN** any of `status`, `start`, or `purge --stale`
  performs the staleness check
- **THEN** the resulting process tree SHALL contain exactly
  one `tmux has-session` invocation per session being
  probed

#### Scenario: Probe failure modes are tolerated

- **GIVEN** a system where the `tmux` binary is absent or
  unreachable
- **WHEN** the staleness check runs
- **THEN** the system SHALL treat the probe failure as
  inconclusive (preserve the receipt's current state) and
  SHALL NOT report `🔴 stale` based on a tmux-missing
  failure

### Requirement: Recovery rebuilds exactly the session's panes

Recovering a stopped session SHALL rebuild in window 0 exactly the panes the session defines: the dashboard pane when the session has a dashboard, plus one pane per recorded worktree. That is `N + 1` panes with a dashboard and `N` without one. The recovery SHALL NOT create more panes in window 0 than the session defines and SHALL NOT create an orchestrator pane, including when the stopped session was saved with an earlier layout. The detached `broker` service window is recreated separately (`broker-runtime`) and is not counted.

#### Scenario: Recovery of an N-worktree supervised session creates N+1 panes

- **GIVEN** a stopped coordinated session with a dashboard and 3 recorded worktrees
- **WHEN** `git paw start` recovers it
- **THEN** window 0 of the rebuilt tmux session SHALL have exactly 4 panes (dashboard + 3 agents)

#### Scenario: Recovery of an N-worktree session without a dashboard creates N panes

- **GIVEN** a stopped coordinated session without a dashboard and 3 recorded worktrees
- **WHEN** `git paw start` recovers it
- **THEN** window 0 of the rebuilt tmux session SHALL have exactly 3 panes, the agents at panes 0-2

#### Scenario: Recovery of a pre-relocation session rebuilds the new layout

- **GIVEN** a stopped coordinated session saved with `dashboard_pane = Some(1)` and 2 recorded worktrees
- **WHEN** `git paw start` recovers it
- **THEN** window 0 of the rebuilt session SHALL have exactly 3 panes with the dashboard at pane 0
- **AND** the re-saved session SHALL record `dashboard_pane = Some(0)`

#### Scenario: Recovery that cannot fit fails cleanly

- **GIVEN** a recovery whose panes cannot be tiled in the available canvas
- **WHEN** the rebuild fails
- **THEN** it SHALL NOT leave a half-tiled session and SHALL NOT mutate the persisted session state

### Requirement: A failed start preserves persisted session state

The system SHALL leave the persisted per-repo session JSON unchanged when a
`git paw start` invocation errors before completing its launch. The session
state file SHALL be rewritten only after a launch completes successfully, so
an aborted start cannot destroy a recoverable session (e.g. rewrite it to an
empty worktree list).

#### Scenario: Aborted start does not corrupt the session JSON

- **GIVEN** an existing saved session with N worktrees
- **WHEN** a subsequent `git paw start` errors mid-launch
- **THEN** the saved session JSON SHALL still list those N worktrees
  (unchanged), so a later `git paw start` can still recover it

### Requirement: Headless canvas fits multi-agent supervisor layouts

The system SHALL size the detached/headless `new-session` canvas and the
global `default-size` large enough to tile a supervisor session with the
supported number of agents without tmux returning `no space for new pane`.
An attached client still resizes the session to the real terminal on attach.

#### Scenario: Headless supervisor session tiles without overflow

- **GIVEN** a detached (no attached client) supervisor launch with several
  agents
- **WHEN** the session is built at the headless fallback size
- **THEN** all panes SHALL tile successfully (no `no space for new pane`
  error)

### Requirement: write_session_summary function

The system SHALL provide a public function `pub fn write_session_summary(state: &BrokerState, session: &PawSession, merge_order: &[String], output_path: &Path) -> Result<(), PawError>` in a new `src/summary.rs` module.

The function SHALL extract data from `BrokerState` (agent records and message log) and `PawSession` (project name, start time) to produce the summary. The `merge_order` parameter provides the sequence in which branches were merged.

The function SHALL write the summary to `output_path` as a UTF-8 Markdown file. If the file already exists, it SHALL be overwritten.

#### Scenario: Summary is written to the specified path

- **GIVEN** a valid `BrokerState` with two agents and a `PawSession`
- **WHEN** `write_session_summary(&state, &session, &merge_order, &path)` is called
- **THEN** a file SHALL exist at `path`
- **AND** the function returns `Ok(())`

#### Scenario: Existing summary is overwritten

- **GIVEN** a summary file already exists at the output path
- **WHEN** `write_session_summary` is called again
- **THEN** the file SHALL contain only the new summary content

#### Scenario: Write failure returns PawError

- **GIVEN** the output path is in a read-only directory
- **WHEN** `write_session_summary` is called
- **THEN** the function returns `Err(PawError::...)`

### Requirement: Session metadata section

The summary SHALL begin with a `# Session Summary` heading followed by a metadata block containing:

- Project name (from `PawSession`)
- Session date (formatted as `YYYY-MM-DD`)
- Session duration (from `PawSession` start time to now)
- Number of agents

#### Scenario: Summary contains correct project name

- **GIVEN** a `PawSession` with `project_name = "my-app"`
- **WHEN** `write_session_summary` is called
- **THEN** the output SHALL contain `my-app`

#### Scenario: Summary contains agent count

- **GIVEN** a `BrokerState` with 3 known agents
- **WHEN** `write_session_summary` is called
- **THEN** the output SHALL contain the number `3` adjacent to "Agents"

### Requirement: Per-agent details section

The summary SHALL include an `## Agents` section with one subsection (`### <branch> (<cli>)`) per known agent, containing:

- `Status:` — the agent's final status from its last message
- `Files modified:` — from the last `agent.artifact` message's `modified_files`
- `Exports:` — from the last `agent.artifact` message's `exports`
- `Blocked time:` — estimated from `agent.blocked` to next `agent.status` timestamps in the message log

When an agent has no `agent.artifact` message, the files and exports fields SHALL show `(none)`.

#### Scenario: Per-agent section includes modified files

- **GIVEN** agent `"feat-config"` published `agent.artifact` with `modified_files = ["src/config.rs"]`
- **WHEN** `write_session_summary` is called
- **THEN** the output SHALL contain `src/config.rs` under the `feat-config` agent section

#### Scenario: Per-agent section handles no artifact

- **GIVEN** agent `"feat-config"` only published `agent.status` (never completed)
- **WHEN** `write_session_summary` is called
- **THEN** the output SHALL still include a section for `feat-config`
- **AND** files and exports SHALL show `(none)`

### Requirement: Merge order section

The summary SHALL include an `## Overview` section listing the merge order as a comma-separated list or bullet list.

#### Scenario: Merge order is included

- **GIVEN** `merge_order = ["feat-errors", "feat-config", "feat-detect"]`
- **WHEN** `write_session_summary` is called
- **THEN** the output SHALL list `feat-errors`, `feat-config`, `feat-detect` in that order under the merge order label

### Requirement: Totals section

The summary SHALL include a `## Totals` section with:

- Total agents: count of all known agents
- Total time: overall session duration

#### Scenario: Totals section is present

- **GIVEN** a session with 3 agents
- **WHEN** `write_session_summary` is called
- **THEN** the output SHALL contain a "Totals" section with at least agent count and duration

### Requirement: Summary module is public

The `summary` module SHALL be declared as `pub mod summary` in `src/lib.rs`. The `write_session_summary` function SHALL be callable from `src/main.rs` supervisor handler.

#### Scenario: Summary module is accessible from main

- **WHEN** `src/lib.rs` is compiled
- **THEN** `git_paw::summary::write_session_summary` SHALL be a callable public function

### Requirement: Summary output path is timestamped under .git-paw/sessions/

The supervisor SHALL call `write_supervisor_summary`, which writes the rendered Markdown to a timestamped file under `<repo_root>/.git-paw/sessions/<UTC-timestamp>.md`. The timestamp SHALL be in `YYYY-MM-DDTHH-MM-SSZ` format (filesystem-safe — colons replaced with hyphens) so multiple supervisor runs against the same repository produce distinct files that can coexist on disk without overwriting each other. `write_supervisor_summary` SHALL create `.git-paw/sessions/` if it does not already exist, and SHALL return the absolute path it wrote so the caller can log it.

#### Scenario: Supervisor writes timestamped summary under sessions dir

- **GIVEN** a completed supervisor session with all agents verified and merged
- **WHEN** the supervisor finishes
- **THEN** a file `<repo_root>/.git-paw/sessions/<UTC-timestamp>.md` SHALL exist
- **AND** the timestamp SHALL match `YYYY-MM-DDTHH-MM-SSZ`
- **AND** the filename SHALL NOT contain a `:` character

#### Scenario: Two sequential supervisor runs produce distinct summary files

- **GIVEN** an empty repository with no `.git-paw/sessions/` directory
- **WHEN** `write_supervisor_summary` is called twice with at least one second between calls
- **THEN** both calls SHALL succeed
- **AND** the returned paths SHALL differ
- **AND** both files SHALL exist on disk

#### Scenario: Sessions directory is created on demand

- **GIVEN** a repository where `.git-paw/sessions/` does not exist
- **WHEN** `write_supervisor_summary` is called
- **THEN** `.git-paw/sessions/` SHALL be created
- **AND** the rendered summary SHALL be written inside it

### Requirement: Session lookup matches on the canonical repository path

`find_session_for_repo` SHALL match a stored session to a repository by comparing
the two paths in canonical form, so a repository referred to by a symlinked or
non-normalized path (for example `/var/…` resolving to `/private/var/…`, or a path
containing a `..` segment) still resolves to its session. When a path cannot be
canonicalized (for example the repository directory no longer exists), the system
SHALL fall back to comparing the raw paths, preserving the prior behavior for that
case.

#### Scenario: A session is found through a symlinked repo path

- **GIVEN** a session registered at a repository directory
- **AND** a symlink that resolves to that same directory
- **WHEN** the session is looked up by the symlink path
- **THEN** the session SHALL be found

#### Scenario: A non-existent path falls back to raw comparison

- **GIVEN** a session registered at a repository path that does not exist on disk
- **WHEN** it is looked up by that same (non-existent) path
- **THEN** the session SHALL still be found via the raw-path fallback

### Requirement: Liveness reflects dead agent panes, not just session existence

The tmux-liveness probe that feeds `effective_status` SHALL report a session as not
alive when the tmux session object still exists but its agent panes' CLI processes
have all exited (the `is_tmux_alive` input becomes false) — so a session whose panes
died shortly after launch is reported `Stopped`, not `Active`. Liveness SHALL NOT be
satisfied by the mere existence of the named tmux session; it SHALL require at
least one live agent pane (a pane whose launched CLI process is still running) —
except when the session's receipt records zero agents (every agent was removed
with `git paw remove`) and no live agent pane exists, which SHALL be reported
alive: no agent exited, the session is empty, and its dashboard and broker are
still serving. The pane probe itself stays receipt-blind; the exception is
decided from the receipt, so a session that still records agents whose panes
were all closed SHALL keep the agent-panes-exited outcome. This
ensures `git paw status` and `git paw doctor` never report a session healthy after
its panes have all died (the full-auto boot-exit failure mode). The probe SHALL
tolerate the brief launch window in which panes are still starting their CLIs (it
SHALL NOT flap a just-launched session to `Stopped`).

The probe SHALL report "agent panes exited" as a separate liveness outcome from "tmux
session absent". `🔴 stale` and the JSON `"stale"` value SHALL mean only that the tmux
session is absent. `git paw status` SHALL NOT report a session as stale when its tmux
session exists and all its agent panes have exited. For such a session it SHALL:

- display `🟡 stopped`;
- print a hint that the agent panes exited and that `git paw start` recovers them;
- report the tmux session as running: `Tmux: running` in the human output and
  `"terminal_alive": true` in JSON;
- never say that the tmux session no longer exists.

`start` auto-invalidation and `purge --stale` SHALL keep deciding staleness with the single
`tmux has-session` probe. As a result, `git paw start` recovers a session whose agent panes
exited, and `purge --stale` never purges it.

The probe SHALL identify coding-agent panes by their pane-scoped `@paw_role` option rather
than by pane position, because a pane index shifts when an earlier pane is killed. It SHALL
classify each pane independently: a pane whose role is `dashboard` or `supervisor` is never a
coding-agent pane, any other role is, and a pane carrying no role falls back to the positional
rule. git-paw SHALL set `@paw_role` on every pane it creates, whether or not
`[layout].border_affordances` is enabled. Consequently a paused session — `git paw pause`
kills the dashboard pane, and tmux renumbers the survivors — SHALL NOT be reported as having
exited agent panes while any of its agents is still running.

#### Scenario: A session whose agent panes all exited reports Stopped

- **GIVEN** a session recorded `Active` whose tmux session object still exists but all agent panes' CLI processes have exited
- **WHEN** its effective status is resolved via the liveness probe
- **THEN** the liveness probe SHALL report the session not alive
- **AND** the effective status SHALL be `Stopped` (not `Active`)

#### Scenario: A session with at least one live agent pane remains Active

- **GIVEN** a session recorded `Active` with at least one agent pane whose CLI process is still running
- **WHEN** its effective status is resolved
- **THEN** the liveness probe SHALL report the session alive
- **AND** the effective status SHALL be `Active`

#### Scenario: Exited agent panes are a distinct liveness outcome from an absent session

- **GIVEN** a tmux session that exists, created past the launch grace period, whose every agent pane runs a bare shell
- **WHEN** the agent-pane liveness probe runs
- **THEN** it SHALL return the agent-panes-exited outcome, not the outcome for an absent tmux session
- **AND** for a tmux session that does not exist the same probe SHALL return the absent-session (stale) outcome

#### Scenario: Status shows exited agent panes as stopped with tmux running

- **GIVEN** a session whose receipt says `active`, whose tmux session exists, and whose agent panes have all exited past the launch grace period
- **WHEN** the user runs `git paw status`
- **THEN** the output SHALL display `🟡 stopped`, not `🔴 stale`
- **AND** it SHALL print a hint that the agent panes exited and that `git paw start` recovers them
- **AND** it SHALL print `Tmux: running`
- **AND** it SHALL NOT state that the tmux session no longer exists

#### Scenario: JSON status for exited agent panes reports stopped with tmux running

- **GIVEN** the same session (tmux session present, all agent panes exited)
- **WHEN** the user runs `git paw status --json`
- **THEN** the response object SHALL contain `"status": "stopped"` and `"terminal_alive": true`

#### Scenario: An absent tmux session still reports stale with tmux not running

- **GIVEN** a session whose receipt says `active` and whose tmux session does not exist
- **WHEN** the user runs `git paw status --json`
- **THEN** the response object SHALL contain `"status": "stale"` and `"terminal_alive": false`

#### Scenario: purge --stale leaves a session whose agent panes exited

- **GIVEN** a session in the current repository whose receipt says `active`, whose tmux session exists, and whose agent panes have all exited
- **WHEN** the user runs `git paw purge --stale`
- **THEN** that session's receipt SHALL NOT be purged
- **AND** the command SHALL report that there is nothing to purge

#### Scenario: A paused session whose dashboard pane was killed reports paused, not exited

- **GIVEN** a paused session whose dashboard pane `git paw pause` killed, whose remaining agent pane tmux has renumbered into the dashboard's old index, and whose agent process is still running
- **WHEN** the user runs `git paw status` and `git paw doctor`
- **THEN** status SHALL display `🔵 paused` and SHALL NOT print the agent-panes-exited hint
- **AND** doctor's session-state finding SHALL NOT say that its agent panes exited

#### Scenario: A live session emptied by remove stays active

- **GIVEN** a session recorded `Active`, created past the launch grace period, whose last agent was removed with `git paw remove` so its receipt records zero agents and its tmux session holds only infrastructure panes (dashboard, and supervisor where present)
- **WHEN** its effective status is resolved
- **THEN** the session SHALL be reported alive, not with the agent-panes-exited outcome
- **AND** `git paw status` SHALL NOT display `🟡 stopped` or the agent-panes-exited hint for it

Test: `session::tests::an_emptied_session_with_no_agent_pane_is_alive`, `tests/emptied_session_refill_e2e.rs::add_refills_a_live_session_emptied_by_remove`

#### Scenario: A session whose agents' panes were all closed still reports Stopped

- **GIVEN** a session recorded `Active`, created past the launch grace period, whose receipt still records an agent but whose window holds no agent pane
- **WHEN** its effective status is resolved and the user runs `git paw start`
- **THEN** the session SHALL keep the agent-panes-exited outcome and display `🟡 stopped`
- **AND** `start` SHALL recover it rather than reattach to an empty grid

Test: `session::tests::a_session_recording_agents_with_no_live_pane_stays_agents_exited`, `tests/emptied_session_refill_e2e.rs::closed_agent_panes_with_agents_recorded_still_recover`

### Requirement: Worktree entry records the worker CLI session id

The `WorktreeEntry` struct SHALL include an optional field `cli_session_id: Option<String>` recording
the session identifier git-paw assigned to the worker's CLI at launch. The field SHALL be annotated
`#[serde(default, skip_serializing_if = "Option::is_none")]` so session files written before this
change load with `None` and an entry without an id serializes byte-identically to before.

#### Scenario: Assigned id round-trips

- **GIVEN** a `WorktreeEntry` with `cli_session_id = Some("3f2c…")` saved to disk
- **WHEN** the session is loaded back
- **THEN** `cli_session_id` SHALL be `Some("3f2c…")`

#### Scenario: Older session files load with None

- **GIVEN** a session JSON file with no `cli_session_id` field on its worktree entries
- **WHEN** the session is loaded
- **THEN** every entry's `cli_session_id` SHALL be `None`
- **AND** loading SHALL succeed without error

#### Scenario: Entry without an id serializes as before

- **GIVEN** a `WorktreeEntry` with `cli_session_id = None`
- **WHEN** the session is saved and the JSON inspected
- **THEN** the JSON SHALL NOT contain a `cli_session_id` key

### Requirement: Recovery relaunches a worker with its recorded session id

When `git paw start` recovers a stopped session, the system SHALL relaunch each worktree with the pane command built by the single launch-command builder (per `cli-provider`) for the entry's recorded CLI: the executable, the CLI's `args`, the approval flags for the configured `agent_approval`, and — when the entry carries a `cli_session_id`, its CLI resolves a resume template, AND the recorded conversation is not known to be absent — that template's arguments, so the worker's conversation context is restored. A worktree whose entry has no id, or whose CLI resolves no resume template, SHALL be relaunched without resume arguments. Recovery SHALL NOT fail because a resume template is absent.

#### Scenario: Recovered Claude worker is resumed

- **GIVEN** a stopped session whose worktree entry for `feat/x` has `cli = "claude"` and
  `cli_session_id = Some("<uuid>")`, no `[clis.claude]` override, and a Claude transcript for `<uuid>`
- **WHEN** the session is recovered
- **THEN** the pane command for `feat/x` SHALL contain `--resume <uuid>`

#### Scenario: Recovered worker keeps its approval flags

- **GIVEN** a stopped session whose entry for `feat/x` has `cli = "claude"` and
  `agent_approval = "auto"` in the current config
- **WHEN** the session is recovered
- **THEN** the pane command for `feat/x` SHALL contain `--permission-mode acceptEdits`

#### Scenario: Entry without an id launches fresh

- **GIVEN** a stopped session whose worktree entry has `cli_session_id = None`
- **WHEN** the session is recovered
- **THEN** the pane command SHALL contain no resume arguments
- **AND** it SHALL equal the command a fresh launch of that CLI at the same approval level would
  build, without session-id arguments

#### Scenario: CLI without a resume template launches fresh

- **GIVEN** a worktree entry with `cli = "my-agent"`, `cli_session_id = Some("<id>")`, and no
  `[clis.my-agent].resume_args`
- **WHEN** the session is recovered
- **THEN** the pane command SHALL contain no resume arguments
- **AND** recovery SHALL succeed

### Requirement: Status JSON exposes the worker CLI session id

`git paw status --json` SHALL include each agent's `cli_session_id` (a string, or `null` when
unassigned) so an operator or external orchestrator can resume a worker by hand. The human-readable
`git paw status` output SHALL be unchanged.

#### Scenario: JSON status carries the id

- **GIVEN** an active session whose `feat/x` entry has `cli_session_id = Some("<uuid>")`
- **WHEN** `git paw status --json` is run
- **THEN** the `feat/x` agent object SHALL contain `"cli_session_id": "<uuid>"`

#### Scenario: JSON status shows null when unassigned

- **GIVEN** an agent whose entry has no session id
- **WHEN** `git paw status --json` is run
- **THEN** that agent object SHALL contain `"cli_session_id": null`

#### Scenario: Human-readable status is unchanged

- **WHEN** `git paw status` is run without `--json`
- **THEN** the output SHALL be byte-identical to the pre-change output for the same session

### Requirement: Worktree entry records the spec it was launched from

The `WorktreeEntry` struct SHALL include an optional field `spec_id: Option<String>` recording the id of the `SpecEntry` an agent was launched from. Every launch path that creates an agent from a spec — the spec-driven launch with or without supervisor mode, and `git paw add --from-spec` — SHALL set it to that spec's id; a launch without a spec (bare `git paw start`, `git paw add <branch>`) SHALL leave it `None`. The field SHALL be annotated `#[serde(default, skip_serializing_if = "Option::is_none")]` so session files written before this field existed load with `None` and an entry without a spec serializes byte-identically to before.

#### Scenario: A spec-driven launch records each agent's spec id

- **GIVEN** a spec-driven launch of specs `003-user-list` and `004-error-handling`
- **WHEN** the session is saved and loaded back
- **THEN** each agent's worktree entry SHALL carry the `spec_id` of the spec it was launched from

#### Scenario: A launch without a spec records no spec id

- **GIVEN** a bare `git paw start` with explicit branches
- **WHEN** the session is saved and the JSON inspected
- **THEN** no worktree entry SHALL contain a `spec_id` key

#### Scenario: Older session files load with no spec id

- **GIVEN** a session JSON file whose worktree entries have no `spec_id` field
- **WHEN** the session is loaded
- **THEN** loading SHALL succeed without error
- **AND** every entry's `spec_id` SHALL be `None`

### Requirement: Session records its pane layout

The `Session` struct SHALL include an optional field recording the window's pane layout, written as the agent grid by every start, recovery and restart that builds or rebuilds the window. The field SHALL be annotated `#[serde(default, skip_serializing_if = "Option::is_none")]` so session files written earlier load unchanged. A session without the field SHALL be read as the agent grid when its mode is supervised, and as the earlier tiled layout when its mode is bare; consumers that depend on the geometry (`add`, `remove`) SHALL decide from this field and the mode, never from the mode alone.

#### Scenario: New sessions record the grid

- **GIVEN** a bare `git paw start` with two branches
- **WHEN** the session state is saved
- **THEN** the session file SHALL record the grid layout

#### Scenario: Earlier session files load unchanged

- **GIVEN** a session file written before this field existed
- **WHEN** it is loaded
- **THEN** loading SHALL succeed and the layout field SHALL be absent

#### Scenario: An earlier bare session reads as tiled

- **GIVEN** a loaded bare session without the layout field
- **WHEN** `git paw add` inspects its layout
- **THEN** it SHALL be treated as the tiled layout

#### Scenario: An earlier supervised session reads as the grid

- **GIVEN** a loaded supervised session without the layout field
- **WHEN** `git paw add` inspects its layout
- **THEN** it SHALL be treated as the agent grid

### Requirement: Session file records the authority credential

The `Session` struct SHALL include an optional field `broker_authority: Option<String>` annotated `#[serde(default, skip_serializing_if = "Option::is_none")]`, so session files written before this change load with `None` and a session without a broker serializes byte-identically to before. `save_session` SHALL write the session file with owner-only permissions (`0600`) on Unix. The per-repo discovery file (`RepoSessionFile`) SHALL NOT carry the credential.

#### Scenario: Credential round-trips

- **GIVEN** a `Session` with `broker_authority = Some("<hex>")` saved to disk
- **WHEN** the session is loaded back
- **THEN** `broker_authority` SHALL be `Some("<hex>")`

#### Scenario: Older session files load with None

- **GIVEN** a session JSON file with no `broker_authority` field
- **WHEN** the session is loaded
- **THEN** `broker_authority` SHALL be `None`
- **AND** loading SHALL succeed

#### Scenario: Session file is owner-only

- **WHEN** `save_session` writes a session file on Unix
- **THEN** the file's mode SHALL be `0600`

#### Scenario: Discovery file never carries the credential

- **GIVEN** a session with a credential
- **WHEN** the per-repo discovery file is written
- **THEN** it SHALL NOT contain a `broker_authority` key

### Requirement: Status JSON exposes attributed usage

`git paw status --json` SHALL include, on each worktree object, a `usage` object with the worker's
token totals (and `cost` when the CLI reports one) or `null` when unknown, and a top-level
`usage_total` summing the known figures of the workers currently in the session, with `tokens`
(all four kinds summed, the cap's formula) and the count of unknown workers. Existing fields and the human-readable
output SHALL be unchanged. Sessions git-paw did not launch SHALL be excluded.

#### Scenario: A worker with a usage report shows figures

- **GIVEN** an active session whose `feat/x` worker has a parseable usage report
- **WHEN** `git paw status --json` is run
- **THEN** the `feat/x` worktree object SHALL contain a `usage` object with its token totals
- **AND** `usage_total.tokens` SHALL equal its input, output, cache-read and cache-write tokens summed

Test: `tests/status_json_usage.rs::a_worker_with_a_usage_report_shows_its_token_totals`

#### Scenario: Unknown usage is null and counted

- **GIVEN** an active session with one worker whose usage is unknown
- **WHEN** `git paw status --json` is run
- **THEN** that worktree object SHALL contain `"usage": null`
- **AND** `usage_total` SHALL report one worker with unknown usage

Test: `tests/status_json_usage.rs::an_unknown_worker_is_null_and_counted_in_the_total`

#### Scenario: Human-readable status is unchanged by usage

- **WHEN** `git paw status` is run without `--json`
- **THEN** the output SHALL be byte-identical to the output before this requirement for the same session

Test: `tests/status_json_usage.rs::human_status_is_byte_identical_with_and_without_usage`

#### Scenario: A CLI session git-paw did not launch is excluded

- **GIVEN** an active session whose `feat/x` worker has a usage report, and a second report in the same worktree's CLI history under a session id git-paw did not record
- **WHEN** `git paw status --json` is run
- **THEN** `feat/x`'s `usage` and `usage_total` SHALL count only the recorded session's report

Test: `tests/status_json_usage.rs::a_session_git_paw_did_not_launch_is_excluded`

### Requirement: Worktree entry records the worker profile

The `WorktreeEntry` struct SHALL include an optional field `profile: Option<String>` naming the worker profile the worker was launched with, annotated `#[serde(default, skip_serializing_if = "Option::is_none")]`, so older session files load with `None` and an entry launched without a profile serializes as before. The entry's `cli` SHALL still record the CLI id the profile resolved to.

#### Scenario: The profile round-trips

- **GIVEN** a worker launched with profile `routine` on CLI `beta`
- **WHEN** the session is saved and loaded back
- **THEN** its entry SHALL have `profile = Some("routine")` and `cli = "beta"`

#### Scenario: Older session files load with None

- **GIVEN** a session JSON file whose worktree entries have no `profile` field
- **WHEN** the session is loaded
- **THEN** every entry's `profile` SHALL be `None` and loading SHALL succeed

### Requirement: Status JSON exposes each worker's profile

`git paw status --json` SHALL include each worktree's `profile` (a string, or `null`). The human-readable `git paw status` output SHALL be unchanged.

#### Scenario: Status JSON carries the profile

- **GIVEN** an active session with one worker launched with `routine` and one with a plain CLI
- **WHEN** `git paw status --json` is run
- **THEN** the first worktree object SHALL contain `"profile": "routine"` and the second `"profile": null`

### Requirement: Recovery relaunches a worker with its recorded profile

When `git paw start` recovers a stopped session, a worktree whose entry records a `profile` SHALL be relaunched as that worker profile, resolved from the current configuration (its CLI, `args` and approval level), with the resume behaviour of *Recovery relaunches a worker with its recorded session id* unchanged.

#### Scenario: A recovered worker keeps its profile's arguments

- **GIVEN** a stopped session whose `feat/x` entry records `profile = "routine"`, and `[profiles.routine]` with `args = "--model small"`
- **WHEN** the session is recovered
- **THEN** the pane command for `feat/x` SHALL contain `--model small`

### Requirement: Recovery tolerates a profile that no longer exists

When a recorded profile no longer exists or is no longer a worker profile, recovery SHALL relaunch the worktree with its recorded `cli` at the default worker approval, SHALL print one warning naming the branch and the profile, and SHALL NOT fail because of it.

#### Scenario: A removed profile falls back with a warning

- **GIVEN** a stopped session whose `feat/x` entry records `profile = "gone"` and `cli = "beta"`, and no `[profiles.gone]`
- **WHEN** the session is recovered
- **THEN** `feat/x` SHALL be relaunched with `beta`
- **AND** recovery SHALL print one warning naming `feat/x` and `gone`

### Requirement: Status JSON attributes usage per profile

`git paw status --json` SHALL include a top-level `usage_by_profile` object keyed by profile name. Each value SHALL carry the profile's `kind`, its number of workers and of delegate runs, the sum of their known usage in the fields of a worktree's `usage` object, and how many of them have unknown usage. Workers without a profile SHALL NOT appear in it; with no profile in use it SHALL be `{}`. `usage_total` and every other field SHALL keep its name and value.

#### Scenario: Worker and delegate usage are grouped by profile

- **GIVEN** an active session with two workers on profile `routine` with known usage, one delegate run of profile `spec-audit` with known usage, and one delegate run of `explorer` whose CLI reports no usage
- **WHEN** `git paw status --json` is run
- **THEN** `usage_by_profile.routine` SHALL report 2 workers and the sum of their usage
- **AND** `usage_by_profile["spec-audit"]` SHALL report 1 delegate run and its usage
- **AND** `usage_by_profile.explorer` SHALL report 1 delegate run with unknown usage
- **AND** `usage_total` SHALL count only the workers, as before

#### Scenario: No profiles yields an empty object

- **GIVEN** a session in which no worker or delegate used a profile
- **WHEN** `git paw status --json` is run
- **THEN** `usage_by_profile` SHALL be `{}`

### Requirement: Delegate usage is attributed from the run ledger

Delegate usage SHALL be attributed to the profile of each run recorded in `.git-paw/logs/delegates/runs.jsonl` that started at or after the session's creation, resolved through the CLI usage facet with the run's recorded CLI session id and the repository root as the run's working directory. A run without a recorded session id SHALL count as unknown.

#### Scenario: Runs before the session are excluded

- **GIVEN** a delegate run recorded before the current session was created
- **WHEN** `git paw status --json` is run
- **THEN** that run SHALL NOT be counted in `usage_by_profile`

### Requirement: Status JSON is a versioned document with terminal-neutral liveness and broker state

`git paw status --json` SHALL follow the `cli-machine-output` contract. When no session exists for the repository it SHALL print `{"schema_version": 1, "session": null}`. Otherwise the document SHALL contain `schema_version`, `session`, `status` (`active`, `paused`, `stopped`, or `stale`), `terminal_alive`, `broker`, and `worktrees`. `terminal_alive` SHALL report whether the session's terminal session exists (a session whose agent CLIs have all exited but whose terminal session is still up reports `true`). The document SHALL NOT contain `tmux_running`; `terminal_alive` replaces it. `broker` SHALL be `null` when the session recorded no broker, and otherwise an object with `url` and `state`, where `state` is one of `running`, `paused`, `not_responding`, or `foreign`, decided by the same broker probe the human output uses. Each `worktrees` entry SHALL keep `branch`, `cli`, `worktree_path`, and `cli_session_id`. The human-readable output SHALL be unchanged.

#### Scenario: No session yields a versioned null document

- **GIVEN** a repository with no session
- **WHEN** `git paw status --json` is run
- **THEN** stdout SHALL be a single object equal to `{"schema_version": 1, "session": null}`

#### Scenario: Liveness is reported as terminal_alive

- **GIVEN** an active session whose terminal session is alive
- **WHEN** `git paw status --json` is run
- **THEN** `terminal_alive` SHALL be `true`

#### Scenario: tmux_running is absent

- **GIVEN** any session, alive, stopped, or stale
- **WHEN** `git paw status --json` is run
- **THEN** the document SHALL NOT contain a `tmux_running` key

#### Scenario: Exited agents in a live terminal session report alive

- **GIVEN** an active session whose agent CLIs have all exited while its terminal session is still up
- **WHEN** `git paw status --json` is run
- **THEN** `terminal_alive` SHALL be `true`

#### Scenario: A stale receipt reports not alive

- **GIVEN** a session whose receipt says `active` but whose terminal session no longer exists
- **WHEN** `git paw status --json` is run
- **THEN** `status` SHALL be `"stale"` and `terminal_alive` SHALL be `false`

#### Scenario: Broker state is reported

- **GIVEN** an active session that recorded a broker URL and whose broker answers
- **WHEN** `git paw status --json` is run
- **THEN** `broker` SHALL be an object whose `url` is the recorded URL and whose `state` is `"running"`

#### Scenario: A session without a broker reports null

- **GIVEN** a session started with the broker disabled
- **WHEN** `git paw status --json` is run
- **THEN** `broker` SHALL be `null`

#### Scenario: Other existing keys are unchanged

- **GIVEN** a session that produced a status JSON before this change
- **WHEN** `git paw status --json` is run after it
- **THEN** `session`, `status`, and every `worktrees` entry's keys SHALL carry the same values as before

### Requirement: Session writes run under an exclusive per-session lock

Every creation, read-modify-write, and deletion of a session's global session file SHALL run while holding an exclusive advisory lock specific to that session, taken on a lock file beside the session files. A read-modify-write SHALL load the session file after acquiring the lock and SHALL NOT save a session value that was loaded before the lock was acquired. Reading a session without modifying it SHALL NOT require the lock.

#### Scenario: Concurrent read-modify-writes lose no update

- **GIVEN** an active session
- **WHEN** two git-paw processes concurrently apply different read-modify-write mutations to it (for example one adds a worktree entry while the other changes the recorded status)
- **THEN** the session file afterwards SHALL reflect both mutations

#### Scenario: Readers are not blocked by a writer

- **GIVEN** a process holding a session's lock
- **WHEN** `git paw status` reads that session
- **THEN** it SHALL complete without waiting for the lock and SHALL see a complete session file

### Requirement: Session locks are released by the operating system and never deleted

A session lock SHALL be released when the operation holding it completes, when it fails, and — by the operating system — when the holding process exits for any reason, so a crashed holder never blocks later writers. Lock files SHALL NOT be deleted, including when the session itself is deleted or purged.

#### Scenario: A killed lock holder does not block the next writer

- **GIVEN** a process that acquired a session's lock and was then killed with SIGKILL
- **WHEN** another git-paw command mutates the same session
- **THEN** it SHALL acquire the lock and succeed without manual cleanup

#### Scenario: Deleting a session keeps its lock file

- **GIVEN** a session with a lock file
- **WHEN** the session is purged
- **THEN** the session file SHALL be gone
- **AND** the lock file SHALL remain

### Requirement: Lock acquisition is bounded and reports the holder's lock file

A writer that cannot acquire a session's lock SHALL retry for a bounded time of ten seconds and SHALL then fail with a session error that names the session and the lock file and says another git-paw process holds it. No session-file lock SHALL be held across terminal operations, readiness waits, sleeps, or a drive-loop sweep, and when an operation needs both the repository's add/remove lock and a session lock it SHALL acquire the add/remove lock first.

#### Scenario: A held lock times out with an actionable error

- **GIVEN** a test process holding a session's lock for longer than ten seconds
- **WHEN** `git paw pause` is run for that session
- **THEN** the command SHALL fail after about ten seconds with an error naming the session and the lock file
- **AND** the session file SHALL be unchanged

### Requirement: Session file writes use a private temporary file and flush before rename

Each session-file write SHALL serialize to a temporary file whose name is unique to the writing process and call, SHALL flush the temporary file's data to stable storage before renaming it over the session file, and SHALL remove its temporary file if any step fails. Temporary files SHALL never be read as sessions.

#### Scenario: Concurrent writers never share a temporary file

- **GIVEN** two writers saving the same session at the same moment
- **WHEN** both writes complete
- **THEN** the session file SHALL parse as a complete session written by one of them
- **AND** no temporary file SHALL remain

#### Scenario: A failed write leaves no temporary file

- **GIVEN** a session directory in which the final rename fails
- **WHEN** a save is attempted
- **THEN** the save SHALL return an error and no temporary file SHALL remain

### Requirement: The per-repo discovery file is written under the session lock

When an operation rewrites the per-repo discovery file for a session, it SHALL do so while holding that session's lock, after writing the session file and before releasing the lock, so the discovery file never reflects a different state than the session file it was derived from.

#### Scenario: Discovery file and session file agree after concurrent mutations

- **GIVEN** an active session
- **WHEN** two concurrent operations each mutate the session's worktree set and rewrite the discovery file
- **THEN** afterwards the discovery file's agent list SHALL correspond exactly to the session file's worktree entries

### Requirement: start recovers a session whose terminal session is gone

When a session's receipt says `active` and the liveness probe shows its terminal session is gone, every `git paw start` path SHALL recover the session as it recovers a stopped one: rebuild its surfaces on the recorded worktrees and relaunch its agents. It SHALL NOT remove a worktree, delete a branch, or delete the receipt. Before recovering, it SHALL print a notice naming the session and saying it is being recovered.

#### Scenario: A stale session is recovered on its existing worktrees

- **GIVEN** a session `paw-x` whose receipt says `active`, whose tmux server was killed, and which records `feat/a` (a worktree with uncommitted changes) and `feat/b` (a branch with no commits)
- **WHEN** the user runs `git paw start`
- **THEN** `paw-x` SHALL be running with one agent surface per recorded worktree
- **AND** the uncommitted files in `feat/a`'s worktree SHALL be byte-identical to before
- **AND** branches `feat/a` and `feat/b` SHALL both still exist
- **AND** the receipt SHALL say `active`

Test: `tests/session_stale_hygiene.rs::start_recovers_a_stale_session_on_its_worktrees`

#### Scenario: The recovery notice names the session

- **GIVEN** a stale session `paw-x`
- **WHEN** the user runs `git paw start`
- **THEN** stderr SHALL contain a notice naming `paw-x`, its last-seen time when recorded, that its tmux session no longer exists, and that it is being recovered
- **AND** stderr SHALL NOT contain "removed stale session receipt"

Test: `tests/session_stale_hygiene.rs::start_on_a_stale_session_prints_the_recovery_notice`

#### Scenario: A launch selection is not applied to a recovered stale session

- **GIVEN** a stale session `paw-x` recording only `feat/a`
- **WHEN** the user runs `git paw start --branches feat/c`
- **THEN** `paw-x` SHALL be recovered with `feat/a` only
- **AND** stderr SHALL say the launch selection was not applied
- **AND** no worktree for `feat/c` SHALL be created

Test: `tests/session_stale_hygiene.rs::stale_recovery_ignores_the_launch_selection`

### Requirement: Only a confirmed purge removes a worktree with uncommitted changes

A git-paw command SHALL remove a worktree that has uncommitted changes (judged as `git paw remove` judges them, an unreadable worktree counting as dirty) only when the user confirmed it: `git paw purge` answered yes, `purge --force`, `purge --stale --force`, or `remove --force`. Any other teardown SHALL leave every worktree, branch and session file in place when one worktree is dirty, and SHALL report the dirty worktrees.

#### Scenario: An automatic teardown leaves a dirty session untouched

- **GIVEN** a session with two worktrees, one of which has an untracked file
- **WHEN** a teardown runs with the keep-dirty policy
- **THEN** both worktree directories, both branches and the session file SHALL still exist
- **AND** the result SHALL name the dirty worktree with its count of changed files

Test: `commands::purge::tests::keep_policy_leaves_a_dirty_session_untouched`

#### Scenario: An unreadable worktree counts as dirty

- **GIVEN** a session whose worktree status cannot be read
- **WHEN** a teardown runs with the keep-dirty policy
- **THEN** nothing SHALL be removed and the worktree SHALL be reported

Test: `commands::purge::tests::keep_policy_treats_an_unreadable_worktree_as_dirty`

#### Scenario: A clean session is torn down as before

- **GIVEN** a session whose worktrees have no uncommitted changes
- **WHEN** a teardown runs with the keep-dirty policy
- **THEN** its worktrees and receipt SHALL be removed, and its branches SHALL be kept or deleted by the unmerged-branch rules

Test: `commands::purge::tests::keep_policy_tears_down_a_clean_session`

### Requirement: The purge preview lists worktrees with uncommitted changes

Before `git paw purge` asks for confirmation, and before `purge --force` acts, it SHALL print every worktree that has uncommitted changes, with its branch, path and count of changed files, and say those changes will be lost. The confirmation SHALL default to no.

#### Scenario: The preview names a dirty worktree before the prompt

- **GIVEN** a session whose `feat/a` worktree has three modified files
- **WHEN** the user runs `git paw purge` and answers no
- **THEN** the output before the prompt SHALL name `feat/a`, its path and `3`
- **AND** the worktree, its files and the session SHALL be unchanged

Test: `tests/session_stale_hygiene.rs::purge_preview_lists_dirty_worktrees`

### Requirement: Session-state reconciliation is a pure decision over observed state

The system SHALL provide a reconciliation decision that takes a session record, the session's per-repo discovery record, and a set of observations, and returns the list of drifts between them, performing no I/O itself. Observations SHALL be gathered by the caller through ports: the terminal backend (session liveness, and the live surfaces with the worktree each one is in), version control (registered worktrees and whether each directory exists, and what a worktree prune would remove), the broker client (whether `/status` answers and for which repository), and the filesystem (the discovery file, untracked directories under `.git-paw/worktrees/`, and leftover session temp files). The drift kinds SHALL be: session gone while recorded active or paused; recorded worktree missing; stale git-paw-owned worktree registration; recorded agent without a live surface; terminal session up but every agent CLI exited; untracked worktree directory; broker unreachable; broker serving another repository; discovery file out of sync; leftover temp file; and session file from a newer schema. An observation that could not be made SHALL produce no drift. This reconciliation SHALL NOT replace or extend the single liveness probe that `status`, `start`, and `purge --stale` use for receipt staleness.

#### Scenario: A dead terminal session behind an active record is drift

- **GIVEN** a record with status `active` and an observation that the terminal session is gone
- **WHEN** reconciliation runs
- **THEN** it SHALL return a session-gone drift

#### Scenario: An indeterminate terminal observation yields no drift

- **GIVEN** a record with status `active` and a terminal observation that could not be made
- **WHEN** reconciliation runs
- **THEN** it SHALL return no session-gone drift

#### Scenario: A missing worktree and a missing surface are distinguished

- **GIVEN** a live session whose record lists `feat/a` with a worktree directory that no longer exists, and `feat/b` whose directory exists but which no live surface is in
- **WHEN** reconciliation runs
- **THEN** it SHALL return a worktree-missing drift for `feat/a` and a surface-missing drift for `feat/b`

#### Scenario: A discovery file that disagrees with the record is drift

- **GIVEN** a live session whose record lists three worktrees and whose discovery file lists two agents
- **WHEN** reconciliation runs
- **THEN** it SHALL return a discovery-out-of-sync drift

#### Scenario: A consistent session yields no drift

- **GIVEN** a live session whose worktrees all exist, each with a live surface, a matching discovery file, an answering broker for this repository, and no leftover files
- **WHEN** reconciliation runs
- **THEN** it SHALL return no drift

### Requirement: A session marked stopped by repair is recovered by start

When reconciliation repair marks a session `stopped` because its terminal session is gone, a subsequent `git paw start` SHALL take the recovery path for that session — rebuilding its surfaces from the record and relaunching each worker with its recorded CLI session id where available — and SHALL NOT purge the session's worktrees or branches.

#### Scenario: Crash recovery through repair then start

- **GIVEN** a session recorded `active` whose terminal session was killed externally, with all worktrees intact
- **WHEN** the user runs `git paw doctor --fix` and then `git paw start`
- **THEN** the session SHALL be rebuilt with one surface per recorded worktree
- **AND** every recorded worktree and branch SHALL still exist

### Requirement: The session file is a versioned wire document separate from the session model

The global session file SHALL be serialized from and deserialized into a dedicated wire type, separate from the in-memory `Session` / `WorktreeEntry` model, through total mappers in both directions; the model SHALL NOT derive `Serialize` or `Deserialize`. The wire type SHALL carry a top-level integer `schema_version`, written as 1 and treated as 1 when absent, serialized before every other key. Apart from that key the written bytes SHALL be identical to the pre-change serialization of the same session, including the `created_at` timestamp format and every omission rule for optional fields.

#### Scenario: A pre-change session file loads unchanged

- **GIVEN** a session file written before this change (no `schema_version`)
- **WHEN** it is loaded
- **THEN** loading SHALL succeed and every field SHALL equal what the pre-change loader produced

#### Scenario: A saved session declares schema version 1

- **WHEN** `save_session()` writes a session
- **THEN** the file SHALL contain `"schema_version": 1` as its first key
- **AND** the remainder SHALL equal the pre-change bytes for the same session

#### Scenario: Model and wire round-trip

- **GIVEN** a fully populated session with broker fields, a dashboard pane, and worktree entries carrying every optional field
- **WHEN** it is saved and loaded back
- **THEN** the loaded session SHALL equal the original

### Requirement: Session files from a newer schema are neither ignored nor overwritten

When the session lookup for a repository finds a session file whose recorded repository matches and whose `schema_version` is greater than the binary supports, the lookup SHALL fail with a session error naming the file, the declared version, and the supported version, and telling the user to upgrade git-paw; it SHALL NOT treat the session as absent. A newer-schema file belonging to a different repository SHALL be skipped as before. Saving a session SHALL refuse, with the same error, to replace an existing file that declares a newer `schema_version`.

#### Scenario: A newer session file for this repository blocks the lookup

- **GIVEN** a session file for the current repository declaring `"schema_version": 2` and a binary supporting version 1
- **WHEN** `git paw status` is run
- **THEN** the command SHALL fail with an error naming the file and both versions and saying to upgrade git-paw
- **AND** it SHALL NOT report that no session exists

#### Scenario: start does not overwrite a newer session file

- **GIVEN** the same newer-schema session file
- **WHEN** `git paw start` is run
- **THEN** the command SHALL fail before launching anything
- **AND** the session file SHALL be byte-identical afterwards

#### Scenario: Another repository's newer file is skipped

- **GIVEN** a newer-schema session file belonging to a different repository and none for the current one
- **WHEN** the current repository's session is looked up
- **THEN** the lookup SHALL return no session without error

### Requirement: The per-repo discovery file declares its schema version

The per-repo discovery file (`.git-paw/sessions/<session>.json`) SHALL carry a top-level integer `schema_version` written as 1; a file without it SHALL be read as version 1. Every existing key (`session_name`, `agents[]` with `branch_id`, `worktree_path`, `cli`, `pane_index`, and the optional orchestrator entry) SHALL keep its name, type, and meaning, so the bundled `sweep.sh` reads the file unchanged.

#### Scenario: The discovery file is versioned

- **WHEN** `git paw start` writes the per-repo discovery file
- **THEN** it SHALL contain `"schema_version": 1` alongside the existing keys

#### Scenario: sweep.sh still discovers agents

- **GIVEN** a versioned discovery file
- **WHEN** `sweep.sh` reads it
- **THEN** it SHALL resolve the session name and agent list exactly as for an unversioned file

### Requirement: Start prints a resume summary when it resumes a session

When `git paw start` resumes an existing session for the repository — restarting a paused session, recovering a stopped session, or reattaching to an active one — it SHALL print, before attaching (or before the detached-mode attach hint when not attached to a terminal), a summary with one line per coding agent containing: the branch; the CLI; how the agent resumes (`resumes session <id>` when recovery relaunches it with its recorded CLI session id, `starts fresh` when it is relaunched without one, `running` when reattaching to a live agent); and a worktree diff summary — the number of uncommitted files, the number of commits on the branch not in the default branch, and the files changed, insertions and deletions of the branch against its merge base with the default branch. When an agent's worktree directory does not exist, its line SHALL say the worktree is missing and point at `git paw doctor`. A git probe that fails SHALL render that field as unknown and SHALL NOT fail the start. The resume mode shown SHALL be derived from the same decision recovery uses to build the launch command. Starting a fresh session (no existing session) SHALL print no resume summary.

#### Scenario: Recovered session shows resume mode and work per agent

- **GIVEN** a stopped session with `feat/a` (claude, recorded session id `abc`) having 2 uncommitted files and 3 commits ahead, and `feat/b` (no session id) clean and 0 ahead
- **WHEN** the user runs `git paw start`
- **THEN** the output SHALL contain a line for `feat/a` naming `claude`, `resumes session abc`, 2 uncommitted, 3 ahead and its shortstat
- **AND** a line for `feat/b` naming `starts fresh`, 0 uncommitted and 0 ahead

#### Scenario: Paused session restart prints the summary

- **GIVEN** a paused session
- **WHEN** the user runs `git paw start`
- **THEN** the resume summary SHALL be printed before the session is reattached

#### Scenario: Reattach shows running agents

- **GIVEN** an active session with live agents, started from an interactive terminal
- **WHEN** the user runs `git paw start`
- **THEN** the summary SHALL mark each agent `running` before reattaching

#### Scenario: Missing worktree is flagged

- **GIVEN** a stopped session whose `feat/c` worktree directory was deleted by hand
- **WHEN** the user runs `git paw start`
- **THEN** the `feat/c` line SHALL say the worktree is missing and name `git paw doctor`

#### Scenario: Detached start prints the summary before the attach hint

- **GIVEN** a stopped session and a non-interactive invocation
- **WHEN** the user runs `git paw start`
- **THEN** the resume summary SHALL appear on stdout before the "Attach with" hint

#### Scenario: Fresh launch prints no summary

- **GIVEN** no session exists for the repository
- **WHEN** the user runs `git paw start --cli claude --branches feat/x`
- **THEN** no resume summary SHALL be printed

### Requirement: The session mode is read in either spelling

The session file's `mode` SHALL be read as coordinated mode when it holds `"coordinated"` or `"supervisor"`, and as bare mode when it holds `"bare"` or is absent. Until v1.0.0 git-paw SHALL keep writing `"supervisor"` for a coordinated session, so a session file it writes stays readable by releases that predate the `"coordinated"` spelling. Every consumer of the session mode — layout offsets, recovery, `add`, `remove`, status and the MCP session tools — SHALL behave identically for both spellings.

#### Scenario: Both spellings load as coordinated

- **GIVEN** two session files identical except that one has `"mode": "supervisor"` and the other `"mode": "coordinated"`
- **WHEN** both are loaded
- **THEN** both SHALL load as coordinated-mode sessions with equal fields

#### Scenario: A coordinated session is written with the compatible spelling

- **WHEN** a coordinated session is saved
- **THEN** its session file SHALL contain `"mode": "supervisor"`

#### Scenario: Recovery is unaffected by the spelling

- **GIVEN** a stopped coordinated session whose file says `"mode": "coordinated"`
- **WHEN** `git paw start` recovers it
- **THEN** it SHALL rebuild the coordinated layout exactly as for `"mode": "supervisor"`

### Requirement: Worktree entry records whether its conversation started

`WorktreeEntry` SHALL carry an optional `conversation_started` flag, omitted from the file when unset. It SHALL be set to false when git-paw assigns the entry a session id, and to true when git-paw submits that worker's first prompt into a ready pane. A session file without the field SHALL load with it unset, meaning unknown.

#### Scenario: Assignment records not started

- **GIVEN** `git paw start` launching `feat/x` with `claude`
- **WHEN** the session file is written before the boot prompt is submitted
- **THEN** the `feat/x` entry SHALL carry a `cli_session_id` and `conversation_started` false

#### Scenario: Submitting the first prompt records started

- **GIVEN** the `feat/x` pane passed its readiness gate
- **WHEN** git-paw submits its boot prompt
- **THEN** the saved entry SHALL carry `conversation_started` true

#### Scenario: Older files read as unknown

- **GIVEN** a session file whose entries have no `conversation_started` key
- **WHEN** it is loaded
- **THEN** loading SHALL succeed and every entry's flag SHALL be unset

### Requirement: Recovery decides from the CLI's answer, then the marker

For an entry with a session id and a resume template, recovery SHALL resume when the CLI family reports the conversation exists. It SHALL relaunch fresh when the family reports it absent and `conversation_started` is not true, or when the family cannot tell and `conversation_started` is false. In every other case it SHALL resume. This decision SHALL be a pure function of those facts, and the resume summary SHALL render it.

#### Scenario: Transcript absent relaunches fresh

- **GIVEN** a stopped session whose `claude` entry has id `abc`, `conversation_started` not true, and no Claude transcript `abc.jsonl` exists
- **WHEN** the user runs `git paw start` or `git paw start --unattended`
- **THEN** the pane command SHALL contain `--session-id` with a new id and SHALL NOT contain `--resume abc`

#### Scenario: A started conversation is resumed despite an absent transcript

- **GIVEN** a `claude` entry with id `abc`, `conversation_started` true, and no transcript `abc.jsonl` in any directory the family searches
- **WHEN** the session is recovered
- **THEN** the pane command SHALL contain `--resume abc`

#### Scenario: Unknown family uses the marker

- **GIVEN** an entry for a CLI that reports nothing about conversations, with a resume template, an id and `conversation_started` false
- **WHEN** the session is recovered
- **THEN** the worker SHALL be relaunched fresh

#### Scenario: Unknown everything resumes as before

- **GIVEN** such an entry with `conversation_started` unset
- **WHEN** the session is recovered
- **THEN** the pane command SHALL carry the resume arguments for its id

### Requirement: A fresh relaunch records a new session id

When recovery relaunches a worker fresh and its CLI has a session-id template, it SHALL assign a new session id and launch with the session-id arguments. It SHALL then record the new id and `conversation_started` false in the session file, replacing the old id. The old id SHALL NOT be reused.

#### Scenario: New id replaces the old one

- **GIVEN** a `claude` entry with id `abc`, `conversation_started` not true, whose conversation is absent
- **WHEN** the session is recovered
- **THEN** the saved entry SHALL carry a new id different from `abc`, and that id SHALL appear after `--session-id` in its pane command

### Requirement: A resume whose CLI exits falls back to a fresh launch once

After recovery relaunches a worker with resume arguments, git-paw SHALL gate its pane for readiness. When the pane is a bare shell because the CLI exited, git-paw SHALL relaunch it once fresh with a new session id, record that id, and print a warning naming the branch. A second exit SHALL be reported as the readiness gate reports it, without failing the recovery.

#### Scenario: "No conversation found" is recovered from

- **GIVEN** a recovered `claude` worker launched with `--resume abc` whose CLI exits immediately
- **WHEN** recovery gates its pane
- **THEN** the pane SHALL be relaunched with `--session-id <new id>`, the session file SHALL record the new id, and stderr SHALL name the branch

### Requirement: A worker relaunched fresh receives its launch prompt

When recovery relaunches a worker fresh, git-paw SHALL submit its launch prompt once its pane is ready: the held `pending_boot_prompt` when one exists, otherwise a prompt rebuilt from the boot block, the task prose of the entry's spec when it still resolves, and the worktree rule. A task-less worker in a bare session is the exception below. It SHALL NOT send the resume nudge to that worker.

#### Scenario: Fresh worker gets its boot prompt

- **GIVEN** a stopped coordinated or spec-driven session whose `feat/x` conversation never started and whose broker is enabled
- **WHEN** the session is recovered
- **THEN** the `feat/x` pane SHALL receive a prompt containing the boot block and the worktree rule, and no resume nudge

#### Scenario: A held prompt is submitted on recovery

- **GIVEN** an agent added to a paused session (prompt held) whose session was then stopped
- **WHEN** the session is recovered
- **THEN** the held prompt SHALL be submitted to that agent's pane and cleared from the session file

### Requirement: A resumed worker receives a resume nudge

When recovery relaunches a worker with resume arguments and its pane passes the readiness gate, git-paw SHALL submit one resume message: the bundled text by default, or `[workers] resume_message` when set. `[workers] resume_nudge = false` SHALL turn the message off. A paused restart and a reattach to an active session SHALL send no resume message.

#### Scenario: Attended recovery nudges resumed workers

- **GIVEN** a stopped session with two resumable workers and default config
- **WHEN** the user runs `git paw start`
- **THEN** each worker pane SHALL receive the resume message exactly once before the terminal attaches

#### Scenario: Unattended recovery nudges resumed workers

- **GIVEN** a stopped coordinated session with a resumable worker
- **WHEN** the user runs `git paw start --unattended`
- **THEN** the worker pane SHALL receive the resume message before the drive loop's first tick

#### Scenario: Custom message and opt-out

- **GIVEN** `[workers] resume_message = "carry on"`
- **WHEN** a session is recovered
- **THEN** resumed panes SHALL receive `carry on`
- **AND** with `[workers] resume_nudge = false` they SHALL receive nothing

#### Scenario: Paused restart sends no nudge

- **GIVEN** a paused session with live worker panes
- **WHEN** the user runs `git paw start`
- **THEN** no resume message SHALL be typed into any worker pane

### Requirement: Recovery messages reach only a ready pane

Recovery SHALL submit a resume message or launch prompt only to a pane resolved live as owned by the worker's worktree and passing the readiness gate; a pane the gate gave up on that still shows a bare shell SHALL count as blocked, since each line typed there would run as a shell command. A pane that cannot be resolved, or stays blocked, SHALL get nothing and SHALL be reported in one warning; the recovery SHALL NOT fail. A launch prompt that was not delivered SHALL stay held in the session file.

#### Scenario: A blocked pane is warned about, not typed into

- **GIVEN** a recovered worker whose pane stays at a CLI dialog the gate cannot answer
- **WHEN** recovery tries to deliver its message
- **THEN** nothing SHALL be typed into that pane, stderr SHALL name its branch, and `git paw start` SHALL still succeed

### Requirement: A recorded session id that is not a plain id is never placed in a pane command

Recovery SHALL treat a recorded `cli_session_id` that is not a plain id (ASCII letters, digits and `-`) as no id, so an edited session file cannot place shell text in a pane command.

#### Scenario: An id that is not a plain id is not resumed

- **GIVEN** an entry whose `cli_session_id` is `x; touch /tmp/pwned`
- **WHEN** the session is recovered
- **THEN** the pane command SHALL carry no resume arguments and SHALL NOT contain that id

### Requirement: A task-less worker in a bare session is pre-filled on recovery

When recovery relaunches fresh a worker of a bare session that has no spec and no held prompt, git-paw SHALL pre-fill the boot block and the worktree rule and leave them unsubmitted, as a plain `git paw start` does, since that worker's task is the human's to type.

#### Scenario: A task-less bare worker is pre-filled, not started

- **GIVEN** a stopped bare session whose `feat/x` entry has no spec and no held prompt, relaunched fresh
- **WHEN** the session is recovered
- **THEN** the `feat/x` composer SHALL hold the boot block and the worktree rule, unsubmitted

### Requirement: Session records its agent-grid settings

The `Session` struct SHALL include an optional field `grid` recording the agent-grid settings (`max_agents`, `agents_per_row`) the session was launched with, annotated `#[serde(default, skip_serializing_if = "Option::is_none")]` so earlier session files load unchanged; every launch SHALL write it. A session without it SHALL read as the defaults (25 agents, 5 per row), and within a recorded `grid` a missing key SHALL read as its default and a `0` as 1.

#### Scenario: A launch records the grid settings

- **GIVEN** `git paw start --max-agents 12` with `[layout] agents_per_row = 3`
- **WHEN** the session state is saved
- **THEN** the session file SHALL contain `"grid": {"max_agents": 12, "agents_per_row": 3}`

#### Scenario: Earlier session files read as the defaults

- **GIVEN** a session file written before this field existed
- **WHEN** it is loaded
- **THEN** loading SHALL succeed and the session's grid settings SHALL be 25 agents and 5 per row

#### Scenario: A partial or zeroed grid still loads

- **GIVEN** a session file whose `grid` object omits `max_agents` and sets `agents_per_row` to `0`
- **WHEN** it is loaded
- **THEN** loading SHALL succeed with `max_agents` 25 and `agents_per_row` 1

### Requirement: Session records headless orchestrator invocations

When the drive loop starts a headless orchestrator invocation, it SHALL append a record to the session file through the session lock, carrying its CLI id and the CLI session id assigned to it (none when the CLI has no session-id template). The list SHALL be an additive field with `#[serde(default, skip_serializing_if = "Vec::is_empty")]`. The list SHALL survive restart from pause and recovery and SHALL be deleted with the session. An invocation without a session id SHALL count as unknown usage.

#### Scenario: An invocation is recorded at spawn

- **GIVEN** an unattended drive loop whose orchestrator CLI has a session-id template
- **WHEN** it starts a headless invocation
- **THEN** the session file SHALL list that invocation with its CLI id and assigned session id before the invocation exits

#### Scenario: Earlier session files load unchanged

- **GIVEN** a session file written before this field existed
- **WHEN** it is loaded
- **THEN** loading SHALL succeed with an empty invocation list
- **AND** saving it back SHALL produce no invocation field

#### Scenario: A session without invocations serializes as before

- **GIVEN** a session that records no headless orchestrator invocation
- **WHEN** it is saved
- **THEN** the session file SHALL contain no invocation field

#### Scenario: The list survives restart and recovery and goes with the session

- **GIVEN** a session that records two headless orchestrator invocations
- **WHEN** it is restarted from pause, or recovered
- **THEN** the session file SHALL still list both invocations
- **AND** when the session is deleted, its invocation list SHALL be deleted with it

#### Scenario: An invocation without a session id counts as unknown

- **GIVEN** an orchestrator CLI with no session-id template
- **WHEN** the drive loop starts a headless invocation
- **THEN** the session file SHALL record it with its CLI id and no session id
- **AND** usage readers SHALL report it as one invocation with unknown usage

### Requirement: Status JSON reports orchestrator invocation usage

`git paw status --json` SHALL include a top-level `orchestrator_usage` field: `null` when the session records no headless orchestrator invocation, otherwise an object carrying the number of recorded invocations, their summed known token totals and cost (`null` unless every known invocation reports cost, as in `usage_total`), and the number whose usage is unknown, from the query each worktree's `usage` uses. `usage_total` SHALL keep covering workers only.

#### Scenario: Recorded invocations are summed

- **GIVEN** a session recording two invocations with known usage of 30 in / 5 out and 10 in / 5 out
- **WHEN** `git paw status --json` is run
- **THEN** `orchestrator_usage` SHALL report 2 invocations, 40 input and 10 output tokens, and 0 unknown
- **AND** `usage_total` SHALL be unchanged by them

#### Scenario: No invocations yields null

- **GIVEN** a session recording no invocation
- **WHEN** `git paw status --json` is run
- **THEN** `orchestrator_usage` SHALL be `null`

#### Scenario: Human-readable status is unchanged by invocation usage

- **GIVEN** a session recording two headless orchestrator invocations
- **WHEN** `git paw status` is run without `--json`
- **THEN** its output SHALL be the same as for the session without those invocations

### Requirement: Status shows each agent's broker-reported state

When the session's broker answers, `git paw status` SHALL show three things on each worktree line: the agent's broker-reported phase (or its status when it reports no phase), how long ago it last reported, and its pane index. The broker request SHALL use the bounded HTTP timeout. When the broker does not answer, the human worktree lines SHALL be printed exactly as they were before this requirement.

#### Scenario: A live broker adds the agent state

- **GIVEN** an active session whose broker reports agent `feat-a` with status `working` and phase `running tests`, last seen 40 seconds ago, in pane 1
- **WHEN** `git paw status` is run
- **THEN** the `feat/a` worktree line SHALL contain `running tests`, `40s ago` and pane `1`

#### Scenario: An agent with no phase shows its status

- **GIVEN** an active session whose broker reports agent `feat-a` with status `working` and no phase
- **WHEN** `git paw status` is run
- **THEN** the `feat/a` worktree line SHALL contain `working`

#### Scenario: An unreachable broker leaves the lines unchanged

- **GIVEN** an active session whose broker does not answer
- **WHEN** `git paw status` and `git paw status --json` are run
- **THEN** the human worktree lines SHALL be identical to the output before this requirement
- **AND** every worktree object SHALL contain `"agent": null`

### Requirement: Status JSON carries each agent's broker-reported state

`git paw status --json` SHALL add an `agent` field to each worktree object. The field SHALL be an object with `status`, `phase` (or `null`), `last_seen_seconds` and `pane_index` (or `null` when the pane cannot be resolved), or `null` when the broker has no record of that agent or does not answer.

#### Scenario: JSON carries the agent object

- **GIVEN** an active session whose broker reports agent `feat-a` with status `working` and phase `running tests`, last seen 40 seconds ago, in pane 1
- **WHEN** `git paw status --json` is run
- **THEN** the `feat/a` worktree object SHALL contain `agent` with `status` `working`, `phase` `running tests`, `last_seen_seconds` 40 and `pane_index` 1

#### Scenario: An agent the broker does not know is null

- **GIVEN** an active session whose broker answers but has no record of agent `feat-b`
- **WHEN** `git paw status --json` is run
- **THEN** the `feat/b` worktree object SHALL contain `"agent": null`

#### Scenario: An unresolved pane is null

- **GIVEN** an active session whose broker reports agent `feat-a` whose pane cannot be resolved
- **WHEN** `git paw status --json` is run
- **THEN** the `feat/a` worktree object's `agent` SHALL have `pane_index` `null`

### Requirement: Session records its dashboard pane and pane layout

The `Session` struct SHALL include an optional field `dashboard_pane: Option<u32>` holding the dashboard pane's index within the tmux session. The field SHALL use `#[serde(default, skip_serializing_if = "Option::is_none")]` so sessions saved without it load with `None`. Every start flow that creates a dashboard pane SHALL populate the field with `Some(0)`, in bare and coordinated sessions alike. A start flow that creates no dashboard pane SHALL leave it absent, including when the broker runs.

#### Scenario: Dashboard pane index round-trips

- **GIVEN** a `Session` with `dashboard_pane = Some(0)` saved to disk
- **WHEN** the session is loaded back
- **THEN** `dashboard_pane` SHALL be `Some(0)`

#### Scenario: Session without dashboard_pane defaults to None on load

- **GIVEN** a session JSON file with no `dashboard_pane` field
- **WHEN** the session is loaded
- **THEN** `dashboard_pane` SHALL be `None`

#### Scenario: Dashboard pane field is omitted when None

- **GIVEN** a `Session` with `dashboard_pane = None`
- **WHEN** `save_session()` is called and the JSON file is inspected
- **THEN** the JSON SHALL NOT contain a `dashboard_pane` field

#### Scenario: A launch with a dashboard records it at pane 0

- **GIVEN** `[broker] enabled = true`, `[dashboard] enabled = true` and a coordinated launch
- **WHEN** the session state is saved
- **THEN** `dashboard_pane` SHALL be `Some(0)`
- **AND** the first recorded coding agent's `pane_index` in the per-repo discovery file SHALL be `1`

#### Scenario: A version-1 coordinated broker config still records the dashboard at pane 0

- **GIVEN** a config with no `version`, `[broker] enabled = true` and `[supervisor] enabled = true`, and a coordinated launch
- **WHEN** the session state is saved
- **THEN** `dashboard_pane` SHALL be `Some(0)`, the version-1 config implying the dashboard

#### Scenario: A broker-less coordinated start records no dashboard

- **GIVEN** a coordinated launch whose session runs no broker
- **WHEN** the session state is saved
- **THEN** `dashboard_pane` SHALL be absent and the first recorded coding agent's `pane_index` SHALL be `0`

#### Scenario: A broker session without a dashboard starts agents at pane 0

- **GIVEN** `[broker] enabled = true` and no dashboard enabled
- **WHEN** the session state is saved
- **THEN** `dashboard_pane` SHALL be absent and the session SHALL record its pane layout
- **AND** the first recorded coding agent's `pane_index` SHALL be `0`

### Requirement: A session has a dashboard when its records say so

A session SHALL be treated as *having a dashboard* when it records `dashboard_pane`, or when it records no pane layout (it was saved before the layout record existed) and it recorded a broker. Otherwise it SHALL be treated as having no dashboard.

#### Scenario: A session saved before the layout record keeps its implied dashboard

- **GIVEN** a saved bare session with `broker_port = Some(9119)`, no `dashboard_pane` and no layout record
- **WHEN** `git paw status` resolves its agent panes
- **THEN** it SHALL treat pane 0 as the dashboard and pane 1 as the first coding-agent pane

#### Scenario: A recorded layout without a dashboard pane means no dashboard

- **GIVEN** a saved session with `broker_port = Some(9119)`, a recorded pane layout and no `dashboard_pane`
- **WHEN** `git paw status` resolves its agent panes
- **THEN** it SHALL treat the session as having no dashboard and pane 0 as the first coding-agent pane

### Requirement: Pane-index consumers read the recorded dashboard pane

Consumers needing the first coding-agent or dashboard pane index SHALL derive them from the session's records, reading the RECORDED `dashboard_pane`. Those consumers are `status`, `stop`, `pause`, restart from pause, `add`, `remove`, liveness, recovery, and the keystroke senders: the drive loop's sweep (nudge, stale-input and buffered-input submit keystrokes) and `sweep.sh approve`, through the discovery roster it reads. No consumer SHALL derive the index from the broker fields alone.

#### Scenario: Every consumer resolves the same first agent pane

- **GIVEN** a live saved session with `dashboard_pane = Some(0)` and a recorded pane layout
- **WHEN** `status`, `stop`, `pause`, `add`, `remove`, the drive loop's sweep or `sweep.sh approve` resolves the session's agent panes
- **THEN** each SHALL treat pane 0 as the dashboard and pane 1 as the first coding-agent pane

#### Scenario: Broker fields alone do not place a dashboard

- **GIVEN** a live saved session with `broker_port = Some(9119)`, a recorded pane layout and no `dashboard_pane`
- **WHEN** the drive loop's sweep sends its nudge keystrokes
- **THEN** it SHALL treat pane 0 as a coding agent and SHALL NOT skip it as a dashboard

### Requirement: Pane indices follow the recorded dashboard pane

When `dashboard_pane` is `Some(n)`, the dashboard SHALL be pane `n` and the first coding agent pane `n + 1`. When it is absent and the session records its pane layout, the session has no dashboard and the first coding agent SHALL be pane `0`. A session saved by a pre-relocation binary with `dashboard_pane = Some(1)` (orchestrator pane at 0, dashboard at 1, agents from 2) therefore keeps resolving its agent panes from index 2 while it is still alive after an upgrade.

#### Scenario: A pre-relocation live session keeps its agent offset

- **GIVEN** a saved session with `mode = Coordinated`, `dashboard_pane = Some(1)` and broker enabled
- **WHEN** `git paw status` resolves the session's agent panes
- **THEN** it SHALL treat pane 2 as the first coding-agent pane
- **AND** neither the drive loop's sweep nor `sweep.sh approve` SHALL treat pane 0 or pane 1 of that session as a coding agent

### Requirement: Sessions without dashboard or layout records follow the earlier pane rules

When the session records neither `dashboard_pane` nor a pane layout, the earlier (pre-relocation) rules SHALL apply, so live sessions saved by older binaries keep resolving: a coordinated session's coding agents start at pane 2, a bare session's at pane 1 when it recorded a broker and pane 0 when it did not, and the dashboard index defaults to `0` for pause and restart from pause. `SessionMode` SHALL be consulted only in this case.

#### Scenario: A session without dashboard_pane follows the earlier rules

- **GIVEN** a live saved session with `mode = Coordinated`, `dashboard_pane = None`, no layout record and no broker (a broker-less coordinated session from a pre-relocation binary)
- **WHEN** `git paw status` resolves the session's agent panes
- **THEN** it SHALL treat pane 2 as the first coding-agent pane
- **AND** a saved bare session with `dashboard_pane = None` and no layout record SHALL resolve its first coding agent at pane 1 when it recorded a broker and at pane 0 when it did not

#### Scenario: Pause of an older session targets pane 0 as the dashboard

- **GIVEN** a live saved session with a broker, `dashboard_pane = None` and no layout record
- **WHEN** `git paw pause` runs
- **THEN** it SHALL treat pane 0 as the dashboard pane

#### Scenario: SessionMode is ignored once a record exists

- **GIVEN** a saved session with `mode = Coordinated`, no `dashboard_pane` and a recorded pane layout
- **WHEN** `git paw status` resolves the session's agent panes
- **THEN** it SHALL treat pane 0 as the first coding-agent pane, not pane 2

### Requirement: git paw forget drops a stopped session that records no agents

`git paw forget` SHALL drop the current repository's session record when the session records no agents and the liveness probe confirms its terminal session is gone, whatever its receipt says. It SHALL remove the session file, the discovery file, the broker log, the AGENTS.md boot block and the post-rewrite hook, as purge does. It SHALL NOT delete a worktree or branch, nor signal a process.

#### Scenario: A stopped empty session is forgotten

- **GIVEN** a stopped session `paw-x` in the current repository whose roster lists no agents
- **WHEN** the user runs `git paw forget`
- **THEN** `paw-x`'s session file and per-repo discovery file SHALL no longer exist
- **AND** the output SHALL name `paw-x`
- **AND** the command SHALL exit 0

#### Scenario: Forget leaves branches and worktrees alone

- **GIVEN** a stopped session that records no agents, and a branch and a worktree that an earlier `git paw remove` kept
- **WHEN** the user runs `git paw forget`
- **THEN** that branch and that worktree SHALL be unchanged

#### Scenario: Forget with no session exits cleanly

- **GIVEN** the current repository has no session
- **WHEN** the user runs `git paw forget`
- **THEN** the command SHALL exit 0 with a message that there is no session to forget

#### Scenario: Forget touches only the current repository

- **GIVEN** a stopped empty session in the current repository and one in another repository
- **WHEN** the user runs `git paw forget`
- **THEN** only the current repository's session SHALL be dropped

### Requirement: git paw forget refuses a running session or one that records agents

`git paw forget` SHALL change nothing and exit non-zero when its terminal session is alive, when its liveness cannot be confirmed, or when it still records an agent. A refusal of a running session SHALL name `git paw stop`. A refusal over agents SHALL list each recorded branch with `git paw remove <branch>`.

#### Scenario: A running session is refused

- **GIVEN** an active session in the current repository that records no agents
- **WHEN** the user runs `git paw forget`
- **THEN** the session file SHALL be unchanged
- **AND** the command SHALL exit non-zero with a message naming `git paw stop`

#### Scenario: A stopped session with agents is refused

- **GIVEN** a stopped session whose roster lists `feat/a` and `feat/b`
- **WHEN** the user runs `git paw forget`
- **THEN** the session file and both worktrees SHALL be unchanged
- **AND** the command SHALL exit non-zero with a message naming `git paw remove feat/a` and `git paw remove feat/b`

#### Scenario: Unknown liveness is refused

- **GIVEN** a session whose terminal liveness cannot be confirmed, for example because the `tmux` binary is unavailable
- **WHEN** the user runs `git paw forget`
- **THEN** the session file SHALL be unchanged
- **AND** the command SHALL exit non-zero
