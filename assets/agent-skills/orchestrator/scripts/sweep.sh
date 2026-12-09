#!/usr/bin/env bash
# Orchestrator sweep helpers for a paw-* tmux session.
#
# Generalized helper installed by `git paw init` into
# `<repo>/.git-paw/scripts/sweep.sh`. The orchestrator invokes this
# script via relative path from the repo root; it discovers everything it needs at runtime:
#
#   - session name from <repo>/.git-paw/sessions/*.json (most recently
#     modified file's session_name field),
#   - broker URL from GIT_PAW_BROKER_URL, else <repo>/.git-paw/config.toml
#     [broker] port and bind, else `git paw __broker-url`,
#   - test command from <repo>/.git-paw/config.toml [orchestrator.gates] (version-1 [supervisor] fallback)
#     test_command (commands that need it no-op with a message when unset).
#
# Subcommands implemented (per supervisor-bugfixes-v0-5-x §3.2):
#   snapshot                            — capture-pane tail of every coding pane
#   capture <agent|pane>                — single-pane full tail-50 capture
#   approve <agent|pane>                — take the pane's exclusive approval claim,
#                                         re-confirm live prompt on a fresh capture,
#                                         then answer it ONCE with option 1 + Enter;
#                                         judges no command, never selects a durable
#                                         grant; refuses any pane the discovery roster does not list as a coding agent (pane 0 without a roster) and skips a pane
#                                         another approver has claimed. Run only by a
#                                         human, or by the orchestrator on the human's
#                                         explicit instruction
#   status [--all]                      — broker /status, phantoms filtered by default
#   worktrees-status                    — uncommitted-file count per agent worktree
#   inbox                               — agent.question/feedback/blocked from the orchestrator inbox
#   feedback-gate [--tell] <agent> <gate> <msg…>
#                                       — publish agent.feedback with bracketed gate prefix;
#                                         --tell also types it into the agent's pane and,
#                                         when that reports delivered, records the seq at
#                                         the broker as pane-delivered
#   verified [--sha <sha>] <agent> <msg…>
#                                       — publish agent.verified with the verified tip
#                                         (the agent worktree's HEAD unless --sha)
#   freeze <agent>                      — mark the agent's branch under verification:
#                                         write paw-frozen and publish orchestrator.freeze
#   unfreeze <agent>                    — remove a stale paw-frozen marker (no verdict)
#   status-publish [--phase <p>] [--detail '<obj>'] <msg…>
#                                       — publish agent.status as orchestrator
#                                         (--phase / --detail are optional; the
#                                         plain <msg…> form is unchanged)
#   learn <category> <title> <body-json>
#                                       — publish agent.learning as orchestrator
#                                         (least-privilege publish path for
#                                         qualitative learnings; body passes
#                                         through verbatim)

set -u

# A delegate run (GIT_PAW_DELEGATE set, any value) returns its result on its
# standard output, never as a broker message or a keystroke into a pane. Inside
# one, every subcommand is refused here, before any broker or pane is reached.
if [[ -n "${GIT_PAW_DELEGATE+set}" ]]; then
  echo "sweep.sh: refused inside a delegate run (GIT_PAW_DELEGATE=${GIT_PAW_DELEGATE}): a delegate publishes nothing and types into no pane; its result is its standard output" >&2
  exit 3
fi

# ---------------------------------------------------------------------------
# Discovery: project root, paw dir, broker URL, session name, test command.
#
# The project root, `.git-paw` paths, Python 3 interpreter and
# `discover_broker_url` all come from the shared preamble `_paw_common.sh`,
# installed beside this script — in its package's `.git-paw/skills/<package>/scripts/`
# and in the compatibility copy `.git-paw/scripts/` — by `git paw init` and
# `git paw start`. Resolving it relative to this file's own location works from
# either installed directory.
# ---------------------------------------------------------------------------

PAW_SCRIPT_NAME="sweep.sh"
_PAW_COMMON="$(cd "$(dirname "${BASH_SOURCE[0]:-$0}")" && pwd)/_paw_common.sh"
# shellcheck source=_paw_common.sh
if [[ ! -r "${_PAW_COMMON}" ]] || ! . "${_PAW_COMMON}"; then
  echo "sweep.sh: cannot load shared preamble '${_PAW_COMMON}' — re-run \`git paw init\`" >&2
  exit 3
fi

SESSIONS_DIR="${MAIN_ROOT}/.git-paw/sessions"

# Discover the active session name.
#
# Prefers the per-repo discovery JSON in .git-paw/sessions/ (the richer
# surface — `git paw start` writes session_name + the agent roster there).
# When no JSON is present (e.g. the supervisor attached to a pre-existing
# paw-* session created outside the normal start flow), falls back to the
# live tmux session via $TMUX / `tmux display-message -p '#S'`, so the
# session file never needs to be hand-authored.
discover_session_name() {
  local name=""
  if [[ -d "${SESSIONS_DIR}" ]]; then
    local newest
    # Pick the most recently modified *.json. Use Python so we don't depend
    # on GNU vs BSD `stat`/`find` flag differences.
    newest=$(
      "${PY}" - "${SESSIONS_DIR}" <<'PY'
import os, sys
d = sys.argv[1]
try:
    files = [os.path.join(d, f) for f in os.listdir(d) if f.endswith(".json")]
except FileNotFoundError:
    sys.exit(0)
if not files:
    sys.exit(0)
files.sort(key=lambda p: os.path.getmtime(p), reverse=True)
print(files[0])
PY
    )
    if [[ -n "${newest}" ]]; then
      name=$(
        "${PY}" - "${newest}" <<'PY'
import json, sys
with open(sys.argv[1]) as f:
    data = json.load(f)
name = data.get("session_name")
if name:
    print(name)
PY
      )
    fi
  fi
  # Fall back to the live tmux session when no per-repo JSON yielded a name.
  if [[ -z "${name}" && -n "${TMUX:-}" ]]; then
    name=$(tmux display-message -p '#S' 2>/dev/null)
  fi
  if [[ -z "${name}" ]]; then
    return 1
  fi
  printf '%s\n' "${name}"
}

# Read one value from config.toml: the first of the candidate
# "<section>.<key>" locations that the file sets. Candidates name the
# version-2 location first and its version-1 [supervisor] fallback second,
# mirroring the in-memory config migration. Reads through tomllib (or tomli)
# when available, else through a line-based regex over the section headers.
# Prints the raw value (a string unquoted), or nothing when no candidate is set.
read_config_value() {
  if [[ ! -f "${CONFIG_TOML}" ]]; then
    return
  fi
  "${PY}" - "${CONFIG_TOML}" "$@" <<'PY'
import re
import sys

path, candidates = sys.argv[1], sys.argv[2:]

try:
    import tomllib
except ModuleNotFoundError:
    try:
        import tomli as tomllib
    except ModuleNotFoundError:
        tomllib = None


def split(candidate):
    section, _, key = candidate.rpartition(".")
    return section, key


if tomllib is None:
    text = open(path).read()
    for candidate in candidates:
        section, key = split(candidate)
        header = "[" + section + "]"
        inside = False
        pat = re.compile(r"^\s*" + re.escape(key) + r"\s*=\s*(\"([^\"]*)\"|(-?\d+))")
        found = None
        for line in text.splitlines():
            stripped = line.strip()
            if stripped.startswith("[") and stripped.endswith("]"):
                inside = stripped == header
                continue
            if not inside:
                continue
            m = pat.match(line)
            if m:
                found = m.group(2) if m.group(2) is not None else m.group(3)
                break
        if found is not None:
            print(found)
            break
else:
    with open(path, "rb") as f:
        data = tomllib.load(f)
    for candidate in candidates:
        section, key = split(candidate)
        table = data
        for part in section.split("."):
            table = table.get(part, {}) if isinstance(table, dict) else {}
        value = table.get(key) if isinstance(table, dict) else None
        if value is None or isinstance(value, bool):
            continue
        print(value)
        break
PY
}

# The gate test command: [orchestrator.gates] test_command, else the
# version-1 [supervisor] test_command. Prints empty string if unset; callers
# SHALL check for non-empty before using.
discover_test_command() {
  read_config_value orchestrator.gates.test_command supervisor.test_command
}

# An integer stuck-detection window from [drive] <field>, else the version-1
# [supervisor] <v1_field>. Prints <default> when neither is set to an integer.
discover_drive_int() {
  local field=$1 v1_field=$2 default=$3 value
  value=$(read_config_value "drive.${field}" "supervisor.${v1_field}")
  if [[ "${value}" =~ ^[0-9]+$ ]]; then
    printf '%s\n' "${value}"
  else
    printf '%s\n' "${default}"
  fi
}

# Most-recently-modified session JSON path (for pane->agent resolution).
discover_session_file() {
  if [[ ! -d "${SESSIONS_DIR}" ]]; then
    return 1
  fi
  "${PY}" - "${SESSIONS_DIR}" <<'PY'
import os, sys
d = sys.argv[1]
try:
    files = [os.path.join(d, f) for f in os.listdir(d) if f.endswith(".json")]
except FileNotFoundError:
    sys.exit(0)
if not files:
    sys.exit(0)
files.sort(key=lambda p: os.path.getmtime(p), reverse=True)
print(files[0])
PY
}

SESSION=$(discover_session_name || true)
SESSION_FILE=$(discover_session_file || true)
# The broker URL resolves on first use, once per process: a verb that never
# talks to the broker, and the usage text, start no `git paw __broker-url`.
BROKER=""
ensure_broker() {
  if [[ -z "${BROKER}" ]]; then
    BROKER=$(discover_broker_url)
  fi
}

# --- Bug 4: stuck-on-prompt detection tuning ---------------------------------
# A pane is "stuck on prompt" when its capture matches a permission/paste-buffer
# marker AND the agent's broker last_seen has not advanced for more than
# STUCK_THRESHOLD_SECONDS. The helper dedups repeat detections of the same
# (agent_id, prompt-shape) within STUCK_DEDUP_WINDOW_SECONDS so a persistently
# stuck agent produces exactly one synthetic publish per detection window.
STUCK_THRESHOLD_SECONDS=30
STUCK_DEDUP_WINDOW_SECONDS=300
# Every prompt-shape value below is sourced from the resolved CLI profile
# (cli-prompt-profiles capability, D3) via `git paw __prompt-profile --all`,
# so this and the compiled Rust detector cannot drift. The literals assigned
# here are only the fallbacks used when the binary is not resolvable; the
# profile is read on first use by ensure_session_profile (one binary call for
# the session CLI, one per other pane CLI), never at load.
STUCK_MARKERS_REGEX='Do you want to proceed|Do you want to allow|requires approval|Allow this command|\(y/n\)|\[y/N\]'
STUCK_DEDUP_FILE="${MAIN_ROOT}/.git-paw/.sweep-stuck-dedup"

# Live-prompt structural markers (approve-send gate). Textual markers of a
# LIVE permission prompt, matched case-insensitively; numbered option lines
# (`1.` / `2)`) anchor a multi-option prompt whose question sits above the
# 4-line tail (block window: last 15 non-blank lines) at the capture's true
# end. Detection also searches upward over a bounded trailing region above
# that end -- see is_live_capture below for the full anchored-search and
# footer-shape discipline. Sourced from the resolved profile so this helper
# and the compiled detector (src/supervisor/permission_prompt.rs) agree on
# what "live" means.
LIVE_PROMPT_MARKERS_REGEX='do you want to|esc to cancel'
# Widest number of trailing non-blank lines of non-prompt content (a task
# list, a status strip, a progress footer) tolerated between a modal's own
# footer and the end of the capture. Mirrors LIVE_PROMPT_TRAILING_BOUND in
# src/supervisor/permission_prompt.rs -- keep both in lockstep.
LIVE_PROMPT_TRAILING_BOUND=10
# Marker drawn only while a modal is actively live -- never left behind by an
# already-answered prompt -- so it is the only marker allowed to anchor a
# match at a bounded offset above the capture's end. Mirrors
# LIVE_PROMPT_FOOTER_MARKERS in src/supervisor/permission_prompt.rs: a bare
# confirmation question on its own must NOT extend past the narrow 4-line
# tail, or an answered prompt followed by ordinary command output would
# misread as live.
LIVE_PROMPT_FOOTER_REGEX='esc to cancel'
# Anchored form of the marker above: must START the line (once leading TUI
# decoration and an optional open-paren are skipped), not merely appear
# ANYWHERE in it. Mirrors is_footer_line in src/supervisor/permission_prompt.rs.
# Gate-review safety finding: a bare substring check at a bounded offset
# above the capture's end also fires on narration ("the footer reads \"Esc to
# cancel\" below it") or grep-style output that happens to echo the marker
# text -- neither is a live modal. This anchored form, combined with the
# option-line check in LIVE_PROMPT_OPTION_REGEX, requires the modal's actual
# shape instead of a lone string.
# Leading TUI decoration: box-drawing glyphs and bullets, a terminal-rendering
# detail shared by every CLI. The selection cursor is NOT in this class: it is
# CLI prompt shape, read from the resolved profile's menu_cursor_glyphs (each
# glyph regex-escaped by the binary; the literal is only the fallback used
# when the binary cannot answer) and matched only where an option line or the
# footer follows it, so a leading `>` in command text is never taken for one.
DECORATION_CLASS='[[:space:]│─╭╮╰╯├┤┐└┘┌⎿●•*·]'
MENU_CURSOR_GLYPHS_REGEX='❯|›|>'
# The optional cursor-glyph group, empty when the profile names no glyph.
cursor_group() {
  if [[ -n "${MENU_CURSOR_GLYPHS_REGEX}" ]]; then
    printf '(%s)?' "${MENU_CURSOR_GLYPHS_REGEX}"
  fi
}
derive_footer_regex() {
  LIVE_PROMPT_FOOTER_LINE_REGEX="^${DECORATION_CLASS}*$(cursor_group)[[:space:]]*\(?(${LIVE_PROMPT_FOOTER_REGEX})"
}
derive_footer_regex
# A numbered option line once its leading TUI decoration (box-drawing glyphs,
# bullets, the selection caret) is skipped. The decoration class is a
# terminal-rendering detail shared by every CLI, not vendor prompt shape, so
# it stays here; the digit/punctuation shape itself comes from the resolved
# profile's option_line_pattern (mirrors strip_decoration + is_option_line in
# src/supervisor/permission_prompt.rs).
#
# The same shape anchored on option ONE specifically. cmd_approve presses `1`,
# so `1` is the only line whose wording it may act on -- matching any numbered
# line would let it clear a prompt after inspecting option 2 or 3. Derived by
# narrowing the profile pattern's digit class; if the override has no `[0-9]`
# to narrow, fall back to a compiled literal rather than silently reusing the
# any-digit pattern.
derive_option_regexes() {
  local digit=$1 one
  LIVE_PROMPT_OPTION_REGEX="^${DECORATION_CLASS}*$(cursor_group)[[:space:]]*${digit#^}"
  one=${digit//\[0-9\]/1}
  if [[ "${one}" == "${digit}" ]]; then
    one='^1[.)]'
  fi
  LIVE_PROMPT_OPTION_ONE_REGEX="^${DECORATION_CLASS}*$(cursor_group)[[:space:]]*${one#^}"
}
OPTION_LINE_PATTERN_FALLBACK='^[0-9][.)]'
derive_option_regexes "${OPTION_LINE_PATTERN_FALLBACK}"
# The CLI's composer/input-line sigils (e.g. `>`, `❯`), sourced from the
# resolved profile's input_sigils. A line carrying one of these with no
# option-line text following it is a CANDIDATE idle input box -- mirrors
# is_idle_input_box_line in src/supervisor/permission_prompt.rs. Gate-review safety
# finding: a real live modal REPLACES the input box while it is up, so an idle
# input-box line appearing below a shape-gated footer match (e.g. the
# orchestrator's own terminal (or, in a legacy session, a supervisor pane)
# echoing another pane's modal via `sweep.sh capture`,
# with its own idle composer below) means the footer is quoted/historical
# content, not an active modal.
#
# The `│` border is OPTIONAL in INPUT_BOX_LINE_REGEX: ground-truthed against a
# live `tmux capture-pane -p`, current Claude Code's idle input box has NO
# side borders at all -- a rule line (RULE_LINE_REGEX), the bare sigil line,
# another rule line, then the mode strip. A borderless sigil line only counts
# as the input box when the line immediately above it is a pure rule line
# (see is_idle_input_box_line); a bordered line always counts.
# Durable-grant markers (the "and do not ask again" option wording).
# cmd_approve refuses to press an option 1 that carries one, because that
# answer writes a permanent permission rule the human did not ask for.
#
# TWO regexes, checked as OR, and that is deliberate. The profile-sourced one
# carries the resolved CLI wording; `git paw __prompt-profile` already renders
# its apostrophe as a both-forms character class, so the terminal may draw
# either an ASCII apostrophe or the Unicode right single quote. But a profile
# is operator-supplied data: an override NARROWING the marker to something
# that never matches would disarm the guard entirely. So a compiled fallback
# is ALWAYS checked alongside it -- a profile can widen what counts as a
# durable grant, never shrink it. That is the fail-closed direction.
#
# The compiled fallback is punctuation-free on purpose: this file must stay
# free of apostrophes, which desync quoting inside its `$(cat <<'PY' ... )`
# heredocs.
BROAD_GRANT_MARKER_REGEX='ask again'
BROAD_GRANT_COMPILED_REGEX='ask again'

INPUT_SIGILS_REGEX='>|❯'
INPUT_BOX_LINE_REGEX="^[[:space:]]*│?[[:space:]]*(${INPUT_SIGILS_REGEX})"
RULE_LINE_REGEX='^[─━═-]+$'

# --- Additional stuck shapes: stream-timeout, context-bloat, no-progress -----
# A coding agent's CLI API call can fail mid-stream (transport error / timeout)
# and sit dead with no permission marker present; and its context can bloat past
# the point where the CLI surfaces a `/clear to save <N>k tokens` hint. Both are
# pane-text markers sourced from the resolved profile, same as
# STUCK_MARKERS_REGEX above.
STREAM_TIMEOUT_MARKERS_REGEX='Request timed out|Request timeout|stream error|stream timed out|stream disconnected|transport error|Connection error|error streaming'
# Group 2 captures N (thousands of tokens) from a `/clear to save <N>k tokens`
# (or `/compact ...`) hint; the leading slash is optional for CLI variants.
CONTEXT_BLOAT_MARKER_REGEX='/?(clear|compact) to save ([0-9]+)k tokens'
# A paste-aware CLI's own "N lines pasted" acknowledgement, e.g. `Pasted text
# #1`; also sourced from the resolved profile.
PASTE_BUFFER_MARKER_REGEX='Pasted text #[0-9]'
# Text a CLI draws only while a turn is running (e.g. `esc to interrupt`).
# Mirrors pane_is_mid_response in src/supervisor/drive.rs: a pane showing one
# is busy even when its input box is drawn, so it is never finished-idle.
MID_RESPONSE_MARKERS_REGEX='esc to interrupt|ctrl\+c to interrupt'

# --- Per-pane profile (cli-profile-threading) --------------------------------
# Every field above resolves for the session CLI. A pane whose roster entry
# records its own CLI is read with the profile of THAT CLI instead, the same
# resolution the compiled detectors use: use_pane_profile re-resolves the
# fields through `git paw __prompt-profile --all --cli`, at most once per
# distinct CLI per invocation, and a pane with no recorded CLI keeps the
# session set.
PROFILE_VARS=(STUCK_MARKERS_REGEX LIVE_PROMPT_MARKERS_REGEX MENU_CURSOR_GLYPHS_REGEX
  LIVE_PROMPT_FOOTER_LINE_REGEX LIVE_PROMPT_OPTION_REGEX
  LIVE_PROMPT_OPTION_ONE_REGEX BROAD_GRANT_MARKER_REGEX INPUT_SIGILS_REGEX
  INPUT_BOX_LINE_REGEX STREAM_TIMEOUT_MARKERS_REGEX CONTEXT_BLOAT_MARKER_REGEX
  PASTE_BUFFER_MARKER_REGEX MID_RESPONSE_MARKERS_REGEX)

# Saves (save) or restores (load) every PROFILE_VARS value under <key>.
profile_set() {
  local action=$1 key=$2 var slot
  for var in "${PROFILE_VARS[@]}"; do
    slot="_PAWP_${key}_${var}"
    if [[ "${action}" == "save" ]]; then
      printf -v "${slot}" '%s' "${!var}"
    else
      printf -v "${var}" '%s' "${!slot}"
    fi
  done
}
# Resolves every profile field for <cli> (the session CLI when empty) with
# one `git paw __prompt-profile --all` call. Each field the binary cannot
# resolve keeps its current value: the compiled fallback for the session set,
# the session value for a pane CLI. The option-line shape falls back to the
# compiled literal either way.
resolve_profile_fields() {
  local option_line="${OPTION_LINE_PATTERN_FALLBACK}"
  paw_load_profile_fields "${1:-}"
  paw_profile_field_into STUCK_MARKERS_REGEX approval_markers
  paw_profile_field_into LIVE_PROMPT_MARKERS_REGEX live_prompt_markers
  paw_profile_field_into MENU_CURSOR_GLYPHS_REGEX menu_cursor_glyphs
  paw_profile_field_into option_line option_line_pattern
  paw_profile_field_into BROAD_GRANT_MARKER_REGEX broad_grant_marker
  paw_profile_field_into INPUT_SIGILS_REGEX input_sigils
  paw_profile_field_into STREAM_TIMEOUT_MARKERS_REGEX stream_error_markers
  paw_profile_field_into CONTEXT_BLOAT_MARKER_REGEX context_bloat_pattern
  paw_profile_field_into PASTE_BUFFER_MARKER_REGEX paste_buffer_pattern
  paw_profile_field_into MID_RESPONSE_MARKERS_REGEX mid_response_markers
  derive_footer_regex
  derive_option_regexes "${option_line}"
  INPUT_BOX_LINE_REGEX="^[[:space:]]*│?[[:space:]]*(${INPUT_SIGILS_REGEX})"
}

# Resolves the session CLI profile on first use and saves it as the session
# set; later calls are free.
_PAW_SESSION_PROFILE_LOADED=""
ensure_session_profile() {
  if [[ -z "${_PAW_SESSION_PROFILE_LOADED}" ]]; then
    resolve_profile_fields ""
    profile_set save session
    _PAW_SESSION_PROFILE_LOADED=1
  fi
}

# Resolves every profile field for <cli>, starting from the session set so a
# field the binary cannot resolve keeps the session value.
resolve_cli_profile() {
  ensure_session_profile
  profile_set load session
  resolve_profile_fields "$1"
}

# Loads the profile of the CLI the roster records for pane <pane>.
use_pane_profile() {
  use_cli_profile "$(roster_cli_for_pane "${1}")"
}

# Loads the profile of the CLI the roster records for agent <agent_id>.
use_agent_profile() {
  use_cli_profile "$(roster_cli_for_agent "${1}")"
}

# Loads the profile of <cli>, or the session set when <cli> is empty.
use_cli_profile() {
  local cli=$1 key loaded
  ensure_session_profile
  if [[ -z "${cli}" ]]; then
    profile_set load session
    return 0
  fi
  # Hex-encode the CLI name: injective, and always a valid variable name.
  key="c_$(printf '%s' "${cli}" | od -An -tx1 | tr -d ' \n')"
  loaded="_PAWP_${key}_LOADED"
  if [[ -n "${!loaded:-}" ]]; then
    profile_set load "${key}"
    return 0
  fi
  resolve_cli_profile "${cli}"
  profile_set save "${key}"
  printf -v "${loaded}" '%s' 1
}
# No-progress heartbeat snapshot: one line per agent,
# `agent<TAB>checkbox_count<TAB>commit_count<TAB>timestamp`.
SWEEP_PROGRESS_FILE="${MAIN_ROOT}/.git-paw/.sweep-progress"

# Detection thresholds/windows, read from [drive] (version-1 [supervisor]) with documented
# defaults (no-progress ~25 min, context-bloat 250k tokens, blocked-on-
# orchestrator ~15 min). See src/config/supervisor.rs SupervisorConfig for the field docs.
# Read on first use, once per process.
NO_PROGRESS_WINDOW_SECONDS=""
CONTEXT_BLOAT_THRESHOLD_K=""
BLOCKED_ON_ORCHESTRATOR_WINDOW_SECONDS=""
ensure_drive_tunables() {
  if [[ -z "${NO_PROGRESS_WINDOW_SECONDS}" ]]; then
    NO_PROGRESS_WINDOW_SECONDS=$(discover_drive_int no_progress_window_seconds no_progress_window_seconds 1500)
    CONTEXT_BLOAT_THRESHOLD_K=$(discover_drive_int context_bloat_threshold_k context_bloat_threshold_k 250)
    BLOCKED_ON_ORCHESTRATOR_WINDOW_SECONDS=$(discover_drive_int blocked_on_orchestrator_window_seconds blocked_on_supervisor_window_seconds 900)
  fi
}

if [[ -z "${SESSION}" ]]; then
  # `status`, `verified`, `feedback-gate`, `status-publish`, and `inbox`
  # don't need a tmux session — only broker access. Tmux-touching commands
  # below fail loudly if SESSION is empty.
  SESSION=""
fi

# Discover coding-agent pane indices for the session. Excludes:
#   - dashboard pane (pane_current_command == "git-paw", or title "dashboard")
#   - supervisor pane (title "supervisor"), present only in legacy sessions
#     launched before the orchestrator moved outside the session
discover_coding_panes() {
  [[ -z "${SESSION}" ]] && return
  # Window 0 explicitly: a bare session target lists only the CURRENT window,
  # and the broker host lives in its own `broker` window.
  tmux list-panes -t "${SESSION}:0" -F "#{pane_index} #{pane_current_command} #{pane_title}" 2>/dev/null \
    | while read -r idx cmd title; do
        case "${cmd}" in
          git-paw|git-paw-dashboard) continue ;;
        esac
        case "${title}" in
          dashboard|supervisor) continue ;;
        esac
        echo "${idx}"
      done
}

PANES=()
while IFS= read -r idx; do
  [[ -n "${idx}" ]] && PANES+=("${idx}")
done < <(discover_coding_panes)
PANE_COUNT=${#PANES[@]}

usage() {
  # The usage text starts no git paw call: the broker URL shows only when it
  # was already resolved or is set in the environment.
  local test_command
  test_command=$(discover_test_command)
  ensure_drive_tunables
  printf 'usage: %s <subcommand> [args]\n' "$0" >&2
  cat >&2 <<'USAGE'

  snapshot                            capture-pane tail of every coding-agent pane
  capture <agent|pane>                single-pane full tail-50 capture
  approve <agent|pane>                re-confirm live prompt on a fresh capture, then
                                      answer it once with option 1 + Enter; judges no
                                      command and never selects a durable grant;
                                      refuses a pane the roster does not list as a coding agent; skips a pane another approver
                                      has claimed
  tell <agent|pane> [<message…>]      type a message into a coding agent and verify it
                                      submitted (no message arguments: read it from stdin);
                                      prints delivered / wedged / refused: <reason> and
                                      exits 0 / 2 / 3, or 4 when git paw __send fails;
                                      refuses a live permission prompt, a selection menu,
                                      a busy or mid-response pane, text already in the
                                      input line, a non-agent target and a linked worktree
  detect-stuck [--verbose]            flag stuck agents (prompt/stream-timeout/bloat/no-progress/
                                      finished-idle/blocked); a repeat of a detection already
                                      published prints nothing, or one stderr line with --verbose.
                                      finished-idle: committed, idle input box, counters unchanged
  stuck-eval [--verbose] <agent> <last_seen> [checkbox_count] [commit_count] [blocked_age] [status]
                                      (stdin: capture) run the stuck decision for one agent;
                                      status is its broker status (done, verified, committed, ...)
  status [--all]                      broker /status, one line per agent (phantoms filtered)
  events <since> [wait]               long-poll broker /log from the <since> cursor (default
                                      wait 30s) and print one JSON object
                                      {entries, last_seq, epoch, wave}; read-only — sends no
                                      keystroke and publishes nothing. Pass since=0 again
                                      whenever `epoch` changes (the broker restarted and its
                                      sequence numbers began again). With no broker it
                                      prints {"no_session": true} and exits 0
  worktrees-status                    uncommitted-file count per agent worktree
  inbox                               orchestrator inbox payloads (question/feedback/blocked)
  feedback-gate [--tell] <agent> <gate> <msg…>
                                      publish agent.feedback with bracketed gate prefix.
                                      --tell then types the same text into the agent's
                                      pane as tell does, prints its result, and on
                                      delivered records the seq at the broker as
                                      pane-delivered (a later commit raises no
                                      [delivery] question for it); exits as tell does.
                                      A plain tell records nothing
  verified [--sha <sha>] <agent> <msg…>
                                      publish agent.verified carrying the verified
                                      tip (the agent worktree's HEAD unless --sha);
                                      lifts a freeze first
  freeze <agent>                      freeze the agent's branch before the first
                                      gate: writes paw-frozen (the worker's commits
                                      are refused) and publishes orchestrator.freeze.
                                      verified or feedback-gate lifts it
  unfreeze <agent>                    remove a stale freeze marker left without a
                                      verdict (e.g. after an orchestrator crash);
                                      publishes nothing
  conflict-ack <agent-a> <agent-b> <file> [note…]
                                      record that an in-flight conflict has been
                                      adjudicated; stops further escalation
                                      questions for that pair and file while the
                                      detector keeps tracking the overlap. Both
                                      agents are told; a default note explains
                                      there is nothing to fix if none is given
  answer <agent> <text> [re]          publish agent.answer from the orchestrator to <agent>
                                      (the asking agent); [re] names the question
  delivery <agent|pane> [<seq>]       has the agent read orchestrator message <seq>
                                      (its broker read cursor)? prints read /
                                      delivered (pane) / unread and exits 0 / 0 / 1;
                                      without <seq> lists each unread orchestrator
                                      message as `seq <N> age <age>` and each
                                      pane-delivered one as `seq <N> delivered (pane)`

  feedback-gate, verified, freeze, conflict-ack and answer end their success
  line with `(seq <N>)`, the broker sequence number of each message published,
  for a later `delivery` check.
  advanced-main [--sha <sha>] <merged-branch> <summary…>
                                      publish agent.advanced-main after a merge; run on
                                      the branch merged into — base, the 12-char HEAD
                                      SHA and the UTC time are resolved here; the
                                      merged tip is the branch's unless --sha (pass the
                                      target_tip finish reported: finish deletes the branch)
  status-publish [--phase <p>] [--detail '<obj>'] <msg…>
                                      publish an agent.status from agent_id="orchestrator";
                                      --phase adds a phase label, --detail a JSON-object detail
  learn <category> <title> <body-json>
                                      publish an agent.learning from agent_id="orchestrator"
                                      (least-privilege qualitative-learning publish path)

  <agent|pane>: an agent id (as status prints it) resolves to the pane its worktree
  owns now; a numeric pane index works as before. Exit 4 when git paw __pane fails.

USAGE
  cat >&2 <<USAGE
Discovered configuration:
  session:        ${SESSION:-<none>}
  broker:         ${BROKER:-${GIT_PAW_BROKER_URL:-<resolved on first use>}}
  project root:   ${PROJECT_ROOT}
  test_command:   ${test_command:-<unset>}
  stuck windows:  no-progress ${NO_PROGRESS_WINDOW_SECONDS}s, context-bloat ${CONTEXT_BLOAT_THRESHOLD_K}k, blocked-on-orchestrator ${BLOCKED_ON_ORCHESTRATOR_WINDOW_SECONDS}s
USAGE
}

# Abort a subcommand that needs the session when none could be resolved.
#
# Resolution is primary-then-secondary: the per-repo discovery file under
# `.git-paw/sessions/` is the real surface (it carries the agent roster), and
# an inference from the live multiplexer (`$TMUX`) is the secondary path, used
# when the supervisor attached to a pre-existing session. When neither
# resolves, say so explicitly and exit non-zero rather than letting the
# subcommand report an empty result as though it had done its work.
require_session() {
  if [[ -z "${SESSION}" ]]; then
    echo "sweep.sh: no session found — no discovery file under ${SESSIONS_DIR}" \
         "and no live session to infer from (\$TMUX unset)" >&2
    exit 3
  fi
  if [[ -z "${SESSION_FILE}" ]]; then
    echo "sweep.sh: warning: session '${SESSION}' was inferred from \$TMUX;" \
         "no discovery file under ${SESSIONS_DIR}, so panes cannot be mapped to agents" >&2
  fi
}

# Publish a JSON BrokerMessage payload to /publish via the shared preamble's
# status-checking publisher: a publish the broker rejects prints its error to
# stderr and returns non-zero, so no subcommand reports a rejected publish as
# done.
publish() {
  ensure_broker
  paw_publish "${BROKER}" "$1"
}

# Publish a verdict message (agent.verified, or agent.feedback from
# supervisor), which the broker accepts only with the session authority
# credential in the X-Paw-Authority header. The credential comes from
# `git paw __authority` (root checkout only; never read from a file here) and
# reaches curl as a header on STDIN (`-H @-`), so it is never on any argv,
# never in the JSON body, and never printed. A missing credential or a
# rejected publish exits non-zero. An optional second argument names another
# root-only broker path to POST the payload to (`/pane-delivered`); the
# default is `/publish`.
publish_verdict() {
  local payload=$1 path=${2:-/publish} authority body status rc
  ensure_broker
  if ! authority=$(git paw __authority); then
    echo "sweep.sh: cannot read the broker authority credential; run this from the" \
         "repository root of a running session" >&2
    return 1
  fi
  body=$(mktemp "${TMPDIR:-/tmp}/paw-publish.XXXXXX") || {
    echo "sweep.sh: cannot create a temporary file for the publish response" >&2
    return 1
  }
  status=$(printf 'X-Paw-Authority: %s\n' "${authority}" | \
    curl -sS "${PAW_BROKER_CURL_BOUNDS[@]}" -o "${body}" -w '%{http_code}' -X POST "${BROKER}${path}" \
      -H "Content-Type: application/json" -H @- \
      -d "${payload}" 2>>"${body}")
  rc=$?
  if [[ ${rc} -ne 0 || -z "${status}" || "${status}" == "000" ]]; then
    echo "sweep.sh: publish to ${BROKER}${path} failed — no response from the broker" >&2
    cat "${body}" >&2
    rm -f "${body}"
    return 1
  fi
  if [[ "${status}" != 2* ]]; then
    echo "sweep.sh: broker rejected the publish (HTTP ${status})" >&2
    cat "${body}" >&2
    rm -f "${body}"
    return 1
  fi
  cat "${body}"
  rm -f "${body}"
}

# Prints " (seq <N>)" for a /publish response body $1 that carries the
# message's sequence number, and nothing for one that does not (an older
# broker answers with an empty body). The body reaches Python through the
# environment, never argv.
seq_note() {
  PUBLISH_RESPONSE="$1" "${PY}" -c "$(cat <<'PY'
import json, os
try:
    seq = json.loads(os.environ.get("PUBLISH_RESPONSE", "")).get("seq")
except Exception:  # noqa: BLE001
    seq = None
if isinstance(seq, int) and not isinstance(seq, bool):
    print(f" (seq {seq})", end="")
PY
)"
}

# Prints the bare sequence number a /publish response body $1 carries, and
# nothing when it carries none.
published_seq() {
  local note
  note=$(seq_note "$1")
  note=${note# (seq }
  printf '%s' "${note%)}"
}

cmd_snapshot() {
  require_session
  if [[ ${PANE_COUNT} -eq 0 ]]; then
    echo "no coding panes discovered in session '${SESSION}'" >&2
    return 0
  fi
  for p in "${PANES[@]}"; do
    echo "=== pane ${p} ==="
    tmux capture-pane -t "${SESSION}:0.${p}" -p -S -20 2>&1 | tail -20
  done
}

# Resolves a verb's target, an agent id or a numeric pane index, through
# `git paw __pane`, which applies the owner rule `__send` uses: the live pane
# whose working directory lies in the agent's worktree. Digits are a pane
# index, resolved to the agent that owns it; any other argument is an agent id,
# resolved to its pane. No agent id is digits only, since the broker's id rule
# needs a separator. Sets TARGET_AGENT, TARGET_PANE and TARGET_CLI (the CLI
# the session records for that agent; may be empty) and returns 0; on a
# refusal sets TARGET_REFUSAL to the `refused:` line and returns 3; returns 4
# when `__pane` fails or is missing, as on an older git-paw. An id is never
# handed to tmux: only the resolved numeric index is.
resolve_target() {
  local target=$1 flag out rc=0 err
  TARGET_ERROR=""
  TARGET_AGENT=""
  TARGET_PANE=""
  TARGET_CLI=""
  TARGET_REFUSAL=""
  if [[ "${target}" =~ ^[0-9]+$ ]]; then
    flag="--pane=${target}"
  else
    flag="--agent=${target}"
  fi
  # The result comes from stdout only; stderr is kept apart, for the error
  # report, so nothing it prints can pass for a result.
  err=$(mktemp "${TMPDIR:-/tmp}/paw-pane.XXXXXX") || return 4
  out=$(git paw __pane "${flag}" 2>"${err}") || rc=$?
  TARGET_ERROR=$(cat "${err}")
  rm -f "${err}"
  case "${rc}:${out}" in
    3:refused:*)
      TARGET_REFUSAL=${out}
      return 3
      ;;
    0:*)
      if [[ "${out}" != *$'\n'* ]]; then
        read -r TARGET_AGENT TARGET_PANE TARGET_CLI <<<"${out}"
        if [[ -n "${TARGET_AGENT}" && "${TARGET_PANE}" =~ ^[0-9]+$ ]]; then
          return 0
        fi
      fi
      ;;
  esac
  TARGET_AGENT=""
  TARGET_PANE=""
  TARGET_CLI=""
  return 4
}

# Succeeds when <target> has the shape of a broker agent id (the rule
# cmd_status mirrors), so only such a target is ever looked up as an id.
is_agent_id_shape() {
  [[ "$1" =~ ^[a-z0-9][a-z0-9-]*[/-][a-z0-9][a-z0-9-]*$ ]]
}

# Reports a failed `__pane` lookup on stderr; exit 4 means the binary could
# not answer.
target_lookup_failed() {
  if [[ "${TARGET_ERROR}" == *"unrecognized subcommand"* ]]; then
    echo "error: git paw __pane is missing; this git-paw predates agent-id targets" >&2
  else
    echo "error: git paw __pane failed: ${TARGET_ERROR:-no output}" >&2
  fi
  exit 4
}

cmd_capture() {
  require_session
  local target=${1:-} pane
  if [[ -z "${target}" ]]; then
    echo "usage: $0 capture <agent|pane>" >&2
    exit 2
  fi
  if [[ "${target}" =~ ^[0-9]+$ ]]; then
    pane=${target}
  elif is_agent_id_shape "${target}"; then
    resolve_target "${target}"
    case $? in
      0) ;;
      3)
        printf '%s\n' "${TARGET_REFUSAL}" >&2
        exit 3
        ;;
      *) target_lookup_failed ;;
    esac
    pane=${TARGET_PANE}
    echo "=== ${TARGET_AGENT} (pane ${pane}) ===" >&2
  else
    # tmux resolves `.` and pattern targets to some pane, so only a numeric
    # index ever reaches it.
    echo "refused: capture takes an agent id or a numeric pane index, not ${target}" >&2
    exit 2
  fi
  tmux capture-pane -t "${SESSION}:0.${pane}" -p -S -50 2>&1 | tail -50
}

# ---------------------------------------------------------------------------
# Per-pane approval claim.
#
# Approval keystrokes reach a pane from this helper, from git-paw's in-process
# drive loop, and from its dashboard auto-approver — three separate processes.
# Each takes the pane's claim before sending, so two can never both land a
# keystroke on the same pane. The path formula and the TTL below MUST stay
# byte-identical to the ones the binary uses, or the exclusion stops spanning
# processes.
# ---------------------------------------------------------------------------

# Seconds after which an untouched claim is treated as abandoned by a
# hard-killed approver and may be stolen, bounding the wedge to one TTL.
# Mirror of the canonical supervisor::claim::CLAIM_TTL in the binary;
# tests/claim_ttl_parity.rs fails if the two disagree.
CLAIM_TTL_SECONDS=10

# Claim file for a pane: <main checkout>/.git-paw/tmp/approve-pane-<N>.claim —
# the path the binary claims at, so the exclusion spans a worktree-run helper.
claim_path() {
  printf '%s\n' "${MAIN_ROOT}/.git-paw/tmp/approve-pane-${1}.claim"
}

# Succeeds when the claim file exists and has gone untouched for longer than
# CLAIM_TTL_SECONDS. An unreadable claim is never reported abandoned.
claim_is_abandoned() {
  CLAIM_FILE="$1" CLAIM_TTL="${CLAIM_TTL_SECONDS}" "${PY}" -c "$(cat <<'PY'
import os, sys, time
try:
    age = time.time() - os.path.getmtime(os.environ["CLAIM_FILE"])
except OSError:
    sys.exit(1)
sys.exit(0 if age > float(os.environ["CLAIM_TTL"]) else 1)
PY
)"
}

# Path of the claim this process holds, released by the EXIT trap. Global, not
# local to cmd_approve, so the trap can still read it after that function
# returns.
PAW_CLAIM_FILE=""
release_pane_claim() {
  if [[ -n "${PAW_CLAIM_FILE}" ]]; then
    rm -f "${PAW_CLAIM_FILE}"
  fi
  return 0
}

# Atomically takes the claim at $1: 0 when acquired, 1 when another approver
# holds it. `set -C` (noclobber) makes the create-if-absent atomic, so exactly
# one of two concurrent acquirers wins. Acquisition is NON-BLOCKING — a caller
# that fails skips the pane rather than waiting. On success an EXIT trap is
# armed, so the claim is released on a normal exit, an error, and an interrupt.
acquire_pane_claim() {
  local claim=$1
  mkdir -p "$(dirname "${claim}")" 2>/dev/null || return 1
  if ! ( set -C; : > "${claim}" ) 2>/dev/null; then
    # Held. Steal it only if its owner left it untouched past the TTL, and only
    # once — a racer that wins the re-create keeps it and we skip the pane.
    claim_is_abandoned "${claim}" || return 1
    rm -f "${claim}" 2>/dev/null
    ( set -C; : > "${claim}" ) 2>/dev/null || return 1
  fi
  PAW_CLAIM_FILE="${claim}"
  trap release_pane_claim EXIT
  return 0
}

cmd_approve() {
  require_session
  local pane=${1:-} who="" owner="" owner_cli=""
  if [[ -z "${pane}" ]]; then
    echo "usage: $0 approve <agent|pane>" >&2
    exit 2
  fi
  # An agent id resolves to the pane its worktree owns before any other
  # check, so the sequence below always runs on a numeric index.
  if ! [[ "${pane}" =~ ^[0-9]+$ ]] && is_agent_id_shape "${pane}"; then
    resolve_target "${pane}"
    case $? in
      0) ;;
      3)
        echo "${pane} ${TARGET_REFUSAL}, no keys sent" >&2
        exit 3
        ;;
      *) target_lookup_failed ;;
    esac
    pane=${TARGET_PANE}
    owner=${TARGET_AGENT}
    owner_cli=${TARGET_CLI}
  fi
  # A pane is a numeric index, checked before the roster lookup: tmux resolves
  # a non-numeric target such as `.` to the active pane, so no other spelling
  # may reach the claim or any tmux call.
  if ! [[ "${pane}" =~ ^[0-9]+$ ]]; then
    echo "pane ${pane} refused: approve takes a numeric pane index, no keys sent (or an agent id such as feat-x)" >&2
    exit 2
  fi
  # Keys go only to a pane the discovery roster lists as a coding agent. The
  # dashboard, and any pane no roster entry claims, is refused by role, never
  # by index: pane 0 is the dashboard in a broker-enabled session but the
  # first coding agent in a broker-less one. With no readable roster, fall
  # back to refusing pane 0. For an agent id, the binary already proved the
  # pane is the one that roster agent's worktree owns now, so the recorded
  # pane_index -- stale after a restart or a remove/add -- is not consulted;
  # without a readable roster pane 0 is still refused.
  local roster_panes
  roster_panes=$(roster_pane_indices)
  if [[ -n "${owner}" ]]; then
    if [[ -z "${roster_panes}" && "${pane}" == "0" ]]; then
      echo "pane 0 excluded from blind send-keys (not a coding agent; no roster to check)"
      return 0
    fi
  elif [[ -n "${roster_panes}" ]]; then
    if ! grep -qxF -- "${pane}" <<<"${roster_panes}"; then
      echo "pane ${pane} excluded from blind send-keys (not a coding agent)"
      return 0
    fi
  elif [[ "${pane}" == "0" ]]; then
    echo "pane 0 excluded from blind send-keys (not a coding agent; no roster to check)"
    return 0
  fi
  # Take the pane's exclusive claim before doing anything else that could send
  # keys. git-paw's drive loop honours the same claim for its nudge and
  # buffered-input sends, so this helper and the loop never type into the same
  # pane at once.
  local claim
  claim=$(claim_path "${pane}")
  if ! acquire_pane_claim "${claim}"; then
    echo "pane ${pane} claimed by another approver, no keys sent (${claim})"
    return 0
  fi
  # A pane index names its agent too, when the binary can say which one owns
  # it. The lookup never admits a pane the roster check refused; it only
  # labels the result lines and picks the profile below.
  if [[ -z "${owner}" ]] && resolve_target "${pane}" && [[ "${TARGET_PANE}" == "${pane}" ]]; then
    owner=${TARGET_AGENT}
    owner_cli=${TARGET_CLI}
  fi
  if [[ -n "${owner}" ]]; then
    who=", agent ${owner}"
  fi
  # The re-confirm and the option-1 guard below read the prompt with the
  # profile of the CLI this pane runs, not the session CLI: the CLI the
  # binary names for the agent that owns the pane now, else the one the
  # discovery roster records for that agent, else the one recorded for the
  # pane index.
  if [[ -n "${owner_cli}" ]]; then
    use_cli_profile "${owner_cli}"
  elif [[ -n "${owner}" ]]; then
    use_agent_profile "${owner}"
  else
    use_pane_profile "${pane}"
  fi
  # Re-confirm a live permission prompt on a FRESH capture taken immediately
  # before sending keys (structural markers at the tail). If the prompt cleared
  # between the human deciding and now, send NOTHING -- a stray digit would
  # land in the agent's input box.
  local cap
  cap=$(tmux capture-pane -t "${SESSION}:0.${pane}" -p -S -50 2>/dev/null | tail -50)
  if ! is_live_capture "${cap}"; then
    echo "cleared before send, no keys sent (pane ${pane}${who})"
    return 0
  fi
  # Answer ONCE, with option 1. This helper judges no command -- the decision
  # to approve came from the human who ran it. Two guards stand between that
  # decision and the keystroke:
  #   1. option 1 must actually be on screen;
  #   2. option 1 must not itself read as a durable grant. On some prompt
  #      shapes the first option is "Yes, and do not ask again ...", and
  #      pressing it would write a permanent permission rule into the agent
  #      CLI's settings. git-paw never creates one of those on its own.
  #
  # Match option ONE specifically, and take the LAST such line in the capture.
  # The live modal is the bottom-most thing on screen, so its option 1 is the
  # last one; an earlier answered modal higher up cannot stand in for it. A
  # fixed-size window would be wrong here -- the live gate tolerates up to 13
  # trailing chrome lines, so a wrapped multi-option modal plus chrome can push
  # option 1 out of any fixed tail, and the guard would then inspect option 2
  # or 3 and clear a durable grant.
  local opt1
  opt1=$(grep -E "${LIVE_PROMPT_OPTION_ONE_REGEX}" <<<"${cap}" | tail -1)
  if [[ -z "${opt1}" ]]; then
    echo "no option 1 on screen, no keys sent (pane ${pane}${who})"
    return 0
  fi
  if grep -Eqi "${BROAD_GRANT_MARKER_REGEX}" <<<"${opt1}" \
    || grep -Eqi "${BROAD_GRANT_COMPILED_REGEX}" <<<"${opt1}"; then
    echo "option 1 reads as a durable grant, no keys sent (pane ${pane}${who})"
    return 0
  fi
  # Dispatch the digit and Enter as two separate keystrokes -- never a blind
  # cursor-movement sequence, whose landing option depends on the prompt shape
  # (Down+Enter selects "No" on a 2-option prompt and the permanent broad
  # grant on a 3-option one).
  tmux send-keys -t "${SESSION}:0.${pane}" 1 >/dev/null 2>&1
  sleep 0.05
  tmux send-keys -t "${SESSION}:0.${pane}" Enter >/dev/null 2>&1
  echo "approved pane ${pane} (option 1${who})"
}

# Types a message into a coding agent and verifies it submitted, through
# `git paw __send`, which reuses the submit-and-verify actuator of the drive
# loop with the CLI profile of that agent: text, settle delay, a separate
# Enter, a check that the input emptied, and a bounded recovery. The message
# goes on STDIN, so it never appears in the argv of `__send`; pass no message
# arguments and pipe it in to keep it out of the argv of this script too.
# Exit status: 0 delivered, 2 wedged, 3 refused (nothing sent), 4 error
# (`__send` failed or is missing, as on an older git-paw). `__send` itself
# takes the pane claim and refuses a live permission prompt, a selection
# menu, a non-agent target and a linked-worktree caller.
cmd_tell() {
  local agent=${1:-}
  if [[ -z "${agent}" ]]; then
    echo "refused: usage: $0 tell <agent|pane> [<message...>] (no message: read stdin)"
    exit 3
  fi
  shift
  # A pane index resolves to the agent whose worktree owns it; `__send` itself
  # addresses agents by id only.
  if [[ "${agent}" =~ ^[0-9]+$ ]]; then
    resolve_target "${agent}"
    case $? in
      0) agent=${TARGET_AGENT} ;;
      3)
        printf '%s\n' "${TARGET_REFUSAL}"
        exit 3
        ;;
      *) target_lookup_failed ;;
    esac
  fi
  local out rc=0
  # `--agent=<id>` in one word, so an id starting with `-` cannot be read as
  # a flag.
  if [[ $# -gt 0 ]]; then
    out=$(printf '%s' "$*" | git paw __send "--agent=${agent}") || rc=$?
  elif [[ -t 0 ]]; then
    echo "refused: no message given and stdin is a terminal"
    exit 3
  else
    out=$(git paw __send "--agent=${agent}") || rc=$?
  fi
  # Trust an exit status only together with the result line `__send` prints
  # for it, so a usage error from a git-paw without `__send` (exit 2) never
  # reads as wedged.
  case "${rc}:${out}" in
    0:delivered|2:wedged|3:refused:*)
      printf '%s\n' "${out}"
      return "${rc}"
      ;;
  esac
  if [[ -n "${out}" ]]; then
    printf '%s\n' "${out}" >&2
  fi
  echo "error: git paw __send failed (exit ${rc}); this git-paw may predate sweep.sh tell" >&2
  return 4
}

cmd_status() {
  ensure_broker
  local show_all=0
  if [[ "${1:-}" == "--all" ]]; then
    show_all=1
  fi
  # Pipe curl into python via `-c` so the script body doesn't compete
  # with the curl body for stdin (bash heredocs win over pipes, so
  # `python3 - <<'PY'` swallowed the pipe content and read its own body).
  # Known agents come from the session's own roster (`orchestrator` plus every
  # discovery-file `branch_id`), so an agent on any branch prefix — a
  # spec-driven `spec/…` branch, a `fix/…` branch, anything the operator chose
  # — is shown rather than hidden as a phantom. Without a discovery file the
  # roster is empty and the filter falls back to the broker's own agent-id
  # rule (`orchestrator` -- or its deprecated spelling `supervisor` -- or a
  # `<prefix>-<name>` / `<prefix>/<name>` slug).
  local roster
  roster=$(roster_agent_ids)
  curl -s "${PAW_BROKER_CURL_BOUNDS[@]}" "${BROKER}/status" | SHOW_ALL=${show_all} ROSTER="${roster}" "${PY}" -c "$(cat <<'PY'
import json, os, re, sys
try:
    data = json.load(sys.stdin)
except Exception as exc:  # noqa: BLE001
    print(f"sweep.sh: failed to parse broker /status: {exc}", file=sys.stderr)
    sys.exit(5)
show_all = os.environ.get("SHOW_ALL") == "1"
known = {line.strip() for line in os.environ.get("ROSTER", "").splitlines() if line.strip()}
broker_rule = re.compile(r"^(orchestrator|supervisor|[a-z0-9][a-z0-9-]*[/-][a-z0-9][a-z0-9-]*)$")
def is_known(aid):
    if aid in ("orchestrator", "supervisor"):
        return True
    if known:
        return aid in known
    return bool(broker_rule.match(aid))
phantoms = []
for a in data.get("agents", []):
    aid = a.get("agent_id", "?")
    if not show_all and not is_known(aid):
        phantoms.append(aid)
        continue
    print("{:40s} {:10s} {:>5}s".format(
        aid, a.get("status", "?"), a.get("last_seen_seconds", 0)
    ))
# A roster agent that has not published yet (a booting worker) still gets a
# row, so every launched agent is accounted for.
seen = {a.get("agent_id") for a in data.get("agents", [])}
roster = [line.strip() for line in os.environ.get("ROSTER", "").splitlines() if line.strip()]
for aid in dict.fromkeys(roster):
    if aid not in seen:
        print("{:40s} {:10s} {:>6}".format(aid, "not-seen", "-"))
if phantoms and not show_all:
    print("phantoms (use --all to show):", ", ".join(phantoms))
PY
)"
}

# Long-poll the broker's message log and print one JSON object
# {entries, last_seq, wave} on stdout.
#
# This is the read surface for an orchestrator that works a turn at a time:
# sampling pane state misses anything that happens and un-happens between two
# samples, while an ordered log read by cursor cannot. When the wait elapses
# with nothing new, the wave object still says whether the quiet is healthy
# or a stall.
#
# Read-only by construction: it GETs /log and /status, sends no keystroke and
# publishes nothing. With no reachable broker it prints an empty object with
# no_session true and exits 0, so a caller polling a repository with no live
# session gets an answer rather than an error.
cmd_events() {
  ensure_broker
  local since=${1:-0}
  local wait=${2:-30}
  if ! [[ "${since}" =~ ^[0-9]+$ ]] || ! [[ "${wait}" =~ ^[0-9]+$ ]]; then
    echo "usage: $0 events <since> [wait-seconds]" >&2
    exit 2
  fi

  local log status
  # --max-time must outlast the broker's own wait, or curl would abandon a
  # request the broker is legitimately still holding.
  log=$(curl -s "${PAW_BROKER_CURL_BOUNDS[@]}" --max-time "$((wait + 10))" "${BROKER}/log?since=${since}&wait=${wait}" || true)
  status=$(curl -s "${PAW_BROKER_CURL_BOUNDS[@]}" --max-time 5 "${BROKER}/status" || true)

  SINCE="${since}" LOG_JSON="${log}" STATUS_JSON="${status}" "${PY}" -c "$(cat <<'PY'
import json, os, sys
since = int(os.environ.get("SINCE", "0"))
def load(raw):
    if not raw:
        return None
    try:
        return json.loads(raw)
    except Exception:  # noqa: BLE001
        return None
log = load(os.environ.get("LOG_JSON", ""))
status = load(os.environ.get("STATUS_JSON", ""))
# No body at all (connection refused), an unparseable body, or a broker
# error object: in every case there are no entries to report and the
# caller must not read the empty result as "nothing happened".
if not isinstance(log, dict) or "entries" not in log:
    out = {"entries": [], "last_seq": since, "no_session": True}
    if isinstance(log, dict) and log.get("error"):
        out["error"] = str(log["error"])
    json.dump(out, sys.stdout)
    print()
    sys.exit(0)
out = {
    "entries": log.get("entries", []),
    "last_seq": log.get("last_seq", since),
}
# Identifies the broker instance. Sequence numbers restart at zero on
# every broker start, so a caller whose recorded epoch changes must pass
# since=0 next time or it will sit above everything the new broker
# appends and time out forever.
if "epoch" in log:
    out["epoch"] = log["epoch"]
if isinstance(status, dict) and isinstance(status.get("wave"), dict):
    out["wave"] = status["wave"]
json.dump(out, sys.stdout)
print()
PY
)"
}

cmd_worktrees_status() {
  # Iterate worktrees from `git worktree list --porcelain` so we don't
  # depend on a directory-name convention.
  git -C "${PROJECT_ROOT}" worktree list --porcelain 2>/dev/null \
    | "${PY}" -c "$(cat <<'PY'
import os, subprocess, sys
worktrees = []
current = {}
for line in sys.stdin:
    line = line.rstrip("\n")
    if not line:
        if current:
            worktrees.append(current)
            current = {}
        continue
    if " " in line:
        key, _, value = line.partition(" ")
    else:
        key, value = line, ""
    current[key] = value
if current:
    worktrees.append(current)
for wt in worktrees:
    path = wt.get("worktree")
    branch = wt.get("branch", "").removeprefix("refs/heads/") or "(detached)"
    if not path:
        continue
    try:
        out = subprocess.check_output(
            ["git", "-C", path, "status", "--short"], text=True
        )
    except subprocess.CalledProcessError:
        continue
    count = sum(1 for _ in out.splitlines() if _.strip())
    print(f"{branch}: {count} uncommitted files ({path})")
PY
)"
}

cmd_inbox() {
  ensure_broker
  curl -s "${PAW_BROKER_CURL_BOUNDS[@]}" "${BROKER}/messages/orchestrator?since=0" | "${PY}" -c "$(cat <<'PY'
import json, sys
try:
    data = json.load(sys.stdin)
except Exception as exc:  # noqa: BLE001
    print(f"sweep.sh: failed to parse broker /messages/orchestrator: {exc}", file=sys.stderr)
    sys.exit(5)
for m in data.get("messages", []):
    t = m.get("type")
    if t not in ("agent.question", "agent.feedback", "agent.blocked"):
        continue
    a = m.get("agent_id", "?")
    p = m.get("payload", {})
    q = p.get("question") or p.get("errors") or p.get("needs") or ""
    if isinstance(q, list):
        q = " / ".join(map(str, q))
    print(f"--- {t} from {a} ---")
    print(str(q)[:500])
    print()
PY
)"
}

# Reports whether agent $1 has read orchestrator message <seq> $2, from the
# read cursor broker /status records (the highest `since` the agent has
# polled its inbox with). With a seq: prints `read`, `delivered (pane)` (typed
# into its pane by feedback-gate --tell and reported delivered) or `unread`.
# Without one: lists the agent's unread orchestrator messages, one
# `seq <N> age <age>` line each, then each pane-delivered one as
# `seq <N> delivered (pane)`, or `read` when there are none. Exits 0 when
# everything asked about is read or pane-delivered, 1 otherwise (an agent
# /status does not list included).
cmd_delivery() {
  local agent=${1:-} seq=${2:-}
  if [[ -z "${agent}" || ( -n "${seq}" && ! "${seq}" =~ ^[0-9]+$ ) ]]; then
    echo "usage: $0 delivery <agent|pane> [<seq>]" >&2
    exit 2
  fi
  if [[ "${agent}" =~ ^[0-9]+$ ]]; then
    resolve_target "${agent}"
    case $? in
      0) agent=${TARGET_AGENT} ;;
      3)
        printf '%s\n' "${TARGET_REFUSAL}"
        exit 3
        ;;
      *) target_lookup_failed ;;
    esac
  fi
  ensure_broker
  local status
  if ! status=$(curl -sS "${PAW_BROKER_CURL_BOUNDS[@]}" "${BROKER}/status"); then
    echo "sweep.sh: delivery: cannot read ${BROKER}/status" >&2
    exit 5
  fi
  STATUS_JSON="${status}" AGENT="${agent}" SEQ="${seq}" "${PY}" -c "$(cat <<'PY'
import json, os, sys
try:
    data = json.loads(os.environ["STATUS_JSON"])
except Exception as exc:  # noqa: BLE001
    print(f"sweep.sh: failed to parse broker /status: {exc}", file=sys.stderr)
    sys.exit(5)
agent, seq = os.environ["AGENT"], os.environ["SEQ"]
row = next((r for r in data.get("agents", []) if r.get("agent_id") == agent), None)
if row is None:
    print(f"unknown: /status lists no agent {agent}")
    sys.exit(1)
if "read_through" not in row:
    print("unknown: this broker does not report read cursors (it predates them)")
    sys.exit(1)
pane = [int(s) for s in row.get("pane_delivered") or []]
if seq:
    if int(seq) <= int(row.get("read_through", 0)):
        print("read")
        sys.exit(0)
    if int(seq) in pane:
        print("delivered (pane)")
        sys.exit(0)
    print("unread")
    sys.exit(1)
unread = (row.get("unread") or {}).get("messages", [])
if not unread:
    for s in pane:
        print(f"seq {s} delivered (pane)")
    if not pane:
        print("read")
    sys.exit(0)
def age(s):
    m, s = divmod(int(s), 60)
    h, m = divmod(m, 60)
    return f"{h}h{m}m" if h else (f"{m}m{s}s" if m else f"{s}s")
for m in unread:
    print(f"seq {m.get('seq')} age {age(m.get('age_seconds', 0))}")
for s in pane:
    print(f"seq {s} delivered (pane)")
sys.exit(1)
PY
)"
}

# Print the worktree path of the agent whose broker id is $1, resolved from
# `git worktree list --porcelain` by slugifying each branch the way git-paw
# derives agent ids. Prints nothing and returns 1 when no worktree matches.
agent_worktree() {
  git -C "${PROJECT_ROOT}" worktree list --porcelain 2>/dev/null \
    | "${PY}" -c "$(cat <<'PY'
import re, sys
want = sys.argv[1]
def agent_id(branch):
    s = re.sub(r"[^a-z0-9]", "-", branch.lower())
    s = re.sub(r"-+", "-", s).strip("-")
    if not s:
        return "agent-unnamed"
    return s if "-" in s else f"agent-{s}"
path = None
for line in sys.stdin:
    line = line.rstrip("\n")
    if line.startswith("worktree "):
        path = line[len("worktree "):]
    elif line.startswith("branch ") and path:
        if agent_id(line[len("branch "):].removeprefix("refs/heads/")) == want:
            print(path)
            sys.exit(0)
sys.exit(1)
PY
)" "$1"
}

# Print the absolute linked gitdir of the agent $1's worktree, where the
# pre-commit hook looks for paw-frozen. Returns 1 when it cannot be resolved.
agent_gitdir() {
  local wt
  wt=$(agent_worktree "$1") || return 1
  git -C "${wt}" rev-parse --absolute-git-dir 2>/dev/null
}

# Remove agent $1's paw-frozen marker, if any. A verdict lifts the freeze,
# so verified and feedback-gate run this once the broker accepted it. With
# $2, the marker is removed only while it still holds that SHA — the freeze
# the verdict was given for; a newer freeze written meanwhile stays.
lift_freeze() {
  local gd
  gd=$(agent_gitdir "$1") || return 0
  if [[ -n "${2:-}" && -s "${gd}/paw-frozen" ]] \
    && [[ "$(head -n 1 "${gd}/paw-frozen")" != "$2" ]]; then
    return 0
  fi
  rm -f "${gd}/paw-frozen"
}

# The SHA agent $1 is frozen at, or nothing.
frozen_sha() {
  local gd
  gd=$(agent_gitdir "$1") || return 0
  [[ -s "${gd}/paw-frozen" ]] && head -n 1 "${gd}/paw-frozen"
  return 0
}

# Freeze the agent's branch before the first verification gate: write
# paw-frozen (holding the worktree HEAD) into its linked gitdir, so its
# pre-commit hook refuses commits, and publish orchestrator.freeze. A publish
# the broker rejects removes the marker again and exits non-zero.
cmd_freeze() {
  local target=${1:-}
  if [[ -z "${target}" ]]; then
    echo "usage: $0 freeze <agent-id>" >&2
    exit 2
  fi
  local wt gd common sha
  if ! wt=$(agent_worktree "${target}") \
    || ! gd=$(git -C "${wt}" rev-parse --absolute-git-dir 2>/dev/null) \
    || ! common=$(cd "${wt}" && cd "$(git rev-parse --git-common-dir 2>/dev/null)" && pwd -P) \
    || ! sha=$(git -C "${wt}" rev-parse --verify HEAD 2>/dev/null); then
    echo "sweep.sh: freeze: cannot resolve the worktree, gitdir and HEAD of '${target}'" >&2
    exit 2
  fi
  # The main checkout's gitdir is the shared one: a marker there would block
  # every commit in it, including the orchestrator's own.
  if [[ "$(cd "${gd}" && pwd -P)" == "${common}" ]]; then
    echo "sweep.sh: freeze: '${target}' resolves to the main checkout; only an agent worktree can be frozen" >&2
    exit 2
  fi
  printf '%s\n' "${sha}" > "${gd}/paw-frozen" || exit 1
  local payload
  payload=$("${PY}" - "${target}" "${sha}" <<'PY'
import json, sys
print(json.dumps({"type": "orchestrator.freeze", "agent_id": sys.argv[1], "sha": sys.argv[2]}))
PY
)
  local resp
  if ! resp=$(publish_verdict "${payload}"); then
    rm -f "${gd}/paw-frozen"
    exit 1
  fi
  echo "frozen: ${target} at ${sha}$(seq_note "${resp}")"
}

cmd_unfreeze() {
  local target=${1:-}
  if [[ -z "${target}" ]]; then
    echo "usage: $0 unfreeze <agent-id>" >&2
    exit 2
  fi
  local gd
  if ! gd=$(agent_gitdir "${target}"); then
    echo "sweep.sh: unfreeze: cannot resolve the worktree gitdir of '${target}'" >&2
    exit 2
  fi
  rm -f "${gd}/paw-frozen"
  echo "unfrozen: ${target}"
}

# With --tell, the published feedback is also typed into the agent's pane
# through cmd_tell. Only a `delivered` result records the seq at the broker
# as pane-delivered, so a commit made after reading it in the pane raises no
# [delivery] question; a failed publish types nothing, and wedged, refused
# or a failed __send record nothing and exit with tell's status.
cmd_feedback_gate() {
  local tell=0
  if [[ "${1:-}" == "--tell" ]]; then
    tell=1
    shift
  fi
  local target=${1:-}
  local gate=${2:-}
  shift 2 || true
  local msg=$*
  if [[ -z "${target}" || -z "${gate}" || -z "${msg}" ]]; then
    echo "usage: $0 feedback-gate [--tell] <agent-id> <gate> <message>" >&2
    echo "  gates: testing | regression | spec audit | doc audit | security audit | scope" >&2
    exit 2
  fi
  local payload
  payload=$("${PY}" - "${target}" "${gate}" "${msg}" <<'PY'
import json, sys
target, gate, msg = sys.argv[1], sys.argv[2], sys.argv[3]
print(json.dumps({
    "type": "agent.feedback",
    "agent_id": target,
    "payload": {"from": "orchestrator", "errors": [f"[{gate}] {msg}"]},
}))
PY
)
  local frozen
  frozen=$(frozen_sha "${target}")
  local resp
  resp=$(publish_verdict "${payload}") || exit 1
  lift_freeze "${target}" "${frozen}"
  echo "feedback (${gate}) -> ${target}$(seq_note "${resp}")"
  [[ ${tell} -eq 1 ]] || return 0

  # The text goes on stdin, so it stays out of every argv.
  local out rc=0
  out=$(printf '[%s] %s' "${gate}" "${msg}" | cmd_tell "${target}") || rc=$?
  [[ -n "${out}" ]] && printf '%s\n' "${out}"
  if [[ ${rc} -ne 0 || "${out}" != "delivered" ]]; then
    exit "${rc}"
  fi
  local seq
  seq=$(published_seq "${resp}")
  if [[ -z "${seq}" ]]; then
    echo "sweep.sh: the broker answered with no seq; the pane delivery is not recorded" >&2
    exit 1
  fi
  local record
  record=$("${PY}" - "${target}" "${seq}" <<'PY'
import json, sys
print(json.dumps({"agent_id": sys.argv[1], "seq": int(sys.argv[2])}))
PY
)
  if ! publish_verdict "${record}" /pane-delivered >/dev/null; then
    echo "sweep.sh: the feedback reached the pane, but recording seq ${seq} as pane-delivered failed" >&2
    exit 1
  fi
}

cmd_verified() {
  local sha=""
  if [[ "${1:-}" == "--sha" ]]; then
    sha=${2:-}
    shift 2 || true
  elif [[ "${1:-}" == --sha=* ]]; then
    sha=${1#--sha=}
    shift
  fi
  local target=${1:-}
  shift || true
  local msg=$*
  if [[ -z "${target}" || -z "${msg}" ]]; then
    echo "usage: $0 verified [--sha <sha>] <agent-id> <message>" >&2
    exit 2
  fi
  if [[ -z "${sha}" ]]; then
    local wt head gd frozen=""
    if ! wt=$(agent_worktree "${target}") \
      || ! head=$(git -C "${wt}" rev-parse --verify HEAD 2>/dev/null); then
      echo "sweep.sh: verified: cannot resolve the worktree HEAD of '${target}'; pass --sha <sha>" >&2
      exit 2
    fi
    if gd=$(agent_gitdir "${target}") && [[ -s "${gd}/paw-frozen" ]]; then
      frozen=$(head -n 1 "${gd}/paw-frozen")
    fi
    # Frozen: the gates checked the frozen tip, so that is what is verified.
    # A HEAD that moved anyway (reset, --no-verify) was never checked.
    if [[ -n "${frozen}" && "${head}" != "${frozen}" ]]; then
      echo "sweep.sh: verified: '${target}' is frozen at ${frozen} but its HEAD is ${head};" \
           "the branch moved after the freeze — re-run the gates, or pass --sha" >&2
      exit 1
    fi
    sha=${frozen:-${head}}
  fi
  local frozen_at
  frozen_at=$(frozen_sha "${target}")
  local payload
  payload=$("${PY}" - "${target}" "${msg}" "${sha}" <<'PY'
import json, sys
target, msg, sha = sys.argv[1], sys.argv[2], sys.argv[3]
print(json.dumps({
    "type": "agent.verified",
    "agent_id": target,
    "payload": {"verified_by": "orchestrator", "message": msg, "sha": sha},
}))
PY
)
  local resp
  resp=$(publish_verdict "${payload}") || exit 1
  lift_freeze "${target}" "${frozen_at:-}"
  echo "verified: ${target}$(seq_note "${resp}")"
}

# Record an orchestrator adjudication of an in-flight conflict.
#
# Publishes an agent.feedback carrying the [conflict-ack] token to BOTH
# agents. The broker conflict detector reads it as "this pair and file has
# been adjudicated" and stops emitting further agent.question for them,
# while leaving the overlap visible in the in-flight view. A conflict whose
# region declarations later change materially can still escalate again.
#
# The token must be its own entry in errors (the file path runs to the end of
# the string), so the human-readable note is appended as a second entry. The
# note is not optional in the wire sense: agents are taught that
# agent.feedback carries errors to fix, so a bare tag line would read as a
# cryptic error. When no note is given, a default one explains that the
# overlap was reviewed and there is nothing for them to fix.
cmd_conflict_ack() {
  local a=${1:-} b=${2:-} file=${3:-}
  shift 3 2>/dev/null || true
  local note=$*
  if [[ -z "${a}" || -z "${b}" || -z "${file}" ]]; then
    echo "usage: $0 conflict-ack <agent-a> <agent-b> <file> [note]" >&2
    exit 2
  fi
  local target payload resp notes=""
  for target in "${a}" "${b}"; do
    payload=$("${PY}" - "${target}" "${a}" "${b}" "${file}" "${note}" <<'PY'
import json, sys
target, a, b, path, note = sys.argv[1:6]
if not note:
    note = (
        f"conflict on {path} between {a} and {b} was reviewed and ruled "
        "acceptable - nothing for you to fix, carry on with your task"
    )
errors = [f"[conflict-ack] {a} {b} {path}", note]
print(json.dumps({
    "type": "agent.feedback",
    "agent_id": target,
    "payload": {"from": "orchestrator", "errors": errors},
}))
PY
)
    # Both acks must land: the pair only stops re-escalating when each agent
    # has been told. A publish the broker rejects exits non-zero here rather
    # than letting the success line claim a delivery that did not happen.
    resp=$(publish_verdict "${payload}") || exit 1
    notes+=$(seq_note "${resp}")
  done
  echo "conflict-ack: ${a} + ${b} on ${file}${notes}"
}

# Publish an agent.answer from the orchestrator to the agent that asked.
#
# The top-level agent_id is the RECIPIENT (the asking agent); the sender is
# the payload from field, as for agent.feedback. An answer is authoritative
# guidance, so this verb is root-side only and never granted to workers.
cmd_answer() {
  local target=${1:-} text=${2:-} re=${3:-}
  if [[ -z "${target}" || -z "${text}" ]]; then
    echo "usage: $0 answer <agent-id> <text> [re]" >&2
    exit 2
  fi
  local payload
  payload=$("${PY}" - "${target}" "${text}" "${re}" <<'PY'
import json, sys
target, text, re = sys.argv[1:4]
body = {"from": "orchestrator", "answer": text}
if re:
    body["re"] = re
print(json.dumps({"type": "agent.answer", "agent_id": target, "payload": body}))
PY
)
  local resp
  resp=$(publish "${payload}") || exit 1
  echo "answer -> ${target}$(seq_note "${resp}")"
}

# Publish an agent.advanced-main after a merge to the default branch.
#
# Run it on the branch just merged into: the helper resolves base (the
# checked-out branch name, never a hard-coded literal), new_main_sha (the
# 12-character abbreviation of HEAD) and merged_at (ISO-8601 UTC) itself.
# The wire shape is flat: the payload fields sit beside the type field.
cmd_advanced_main() {
  local merged_sha=""
  if [[ "${1:-}" == "--sha" ]]; then
    merged_sha=${2:-}
    shift 2 || true
  elif [[ "${1:-}" == --sha=* ]]; then
    merged_sha=${1#--sha=}
    shift
  fi
  local merged=${1:-}
  shift || true
  local summary=$*
  if [[ -z "${merged}" || -z "${summary}" ]]; then
    echo "usage: $0 advanced-main [--sha <sha>] <merged-branch> <summary>" >&2
    exit 2
  fi
  local base sha merged_at
  base=$(git -C "${PROJECT_ROOT}" rev-parse --abbrev-ref HEAD 2>/dev/null) || base=""
  sha=$(git -C "${PROJECT_ROOT}" rev-parse --short=12 HEAD 2>/dev/null) || sha=""
  if [[ -z "${base}" || "${base}" == "HEAD" || -z "${sha}" ]]; then
    echo "sweep.sh: advanced-main: cannot resolve the checked-out branch and HEAD at ${PROJECT_ROOT}" >&2
    exit 2
  fi
  if [[ -z "${merged_sha}" ]] && { ! merged_sha=$(git -C "${PROJECT_ROOT}" rev-parse --verify --quiet "${merged}^{commit}" 2>/dev/null) \
    || [[ -z "${merged_sha}" ]]; }; then
    echo "sweep.sh: advanced-main: cannot resolve the tip of '${merged}' at ${PROJECT_ROOT}; pass --sha <sha>" >&2
    exit 2
  fi
  merged_at=$(date -u +%Y-%m-%dT%H:%M:%SZ)
  local payload
  payload=$("${PY}" - "${merged}" "${summary}" "${base}" "${sha}" "${merged_at}" "${merged_sha}" <<'PY'
import json, sys
merged, summary, base, sha, merged_at, merged_sha = sys.argv[1:7]
print(json.dumps({
    "type": "agent.advanced-main",
    "from": "orchestrator",
    "merged_branch": merged,
    "new_main_sha": sha,
    "base": base,
    "merged_at": merged_at,
    "summary": summary,
    "merged_sha": merged_sha,
}))
PY
)
  # merged_sha is merge truth for the exit summary, so the broker accepts it
  # only with the authority credential.
  publish_verdict "${payload}" >/dev/null || exit 1
  echo "advanced-main: ${base} -> ${sha} (${merged})"
}

cmd_status_publish() {
  # Optional --phase / --detail flags precede the positional message. The
  # plain `status-publish <message…>` form (no flags) is preserved
  # byte-for-byte: the emitted payload then carries neither key (v0.5.0 shape).
  local phase="" detail="" have_phase=0 have_detail=0
  while [[ $# -gt 0 ]]; do
    case "${1:-}" in
      --phase)
        phase="${2:-}"; have_phase=1
        shift 2 || { echo "sweep.sh: --phase requires a value" >&2; exit 2; }
        ;;
      --phase=*)
        phase="${1#--phase=}"; have_phase=1; shift
        ;;
      --detail)
        detail="${2:-}"; have_detail=1
        shift 2 || { echo "sweep.sh: --detail requires a value" >&2; exit 2; }
        ;;
      --detail=*)
        detail="${1#--detail=}"; have_detail=1; shift
        ;;
      --)
        shift; break
        ;;
      *)
        break
        ;;
    esac
  done
  local msg=$*
  if [[ -z "${msg}" ]]; then
    echo "usage: $0 status-publish [--phase <phase>] [--detail '<json-object>'] <message>" >&2
    exit 2
  fi
  # Shape the payload internally via `-c "$(cat <<'EOF' … EOF)"` so stdin stays
  # free (consistent with cmd_feedback_gate / cmd_verified). `phase` is embedded
  # only when --phase was supplied and `detail` only when --detail was supplied;
  # both are omitted otherwise. A --detail that does not parse to a JSON object
  # is rejected (non-zero exit, stderr diagnostic) and nothing is published.
  local payload rc
  payload=$(MSG="${msg}" PHASE="${phase}" DETAIL="${detail}" \
    HAVE_PHASE="${have_phase}" HAVE_DETAIL="${have_detail}" \
    "${PY}" -c "$(cat <<'PY'
import json, os, sys
payload = {"status": "working", "modified_files": [], "message": os.environ["MSG"]}
if os.environ.get("HAVE_PHASE") == "1":
    payload["phase"] = os.environ["PHASE"]
if os.environ.get("HAVE_DETAIL") == "1":
    try:
        parsed = json.loads(os.environ["DETAIL"])
    except ValueError as exc:
        print(f"sweep.sh: --detail is not valid JSON: {exc}", file=sys.stderr)
        sys.exit(6)
    if not isinstance(parsed, dict):
        print("sweep.sh: --detail must be a JSON object", file=sys.stderr)
        sys.exit(6)
    payload["detail"] = parsed
print(json.dumps({
    "type": "agent.status",
    "agent_id": "orchestrator",
    "payload": payload,
}))
PY
)")
  rc=$?
  if [[ ${rc} -ne 0 ]]; then
    exit "${rc}"
  fi
  publish "${payload}" >/dev/null || exit 1
  echo "orchestrator status published"
}

# Publish an agent.learning from agent_id="orchestrator" — the least-privilege
# publish path for qualitative learnings (mirrors cmd_feedback_gate /
# cmd_verified so the supervisor never hand-rolls a raw curl to /publish for a
# learning). <category> and <title> pass through unchanged; <body-json> is
# parsed and passed through verbatim as the payload body (the supervisor skill
# documents the per-category body shape). The id is a stable 16-hex content
# hash and the timestamp is the current UTC time; both are shaped internally so
# the caller supplies only simple args. A <body-json> that is not a JSON object
# is rejected (non-zero exit, stderr diagnostic) and nothing is published, as
# is a body carrying a non-integer number, a negative zero, an integer outside
# the 64-bit range, or a string that is not valid UTF-8 (see the canonical-form
# note in the body below).
cmd_learn() {
  local category=${1:-}
  local title=${2:-}
  local body=${3:-}
  if [[ -z "${category}" || -z "${title}" || -z "${body}" ]]; then
    echo "usage: $0 learn <category> <title> <body-json>" >&2
    exit 2
  fi
  local payload rc
  payload=$("${PY}" - "${category}" "${title}" "${body}" <<'PY'
import json, sys
from datetime import datetime, timezone

category, title, body_raw = sys.argv[1], sys.argv[2], sys.argv[3]


class BadNumberLiteral(Exception):
    """A number whose canonical form the aggregator would not reproduce."""

    def __init__(self, literal, reason):
        super().__init__(literal)
        self.literal = literal
        self.reason = reason


def reject_float_literal(raw):
    raise BadNumberLiteral(raw, "a non-integer number")


def reject_constant_literal(raw):
    raise BadNumberLiteral(raw, "a non-finite number")


def checked_int_literal(raw):
    # The RAW literal is the only place the sign of a negative zero survives:
    # Python folds `-0` to the int 0 and renders it `0`, while the aggregator
    # renders it `-0.0`, so the two canonical forms would differ and the same
    # record would get two ids. Caught here rather than after parsing, where
    # the sign is already gone.
    if raw.lstrip().startswith("-") and int(raw) == 0:
        raise BadNumberLiteral(raw, "a negative zero")
    return int(raw)


try:
    body = json.loads(
        body_raw,
        parse_float=reject_float_literal,
        parse_constant=reject_constant_literal,
        parse_int=checked_int_literal,
    )
except BadNumberLiteral as exc:
    print(
        f"sweep.sh: learn <body-json> carries {exc.reason} ({exc.literal}); "
        "learning bodies carry 64-bit integers, strings, booleans, null, "
        "arrays and objects",
        file=sys.stderr,
    )
    sys.exit(6)
except ValueError as exc:
    print(f"sweep.sh: learn <body-json> is not valid JSON: {exc}", file=sys.stderr)
    sys.exit(6)
if not isinstance(body, dict):
    print("sweep.sh: learn <body-json> must be a JSON object", file=sys.stderr)
    sys.exit(6)

# Numbers are restricted to 64-bit integers because the canonical form must
# render BYTE-IDENTICALLY here and in the aggregator, and only integers do.
# Python and the aggregator disagree on exponent-form floats (1e+16 / 1e-05
# against 1e16 / 1e-5) and on negative zero (0 against -0.0), and an integer
# outside the 64-bit range is a float on the aggregator side and an exact int
# here — in every case the two publishers would hash different strings and
# assign the same record two ids. Learning bodies carry counts and labels, so
# rejecting is the honest answer; a silent mismatch is not.
#
# Floats and negative zero are caught by the parse hooks above, which still
# see the raw literal; the walk below covers the 64-bit range and strings that
# are not encodable as UTF-8, where the parsed value is enough and a path makes
# the message useful.
INT_MIN = -(2 ** 63)
INT_MAX = 2 ** 64 - 1


def reject_unencodable_text(text, what, path):
    # A `\udXXX` escape parses to a LONE SURROGATE, which is not encodable as
    # UTF-8 — so hashing the canonical form (or sending the payload) would die
    # with a UnicodeEncodeError traceback rather than a diagnostic. The
    # aggregator cannot hold such a string at all (Rust `String` is valid
    # UTF-8), so there is no id to agree on either way.
    try:
        text.encode("utf-8")
    except UnicodeEncodeError:
        print(
            f"sweep.sh: learn <body-json> {path} {what} is not valid UTF-8 "
            f"({text!r}); a lone surrogate escape (\\udXXX) cannot be encoded "
            "or hashed",
            file=sys.stderr,
        )
        sys.exit(6)


def reject_unrepresentable_numbers(value, path):
    if isinstance(value, bool):
        return
    if isinstance(value, str):
        reject_unencodable_text(value, "string", path)
        return
    if isinstance(value, float):
        print(
            f"sweep.sh: learn <body-json> {path} is a non-integer number ({value!r}); "
            "learning bodies carry 64-bit integers, strings, booleans, null, "
            "arrays and objects",
            file=sys.stderr,
        )
        sys.exit(6)
    if isinstance(value, int):
        if not INT_MIN <= value <= INT_MAX:
            print(
                f"sweep.sh: learn <body-json> {path} is outside the 64-bit integer "
                f"range ({value})",
                file=sys.stderr,
            )
            sys.exit(6)
        return
    if isinstance(value, dict):
        for key, item in value.items():
            reject_unencodable_text(key, "key", path)
            reject_unrepresentable_numbers(item, f"{path}.{key}")
    elif isinstance(value, list):
        for index, item in enumerate(value):
            reject_unrepresentable_numbers(item, f"{path}[{index}]")


reject_unrepresentable_numbers(body, "body")
now = datetime.now(timezone.utc)
ts = now.strftime("%Y-%m-%dT%H:%M:%SZ")


def canonical(value):
    # Mirrors the aggregator canonicaliser exactly (supervisor-learnings,
    # "Deterministic id for idempotent re-emission"): an object renders as
    # {key:value,...} with keys in ascending order and written UNQUOTED, an
    # array as [item,...] in its own order, and every other value as its
    # compact JSON text.
    if isinstance(value, dict):
        inner = ",".join(f"{k}:{canonical(value[k])}" for k in sorted(value))
        return "{" + inner + "}"
    if isinstance(value, list):
        return "[" + ",".join(canonical(v) for v in value) + "]"
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"))


def fnv1a64(text):
    # 64-bit FNV-1a over the UTF-8 bytes; offset basis and prime are pinned by
    # the same requirement, so the helper and the aggregator assign the same
    # id to the same logical record.
    h = 0xCBF29CE484222325
    for b in text.encode("utf-8"):
        h ^= b
        h = (h * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return h


# Supervisor learnings are cross-cutting, so the branch id is empty. The title
# is deliberately NOT part of the canonical form — two phrasings of the same
# record must dedupe to one id.
canon = "|".join(
    [category, "", canonical(body), now.strftime("%Y-%m-%dT%H")]
)
rec_id = format(fnv1a64(canon), "016x")
print(json.dumps({
    "type": "agent.learning",
    "payload": {
        "id": rec_id,
        "agent_id": "orchestrator",
        "category": category,
        "title": title,
        "body": body,
        "timestamp": ts,
    },
}))
PY
)
  rc=$?
  if [[ ${rc} -ne 0 ]]; then
    exit "${rc}"
  fi
  publish "${payload}" >/dev/null || exit 1
  echo "learning published (${category})"
}

# Resolve the agent_id owning a tmux pane via its current path. Pane indices
# are NOT alphabetical or CLI-arg order, so we match pane_current_path against
# the per-repo discovery file's `agents` roster — each entry carries the
# broker agent id (`branch_id`, already slugified by git-paw) and the
# `worktree_path` it occupies. The longest matching worktree path wins, so a
# worktree nested inside another resolves to the inner agent.
#
# Deliberate difference from git-paw itself: this helper matches by longest
# realpath PREFIX because it maps arbitrary paths (a pane that changed into a
# subdirectory, a file path) to an agent. Inside git-paw, a surface resolves
# to an agent only when its owner EQUALS a worktree root (the core
# resolve_agent rule). For an owner equal to a worktree root both name the
# same agent.
resolve_agent_for_path() {
  local path=$1
  [[ -z "${SESSION_FILE}" || -z "${path}" ]] && return
  SESSION_FILE="${SESSION_FILE}" PANE_PATH="${path}" "${PY}" -c "$(cat <<'PY'
import json, os
sf = os.environ["SESSION_FILE"]
path = os.path.realpath(os.environ["PANE_PATH"])
try:
    d = json.load(open(sf))
except Exception:  # noqa: BLE001
    raise SystemExit(0)
best, best_len = None, -1
for agent in d.get("agents", []):
    wp = agent.get("worktree_path", "")
    aid = agent.get("branch_id", "")
    if not wp or not aid:
        continue
    rp = os.path.realpath(wp)
    if path == rp or path.startswith(rp + os.sep):
        if len(rp) > best_len:
            best, best_len = aid, len(rp)
if best:
    print(best)
PY
)"
}

# Print this session's ROSTER agent ids, one per line: every `branch_id` in the
# per-repo discovery file's `agents` array. `orchestrator` is NOT printed — it is
# always known and the caller treats it separately, so it needs no roster entry.
# Prints nothing when no discovery file is present, which is the caller's
# signal to fall back to the broker's own agent-id rule rather than a
# branch-name pattern.
roster_agent_ids() {
  [[ -z "${SESSION_FILE}" ]] && return
  SESSION_FILE="${SESSION_FILE}" "${PY}" -c "$(cat <<'PY'
import json, os
try:
    d = json.load(open(os.environ["SESSION_FILE"]))
except Exception:  # noqa: BLE001
    raise SystemExit(0)
for agent in d.get("agents", []):
    aid = agent.get("branch_id", "")
    if aid:
        print(aid)
PY
)"
}

# Print the pane_index of every coding agent in the per-repo discovery
# roster, one per line. Prints nothing when no discovery file is present or
# it cannot be read, which tells the caller no roster is available.
roster_pane_indices() {
  [[ -z "${SESSION_FILE}" ]] && return
  SESSION_FILE="${SESSION_FILE}" "${PY}" -c "$(cat <<'PY'
import json, os
try:
    d = json.load(open(os.environ["SESSION_FILE"]))
except Exception:  # noqa: BLE001
    raise SystemExit(0)
for agent in d.get("agents", []):
    idx = agent.get("pane_index")
    if isinstance(idx, int) and not isinstance(idx, bool):
        print(idx)
PY
)"
}

# Print the CLI the per-repo discovery roster records for agent <agent_id>
# (its branch_id). Prints nothing when no roster entry carries that id or it
# records no CLI.
roster_cli_for_agent() {
  [[ -z "${SESSION_FILE}" ]] && return
  SESSION_FILE="${SESSION_FILE}" AGENT="${1}" "${PY}" -c "$(cat <<'PY'
import json, os
try:
    d = json.load(open(os.environ["SESSION_FILE"]))
except Exception:  # noqa: BLE001
    raise SystemExit(0)
for agent in d.get("agents", []):
    if agent.get("branch_id") == os.environ["AGENT"]:
        print(agent.get("cli") or "")
        break
PY
)"
}

# Print the CLI the per-repo discovery roster records for the coding agent on
# pane <pane> -- the launch record git-paw wrote, never anything an agent
# publishes. Prints nothing when no roster entry claims the pane or it records
# no CLI.
roster_cli_for_pane() {
  [[ -z "${SESSION_FILE}" ]] && return
  SESSION_FILE="${SESSION_FILE}" PANE="${1}" "${PY}" -c "$(cat <<'PY'
import json, os
try:
    d = json.load(open(os.environ["SESSION_FILE"]))
except Exception:  # noqa: BLE001
    raise SystemExit(0)
pane = os.environ["PANE"]
for agent in d.get("agents", []):
    idx = agent.get("pane_index")
    if isinstance(idx, int) and not isinstance(idx, bool) and str(idx) == pane:
        print(agent.get("cli") or "")
        break
PY
)"
}

# Print last_seen_seconds for an agent from a broker /status JSON blob.
agent_last_seen() {
  local json=$1 agent=$2
  printf '%s' "${json}" | AGENT="${agent}" "${PY}" -c "$(cat <<'PY'
import json, os, sys
agent = os.environ["AGENT"]
try:
    d = json.load(sys.stdin)
except Exception:  # noqa: BLE001
    raise SystemExit(0)
for a in d.get("agents", []):
    if a.get("agent_id") == agent:
        print(a.get("last_seen_seconds", 0))
        break
PY
)"
}

# Print the broker status (working, committed, done, ...) for an agent from a
# broker /status JSON blob; nothing when the agent is not listed.
agent_status() {
  local json=$1 agent=$2
  printf '%s' "${json}" | AGENT="${agent}" "${PY}" -c "$(cat <<'PY'
import json, os, sys
agent = os.environ["AGENT"]
try:
    d = json.load(sys.stdin)
except Exception:  # noqa: BLE001
    raise SystemExit(0)
for a in d.get("agents", []):
    if a.get("agent_id") == agent:
        print(a.get("status", ""))
        break
PY
)"
}

# Count completed task checkboxes (`- [x]`) across tasks.md files in an agent
# worktree. Used by the no-progress heartbeat. Prints 0 when the worktree has
# no tasks.md (grep -r degrades gracefully to empty output on no match).
agent_checkbox_count() {
  local wt=$1
  if [[ -z "${wt}" || ! -d "${wt}" ]]; then
    printf '0'
    return
  fi
  grep -rhE '^[[:space:]]*- \[[xX]\]' --include='tasks.md' "${wt}" 2>/dev/null \
    | wc -l | tr -d '[:space:]'
}

# Count commits reachable from HEAD in an agent worktree. Used by the
# no-progress heartbeat. Prints empty on failure (treated as unknown).
agent_commit_count() {
  local wt=$1
  [[ -z "${wt}" ]] && return
  git -C "${wt}" rev-list --count HEAD 2>/dev/null
}

# Compute the unanswered age (seconds) of an agent's latest orchestrator-targeted
# agent.blocked, from a broker /log JSON blob. Prints nothing when there is no
# such block or when a later agent.feedback/agent.verified to the agent shows
# the orchestrator already answered.
agent_blocked_age() {
  local json=$1 agent=$2
  [[ -z "${agent}" ]] && return
  printf '%s' "${json}" | AGENT="${agent}" "${PY}" -c "$(cat <<'PY'
import json, os, sys, time
agent = os.environ["AGENT"]
try:
    data = json.load(sys.stdin)
except Exception:  # noqa: BLE001
    raise SystemExit(0)
entries = data.get("entries", [])
block_seq = None
block_ts = None
for e in entries:
    m = e.get("message", {})
    if m.get("type") == "agent.blocked" and m.get("agent_id") == agent:
        p = m.get("payload", {})
        if str(p.get("from", "")).lower() in ("orchestrator", "supervisor"):
            block_seq = e.get("seq", 0)
            block_ts = e.get("timestamp_unix_secs")
if block_seq is None:
    raise SystemExit(0)
# A later orchestrator response addressed to the agent means it was answered.
for e in entries:
    if e.get("seq", 0) <= block_seq:
        continue
    m = e.get("message", {})
    if m.get("type") in ("agent.feedback", "agent.verified") and m.get("agent_id") == agent:
        raise SystemExit(0)
now = int(time.time())
age = now - int(block_ts if block_ts is not None else now)
if age < 0:
    age = 0
print(age)
PY
)"
}

# Core stuck-prompt decision + synthetic publish for a single agent. Reads the
# pane capture from stdin; takes <agent> <last_seen_seconds>. Factored out so
# fixture tests can drive it without tmux via the `stuck-eval` subcommand.
stuck_eval() {
  ensure_broker
  ensure_drive_tunables
  ensure_session_profile
  local agent=${1:-} last_seen=${2:-0} checkbox=${3:-} commit=${4:-} blocked_age=${5:-} status=${6:-}
  if [[ -z "${agent}" ]]; then
    echo "usage: $0 stuck-eval [--verbose] <agent-id> <last_seen_seconds> [checkbox_count] [commit_count] [blocked_age_seconds] [status]" >&2
    exit 2
  fi
  # Read the capture once here so the idle-box check (bash) and the decision
  # (Python) see the same text.
  local cap idle=0
  cap=$(cat)
  if pane_ends_idle "${cap}"; then
    idle=1
  fi
  printf '%s' "${cap}" | \
  AGENT="${agent}" LAST_SEEN="${last_seen}" THRESHOLD="${STUCK_THRESHOLD_SECONDS}" \
    MARKERS="${STUCK_MARKERS_REGEX}" STREAM_MARKERS="${STREAM_TIMEOUT_MARKERS_REGEX}" \
    PASTE_MARKER="${PASTE_BUFFER_MARKER_REGEX}" \
    BLOAT_MARKER="${CONTEXT_BLOAT_MARKER_REGEX}" BLOAT_THRESHOLD_K="${CONTEXT_BLOAT_THRESHOLD_K}" \
    NO_PROGRESS_WINDOW="${NO_PROGRESS_WINDOW_SECONDS}" BLOCKED_WINDOW="${BLOCKED_ON_ORCHESTRATOR_WINDOW_SECONDS}" \
    PROGRESS="${SWEEP_PROGRESS_FILE}" CHECKBOX="${checkbox}" COMMIT="${commit}" BLOCKED_AGE="${blocked_age}" \
    STATUS="${status}" IDLE="${idle}" VERBOSE="${STUCK_VERBOSE}" \
    BROKER="${BROKER}" DEDUP="${STUCK_DEDUP_FILE}" WINDOW="${STUCK_DEDUP_WINDOW_SECONDS}" \
    "${PY}" -c "$(cat <<'PY'
import hashlib, json, os, re, sys, time, urllib.request

cap = sys.stdin.read()
agent = os.environ["AGENT"]
last_seen = int(os.environ.get("LAST_SEEN") or 0)
threshold = int(os.environ["THRESHOLD"])
markers = os.environ["MARKERS"]
stream_markers = os.environ.get("STREAM_MARKERS", "")
paste_marker = os.environ.get("PASTE_MARKER", r"Pasted text #[0-9]")
bloat_marker = os.environ.get("BLOAT_MARKER", "")
bloat_threshold_k = int(os.environ.get("BLOAT_THRESHOLD_K") or 0)
no_progress_window = int(os.environ.get("NO_PROGRESS_WINDOW") or 0)
blocked_window = int(os.environ.get("BLOCKED_WINDOW") or 0)
progress_path = os.environ.get("PROGRESS", "")
checkbox_raw = os.environ.get("CHECKBOX", "").strip()
commit_raw = os.environ.get("COMMIT", "").strip()
blocked_age_raw = os.environ.get("BLOCKED_AGE", "").strip()
status = os.environ.get("STATUS", "").strip()
idle = os.environ.get("IDLE") == "1"
verbose = os.environ.get("VERBOSE") == "1"
broker = os.environ["BROKER"]
dedup_path = os.environ["DEDUP"]
window = int(os.environ["WINDOW"])
now = int(time.time())

prompt = cap.strip()[:200]


def load_entries():
    entries = {}
    try:
        with open(dedup_path) as f:
            for line in f:
                parts = line.rstrip("\n").split("\t")
                if len(parts) == 3:
                    entries[(parts[0], parts[1])] = int(parts[2])
    except FileNotFoundError:
        pass
    return entries


def save_entries(entries):
    os.makedirs(os.path.dirname(dedup_path), exist_ok=True)
    tmp = dedup_path + ".tmp"
    with open(tmp, "w") as f:
        for (a, s), t in entries.items():
            f.write(f"{a}\t{s}\t{t}\n")
    os.replace(tmp, dedup_path)


def clear_dedup_for_agent():
    # Recovery reset: drop dedup entries for this agent so a future stall of any
    # shape re-publishes rather than being suppressed forever.
    entries = load_entries()
    pruned = {k: v for k, v in entries.items() if k[0] != agent}
    if len(pruned) != len(entries):
        save_entries(pruned)


def load_progress():
    prog = {}
    if not progress_path:
        return prog
    try:
        with open(progress_path) as f:
            for line in f:
                parts = line.rstrip("\n").split("\t")
                if len(parts) == 4:
                    try:
                        prog[parts[0]] = (parts[1], parts[2], int(parts[3]))
                    except ValueError:
                        continue
    except FileNotFoundError:
        pass
    return prog


def save_progress(prog):
    if not progress_path:
        return
    os.makedirs(os.path.dirname(progress_path), exist_ok=True)
    tmp = progress_path + ".tmp"
    with open(tmp, "w") as f:
        for a, (cb, ci, ts) in prog.items():
            f.write(f"{a}\t{cb}\t{ci}\t{ts}\n")
    os.replace(tmp, progress_path)


# finished-idle is a state, not a stall that recurs: its dedup entry never
# expires and is dropped only when a counter moves or the status changes.
FINISHED_IDLE = "finished-idle"


def publish(phase, message, detail, shape_key):
    # Dedup per (agent, shape) within the detection window: one publish per
    # window per shape. A persistently-stuck agent emits exactly once. A
    # suppressed repeat prints nothing on stdout, so a sweep loop stays quiet.
    entries = load_entries()
    key = (agent, shape_key)
    last = entries.get(key)
    if last is not None and (shape_key == FINISHED_IDLE or now - last < window):
        if verbose:
            print(f"stuck: {agent} ({phase}, deduped)", file=sys.stderr)
        return
    # A committed agent stays committed: publishing working would erase the
    # very status that tells the orchestrator its work landed.
    payload = json.dumps({
        "type": "agent.status",
        "agent_id": agent,
        "payload": {
            "status": "committed" if status == "committed" else "working",
            "modified_files": [],
            "phase": phase,
            "message": message,
            "detail": detail,
        },
    }).encode("utf-8")
    try:
        req = urllib.request.Request(
            broker + "/publish",
            data=payload,
            headers={"Content-Type": "application/json"},
        )
        urllib.request.urlopen(req, timeout=2).read()
    except Exception as exc:  # noqa: BLE001
        print(f"stuck: {agent} publish failed: {exc}", file=sys.stderr)
        raise SystemExit(0)
    entries[key] = now
    save_entries(entries)
    print(f"stuck: {agent} published (phase={phase})")


# Leaving committed ends a finished-idle state: re-arm its publish.
if status != "committed":
    entries = load_entries()
    if entries.pop((agent, FINISHED_IDLE), None) is not None:
        save_entries(entries)

# Classification order (Decision 2): read LIVE pane state first. Pane-marker
# shapes are evaluated BEFORE the no-progress heuristic so an agent sitting on
# a prompt is never mis-classified as idle.

# 1. Stream-timeout / transport-error marker: the CLI API call failed and the
#    agent is stalled. The marker is definitive evidence (no heartbeat gate).
if stream_markers and re.search(stream_markers, cap):
    publish(
        "stuck-stream-timeout",
        "stream timeout / transport error in pane",
        {"captured_prompt": prompt},
        "stuck-stream-timeout",
    )
    raise SystemExit(0)

# 2. Permission / paste-buffer marker → stuck-on-prompt (existing path).
#    Paste-buffer is checked first so its more specific marker wins. The
#    permission match is case-insensitive: the embedded profile stores
#    approval_markers lowercased (the compiled Rust detectors lowercase both
#    sides before comparing), so a case-sensitive match here silently missed
#    every prompt whose on-screen text was not literally lowercase once the
#    markers started coming from the binary instead of this fallback literal
#    (v0.16.0 regression).
variant = None
if re.search(paste_marker, cap):
    variant = "paste-buffer"
elif re.search(markers, cap, re.IGNORECASE):
    variant = "permission"

if variant is not None:
    if last_seen < threshold:
        # Fresh heartbeat — the agent may have caught it pre-stall. A pane
        # marker is present, so the read-pane rule forbids falling through to
        # the no-progress heuristic: hold off, do not prune.
        print(f"not-stuck: {agent} (fresh heartbeat {last_seen}s < {threshold}s)")
        raise SystemExit(0)
    shape = hashlib.sha1(prompt.encode("utf-8", "replace")).hexdigest()[:16]
    publish(
        "stuck-on-prompt",
        f"stuck on prompt ({variant})",
        {"captured_prompt": prompt, "variant": variant},
        shape,
    )
    raise SystemExit(0)

# 3. Context-bloat clear hint at/over the configured threshold → proactive
#    flag. The agent is still responsive; the flag lets the drive loop pre-empt
#    the eventual freeze. Below threshold is NOT flagged and falls through (the
#    /clear hint alone is not a stall).
if bloat_marker:
    m = re.search(bloat_marker, cap)
    if m:
        try:
            tokens_k = int(m.group(2))
        except (IndexError, ValueError):
            tokens_k = None
        if tokens_k is not None and bloat_threshold_k and tokens_k >= bloat_threshold_k:
            publish(
                "context-bloat",
                f"context bloat (~{tokens_k}k tokens >= {bloat_threshold_k}k)",
                {"captured_prompt": prompt, "tokens_k": tokens_k,
                 "threshold_k": bloat_threshold_k},
                "context-bloat",
            )
            raise SystemExit(0)

# A finished agent (done, or verified by the orchestrator) has counters that
# no longer move by design; it is waiting, not stalled.
if status in ("done", "verified"):
    clear_dedup_for_agent()
    print(f"not-stuck: {agent} (finished)")
    raise SystemExit(0)

# 4. Blocked-on-orchestrator: an unanswered orchestrator-targeted block whose wait
#    exceeds the window. blocked_age is computed by detect-stuck from the
#    broker agent.blocked stream (passed here as an arg for fixture testing).
if blocked_age_raw:
    try:
        blocked_age = int(blocked_age_raw)
    except ValueError:
        blocked_age = None
    if blocked_age is not None and blocked_window and blocked_age >= blocked_window:
        publish(
            "blocked-on-orchestrator",
            f"blocked on orchestrator for {blocked_age}s (unanswered)",
            {"from": "orchestrator", "unanswered_for_seconds": blocked_age},
            "blocked-on-orchestrator",
        )
        raise SystemExit(0)

# 5. No-progress heartbeat: BOTH checkbox count AND commit count unchanged over
#    the window (Decision 3). Only reachable when no pane marker is present.
if checkbox_raw != "" and commit_raw != "":
    prog = load_progress()
    prev = prog.get(agent)
    if prev is None:
        # First observation only records state — never no-progress.
        prog[agent] = (checkbox_raw, commit_raw, now)
        save_progress(prog)
        clear_dedup_for_agent()
        print(f"not-stuck: {agent} (no-progress: first observation recorded)")
        raise SystemExit(0)
    prev_cb, prev_ci, prev_ts = prev
    if checkbox_raw != prev_cb or commit_raw != prev_ci:
        # Movement in either counter clears the timer (reset the snapshot).
        prog[agent] = (checkbox_raw, commit_raw, now)
        save_progress(prog)
        clear_dedup_for_agent()
        print(f"not-stuck: {agent} (no-progress: counters moved)")
        raise SystemExit(0)
    unchanged_for = now - prev_ts
    if no_progress_window and unchanged_for >= no_progress_window and status == "committed" and idle:
        # Committed, then went idle without publishing done: a worker that is
        # probably finished, not a stall. Reported once per state change.
        publish(
            FINISHED_IDLE,
            f"committed and idle for {unchanged_for}s without publishing done",
            {"unchanged_for_seconds": unchanged_for,
             "checkbox_count": checkbox_raw, "commit_count": commit_raw},
            FINISHED_IDLE,
        )
        raise SystemExit(0)
    if no_progress_window and unchanged_for >= no_progress_window:
        # Keep prev_ts so unchanged_for keeps growing across sweeps; dedup keeps
        # the publish to one per detection window.
        publish(
            "no-progress",
            f"no progress for {unchanged_for}s (checkbox+commit unchanged)",
            {"unchanged_for_seconds": unchanged_for,
             "checkbox_count": checkbox_raw, "commit_count": commit_raw},
            "no-progress",
        )
        raise SystemExit(0)
    # Unchanged but within the window — not yet no-progress; keep the snapshot.
    print(f"not-stuck: {agent} (no-progress: unchanged {unchanged_for}s < {no_progress_window}s)")
    raise SystemExit(0)

# Nothing detected — clear any prior dedup so a future stall re-publishes.
clear_dedup_for_agent()
print(f"not-stuck: {agent} (no stuck marker)")
PY
)"
}

cmd_detect_stuck() {
  parse_stuck_flags "$@"
  ensure_broker
  ensure_drive_tunables
  ensure_session_profile
  require_session
  prune_progress_to_roster
  if [[ ${PANE_COUNT} -eq 0 ]]; then
    echo "no coding panes discovered in session '${SESSION}'" >&2
    return 0
  fi
  local status_json log_json
  status_json=$(curl -s "${PAW_BROKER_CURL_BOUNDS[@]}" "${BROKER}/status")
  log_json=$(curl -s "${PAW_BROKER_CURL_BOUNDS[@]}" "${BROKER}/log?since=0")
  for p in "${PANES[@]}"; do
    local cap path agent ls wt cb ci bage st
    use_pane_profile "${p}"
    cap=$(tmux capture-pane -t "${SESSION}:0.${p}" -p -S -50 2>/dev/null | tail -50)
    path=$(tmux display-message -p -t "${SESSION}:0.${p}" '#{pane_current_path}' 2>/dev/null)
    agent=$(resolve_agent_for_path "${path}")
    if [[ -z "${agent}" ]]; then
      continue
    fi
    ls=$(agent_last_seen "${status_json}" "${agent}")
    [[ -z "${ls}" ]] && ls=0
    wt=$(git -C "${path}" rev-parse --show-toplevel 2>/dev/null)
    cb=$(agent_checkbox_count "${wt}")
    ci=$(agent_commit_count "${wt}")
    bage=$(agent_blocked_age "${log_json}" "${agent}")
    st=$(agent_status "${status_json}" "${agent}")
    printf '%s' "${cap}" | stuck_eval "${agent}" "${ls}" "${cb}" "${ci}" "${bage}" "${st}"
  done
}

# Set by --verbose on detect-stuck / stuck-eval: report a suppressed (deduped)
# detection on stderr instead of staying silent.
STUCK_VERBOSE=0
STUCK_ARGS=()
parse_stuck_flags() {
  STUCK_ARGS=()
  local a
  for a in "$@"; do
    if [[ "${a}" == "--verbose" ]]; then
      STUCK_VERBOSE=1
    else
      STUCK_ARGS+=("${a}")
    fi
  done
}

# Drop .sweep-progress entries for agents the current session roster does not
# list, so snapshots from earlier sessions do not pile up. With no readable
# roster (or an empty one) the file is left as it is: pruning against nothing
# would wipe every live agent snapshot.
prune_progress_to_roster() {
  local roster
  roster=$(roster_agent_ids)
  [[ -z "${roster}" || ! -f "${SWEEP_PROGRESS_FILE}" ]] && return 0
  ROSTER="${roster}" PROGRESS="${SWEEP_PROGRESS_FILE}" "${PY}" -c "$(cat <<'PY'
import os
roster = set(line.strip() for line in os.environ["ROSTER"].splitlines() if line.strip())
path = os.environ["PROGRESS"]
with open(path) as f:
    lines = f.readlines()
kept = [line for line in lines if line.split("\t", 1)[0] in roster]
if len(kept) != len(lines):
    tmp = path + ".tmp"
    with open(tmp, "w") as f:
        f.writelines(kept)
    os.replace(tmp, path)
PY
)"
}

# Read a pane capture from stdin and run the stuck decision for one agent.
# Extra positional args (checkbox_count, commit_count, blocked_age_seconds) let
# the no-progress and blocked-on-orchestrator branches be driven from fixtures
# without tmux or a live broker.
cmd_stuck_eval() {
  parse_stuck_flags "$@"
  set -- "${STUCK_ARGS[@]+"${STUCK_ARGS[@]}"}"
  ensure_broker
  ensure_drive_tunables
  ensure_session_profile
  local agent=${1:-} last_seen=${2:-0} checkbox=${3:-} commit=${4:-} blocked_age=${5:-} status=${6:-}
  stuck_eval "${agent}" "${last_seen}" "${checkbox}" "${commit}" "${blocked_age}" "${status}"
}

# Live-prompt gate (arg 1: the pane capture). Structural mirror of
# live_prompt_markers_at_tail in src/supervisor/permission_prompt.rs: anchors on
# the modal block by searching upward from the end of the non-blank lines,
# tolerating up to LIVE_PROMPT_TRAILING_BOUND trailing non-prompt lines (a
# task list, a status strip, a progress footer) so a CLI that renders chrome
# below its input area does not hide a live modal underneath it.
#
# At the true end of the capture (offset 0): a textual marker
# (LIVE_PROMPT_MARKERS_REGEX, case-insensitive) within the last 4 non-blank
# lines, or a numbered option line anchoring that tail with a textual marker
# within the last 15 non-blank lines -- a multi-option prompt bottoms out in
# its option list, with the question above it.
#
# At any bounded offset above the true end, a bare substring match is NOT
# enough: a line merely mentioning the footer text (narration, grep-style
# output echoing it) is not a live modal. The gate instead requires the
# modal's actual SHAPE: LIVE_PROMPT_FOOTER_LINE_REGEX must match a line
# STARTING the last-4 window (not just appear anywhere in it) AND
# LIVE_PROMPT_OPTION_REGEX must match a numbered option line within the last
# 15 non-blank lines. Either alone can appear in prose or tool output; both
# together only render while a modal is genuinely live. A bare confirmation
# question never qualifies here either way -- an answered prompt can leave
# its question text in the pane followed by ordinary command output, and
# admitting that would misread a resolved prompt as live.
#
# Gate-review safety finding: even the shape check above can be fooled by a
# FULL modal copied verbatim into tool output (e.g. a pane -- in a legacy
# session, the supervisor's own -- running `sweep.sh capture 2`, echoing another pane's footer + option lines
# quoted behind the tool-output glyph). So beyond the narrow tail, a match is
# rejected outright when an INPUT_BOX_LINE_REGEX line (the CLI's idle
# composer, not an option line) sits anywhere between the matched footer and
# the capture's true end -- a real live modal replaces the input box while it
# is up, so seeing one below a footer means the footer is quoted/historical.
#
# This gate runs BEFORE any keystroke, so a pane with no live prompt can
# never be typed into.

# True when $1 is the CLI's idle input-box line, recognising BOTH shapes: a
# `│`-bordered composer line, or a borderless composer line framed by a
# horizontal rule immediately above it ($2, the preceding non-blank line --
# current Claude Code's real shape, ground-truthed against a live
# `tmux capture-pane -p`). Either way, a numbered option line is never read as
# the input box (the same selection-caret sigil also prefixes option lines).
# Mirrors is_idle_input_box_line in src/supervisor/permission_prompt.rs.
is_idle_input_box_line() {
  local line="${1}" preceding="${2:-}"
  grep -Eq "${INPUT_BOX_LINE_REGEX}" <<<"${line}" || return 1
  grep -Eq "${LIVE_PROMPT_OPTION_REGEX}" <<<"${line}" && return 1
  if [[ "${line}" == *"│"* ]]; then
    return 0
  fi
  [[ -n "${preceding}" ]] || return 1
  local trimmed_preceding
  trimmed_preceding=$(sed -e 's/^[[:space:]]*//' -e 's/[[:space:]]*$//' <<<"${preceding}")
  grep -Eq "${RULE_LINE_REGEX}" <<<"${trimmed_preceding}"
}

# Whether a pane capture ($1) ends at the CLI idle input box: an input-box
# line among the last IDLE_BOX_TAIL_LINES non-blank lines, and no
# mid-response marker there (a busy CLI still draws its input box below the
# spinner).
IDLE_BOX_TAIL_LINES=6
pane_ends_idle() {
  local -a nonblank
  local line total start i
  while IFS= read -r line; do
    [[ -n "${line//[[:space:]]/}" ]] && nonblank+=("${line}")
  done <<<"${1}"
  total=${#nonblank[@]}
  ((total == 0)) && return 1
  start=$((total > IDLE_BOX_TAIL_LINES ? total - IDLE_BOX_TAIL_LINES : 0))
  for ((i = start; i < total; i++)); do
    grep -Eqi "${MID_RESPONSE_MARKERS_REGEX}" <<<"${nonblank[i]}" && return 1
  done
  local preceding
  for ((i = start; i < total; i++)); do
    preceding=""
    ((i > 0)) && preceding=${nonblank[i - 1]}
    is_idle_input_box_line "${nonblank[i]}" "${preceding}" && return 0
  done
  return 1
}

is_live_capture() {
  local -a nonblank
  local line total limit offset keep tail_start block_start i idx
  while IFS= read -r line; do
    [[ -n "${line//[[:space:]]/}" ]] && nonblank+=("${line}")
  done <<<"${1}"
  total=${#nonblank[@]}
  if ((total == 0)); then
    return 1
  fi
  limit=${LIVE_PROMPT_TRAILING_BOUND}
  if ((limit > total)); then
    limit=${total}
  fi
  for ((offset = 0; offset <= limit; offset++)); do
    keep=$((total - offset))
    if ((keep <= 0)); then
      continue
    fi
    tail_start=$((keep > 4 ? keep - 4 : 0))
    block_start=$((keep > 15 ? keep - 15 : 0))
    if ((offset == 0)); then
      for ((i = tail_start; i < keep; i++)); do
        if grep -Eqi "${LIVE_PROMPT_MARKERS_REGEX}" <<<"${nonblank[i]}"; then
          return 0
        fi
      done
      local tail_has_option=0
      for ((i = tail_start; i < keep; i++)); do
        if grep -Eq "${LIVE_PROMPT_OPTION_REGEX}" <<<"${nonblank[i]}"; then
          tail_has_option=1
          break
        fi
      done
      if ((tail_has_option)); then
        for ((i = block_start; i < keep; i++)); do
          if grep -Eqi "${LIVE_PROMPT_MARKERS_REGEX}" <<<"${nonblank[i]}"; then
            return 0
          fi
        done
      fi
    else
      local block_has_option=0
      for ((idx = block_start; idx < keep; idx++)); do
        if grep -Eq "${LIVE_PROMPT_OPTION_REGEX}" <<<"${nonblank[idx]}"; then
          block_has_option=1
          break
        fi
      done
      if ((block_has_option == 0)); then
        continue
      fi
      for ((i = tail_start; i < keep; i++)); do
        if grep -Eqi "${LIVE_PROMPT_FOOTER_LINE_REGEX}" <<<"${nonblank[i]}"; then
          local blocked=0
          for ((idx = i + 1; idx < total; idx++)); do
            if is_idle_input_box_line "${nonblank[idx]}" "${nonblank[idx - 1]}"; then
              blocked=1
              break
            fi
          done
          if ((blocked == 0)); then
            return 0
          fi
        fi
      done
    fi
  done
  return 1
}

main() {
  local sub=${1:-}
  shift || true
  case "${sub}" in
    snapshot) cmd_snapshot "$@" ;;
    capture) cmd_capture "$@" ;;
    approve) cmd_approve "$@" ;;
    tell) cmd_tell "$@" ;;
    status) cmd_status "$@" ;;
    events) cmd_events "$@" ;;
    detect-stuck) cmd_detect_stuck "$@" ;;
    stuck-eval) cmd_stuck_eval "$@" ;;
    worktrees-status) cmd_worktrees_status "$@" ;;
    inbox) cmd_inbox "$@" ;;
    feedback-gate) cmd_feedback_gate "$@" ;;
    verified) cmd_verified "$@" ;;
    freeze) cmd_freeze "$@" ;;
    unfreeze) cmd_unfreeze "$@" ;;
    conflict-ack) cmd_conflict_ack "$@" ;;
    answer) cmd_answer "$@" ;;
    delivery) cmd_delivery "$@" ;;
    advanced-main) cmd_advanced_main "$@" ;;
    status-publish) cmd_status_publish "$@" ;;
    learn) cmd_learn "$@" ;;
    -h|--help|help|"") usage; [[ -z "${sub}" ]] && exit 2 || exit 0 ;;
    *) echo "sweep.sh: unknown subcommand '${sub}'" >&2; usage; exit 2 ;;
  esac
}

main "$@"
