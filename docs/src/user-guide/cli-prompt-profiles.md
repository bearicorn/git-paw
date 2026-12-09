# CLI Prompt-Shape Profiles

git-paw's drive-loop and prompt detectors recognise an agent CLI's
terminal surface — its "ready" banner, its permission-prompt wording, its
mid-response footer — by matching known markers against captured pane text.
A **prompt-shape profile** is the data that describes what one CLI's
terminal *looks like*. It never describes what that CLI is *allowed to do* —
see [What a profile is not](#what-a-profile-is-not) below.

git-paw ships one profile, embedded in the binary: **Claude Code**. Every
CLI's profile falls back to it, field by field, so an installation with no
profile configuration behaves exactly as it always has. That includes the
other compiled families (`codex`, `agy`, `qwen`, `cursor-agent`): until their
real terminal shapes are audited (planned for v0.23), they are read with
Claude Code's shapes too. Per-CLI shapes today come only from a
`[clis.<name>].prompt_profile` override.

## Why this exists

Before profiles, the markers describing Claude Code's terminal were
compiled into half a dozen Rust modules plus a bash mirror in the bundled
`sweep.sh` helper. For a non-Claude CLI this was not cosmetic — an approval
marker that never matched meant command extraction silently failed, and a
three-option prompt with different wording was read as a two-option one. A
prompt-shape profile gives each of those literals one home, so adding a new
CLI's markers is a data change, not a code change across six files.

## Resolution order

For a given CLI name, each field resolves independently:

1. The field's value in that CLI's `[clis.<name>].prompt_profile` table, if
   set.
2. Otherwise, the embedded Claude Code default.

This is **per-field**, not per-profile: a `[clis.<name>].prompt_profile`
table that sets only `approval_markers` still gets the embedded default for
every other field (readiness markers, mode markers, and so on). A partial
profile can never silently disable detection for the fields it omits, and a
CLI with no `prompt_profile` table at all — including one git-paw has never
heard of — resolves the full embedded default rather than an empty profile.

### Overrides apply per pane

Each pane is read with the profile of **the CLI running in it**, not the
session's default CLI. In a session that mixes `claude` and `my-agent`
workers, the `claude` panes are read with the embedded default and the
`my-agent` panes with `[clis.my-agent].prompt_profile` — in the launch gate,
the drive loop's live-prompt gate and escalation text, stranded-input
recovery, mode inference and the `sweep.sh` helper alike.

Which CLI a pane runs comes from git-paw's own launch record (the session
state written when the agent was launched), never from the `cli` an agent
publishes in its `agent.status`: an agent cannot pick the profile its own
pane is read with. An agent whose record names no CLI is read with the
`generic` family's profile, which is the embedded default.

Swapping a worker's CLI on a kept worktree (`git paw remove <branch>
--keep-worktree`, then `git paw add <branch> --cli <other>`) rewrites that
launch record, so the drive loop and `sweep.sh` both read the pane with the
new CLI's profile from then on.

### Patterns are validated when the configuration loads

Every field you set is checked when the configuration loads, and a bad one
fails the load with an error naming the field:

```text
.git-paw/config.toml: [clis.my-agent].prompt_profile.option_line_pattern: regex parse error: …
```

- Every pattern field (`file_prompt_pattern`, `option_line_pattern`,
  `context_bloat_pattern`, `paste_buffer_pattern`) must compile as a Rust
  `regex`.
- `option_line_pattern`, `context_bloat_pattern` and `paste_buffer_pattern`
  are also matched by `sweep.sh` with `grep -E`, so they must stay within
  the syntax both engines run: POSIX ERE — literals, `.`, bracket classes
  such as `[0-9]` and `[[:space:]]`, anchors `^` `$`, groups, `|`, and the
  greedy quantifiers `*` `+` `?` `{n,m}`. Inline flags such as `(?i)`,
  Perl classes (`\d`, `\s`, `\w`), `\p{…}`, `\A` / `\z` and lazy quantifiers
  (`*?`, `+?`) are rejected. `file_prompt_pattern` is read only by git-paw
  itself and may use the full Rust syntax.
- No marker may be empty or whitespace-only: under `grep -E` an empty
  alternative matches every line.
- `menu_cursor_glyphs` and `menu_footer_markers` may not be empty lists: a
  profile with no menu glyph or footer could never see a menu, so `sweep.sh
  tell` would type into one. The load fails naming the field.

A detector therefore never meets an invalid pattern at run time.

> **Breaking since v0.19:** a configuration that sets an empty or
> whitespace-only marker, sets `menu_cursor_glyphs = []` or
> `menu_footer_markers = []`, or uses a construct outside the `grep -E` subset
> in `option_line_pattern`, `context_bloat_pattern` or
> `paste_buffer_pattern`, no longer loads. Remove the empty marker or list
> (an omitted field keeps its default), or rewrite the pattern in POSIX ERE
> (for example `[0-9]` for `\d`).

## Fields

| Field | Matches | Used by |
|---|---|---|
| `readiness_markers` | Substrings that positively identify the CLI's interactive ready state (as opposed to a bare shell prompt), gating boot-block injection. | `tmux::readiness::classify_pane_readiness` (boot-prompt injection gate) |
| `approval_markers` | Substrings indicating the CLI is waiting for an approval decision. | `supervisor::permission_prompt` approval-marker scan (reports only that a prompt is present) |
| `live_prompt_markers` | The confirmation-question lead-in (`"do you want to"`) and the cancel footer (`"esc to cancel"`) that anchor a LIVE (not scrolled-away) permission prompt. Detection searches upward from the end of the capture, tolerating up to 13 non-blank trailing lines of non-prompt content (a task list, a status strip) below the modal — but once the anchor has shifted past the capture's true end, liveness there requires the modal's actual SHAPE: the footer anchoring the START of a line (not merely appearing anywhere in it) together with a numbered option line nearby. A bare confirmation question, or the footer text only mentioned mid-sentence (narration, grep-style tool output), cannot re-confirm liveness there — an already-answered prompt can leave either behind followed by ordinary output. | `supervisor::permission_prompt::is_live_prompt`, the `sweep.sh approve` re-confirm |
| `mid_response_markers` | Substrings identifying a pane actively producing a response (its interrupt footer showing) rather than sitting at its input box. | `supervisor::drive::pane_is_mid_response` (unattended drive loop) |
| `prompt_boilerplate_markers` | Lower-cased substrings marking a captured line as prompt boilerplate (the question / choices) rather than the command awaiting a decision. | `supervisor::manual_approvals` pattern extraction |
| `command_header_markers` | Lead-in forms of a command-confirmation header — a whole-line header form (e.g. `"Bash command"`) or an inline-embedding form ending in `(` (e.g. `"Bash("`). | `supervisor::permission_prompt::extract_command_slice` |
| `file_prompt_pattern` | Regex source matching the lead-in of a filesystem-operation permission prompt, capturing the target path. | `supervisor::permission_prompt::extract_path_from_file_prompt` |
| `option_line_pattern` | Regex source matching a numbered option line (`"1. …"`, `"2) …"`) once leading decoration is stripped. | `supervisor::permission_prompt::is_option_line` |
| `broad_grant_marker` | Substring identifying a durable ("don't ask again") broad-grant option in a multi-option prompt. | The `sweep.sh approve` option-1 guard: if the prompt's first option carries this wording, pressing it would write a permanent permission rule, so the helper sends nothing. |
| `input_sigils` | Prefixes identifying the CLI's input-box sigil (e.g. `">"`, `"❯"`). | `supervisor::drive::input_box_text` (stranded-input recovery) |
| `mode_accept_edits_markers` | Substrings identifying an accept-edits / bypass-permissions mode footer. | `coordination::inventory::detect_mode` |
| `mode_interactive_markers` | Substrings identifying a visible interactive prompt. | `coordination::inventory::detect_mode` |
| `stream_error_markers` | Phrases indicating the CLI's API call failed mid-turn (transport error, timeout, disconnect). | the bundled `sweep.sh` helper's stuck-shape detector |
| `context_bloat_pattern` | Regex source matching a context-bloat clear/compact hint, capturing the token count in thousands. | the bundled `sweep.sh` helper's stuck-shape detector |
| `paste_buffer_pattern` | Regex source matching a paste-aware CLI's "pasted text" acknowledgement. | the bundled `sweep.sh` helper's stuck-shape detector |
| `menu_cursor_glyphs` | Glyphs that mark a selection menu's selected option (default `"❯"`, `"›"`, `">"`); a line starting with one, followed by an option line, is a menu cursor. | `sweep.sh tell` (`git paw __send`, `supervisor::screen::menu_showing`): refuses to press a key while a menu shows |
| `menu_footer_markers` | Footer phrases that mark a selection menu (default `"enter to select"`), matched case-insensitively. | `sweep.sh tell` (`git paw __send`, `supervisor::screen::menu_showing`) |
| `cli_unavailable_markers` | Substrings/phrases indicating the CLI itself has stopped serving — a usage/session limit (`"You've hit your session limit"`), an organisation spend limit (`"org's monthly spend limit"`), or an expired/missing login — rather than a worker being merely stuck. | the unattended drive loop (`supervisor::drive::cli_unavailable_line`), resolved per pane for its own CLI: an orchestrator-pane match is an immediate `cli-unavailable` exit, a coding-pane match a deduped escalation |

Every marker-list field is matched as a case-insensitive substring, mirroring
the behaviour each site had before profiles existed, except
`menu_cursor_glyphs`, which must start the line (after any box border) and be
followed by an option line. Pattern fields are
Rust `regex` crate syntax.

## Authoring a profile for a new CLI

Add a `prompt_profile` table under that CLI's `[clis.<name>]` entry,
setting only the fields that differ from Claude's terminal surface:

```toml
[clis.my-agent]
command = "my-agent"

[clis.my-agent.prompt_profile]
readiness_markers = ["my-agent ready"]
approval_markers = ["proceed? (y/n)"]
broad_grant_marker = "remember this choice"
```

Every field you omit falls back to the embedded Claude default (see
[Resolution order](#resolution-order)) — start with just the fields you know
differ, and add more once you observe a detection gap in practice.

### What a profile is not

A prompt-shape profile describes what a CLI's terminal **looks like**. It
has **no field** through which it could express what a command is
**allowed to do** — git-paw decides that for no command anyway. What a
profile also cannot touch is the discipline around *sending* a keystroke.
The following stay compiled (or mirrored in the bundled `sweep.sh`), are
never read from a profile, and cannot be widened by one:

- the **live-prompt gate's** anchoring windows and trailing-region bound —
  a profile supplies the marker text, never how far from the end of a
  capture a prompt may sit and still count as live
- the **approval send gate's** fresh-capture re-confirm
- the **pane-0 refusal**, which holds whatever a capture contains
- the **`sweep.sh approve` option-1 rule**: it always answers with option
  `1` and never another digit. A profile's `broad_grant_marker` can only
  make the helper refuse to send (by marking option 1 as a durable grant),
  never make it press something else.

This boundary exists because a profile is configuration a coding agent's own
worktree can influence (via `.git-paw/config.toml`); if a profile could
alter where a keystroke lands or when one is allowed, an agent could widen
the very gate meant to constrain it. If you find yourself wanting a profile
field to affect *whether* or *where* a keystroke is sent rather than *how
the prompt looks*, that is a sign that a compiled rule change is needed
instead.

### Do not ship a guessed profile

git-paw ships only the Claude Code profile — the one CLI its detection is
tested against. A profile for a CLI nobody has verified against live output
is worse than no profile at all: it produces confident *misdetection*
instead of an obvious fallback to Claude's markers. If you author a profile
for another CLI, verify it against that CLI's actual terminal output before
relying on it, and expect to iterate.

### Built-in literals come from captures

Every marker literal a provider family ships — its profile's markers, its
start-up dialogs, notices and blocking dialogs, and its mode markers — must
appear in a reviewed capture of that CLI under `tests/fixtures/clis/`; the
conformance suite fails otherwise. Which CLIs have been captured, and at which
version, is in the [support matrix](../supported-clis.md).

### Notices and blocking dialogs

Besides the acceptance and trust dialogs it answers, the launch gate knows two
more kinds of start-up screen, both compiled into the provider family and
never read from a profile:

- a **notice** (a post-update banner) is dismissed with the key the provider
  declares, at most once per launch attempt; a notice that does not clear
  fails the launch;
- a **blocking dialog** (a usage limit) is never answered: the launch fails
  saying the CLI reports it is unavailable, quoting its line.

Both are checked before the readiness markers, since a dialog drawn over the
idle screen can leave those markers visible. No profile can declare either,
for the same reason a profile cannot add an acceptance dialog.

## `sweep.sh` reads the same profile

The bundled orchestrator helper (`sweep.sh`) resolves its stuck-shape and
live-prompt regexes via the internal `git paw __prompt-profile` command
rather than carrying its own copies of the markers — the same profile every
Rust detector reads. This means an authored profile applies to both the
in-process drive loop and the shell helper without being declared twice.

The helper resolves per pane too. Before it inspects a pane, it looks up the
CLI the session roster records for that pane and resolves each field with
`git paw __prompt-profile --cli <name>` — once per distinct CLI per run. That
covers `sweep.sh approve`'s live-prompt re-confirm and its option-1 guard, so
the guard checks the target pane's own `broad_grant_marker`.

A pane whose roster entry records no CLI is the one case where the helper and
the drive loop differ: the helper runs `git paw __prompt-profile --field
<field>` without `--cli`, which resolves the session's configured CLI
(`[orchestrator] cli`, else `default_cli`), while the drive loop reads that
pane with the `generic` profile.
