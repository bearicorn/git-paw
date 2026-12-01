# Session Logging

git-paw can capture the full terminal output of each AI CLI pane to log files. This lets you review what happened in a session after it ends.

## Enabling Logging

Add the `[logging]` section to your `.git-paw/config.toml` (or global config):

```toml
[logging]
enabled = true
```

When enabled, every run of a session gets its own **session record**: a directory that holds each coding agent's terminal output, a manifest of the run, and (with the broker on) the broker's messages. Terminal output is captured with `tmux pipe-pane` on every path that starts a coding agent — a plain `git paw start`, a spec-driven launch, a coordinated session, `git paw add`, and recovery by `git paw start` after `git paw stop`. The dashboard and the broker host are never captured.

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
    feat--add-auth.log
    fix--pagination.log
```

- **`<branch>.log`** — the agent's raw terminal output. Branch names are sanitized for filenames: `/` becomes `--` (`feat/add-auth` → `feat--add-auth.log`).
- **`manifest.json`** — the run's session name, repository and start time, and one entry per agent: branch, CLI, the CLI's own session id (when it has one), worktree, the commit the worktree was on when the agent started, and when it was attached. `git paw remove` adds the agent's end time and final branch commit; `git paw purge` ends the record.
- **`events.jsonl`** — written only when the broker is enabled: every broker message, one JSON object per line (`seq`, `timestamp_unix_secs`, `message`), the same shape `GET /log` returns. It is appended every few seconds and when the broker stops.

Recovering a session (`git paw start` after `git paw stop`) and `git paw add` reuse the run's record, so captures continue where they left off. A fresh launch after `git paw purge` starts a new record; `purge` never deletes records. Directories named only after the session (`.git-paw/logs/<session>/`) come from earlier releases; they stay listable and are never rewritten or pruned.

## Privacy

Session records can contain secrets: terminal output, the prompts sent to agents, command output and file contents an agent printed. git-paw handles them as follows:

- **Local only.** git-paw writes records only under `.git-paw/logs/` and never transmits a session record anywhere.
- **Owner-only.** Record directories are created with mode `0700` and every record file with mode `0600`. git-paw refuses to write a record file through a symbolic link: the file is skipped with a warning and the link and its target are left alone.
- **Gitignored.** `git paw init` adds `.git-paw/logs/` to `.gitignore`, so records are never committed.
- **Bounded.** Set `retain_sessions = N` to delete the oldest records beyond the newest `N` on each fresh launch (the count is printed). Set `capture_terminal = false` to keep the manifest and broker events but skip terminal output entirely. Delete `.git-paw/logs/` at any time to remove every record.

## Replaying Logs

Use `git paw replay` to view captured logs.

### List available sessions and branches

```bash
git paw replay --list
```

Shows all session records (newest first) and their logged branches.

### Replay a branch

```bash
git paw replay feat/add-auth
```

The argument must match a log exactly — as the original branch name (`feat/add-auth`), the sanitized stem (`feat--add-auth`), or the full filename (`feat--add-auth.log`). Partial names are not matched; when nothing matches, the error lists the available branches.

By default, ANSI escape codes are stripped for clean text output.

### Replay with colors

```bash
git paw replay feat/add-auth --color
```

Preserves ANSI colors and pipes through `less -R` for scrollable colored output.

### Replay from a specific session

```bash
git paw replay feat/add-auth --session paw-my-project-20261018T091500Z
```

By default, the most recent record is used. Use `--session` with a record name from `--list` to pick an older one.

### Flags

| Flag | Description |
|------|-------------|
| `--list` | List available log sessions and branches |
| `--color` | Display with ANSI colors via `less -R` |
| `--session <name>` | Session to replay from (defaults to most recent) |
