# session-logging Specification

## Purpose
Capture raw terminal output from each tmux pane to per-branch log files using tmux pipe-pane, supporting session log directory creation, filename sanitization, and enumeration of available logs, and replay those captured logs — listing available sessions, displaying logs with ANSI codes stripped or preserved, fuzzy branch matching, and automatic selection of the most recent session.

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

The system SHALL derive a log file path for each pane based on the branch name, sanitized for filesystem safety.

#### Scenario: Simple branch name
- **WHEN** a pane is assigned branch `add-auth`
- **THEN** the log path SHALL be `.git-paw/logs/<session-id>/add-auth.log`

#### Scenario: Branch name with slashes
- **WHEN** a pane is assigned branch `feat/add-auth`
- **THEN** the log path SHALL be `.git-paw/logs/<session-id>/feat--add-auth.log`

#### Scenario: Branch name with multiple slashes
- **WHEN** a pane is assigned branch `feat/auth/jwt`
- **THEN** the log path SHALL be `.git-paw/logs/<session-id>/feat--auth--jwt.log`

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

Log files SHALL contain the raw terminal output including ANSI escape codes. No stripping or formatting is applied at capture time.

#### Scenario: Log contains ANSI codes
- **WHEN** an AI CLI outputs colored text to the pane
- **THEN** the log file SHALL contain the raw ANSI escape sequences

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

The system SHALL enumerate log files within a session directory.

#### Scenario: Session with multiple logs
- **WHEN** `list_logs_for_session()` is called for a session with 3 log files
- **THEN** it SHALL return 3 `LogEntry` items with branch name and file path

#### Scenario: Session directory empty
- **WHEN** `list_logs_for_session()` is called for a session with no log files
- **THEN** it SHALL return an empty list

#### Scenario: Session directory does not exist
- **WHEN** `list_logs_for_session()` is called for a nonexistent session
- **THEN** it SHALL return `PawError::SessionError` mentioning the session name

### Requirement: LogEntry derives branch from filename

The `LogEntry.branch` SHALL reverse the filename sanitization to recover the original branch name.

#### Scenario: Simple log filename
- **WHEN** a log file is named `add-auth.log`
- **THEN** `LogEntry.branch` SHALL be `"add-auth"`

#### Scenario: Sanitized log filename
- **WHEN** a log file is named `feat--add-auth.log`
- **THEN** `LogEntry.branch` SHALL be `"feat/add-auth"`

### Requirement: List available log sessions (replay --list output)

The system SHALL display available log sessions and their branches when `--list` is passed.

#### Scenario: Sessions available
- **WHEN** `git paw replay --list` is run and log sessions exist
- **THEN** stdout SHALL display each session name, branch count, and branch names with their log filenames

#### Scenario: No sessions available
- **WHEN** `git paw replay --list` is run and no log sessions exist
- **THEN** stdout SHALL display a message indicating no logs are available

### Requirement: Display stripped log output

By default, the system SHALL display log content with ANSI escape codes removed.

#### Scenario: Replay branch log
- **WHEN** `git paw replay <branch>` is run and the log file exists
- **THEN** the log content SHALL be printed to stdout with all ANSI escape codes stripped

#### Scenario: Log contains SGR sequences
- **WHEN** the log file contains `\x1b[31mred text\x1b[0m`
- **THEN** the stripped output SHALL contain `red text` with no escape sequences

#### Scenario: Log contains cursor movement sequences
- **WHEN** the log file contains CSI cursor sequences (`\x1b[H`, `\x1b[2J`, etc.)
- **THEN** the stripped output SHALL not contain those sequences

### Requirement: Display colored log output

When `--color` is passed, the system SHALL display log content with ANSI codes preserved, piped through `less -R`.

#### Scenario: Replay with color
- **WHEN** `git paw replay <branch> --color` is run
- **THEN** the raw log content SHALL be piped through `less -R`

#### Scenario: less not available
- **WHEN** `--color` is passed and `less` is not found on PATH
- **THEN** the raw content SHALL be printed to stdout with a warning that `less` was not found

### Requirement: Default to most recent session

When `--session` is not specified, the system SHALL replay from the most recently modified session.

#### Scenario: Most recent session selected
- **WHEN** `git paw replay <branch>` is run without `--session` and multiple sessions exist
- **THEN** the log SHALL be read from the session directory with the most recent modification time

#### Scenario: Explicit session
- **WHEN** `git paw replay <branch> --session paw-myproject` is run
- **THEN** the log SHALL be read from the `paw-myproject` session directory

#### Scenario: Specified session does not exist
- **WHEN** `--session nonexistent` is passed and no such session directory exists
- **THEN** the system SHALL return an error mentioning the session name and suggesting `--list`

### Requirement: Fuzzy branch matching

The system SHALL match the `<branch>` argument against both the original branch name and the sanitized log filename.

#### Scenario: Match by original branch name
- **WHEN** `git paw replay feat/add-auth` is run and the log file is `feat--add-auth.log`
- **THEN** the log SHALL be found and displayed

#### Scenario: Match by sanitized name
- **WHEN** `git paw replay feat--add-auth` is run
- **THEN** the log SHALL be found and displayed

#### Scenario: No matching branch
- **WHEN** `git paw replay nonexistent` is run and no log matches
- **THEN** the system SHALL return an error listing available branches for the session

### Requirement: ANSI stripping correctness

The ANSI stripper SHALL remove all CSI sequences (starting with `\x1b[`) and OSC sequences (`\x1b]...\x07` and `\x1b]...\x1b\\`) while preserving all non-escape content.

#### Scenario: Plain text passes through unchanged
- **WHEN** content has no ANSI sequences
- **THEN** the stripped output SHALL be identical to the input

#### Scenario: Multiple sequences in one line
- **WHEN** a line contains `\x1b[1m\x1b[31mBold Red\x1b[0m Normal`
- **THEN** the stripped output SHALL be `Bold Red Normal`

#### Scenario: OSC sequences stripped
- **WHEN** the log file contains OSC sequences (`\x1b]0;window title\x07` or `\x1b]8;;https://example.com\x1b\\`)
- **THEN** the stripped output SHALL not contain those sequences

#### Scenario: Incomplete escape sequence at end of input
- **WHEN** content ends with `\x1b[` (incomplete CSI)
- **THEN** the incomplete sequence SHALL be stripped without error

### Requirement: Handle missing or empty logs

The system SHALL handle edge cases gracefully.

#### Scenario: Log file is empty
- **WHEN** `git paw replay <branch>` is run and the log file is empty
- **THEN** nothing SHALL be printed and the command SHALL succeed

#### Scenario: No logs directory
- **WHEN** `git paw replay <branch>` is run and `.git-paw/logs/` does not exist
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
