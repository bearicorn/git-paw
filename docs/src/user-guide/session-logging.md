# Session Logging

git-paw can record the full terminal output of each AI CLI pane, with its timing. This lets you review what happened in a session after it ends, and watch an agent's screen again as it played out.

## Enabling Logging

Add the `[logging]` section to your `.git-paw/config.toml` (or global config):

```toml
[logging]
enabled = true
```

When enabled, every run of a session gets its own **session record**: a directory that holds each coding agent's terminal output, a manifest of the run, and (with the broker on) the broker's messages. Terminal output is recorded with `tmux pipe-pane` on every path that starts a coding agent — a plain `git paw start`, a spec-driven launch, a coordinated session, `git paw add`, and recovery by `git paw start` after `git paw stop`. The dashboard and the broker host are never captured.

### Options

```toml
[logging]
enabled = true
capture_terminal = true   # false keeps the manifest and broker events, skips terminal output
retain_sessions = 10      # keep only the newest 10 records; unset keeps them all
```

`capture_terminal` and `retain_sessions` take effect only when `enabled = true`. `retain_sessions = 0` is rejected.

## Log Storage

Each run's record is a directory under `.git-paw/logs/` named `<session>-<started>`, where `<started>` is the session's start time in UTC (`YYYYMMDDTHHMMSSZ`):

```
.git-paw/logs/
  paw-my-project-20261018T091500Z/
    manifest.json
    events.jsonl
    feat--add-auth.cast
    fix--pagination.cast
```

- **`<branch>.cast`** — the agent's raw terminal output with its timing, as an [asciinema v2](https://docs.asciinema.org/manual/asciicast/v2/) recording: a header line with the pane's size and the start time, then one `[seconds, "o", text]` line per chunk of output. Branch names are sanitized for filenames: `/` becomes `--` (`feat/add-auth` → `feat--add-auth.cast`). Records written by releases before timed recording hold `<branch>.log` instead: the same bytes with no timing.
- **`manifest.json`** — the run's session name, repository and start time, and one entry per agent: branch, CLI, the CLI's own session id (when it has one), worktree, the commit the worktree was on when the agent started, and when it was attached. `git paw remove` adds the agent's end time and final branch commit; `git paw purge` ends the record.
- **`events.jsonl`** — written only when the broker is enabled: every broker message, one JSON object per line (`seq`, `timestamp_unix_secs`, `message`), the same shape `GET /log` returns. It is appended every few seconds and when the broker stops.

Recovering a session (`git paw start` after `git paw stop`) and `git paw add` reuse the run's record, so captures continue where they left off: a recording continues in the same `.cast` file, timed from its original start, with a size change recorded when the pane's size differs. A fresh launch after `git paw purge` starts a new record; `purge` never deletes records. Directories named only after the session (`.git-paw/logs/<session>/`) come from earlier releases; they stay listable and are never rewritten or pruned.

## Privacy

Session records can contain secrets: terminal output, the prompts sent to agents, command output and file contents an agent printed. git-paw handles them as follows:

- **Local only.** git-paw writes records only under `.git-paw/logs/` and never transmits a session record anywhere.
- **Owner-only.** Record directories are created with mode `0700` and every record file with mode `0600`. git-paw refuses to write a record file through a symbolic link: the file is skipped with a warning and the link and its target are left alone. The recorder itself checks for a link just before it opens the file; without `O_NOFOLLOW` a link planted in that instant is not caught, so keep `.git-paw/logs/` writable only by you.
- **Gitignored.** `git paw init` adds `.git-paw/logs/` to `.gitignore`, so records are never committed.
- **Bounded.** Set `retain_sessions = N` to delete the oldest records beyond the newest `N` on each fresh launch (the count is printed). Set `capture_terminal = false` to keep the manifest and broker events but skip terminal output entirely. Delete `.git-paw/logs/` at any time to remove every record.

## Replaying a Session

`git paw replay` answers "what did each agent do, and when": it prints the
session record as one timeline, oldest first.

```bash
git paw replay                 # the latest record, every agent
git paw replay feat/add-auth   # one agent, plus the session's own entries
```

```
Session record paw-my-project-20261018T091500Z (session paw-my-project), started 2026-10-18 11:15:00 +02:00
11:15:00  session         started   session paw-my-project started
11:15:01  feat-add-auth   attached  feat/add-auth attached (claude)
11:15:04  feat-add-auth   prompt    Add a login form
11:15:09  feat-add-auth   status    working (x6)
11:15:12  feat-add-auth   tool      Bash: cargo test login
11:16:40  feat-add-auth   commit    4f1c2a9 add login form
11:16:41  feat-add-auth   artifact  committed: src/login.rs
```

### What the timeline shows

| Source | Entries | Comes from |
|---|---|---|
| `session` | the session starting and ending; agents attaching and detaching | `manifest.json` |
| `broker` | every broker message, labelled by type, with a one-line summary | `events.jsonl` |
| `commit` | each commit the agent made after it attached: short SHA and subject, timed by author date | git, from the agent's start commit to its end commit (or its branch while it has none) |
| `transcript` | each user prompt and assistant message (first line), each tool call (name and target) | the agent CLI's own transcript, read in place |

A run of identical status heartbeats from one agent collapses into one line
ending `(xN)`. Text from agents, commit subjects and transcripts is stripped of
escape and control sequences before it is printed, so a recorded message cannot
drive your terminal.

What it does not show: tool *results* and full assistant messages are never
printed, and git-paw never copies a transcript. Claude Code is the only CLI
with a transcript source today; it is found from the agent's recorded session
id under the CLI's config directory (the parent of a `[clis.<name>]`
`settings_path`, then `CLAUDE_CONFIG_DIR`, then `~/.claude`). Commits are read
from git, so they remain after `git paw finish` merges and deletes a branch.

When a source contributes nothing — a CLI without a transcript source, a
transcript the CLI has since deleted, a branch that no longer resolves, an
unreadable line — a note on stderr says why, and the rest of the timeline is
still printed.

The `<agent>` argument matches an agent's branch name (`feat/add-auth`), its
agent id (`feat-add-auth`) or its capture-file name (`feat--add-auth`). Partial
names are not matched; when nothing matches, the error lists the record's
agents.

### Choosing a record

```bash
git paw replay --list                                       # every record, newest first
git paw replay --session paw-my-project-20261018T091500Z    # one record
git paw replay --session paw-my-project                     # that session's newest record
```

`--list` shows each record's start time, which sources it holds (manifest,
broker events, terminal capture) and its agents. By default the most recent
record is used.

### JSON

`--json` prints the timeline, or the `--list` listing, as one JSON document
with `schema_version` `1`; notes go into its `notes` array instead of stderr.
See [`git paw replay --json`](../cli-reference.md#git-paw-replay---json).

### Raw terminal output

```bash
git paw replay feat/add-auth --raw | less -R
```

`--raw` writes the agent's captured terminal output exactly as recorded, escape
sequences included, without the recording's timing. It is useful for a quick
look at the screen, but a full-screen agent CLI redraws in place, so the capture
is mostly repaint fragments; `--cast` plays it back properly. It is never
sanitized: only send it to a terminal you trust it with. With
`capture_terminal = false` there is nothing to write, and replay says so.

A recording must hold UTF-8 text, so any byte that is not part of a UTF-8
character is recorded as `�` (U+FFFD). Agent CLIs write UTF-8, so in practice
`--raw` gives back the captured bytes.

### Animated replay

```bash
git paw replay feat/add-auth --cast
```

`--cast` plays the agent's recording in your terminal at the pace it was
recorded, through [asciinema](https://docs.asciinema.org/manual/cli/installation/)
(`asciinema play <file>`). Your terminal redraws the agent's screen as it
happened, so full-screen CLIs, dialogs and prompts look as they did. Install
asciinema first, with `brew install asciinema`, `pipx install asciinema` or your
package manager; any version from 2.0 plays the recording. Without it, replay
names the `.cast` file, which any asciinema v2 player can play, including the
web player. For playback options such as speed or an idle-time limit, run
`asciinema play` on that file yourself.

- **Terminal size.** The recording keeps the pane's size when the recording
  started (or restarted, on recovery), which may be the size before you
  attached. Play it in a terminal at least as large as the session's window.
- **Trust.** Playback writes the recorded escape sequences to your terminal,
  just like `--raw`. Only play recordings of your own sessions.
- **Older captures.** A `.log` capture from before timed recording has no
  timing, so `--cast` refuses it and suggests `--raw`.

### Legacy records

Records from earlier releases (`.git-paw/logs/<session>/`, no manifest) have no
timeline. `git paw replay` names the record and suggests the command that still
works on it, `git paw replay <branch> --raw --session <record>`.

### Migrating from `--color`

`--color` and the ANSI-stripped default output are removed: stripping a
full-screen agent's capture produced unreadable fragments. `git paw replay
<branch> --raw | less -R` shows exactly what `--color` showed.

### Flags

| Flag | Description |
|------|-------------|
| `[agent]` | Show one agent's entries (and the session's own); all agents when omitted |
| `--list` | List the session records, newest first |
| `--session <name>` | A record name, or a session name for its newest record (defaults to most recent) |
| `--json` | Print the timeline or the listing as JSON |
| `--raw` | Write the agent's captured terminal output unmodified (needs an agent; not with `--json` or `--list`) |
| `--cast` | Play the agent's recording at its recorded pace through `asciinema` (needs an agent; not with `--raw`, `--json` or `--list`) |
