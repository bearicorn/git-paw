# Claude Code transcript fixture

Hand-written from the record shapes observed in Claude Code 2.1.334 session
transcripts on 2026-12-02; no real transcript content. It pins the shape the
replay timeline's Claude-format transcript parser supports.

Observed facts:

- **Location:** `<config dir>/projects/<per-project dir>/<session id>.jsonl`,
  where the config dir is `CLAUDE_CONFIG_DIR` when set, else `~/.claude`.
- **Records:** one JSON object per line. User and assistant records carry `type`
  (`user` / `assistant`), an ISO 8601 `timestamp` with milliseconds, and
  `message.content`: a string, or an array of blocks (`text`, `thinking`,
  `tool_use` with `name` and `input`, `tool_result`). A tool's output is a
  `tool_result` block in a `user` record, repeated in its top-level
  `toolUseResult`. Other record types (`permission-mode`, `last-prompt`,
  `attachment`, ...) carry no conversation turn.

`session.jsonl` yields, in order: the prompt `Add a login form`, the message
`I'll add the form first.`, and the tool calls `Bash: cargo test login`,
`Edit: src/login.rs` and `TodoWrite`. Its tool result text `SECRET_TOKEN=abc`
must never be rendered.
