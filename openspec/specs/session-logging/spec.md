# session-logging Specification

## Purpose
Record each run of a session in its own per-run record under `.git-paw/logs/` (a manifest of the session's agents, the broker's event log and, when enabled, each coding agent's raw terminal capture), keep those records owner-only and bounded by retention, and replay them: by default as one session timeline built from the broker events, the agents' commits and their CLI transcripts (human-readable or `--json`), with `--raw` writing one agent's capture unchanged and `--list` enumerating records, legacy per-branch logs included.

## Requirements

### Requirement: Create session log directory

The system SHALL create a per-run **session record** directory at
`.git-paw/logs/<session-name>-<started>/` when a session is launched fresh with logging enabled,
where `<started>` is the session's `created_at` timestamp in UTC formatted `YYYYMMDDTHHMMSSZ`. The
record directory SHALL be derived from the saved session's name and creation time alone, so a
recovery, a restart from pause and a hot-attach of the same session SHALL reuse it, and a fresh
launch after `purge` SHALL start a new one. The record directory SHALL be created with owner-only
permissions (mode `0700`). Every per-agent file path in this capability is relative to the record
directory.

#### Scenario: Log directory created on launch
- **GIVEN** `[logging] enabled = true`
- **WHEN** session `paw-myproject` is launched fresh and its `created_at` is `2026-10-18T09:15:00Z`
- **THEN** `.git-paw/logs/paw-myproject-20261018T091500Z/` SHALL be created
- **AND** its permission bits SHALL be `0700`

Test: `tests/session_logging_capture_integration.rs::logging_enabled_bare_start_creates_per_branch_logs`

#### Scenario: Recovery reuses the record
- **GIVEN** a stopped session whose record directory exists
- **WHEN** the session is recovered by `git paw start`
- **THEN** no new record directory SHALL be created
- **AND** capture SHALL continue into the existing record directory

Test: `tests/session_logging_capture_integration.rs::capture_follows_hot_attach_and_recovery_into_the_same_record`

#### Scenario: Fresh launch after purge starts a new record
- **GIVEN** a record directory left by an earlier, purged run of the same repository
- **WHEN** the repository is launched fresh again
- **THEN** a second record directory named with the new start time SHALL be created
- **AND** the earlier record directory SHALL be left unchanged

Test: `logging::record::tests::record_names_round_trip`

#### Scenario: Log directory already exists
- **WHEN** the record directory for the session already exists
- **THEN** it SHALL be reused without error

Test: `logging::private::tests::existing_directory_is_reused`

#### Scenario: Logging disabled
- **WHEN** a session is launched with `[logging] enabled = false` or no `[logging]` section
- **THEN** no directory SHALL be created under `.git-paw/logs/`

Test: `tests/session_logging_capture_integration.rs::only_coding_agent_panes_stream_and_only_when_capture_is_on`

### Requirement: Derive log file path per pane

The system SHALL derive each coding agent's capture file path in the session record from the agent's
branch name, sanitized for filesystem safety by replacing `/` with `--`, with the `.cast` extension.
Capture files named `<sanitized-branch>.log` in records written before timed capture SHALL remain
readable.

#### Scenario: Simple branch name
- **WHEN** a coding agent is assigned branch `add-auth`
- **THEN** its capture path SHALL be `.git-paw/logs/<record>/add-auth.cast`

#### Scenario: Branch name with slashes
- **WHEN** a coding agent is assigned branch `feat/add-auth`
- **THEN** its capture path SHALL be `.git-paw/logs/<record>/feat--add-auth.cast`

#### Scenario: Branch name with multiple slashes
- **WHEN** a coding agent is assigned branch `feat/auth/jwt`
- **THEN** its capture path SHALL be `.git-paw/logs/<record>/feat--auth--jwt.cast`

### Requirement: Attach pipe-pane to capture output

The system SHALL stream each coding agent's terminal output into that agent's capture file in the
session record on **every** path that creates a coding-agent surface: a fresh launch in any launch
mode, a hot-attach through `git paw add`, and a session recovery. Capture SHALL be attached through
the terminal backend's output-stream operation; the tmux backend realizes it with
`pipe-pane -o` (see `tmux-orchestration`). Surfaces that do not run a coding agent (the dashboard,
the broker host) SHALL NOT be captured. No output stream SHALL be attached when logging is disabled
or when `[logging] capture_terminal = false`.

#### Scenario: pipe-pane attached when logging enabled
- **GIVEN** `[logging] enabled = true` and a bare `git paw start` with branches `feat/a` and `feat/b`
- **WHEN** the session is launched
- **THEN** each of the two coding-agent surfaces SHALL have an active output stream
- **AND** the capture files for `feat/a` and `feat/b` SHALL exist in the record directory

Test: `tests/session_logging_capture_integration.rs::logging_enabled_bare_start_creates_per_branch_logs`

#### Scenario: Capture attached on hot-attach
- **GIVEN** a running session with logging enabled
- **WHEN** `git paw add feat/c` attaches a new coding agent
- **THEN** the new surface SHALL have an active output stream into the `feat/c` capture file

Test: `tests/session_logging_capture_integration.rs::capture_follows_hot_attach_and_recovery_into_the_same_record`

#### Scenario: Capture attached on recovery
- **GIVEN** a stopped session with logging enabled whose `feat/a` capture file already has content
- **WHEN** the session is recovered
- **THEN** every recreated coding-agent surface SHALL have an active output stream
- **AND** the existing content of the `feat/a` capture file SHALL be preserved, with new output appended after it

Test: `tests/session_logging_capture_integration.rs::capture_follows_hot_attach_and_recovery_into_the_same_record`

#### Scenario: Non-agent surfaces are not captured
- **GIVEN** a session with the broker enabled and logging enabled
- **WHEN** the session is launched
- **THEN** the dashboard surface SHALL have no output stream attached

Test: `tests/session_logging_capture_integration.rs::only_coding_agent_panes_stream_and_only_when_capture_is_on`

#### Scenario: pipe-pane not attached when logging disabled
- **WHEN** logging is disabled
- **THEN** no output stream SHALL be attached to any surface

Test: `tests/session_logging_capture_integration.rs::only_coding_agent_panes_stream_and_only_when_capture_is_on`

#### Scenario: Not attached when terminal capture is turned off
- **GIVEN** `[logging] enabled = true` and `capture_terminal = false`
- **WHEN** a session is launched
- **THEN** no output stream SHALL be attached
- **AND** the record directory and its manifest SHALL still be written

Test: `tests/session_logging_capture_integration.rs::only_coding_agent_panes_stream_and_only_when_capture_is_on`

### Requirement: Log files contain raw terminal output

Capture files SHALL be asciinema v2 recordings of the raw terminal output, escape sequences
included, with timing. The first line SHALL be a JSON object with `version` `2`, `width`, `height`
and `timestamp` (Unix seconds at recording start). Each subsequent line SHALL be an output event
`[elapsed, "o", data]`, one per chunk read from the surface's output stream, where `elapsed` is the
seconds since `timestamp` and is non-decreasing. `data` is the chunk as a UTF-8 string. A multi-byte
UTF-8 character split across two reads SHALL be emitted whole in the later event, and byte
sequences that are not valid UTF-8 SHALL be replaced with U+FFFD. No stripping or reformatting of
the output SHALL be applied at capture time.

#### Scenario: Header written first
- **WHEN** a recording starts for a surface of 120 columns by 40 rows
- **THEN** the capture file's first line SHALL be a JSON object with `version` `2`, `width` `120` and `height` `40` and a `timestamp`

#### Scenario: Log contains ANSI codes
- **WHEN** the agent CLI writes `\x1b[31mred text\x1b[0m`
- **THEN** the concatenated `data` of the output events SHALL contain `\x1b[31mred text\x1b[0m` exactly

#### Scenario: Split UTF-8 character emitted whole
- **WHEN** the two bytes of `é` arrive in two separate reads
- **THEN** no event's `data` SHALL contain a replacement character
- **AND** the event that holds the second byte's read SHALL contain `é`

#### Scenario: Elapsed time is non-decreasing
- **WHEN** a recording holds several output events
- **THEN** each event's `elapsed` SHALL be greater than or equal to the previous event's

### Requirement: List available log sessions (library API)

The system SHALL enumerate the session records under `.git-paw/logs/`, returning for each its
directory name, its session name, its start time, and whether it is a legacy record. A per-run
record's session name and start time SHALL be parsed from its `<session-name>-<YYYYMMDDTHHMMSSZ>`
name. Any other directory SHALL be reported as a legacy record whose session name is the directory
name and whose start time is the directory's modification time. Records SHALL be returned newest
first.

#### Scenario: Multiple sessions logged
- **WHEN** the records are listed and `.git-paw/logs/` contains `paw-myproject-20261018T091500Z` and `paw-myproject-20261017T080000Z`
- **THEN** both SHALL be returned, `paw-myproject-20261018T091500Z` first
- **AND** each SHALL report session name `paw-myproject`

Test: `logging::record::tests::multiple_sessions_logged_are_listed_newest_first`

#### Scenario: Legacy record recognized
- **WHEN** the records are listed and `.git-paw/logs/` contains a directory `paw-other` holding only `.log` files
- **THEN** `paw-other` SHALL be returned as a legacy record with session name `paw-other`

Test: `logging::record::tests::legacy_record_is_recognized`

#### Scenario: No log sessions
- **WHEN** the records are listed and `.git-paw/logs/` is empty
- **THEN** an empty list SHALL be returned

Test: `logging::record::tests::no_records_is_an_empty_list`

#### Scenario: Logs directory does not exist
- **WHEN** the records are listed and `.git-paw/logs/` does not exist
- **THEN** an empty list SHALL be returned (not an error)

Test: `logging::record::tests::no_records_is_an_empty_list`

### Requirement: List logs for a session

The system SHALL enumerate the capture files within a session record, both `.cast` recordings and
legacy `.log` captures, returning one `LogEntry` per file with its branch name, its path and whether
it is timed.

#### Scenario: Session with multiple logs
- **WHEN** the captures of a record holding three `.cast` files are listed
- **THEN** three `LogEntry` items SHALL be returned, each marked timed

#### Scenario: Legacy record
- **WHEN** the captures of a legacy record holding two `.log` files are listed
- **THEN** two `LogEntry` items SHALL be returned, each marked not timed

#### Scenario: Session directory empty
- **WHEN** the captures of a record with no capture files are listed
- **THEN** an empty list SHALL be returned

#### Scenario: Session directory does not exist
- **WHEN** the captures of a nonexistent record are listed
- **THEN** `PawError::SessionError` mentioning the record name SHALL be returned

### Requirement: LogEntry derives branch from filename

The `LogEntry.branch` SHALL reverse the filename sanitization to recover the original branch name,
removing a `.cast` or `.log` extension.

#### Scenario: Simple log filename
- **WHEN** a capture file is named `add-auth.log`
- **THEN** `LogEntry.branch` SHALL be `"add-auth"`

#### Scenario: Sanitized log filename
- **WHEN** a log file is named `feat--add-auth.log`
- **THEN** `LogEntry.branch` SHALL be `"feat/add-auth"`

#### Scenario: Sanitized cast filename
- **WHEN** a capture file is named `feat--add-auth.cast`
- **THEN** `LogEntry.branch` SHALL be `"feat/add-auth"`

### Requirement: List available log sessions (replay --list output)

The system SHALL display the available session records, newest first, when `--list` is passed:
each record's name and start time, its agents (agent id, branch, CLI), and which sources it holds
(manifest, broker events, terminal capture). A legacy record SHALL be marked as legacy and list the
branches derived from its capture filenames. With `--json`, the same listing SHALL be printed as one
JSON document carrying `schema_version` (`1`), under the `cli-machine-output` contract.

#### Scenario: Sessions available
- **WHEN** `git paw replay --list` is run and two session records exist
- **THEN** stdout SHALL list both, newest first, each with its start time, its agents and its available sources

#### Scenario: Legacy record marked
- **WHEN** `git paw replay --list` is run and `.git-paw/logs/paw-other/` holds only `feat--a.log`
- **THEN** `paw-other` SHALL be listed as legacy with branch `feat/a`

#### Scenario: Listing as JSON
- **WHEN** `git paw replay --list --json` is run and two session records exist
- **THEN** stdout SHALL be one JSON document with `schema_version` `1` listing both records with the same fields as the text listing

#### Scenario: No sessions available
- **WHEN** `git paw replay --list` is run and no session records exist
- **THEN** stdout SHALL display a message indicating no session records are available

### Requirement: Default to most recent session

When `--session` is not specified, the system SHALL replay the most recent session record. A
`--session <value>` SHALL select the record whose directory name equals the value. When no record
has that name, it SHALL select the most recent record of the session whose name equals the value.

#### Scenario: Most recent session selected
- **WHEN** `git paw replay` is run without `--session` and several records exist
- **THEN** the timeline SHALL be built from the record with the most recent start time

#### Scenario: Explicit session
- **WHEN** `git paw replay --session paw-myproject-20261017T080000Z` is run
- **THEN** the timeline SHALL be built from that record

#### Scenario: Session name selects its latest record
- **WHEN** `git paw replay --session paw-myproject` is run and `paw-myproject` has records from two runs
- **THEN** the timeline SHALL be built from the newer of the two

#### Scenario: Specified session does not exist
- **WHEN** `--session nonexistent` is passed and no record or session matches it
- **THEN** the system SHALL return an error mentioning `nonexistent` and suggesting `--list`

### Requirement: Fuzzy branch matching

The system SHALL match the `<agent>` argument against each recorded agent's branch name, its agent
id, and its sanitized capture-file stem. A partial name SHALL NOT match.

#### Scenario: Match by original branch name
- **WHEN** `git paw replay feat/add-auth` is run and the record lists branch `feat/add-auth`
- **THEN** the timeline SHALL be filtered to that agent

#### Scenario: Match by agent id
- **WHEN** `git paw replay feat-add-auth` is run
- **THEN** the timeline SHALL be filtered to the agent whose agent id is `feat-add-auth`

#### Scenario: Match by sanitized name
- **WHEN** `git paw replay feat--add-auth` is run
- **THEN** the timeline SHALL be filtered to the agent whose capture-file stem is `feat--add-auth`

#### Scenario: No matching branch
- **WHEN** `git paw replay nonexistent` is run and no agent matches
- **THEN** the system SHALL return an error listing the record's agents

### Requirement: ANSI stripping correctness

The terminal-text sanitizer SHALL remove all CSI sequences (starting with `\x1b[`) and OSC
sequences (`\x1b]...\x07` and `\x1b]...\x1b\\`) and SHALL replace every remaining control character
(C0, DEL and C1, including a lone ESC, carriage return, line feed and tab) with a space, preserving
all other content. Every piece of untrusted text the timeline prints — broker message text, commit
subjects, transcript text — SHALL pass through this sanitizer before it is written in text output.

#### Scenario: Plain text passes through unchanged
- **WHEN** content has no escape sequences or control characters
- **THEN** the sanitized output SHALL be identical to the input

#### Scenario: Multiple sequences in one line
- **WHEN** a line contains `\x1b[1m\x1b[31mBold Red\x1b[0m Normal`
- **THEN** the sanitized output SHALL be `Bold Red Normal`

#### Scenario: OSC sequences stripped
- **WHEN** the content contains `\x1b]0;window title\x07` or `\x1b]8;;https://example.com\x1b\\`
- **THEN** the sanitized output SHALL not contain those sequences

#### Scenario: Incomplete escape sequence at end of input
- **WHEN** content ends with `\x1b[` (incomplete CSI)
- **THEN** the incomplete sequence SHALL be removed without error

#### Scenario: Control characters neutralised
- **WHEN** content is `line one\nline\rtwo\x07`
- **THEN** the sanitized output SHALL contain no control character

#### Scenario: Hostile broker text cannot reach the terminal
- **GIVEN** a recorded `agent.status` whose message contains the clipboard-write sequence `\x1b]52;c;ZXZpbA==\x07`
- **WHEN** the timeline is printed as text
- **THEN** stdout SHALL contain no ESC byte

### Requirement: Handle missing or empty logs

The system SHALL handle missing and sparse records gracefully. A record whose manifest lists agents
but which holds no broker events, no commits and no transcripts SHALL still produce a timeline of its
session and agent entries. When the selected agent's terminal capture exists but holds no output,
`--raw` SHALL print nothing and succeed. When `.git-paw/logs/` does not exist, the system SHALL
return an error suggesting that logging may not be enabled.

#### Scenario: Log file is empty
- **GIVEN** a record whose terminal capture for `feat/a` exists but holds no output
- **WHEN** `git paw replay feat/a --raw` is run
- **THEN** nothing SHALL be printed and the command SHALL succeed

#### Scenario: Sparse record
- **GIVEN** a record with a manifest listing two agents, no `events.jsonl`, no commits and no transcript source
- **WHEN** `git paw replay` is run
- **THEN** the timeline SHALL show the session start and both agents' attach entries
- **AND** the command SHALL succeed

#### Scenario: No logs directory
- **WHEN** `git paw replay` is run and `.git-paw/logs/` does not exist
- **THEN** the system SHALL return an error suggesting logging may not be enabled

### Requirement: Session record manifest

Every session record SHALL hold a `manifest.json` carrying `version` (`1`), `session`,
`repo_path`, `started_at`, optional `ended_at`, and one entry per coding agent with `agent_id`,
`branch`, `cli`, optional `cli_session_id`, `worktree_path`, `start_commit`, `attached_at`, optional
`detached_at` and optional `end_commit`. A manifest SHALL load with optional fields absent and
unknown fields ignored.

#### Scenario: Manifest with absent optional fields loads
- **GIVEN** a `manifest.json` with `version` `1` and no `ended_at`, `detached_at`, `end_commit` or `cli_session_id`
- **WHEN** it is loaded
- **THEN** loading SHALL succeed with those fields absent

Test: `logging::manifest::tests::manifest_with_absent_optional_fields_loads`

### Requirement: Session record manifest lifecycle

The manifest SHALL be written at fresh launch and updated when an agent is hot-attached or removed
and when the session is purged. `start_commit` SHALL be the agent worktree's `HEAD` when the agent
is attached; `end_commit` SHALL be the agent branch's tip when the agent is detached. Each write
SHALL replace the file atomically (write to a temporary file in the record, then rename).

#### Scenario: Manifest written at fresh launch
- **GIVEN** logging enabled and a fresh launch of branches `feat/a` (CLI `claude`) and `feat/b` (CLI `codex`)
- **WHEN** the session is launched
- **THEN** `manifest.json` SHALL contain `version` `1`, the session name, the start time, and two agent entries
- **AND** each entry's `start_commit` SHALL equal that worktree's `HEAD` at attach time
- **AND** the `feat/a` entry SHALL carry the `cli_session_id` recorded for it and the `feat/b` entry SHALL omit it

Test: `logging::session_record::tests::manifest_written_at_fresh_launch`

#### Scenario: Hot-attach appends an entry
- **GIVEN** a running session with logging enabled and two agents in its manifest
- **WHEN** `git paw add feat/c` attaches a third agent
- **THEN** the manifest SHALL contain three agent entries, the new one with its own `start_commit` and `attached_at`

Test: `logging::session_record::tests::agent_lifecycle_is_recorded`

#### Scenario: Remove records the end of an agent
- **GIVEN** a session whose manifest lists agent `feat/b`
- **WHEN** `git paw remove feat/b` detaches it
- **THEN** the `feat/b` entry SHALL carry `detached_at` and an `end_commit` equal to the `feat/b` tip before any branch deletion

Test: `logging::session_record::tests::agent_lifecycle_is_recorded`

#### Scenario: Purge ends the record
- **GIVEN** a session with logging enabled and two attached agents
- **WHEN** the session is purged
- **THEN** the manifest SHALL carry `ended_at`
- **AND** every agent entry SHALL carry `detached_at` and `end_commit`

Test: `logging::session_record::tests::agent_lifecycle_is_recorded`

#### Scenario: Recovery does not duplicate entries
- **GIVEN** a stopped session whose manifest lists two agents
- **WHEN** the session is recovered
- **THEN** the manifest SHALL still list exactly two agent entries

Test: `tests/session_logging_capture_integration.rs::capture_follows_hot_attach_and_recovery_into_the_same_record`

### Requirement: Broker event record

When logging and the broker are both enabled, the broker host SHALL append every entry of the
broker's message log to `events.jsonl` in the session record, one JSON object per line with the
fields `seq`, `timestamp_unix_secs` and `message` (the `GET /log` entry shape, `message` in its
broker wire form). When logging is disabled, no event record SHALL be written. In every case, the
broker's existing `broker.log` behaviour SHALL be unchanged.

#### Scenario: Published messages are recorded in order
- **GIVEN** logging and the broker enabled
- **WHEN** three messages are published and the broker flushes
- **THEN** `events.jsonl` SHALL contain three lines in publish order
- **AND** each line SHALL parse as an object with `seq`, `timestamp_unix_secs` and `message`, whose `message` deserializes back into the published broker message

Test: `broker::delivery::tests::published_messages_are_recorded_in_order`

#### Scenario: No event record without logging
- **GIVEN** the broker enabled and logging disabled
- **WHEN** messages are published
- **THEN** no `events.jsonl` SHALL be written

Test: `commands::broker_host::tests::event_record_path_comes_from_the_saved_session_when_logging_is_on`

#### Scenario: No event record without the broker
- **GIVEN** logging enabled and the broker disabled
- **WHEN** a session is launched
- **THEN** no `events.jsonl` SHALL be written
- **AND** the record directory and its manifest SHALL still be written

Test: `tests/session_logging_capture_integration.rs::capture_follows_hot_attach_and_recovery_into_the_same_record`

### Requirement: Broker event record flushing

Event record entries SHALL be appended in message-log order on the broker's existing flush cadence
and at broker shutdown. When the broker host restarts within the same session, its entries SHALL
be appended after the existing lines, even though sequence numbers restart.

#### Scenario: Shutdown flushes pending entries
- **GIVEN** logging and the broker enabled
- **WHEN** a message is published and the broker host shuts down before its next periodic flush
- **THEN** that message SHALL be present in `events.jsonl`

Test: `broker::delivery::tests::shutdown_flushes_pending_entries_to_the_event_record`

#### Scenario: A broker host restart appends
- **GIVEN** an `events.jsonl` holding two lines from a previous broker host lifetime in the same session
- **WHEN** the broker host restarts and one more message is published and flushed
- **THEN** `events.jsonl` SHALL hold three lines, the new line last

Test: `broker::delivery::tests::a_broker_host_restart_appends`

### Requirement: Session record files are owner-only

The system SHALL create every file it writes into a session record (the manifest, the event record
and the agents' capture files) with owner-only permissions (mode `0600`). It SHALL refuse to create
or write a record file or record directory through a symbolic link: when the target path is a
symbolic link, that file SHALL be skipped with a warning on stderr, the link and its target SHALL be
left unmodified, and the launch SHALL proceed.

#### Scenario: Record files are owner-only
- **GIVEN** logging and the broker enabled
- **WHEN** a session is launched and the broker flushes
- **THEN** the manifest, the event record and every capture file SHALL have permission bits `0600`

Test: `logging::private::tests::record_paths_are_created_owner_only`

#### Scenario: Symlinked capture path is refused
- **GIVEN** a recovered session whose record holds a symbolic link at the `feat/a` capture path, pointing at a file outside the record
- **WHEN** the session is recovered
- **THEN** no output stream SHALL be attached for `feat/a` and a warning naming the path SHALL be printed on stderr
- **AND** the link target's content SHALL be unchanged
- **AND** the other agents SHALL be captured normally

Test: `tests/session_logging_capture_integration.rs::capture_follows_hot_attach_and_recovery_into_the_same_record`

### Requirement: Session record retention

When `[logging] retain_sessions = N` is configured, the system SHALL, during a fresh launch and
after creating the new record, delete the oldest session records under `.git-paw/logs/` so that at
most `N` records remain, oldest by start time first. The record being launched SHALL never be
deleted, and the number pruned SHALL be reported on stderr. When `retain_sessions` is unset, no
record SHALL be deleted. Recovery, hot-attach and restart SHALL never prune.

#### Scenario: Oldest records are pruned
- **GIVEN** `retain_sessions = 2` and three existing records
- **WHEN** a fresh launch creates a fourth record
- **THEN** the two oldest records SHALL be deleted
- **AND** the new record and the newest pre-existing record SHALL remain
- **AND** stderr SHALL report that two records were pruned

Test: `commands::helpers::tests::only_a_fresh_launch_prunes_records_beyond_retention`

#### Scenario: Unset retention keeps everything
- **GIVEN** `retain_sessions` unset and ten existing records
- **WHEN** a fresh launch creates a new record
- **THEN** all eleven records SHALL remain

Test: `commands::helpers::tests::only_a_fresh_launch_prunes_records_beyond_retention`

#### Scenario: Recovery never prunes
- **GIVEN** `retain_sessions = 1` and two existing records
- **WHEN** a stopped session is recovered
- **THEN** both records SHALL remain

Test: `commands::helpers::tests::only_a_fresh_launch_prunes_records_beyond_retention`

### Requirement: Session record retention candidates

Only entries that are real directories directly under `.git-paw/logs/` SHALL be retention
candidates. Symbolic links and plain files SHALL never be deleted, and deletion SHALL NOT follow
symbolic links inside a record.

#### Scenario: Symlinks and files are never pruned
- **GIVEN** `retain_sessions = 1`, a symbolic link and a plain file under `.git-paw/logs/`, and one older record
- **WHEN** a fresh launch creates a new record
- **THEN** the older record SHALL be deleted
- **AND** the symbolic link, its target and the plain file SHALL be left unchanged

Test: `logging::record::tests::pruning_deletes_only_old_record_directories`

### Requirement: Session-logging documentation states the privacy posture

The session-logging chapter of the user guide SHALL state that session records can contain secrets
(terminal output, prompts, command output, file contents). It SHALL state that git-paw writes them
only under `.git-paw/logs/` with owner-only permissions, that `git paw init` adds `.git-paw/logs/`
to `.gitignore`, and that git-paw never transmits a session record anywhere. It SHALL document how
to bound records with `retain_sessions` and `capture_terminal`.

#### Scenario: Privacy section present
- **WHEN** `docs/src/user-guide/session-logging.md` is read
- **THEN** it SHALL contain a section stating that records may contain secrets, are owner-only, are gitignored and are never transmitted
- **AND** it SHALL name `retain_sessions` and `capture_terminal`

Test: `tests/session_logging_docs.rs::privacy_section_present`

### Requirement: Replay renders the session timeline by default

The system SHALL, for `git paw replay [<agent>]`, print the selected record's timeline to stdout. The
output SHALL start with a header line naming the record and its start time, followed by one line per
entry carrying the entry's local time (`HH:MM:SS`), its agent id (or `session` for session-level
entries), its kind, and its one-line summary.

#### Scenario: Whole-session timeline
- **GIVEN** a record for agents `feat/a` and `feat/b` holding broker events, commits and a transcript for `feat/a`
- **WHEN** `git paw replay` is run
- **THEN** stdout SHALL contain entries from every source for both agents in time order

### Requirement: Replay filters the timeline to one agent

The system SHALL, for `git paw replay <agent>`, print only that agent's entries and the
session-level entries.

#### Scenario: Timeline filtered to one agent
- **GIVEN** the same record
- **WHEN** `git paw replay feat/b` is run
- **THEN** stdout SHALL contain only `feat/b` entries and session-level entries

### Requirement: Timeline notes go to stderr

The system SHALL print notes about unavailable sources on stderr when it prints the timeline as
text, never on stdout.

#### Scenario: Notes go to stderr
- **GIVEN** a record whose agent `feat/b` runs a CLI with no transcript source
- **WHEN** `git paw replay` is run
- **THEN** the note that `feat/b` has no transcript SHALL appear on stderr and not on stdout

### Requirement: Timeline sources

The system SHALL build the timeline from four sources: the manifest, the broker event record, each
agent's commit history and each agent's CLI transcript, read through its transcript source. The
manifest SHALL yield session started and ended entries and agent attached and detached entries.

#### Scenario: Sparse manifest-only record yields session and agent entries
- **GIVEN** a record whose manifest lists agent `feat/a` and which holds no other source
- **WHEN** the timeline is built
- **THEN** it SHALL hold a session started entry and an agent attached entry for `feat/a`

### Requirement: Timeline broker entries

The system SHALL turn each broker message in the event record into one entry, with the message's
type label as its kind and the shared broker message summary as its summary. A broker event line
that does not parse SHALL be skipped and counted in a note.

#### Scenario: Broker events become entries
- **GIVEN** an `events.jsonl` holding an `agent.status` and an `agent.artifact` for `feat/a`
- **WHEN** the timeline is built
- **THEN** it SHALL hold a `status` entry and an `artifact` entry for `feat/a` at the recorded timestamps

#### Scenario: Malformed event line skipped
- **GIVEN** an `events.jsonl` with one valid line and one truncated line
- **WHEN** the timeline is built
- **THEN** it SHALL hold the valid line's entry and a note counting one skipped line

### Requirement: Timeline commit entries

The system SHALL turn each commit in an agent's `start_commit..end_commit`, or
`start_commit..<branch>` when the agent has no `end_commit`, into one entry timed by author date and
summarized as short SHA plus subject. When the range cannot be resolved, the timeline SHALL carry a
note and no commit entries for that agent.

#### Scenario: Commits are bounded by the agent's start commit
- **GIVEN** agent `feat/a` with `start_commit` `S` and branch `feat/a` holding commits before `S` and two commits after it
- **WHEN** the timeline is built
- **THEN** it SHALL hold exactly the two commits after `S`, each summarized as short SHA plus subject

#### Scenario: Merged and deleted branch keeps its commits
- **GIVEN** agent `feat/a` whose manifest entry has `end_commit` `E` and whose branch has been merged and deleted
- **WHEN** the timeline is built
- **THEN** it SHALL hold the commits in `start_commit..E`

#### Scenario: Unresolvable commit range
- **GIVEN** agent `feat/a` with no `end_commit` whose branch no longer exists
- **WHEN** the timeline is built
- **THEN** it SHALL hold no commit entries for `feat/a`
- **AND** it SHALL carry a note that `feat/a`'s commit history is unavailable

### Requirement: Timeline ordering and heartbeat collapse

The system SHALL order timeline entries by timestamp, breaking ties by source (session, then broker,
then commit, then transcript) and then by their order within the source. A status entry SHALL
collapse into the preceding entry when four conditions hold: the preceding entry is a status entry
for the same agent, both have the same status, activity and message, and no other entry for that
agent lies between them. The surviving entry SHALL carry the run length.

#### Scenario: Sources interleave by time
- **GIVEN** a commit at 10:00:05, a broker status at 10:00:01 and a transcript turn at 10:00:03 for the same agent
- **WHEN** the timeline is built
- **THEN** the entries SHALL appear in the order status, transcript turn, commit

#### Scenario: Ties keep source order
- **GIVEN** a broker entry and a commit entry with the same timestamp
- **WHEN** the timeline is built
- **THEN** the broker entry SHALL precede the commit entry

#### Scenario: Identical heartbeats collapse
- **GIVEN** five consecutive identical `working` status entries for `feat/a` with no other `feat/a` entry between them
- **WHEN** the timeline is built
- **THEN** it SHALL hold one `working` status entry with a run length of 5

#### Scenario: A different entry ends the run
- **GIVEN** two identical `working` statuses for `feat/a` separated by a `feat/a` commit
- **WHEN** the timeline is built
- **THEN** both status entries SHALL remain

### Requirement: CLI transcript source is resolved per CLI

The system SHALL resolve a transcript source for each agent from the agent's resolved CLI profile. A
CLI with no transcript source SHALL resolve to the no-transcript source, which yields no entries and
one note.

#### Scenario: CLI without a transcript source
- **GIVEN** agent `feat/b` whose CLI resolves no transcript source
- **WHEN** the timeline is built
- **THEN** it SHALL hold no transcript entries for `feat/b` and one note naming the CLI

### Requirement: Claude-format transcript entries

The built-in Claude-format source SHALL yield one entry per user prompt (first line), per assistant
text block (first line) and per tool call (tool name plus its primary target argument). It SHALL NOT
render tool results. Lines it cannot parse SHALL be skipped and counted in a note.

#### Scenario: Transcript rendered
- **GIVEN** agent `feat/a` with CLI `claude`, a UUID `cli_session_id`, and a matching transcript fixture under `~/.claude/projects/<dir>/`
- **WHEN** the timeline is built
- **THEN** it SHALL hold the fixture's user prompt, assistant message and tool-call entries at their recorded times

#### Scenario: Tool results are not rendered
- **GIVEN** a transcript whose tool result contains the text `SECRET_TOKEN=abc`
- **WHEN** the timeline is printed as text or JSON
- **THEN** the output SHALL NOT contain `SECRET_TOKEN=abc`

#### Scenario: Unparseable transcript lines are counted
- **GIVEN** a transcript with one unparseable line among valid ones
- **WHEN** the timeline is built
- **THEN** the valid lines SHALL yield entries and a note SHALL count one skipped line

### Requirement: Claude-format transcript lookup

The Claude-format source SHALL attempt a lookup only when the agent's `cli_session_id` is a
canonical UUID. It SHALL search `projects/*/<cli_session_id>.jsonl` under, in order, the parent
directory of the CLI's configured `settings_path`, the directory named by `CLAUDE_CONFIG_DIR`, and
`~/.claude`. It SHALL read the transcript in place and never copy it.

#### Scenario: Non-UUID session id is never used as a path
- **GIVEN** a manifest whose `feat/a` entry has `cli_session_id` `../../etc/passwd`
- **WHEN** the timeline is built
- **THEN** no file outside the candidate `projects/` directories SHALL be opened
- **AND** the timeline SHALL carry a note that `feat/a` has no usable transcript id

#### Scenario: Transcript no longer present
- **GIVEN** agent `feat/a` whose transcript file has been deleted by its CLI
- **WHEN** the timeline is built
- **THEN** the timeline SHALL still hold `feat/a`'s broker and commit entries
- **AND** it SHALL carry a note that the transcript was not found

### Requirement: Timeline JSON output

The system SHALL, when `--json` is passed, print the timeline to stdout as exactly one JSON document
under the `cli-machine-output` contract, with `schema_version` (`1`), `record`, `session`,
`started_at`, `entries` and `notes`. Each entry SHALL carry `at` (RFC 3339, UTC), `agent` (agent id,
or `null` for session-level entries), `source` (`session`, `broker`, `commit` or `transcript`),
`kind`, `summary` (sanitized as for text output) and `repeat`.

#### Scenario: JSON document parses
- **WHEN** `git paw replay --json` is run on a record with entries from every source
- **THEN** stdout SHALL parse as one JSON object with `schema_version` `1`, and its `entries` SHALL match the text timeline's entries in order and content

### Requirement: Timeline JSON notes

The system SHALL, when `--json` is passed, put notes only in the document's `notes`, and SHALL NOT
also print them on stderr.

#### Scenario: Notes inside the document
- **GIVEN** a record with an agent that has no transcript source
- **WHEN** `git paw replay --json` is run
- **THEN** the note SHALL appear in `notes` and stderr SHALL be empty

### Requirement: Raw terminal output

The system SHALL, for `git paw replay <agent> --raw`, write the agent's captured terminal output from
the selected record to stdout exactly as captured (no sanitizing, no paging) and nothing else. When the record
holds no terminal capture for that agent, the system SHALL return an error that names the agent and
says terminal capture was off or missing.

#### Scenario: Raw bytes are unmodified
- **GIVEN** a capture file for `feat/a` containing `\x1b[31mred\x1b[0m`
- **WHEN** `git paw replay feat/a --raw` is run
- **THEN** stdout SHALL be byte-identical to the capture file

#### Scenario: Raw works on a legacy record
- **GIVEN** a legacy record `paw-other` holding `feat--a.log`
- **WHEN** `git paw replay feat/a --raw --session paw-other` is run
- **THEN** stdout SHALL be byte-identical to `feat--a.log`

#### Scenario: No capture for the agent
- **GIVEN** a record created with `capture_terminal = false`
- **WHEN** `git paw replay feat/a --raw` is run
- **THEN** the command SHALL fail with an error naming `feat/a`

### Requirement: Legacy session records

The system SHALL NOT build a timeline from a legacy record (one without a manifest). For such a
record, `git paw replay` without `--raw` SHALL fail with an error that names the record and suggests
`git paw replay <branch> --raw --session <record>` with one of its branches.

#### Scenario: Timeline requested on a legacy record
- **GIVEN** the most recent record is a legacy record `paw-other` holding `feat--a.log`
- **WHEN** `git paw replay` is run
- **THEN** the command SHALL fail with an error naming `paw-other` and suggesting `git paw replay feat/a --raw --session paw-other`

### Requirement: Session recorder subcommand

The system SHALL provide a hidden `git paw __record <path> --cols <C> --rows <R>` subcommand that
reads a surface's output stream on stdin until end of input and writes it to `<path>` as an asciinema
v2 recording, flushing each event line as it is written. `__record` SHALL be hidden from
`git paw --help`.

#### Scenario: Recorder produces a playable recording
- **WHEN** `printf 'hello\x1b[1mworld\x1b[0m' | git paw __record out.cast --cols 80 --rows 24` is run
- **THEN** `out.cast` SHALL hold a v2 header with `width` `80` and `height` `24` followed by output events whose data concatenates to `hello\x1b[1mworld\x1b[0m`
- **AND** `out.cast` SHALL have permission bits `0600`

#### Scenario: Recorder is hidden
- **WHEN** `git paw --help` is run
- **THEN** its output SHALL NOT mention `__record`

#### Scenario: Live capture under tmux
- **GIVEN** logging enabled and a launched session under real tmux
- **WHEN** a coding agent's surface prints a marker string
- **THEN** that agent's `.cast` file SHALL contain an output event whose data includes the marker

### Requirement: Recorder writes only its own capture file

The recorder SHALL write to no file other than `<path>`, and it SHALL NOT contact the broker or the
network. It SHALL create `<path>` with owner-only permissions (`0600`). When `<path>` is a symbolic
link, it SHALL exit non-zero without writing anything.

#### Scenario: Recorder refuses a symlink
- **GIVEN** `out.cast` is a symbolic link to another file
- **WHEN** `git paw __record out.cast --cols 80 --rows 24` is run with input
- **THEN** it SHALL exit non-zero
- **AND** the link target SHALL be unchanged

### Requirement: Recording continues across recovery

The recorder SHALL, when it opens a `<path>` that already starts with a valid asciinema v2 header,
append new output events after the existing ones, measuring `elapsed` from the existing header's
`timestamp`, and SHALL NOT write a second header.

#### Scenario: Append after recovery
- **GIVEN** a `.cast` file whose header `timestamp` is `T` and which holds two events
- **WHEN** the recorder reopens it at `T + 600` seconds and records one chunk
- **THEN** the file SHALL hold one header and three output events, the third with `elapsed` of at least `600`

### Requirement: Size change recorded on reopen

When the recorder continues an existing recording and the given size differs from the header's,
the first appended line SHALL be a resize event `[elapsed, "r", "<C>x<R>"]`.

#### Scenario: Size change recorded on reopen
- **GIVEN** a `.cast` file whose header says `80` by `24`
- **WHEN** the recorder reopens it with `--cols 120 --rows 40`
- **THEN** the first appended line SHALL be a resize event with data `120x40`

### Requirement: A capture that is not a recording is left alone

When an existing non-empty `<path>` does not start with a valid v2 header, the recorder SHALL leave
the file unchanged and exit non-zero.

#### Scenario: Corrupt existing file left alone
- **GIVEN** an existing non-empty file whose first line is not a v2 header
- **WHEN** the recorder is started on it
- **THEN** it SHALL exit non-zero and the file SHALL be unchanged

### Requirement: Animated replay via --cast

The system SHALL, for `git paw replay <agent> --cast`, play the agent's `.cast` recording from the
selected record with `asciinema play <path>` when an `asciinema` executable is on `PATH`. The player
SHALL be invoked with an argument vector (no shell) and SHALL inherit the terminal. A non-zero player
exit SHALL make the command exit non-zero.

#### Scenario: Played through asciinema
- **GIVEN** an agent with a `.cast` capture and an `asciinema` executable on `PATH`
- **WHEN** `git paw replay feat/a --cast` is run
- **THEN** `asciinema` SHALL be invoked with the arguments `play` and the `.cast` path

#### Scenario: Player failure propagates
- **GIVEN** an `asciinema` on `PATH` that exits with status 1
- **WHEN** `git paw replay feat/a --cast` is run
- **THEN** the command SHALL exit non-zero

### Requirement: Cast playback without asciinema names the recording

When no `asciinema` executable is on `PATH`, `git paw replay <agent> --cast` SHALL fail with an
error that names the `.cast` file path and says that any asciinema v2 player can play it.

#### Scenario: No player installed
- **GIVEN** no `asciinema` executable on `PATH`
- **WHEN** `git paw replay feat/a --cast` is run
- **THEN** the command SHALL fail with an error containing the `.cast` file path

### Requirement: Cast playback refuses a capture without timing

When the agent's capture is a legacy `.log` file, `git paw replay <agent> --cast` SHALL fail with an
error saying the capture has no timing and suggesting `--raw`.

#### Scenario: Legacy capture has no timing
- **GIVEN** an agent whose capture is `feat--a.log`
- **WHEN** `git paw replay feat/a --cast` is run
- **THEN** the command SHALL fail with an error suggesting `--raw`

### Requirement: Raw output from a timed recording

The system SHALL, for `git paw replay <agent> --raw` on an agent whose capture is a `.cast`
recording, write to stdout the concatenation of the recording's output-event data in file order, and
nothing else. No header, timing or resize events SHALL be written.

#### Scenario: Raw from a cast
- **GIVEN** a `.cast` whose output events carry `ab`, `\x1b[2J` and `cd`
- **WHEN** `git paw replay feat/a --raw` is run
- **THEN** stdout SHALL be exactly `ab\x1b[2Jcd`
