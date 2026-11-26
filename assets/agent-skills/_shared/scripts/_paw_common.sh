#!/usr/bin/env bash
# Shared preamble for the bundled git-paw helper scripts — binary-managed
# (installed into each helper-shipping package's `.git-paw/skills/<package>/scripts/`
# and the compatibility copy `.git-paw/scripts/`) and sourced by the sibling
# `broker.sh`, `sweep.sh`, and `docs-fetch.sh`; edit
# `assets/agent-skills/_shared/scripts/_paw_common.sh`, never an installed copy.
#
# Sourcing this file resolves the project root, the `.git-paw` directory and its
# config path, and a Python 3 interpreter, then defines the discovery helpers the
# scripts share. It exits non-zero — naming the sourcing script via
# `PAW_SCRIPT_NAME` — when the repository or the interpreter cannot be resolved,
# so a helper never runs on half-resolved discovery.
#
# Project-agnostic: every URL is read from the consumer's resolved
# `.git-paw/config.toml` (or a documented built-in default); no consumer
# toolchain is hard-coded here.
#
# Provides:
#   PROJECT_ROOT / PAW_DIR / CONFIG_TOML / PY  resolved at source time
#   MAIN_ROOT                                  the main working tree (session state)
#   repo_root                                  git top-level, empty when none
#   main_root                                  main working tree of the repository
#   discover_broker_url                        env, pinned [broker] port, git paw __broker-url
#   discover_docs_base_url                     top-level docs_base_url
#   discover_prompt_profile_field <f> <def> [cli]  resolved CLI prompt-shape profile field
#   paw_publish <broker-url> <payload>         POST /publish, non-zero on rejection
#   slugify <branch>                           broker agent_id slug rules

# Name used in this file's diagnostics. Each helper sets it before sourcing;
# the default keeps the preamble self-contained if one ever forgets.
: "${PAW_SCRIPT_NAME:=paw-helper}"

repo_root() {
  git rev-parse --show-toplevel 2>/dev/null
}

PROJECT_ROOT=$(repo_root)
if [[ -z "${PROJECT_ROOT}" ]]; then
  echo "${PAW_SCRIPT_NAME}: not inside a git repository" >&2
  exit 2
fi

PAW_DIR="${PROJECT_ROOT}/.git-paw"
CONFIG_TOML="${PAW_DIR}/config.toml"

# The repository's main working tree — the checkout that owns the git common
# directory — for the main checkout and every linked worktree alike. Session
# state (the discovery files under `.git-paw/sessions/`, sweep.sh's progress,
# dedup and approve-claim files) lives there, so a helper run from inside an
# agent's worktree finds the same session as one run at the root. PROJECT_ROOT
# keeps meaning the current checkout (broker.sh derives its agent id from it).
# `--path-format` needs git >= 2.31; older git prints the common dir relative to
# the current directory. Anything that is not `<main>/.git` (a submodule's
# `.git/modules/<name>`, say) falls back to PROJECT_ROOT.
main_root() {
  local common
  common=$(git rev-parse --path-format=absolute --git-common-dir 2>/dev/null) || common=""
  if [[ "${common}" != /* || ! -d "${common}" ]]; then
    common=$(git rev-parse --git-common-dir 2>/dev/null) || common=""
    [[ -n "${common}" && "${common}" != /* ]] && common="$(pwd)/${common}"
  fi
  if [[ -n "${common}" && -d "${common}" && "$(basename "${common}")" == ".git" ]]; then
    (cd "${common}/.." 2>/dev/null && pwd -P)
  else
    printf '%s\n' "${PROJECT_ROOT}"
  fi
}

MAIN_ROOT=$(main_root)
[[ -n "${MAIN_ROOT}" ]] || MAIN_ROOT="${PROJECT_ROOT}"

# Locate a Python 3 interpreter for JSON / TOML shaping.
if command -v python3 >/dev/null 2>&1; then
  PY=python3
elif command -v python >/dev/null 2>&1 && \
     [[ "$(python -c 'import sys;print(sys.version_info[0])' 2>/dev/null)" == "3" ]]; then
  PY=python
else
  echo "${PAW_SCRIPT_NAME}: requires Python 3 on PATH (python3 or python)" >&2
  exit 4
fi

# Built-in default docs site. Kept in sync with the `docs_base_url` default
# documented in `git paw init`'s config template and the Rust config accessor.
DEFAULT_DOCS_BASE_URL="https://bearicorn.github.io/git-paw"

# The broker URL: GIT_PAW_BROKER_URL, else a pinned [broker] port + bind from
# config.toml, else `git paw __broker-url`, else 127.0.0.1:9119.
# GIT_PAW_BROKER_URL wins, so the drive loop reaches the session's recorded
# broker even after a port edit. It is honoured only as a loopback
# http://host:port: the session environment is writable from any pane, and the
# verdict verbs send the authority credential to whatever this returns.
_paw_is_loopback_url() {
  [[ "$1" =~ ^http://(127\.0\.0\.1|localhost|\[::1\]):[0-9]{1,5}$ ]]
}

discover_broker_url() {
  if [[ -n "${GIT_PAW_BROKER_URL:-}" ]]; then
    if _paw_is_loopback_url "${GIT_PAW_BROKER_URL}"; then
      echo "${GIT_PAW_BROKER_URL}"
      return
    fi
    echo "${PAW_SCRIPT_NAME}: ignoring GIT_PAW_BROKER_URL (not a loopback http://host:port)" >&2
  fi
  # A pinned [broker] port (and bind) from the config; nothing when unpinned.
  local pinned=""
  if [[ -f "${CONFIG_TOML}" ]]; then
    pinned=$("${PY}" -c "$(cat <<'PY'
import sys

path = sys.argv[1]


def client_host(bind):
    # An unspecified bind is reached on loopback, as the binary maps it.
    if bind == "0.0.0.0":
        return "127.0.0.1"
    if bind in ("::", "[::]", "::1"):
        return "[::1]"
    return bind


try:
    import tomllib  # py311+
    mode = "rb"
except ModuleNotFoundError:
    try:
        import tomli as tomllib  # py<311
        mode = "rb"
    except ModuleNotFoundError:
        tomllib = None

if tomllib is None:
    # Fall back to a tiny regex parser for the two fields we care about —
    # avoids requiring tomli on minimal Python installs.
    import re
    text = open(path).read()
    in_broker = False
    port = None
    bind = "127.0.0.1"
    for line in text.splitlines():
        stripped = line.strip()
        if stripped.startswith("[") and stripped.endswith("]"):
            in_broker = stripped == "[broker]"
            continue
        if not in_broker:
            continue
        m = re.match(r"^\s*port\s*=\s*(\d+)", line)
        if m:
            port = int(m.group(1))
            continue
        m = re.match(r"^\s*bind\s*=\s*\"([^\"]+)\"", line)
        if m:
            bind = m.group(1)
            continue
    if port is not None:
        print(f"http://{client_host(bind)}:{port}")
else:
    with open(path, mode) as f:
        data = tomllib.load(f)
    broker = data.get("broker", {})
    port = broker.get("port")
    bind = broker.get("bind", "127.0.0.1")
    if port is not None:
        print(f"http://{client_host(bind)}:{port}")
PY
)" "${CONFIG_TOML}")
  fi
  # Held to the same loopback rule: an unspecified bind maps to loopback
  # (as the binary does), any other non-loopback address is ignored.
  if _paw_is_loopback_url "${pinned}"; then
    echo "${pinned}"
    return
  fi
  if [[ -n "${pinned}" ]]; then
    echo "${PAW_SCRIPT_NAME}: ignoring the pinned [broker] address ${pinned} (not loopback)" >&2
  fi
  # The effective URL for the main working tree's repository (the live
  # session's recorded address, else the per-repository default). The derived
  # port is never computed here. Held to the same loopback rule as
  # GIT_PAW_BROKER_URL: the verdict verbs send the authority credential to it.
  local effective
  effective=$(git -C "${MAIN_ROOT}" paw __broker-url 2>/dev/null) || effective=""
  if _paw_is_loopback_url "${effective}"; then
    echo "${effective}"
    return
  fi
  if [[ -n "${effective}" ]]; then
    echo "${PAW_SCRIPT_NAME}: ignoring git paw __broker-url output (not a loopback http://host:port)" >&2
  fi
  echo "http://127.0.0.1:9119"
}

# Resolve the docs base URL: top-level `docs_base_url` from config.toml, else
# the built-in default. Trailing slashes are trimmed by callers as needed.
discover_docs_base_url() {
  if [[ ! -f "${CONFIG_TOML}" ]]; then
    printf '%s\n' "${DEFAULT_DOCS_BASE_URL}"
    return
  fi
  DEFAULT_URL="${DEFAULT_DOCS_BASE_URL}" "${PY}" -c "$(cat <<'PY'
import os, sys

path = sys.argv[1]
default = os.environ.get("DEFAULT_URL", "")
try:
    import tomllib  # py311+
    mode = "rb"
except ModuleNotFoundError:
    try:
        import tomli as tomllib  # py<311
        mode = "rb"
    except ModuleNotFoundError:
        tomllib = None

if tomllib is None:
    # Minimal fallback: read the top-level `docs_base_url` key that appears
    # before any [section] header, avoiding a tomli dependency.
    import re
    text = open(path).read()
    in_root = True
    val = None
    for line in text.splitlines():
        stripped = line.strip()
        if stripped.startswith("[") and stripped.endswith("]"):
            in_root = False
            continue
        if not in_root:
            continue
        m = re.match(r"^\s*docs_base_url\s*=\s*\"([^\"]+)\"", line)
        if m:
            val = m.group(1)
    print(val or default)
else:
    with open(path, mode) as f:
        data = tomllib.load(f)
    url = data.get("docs_base_url")
    print(url if url else default)
PY
)" "${CONFIG_TOML}"
}

# Resolves one CLI prompt-shape profile field via `git paw __prompt-profile`
# (cli-prompt-profiles capability, D3) — the single source of prompt-shape
# literals shared with the compiled detectors, so the shell and Rust views of
# a prompt cannot drift. A marker-list field prints as a `grep -E`-ready
# alternation (each marker regex-escaped); a pattern field prints its raw
# regex source.
#
# An optional third argument names the CLI to resolve for (a pane's recorded
# CLI); without it the binary resolves the session CLI, as before.
#
# Falls back to `default` when `git paw` is not resolvable on PATH, exits
# non-zero, or prints nothing (e.g. outside a recognised repo) — a helper
# script must never block on the binary being present.
discover_prompt_profile_field() {
  local field=$1 default=$2 cli=${3:-} val
  if [[ -n "${cli}" ]]; then
    val=$(git paw __prompt-profile --cli "${cli}" --field "${field}" 2>/dev/null)
  else
    val=$(git paw __prompt-profile --field "${field}" 2>/dev/null)
  fi
  if [[ -z "${val}" ]]; then
    printf '%s\n' "${default}"
  else
    printf '%s\n' "${val}"
  fi
}

# Loads EVERY prompt-profile field for one CLI (the session CLI when no
# argument is given) with a single `git paw __prompt-profile --all` call, into
# shell variables `_PAWF_<field>`, each in the form the per-field lookup above
# prints. Fields from a previous load are cleared first, so a failed call
# leaves none set and every reader keeps its fallback.
paw_load_profile_fields() {
  local cli=${1:-} out="" line key
  for key in ${!_PAWF_@}; do
    unset "${key}"
  done
  if [[ -n "${cli}" ]]; then
    out=$(git paw __prompt-profile --all --cli "${cli}" 2>/dev/null) || out=""
  else
    out=$(git paw __prompt-profile --all 2>/dev/null) || out=""
  fi
  while IFS= read -r line; do
    key=${line%%=*}
    [[ "${line}" == *=* && "${key}" =~ ^[a-z_]+$ ]] || continue
    printf -v "_PAWF_${key}" '%s' "${line#*=}"
  done <<<"${out}"
}

# Sets variable <var> to loaded profile field <field> (see
# paw_load_profile_fields); leaves <var> unchanged when the field was not
# loaded or is empty, so its current value is the fallback.
paw_profile_field_into() {
  local var=$1 slot="_PAWF_$2"
  if [[ -n "${!slot:-}" ]]; then
    printf -v "${var}" '%s' "${!slot}"
  fi
}

# POST a JSON BrokerMessage to `<broker-url>/publish` and CHECK the answer.
#
#   paw_publish <broker-url> <payload-json>
#
# Prints the broker's response body on stdout when it accepts the publish
# (any 2xx). On any other status — or no response at all — prints the broker's
# error body to stderr and returns non-zero, so a publish the broker rejected
# is never reported as done. A caller that genuinely wants fire-and-forget
# must say so explicitly (`paw_publish … || true`).
# Bounds for every broker HTTP call the helpers make: a port that accepts the
# connection but never answers must fail the call, not hang its caller (the
# unattended drive loop runs these helpers). A long-poll passes a later
# --max-time, which curl takes over this one.
PAW_BROKER_CURL_BOUNDS=(--connect-timeout 2 --max-time 10)

paw_publish() {
  local url=$1 payload=$2
  local body status rc
  body=$(mktemp "${TMPDIR:-/tmp}/paw-publish.XXXXXX") || {
    echo "${PAW_SCRIPT_NAME}: cannot create a temporary file for the publish response" >&2
    return 1
  }
  status=$(curl -sS "${PAW_BROKER_CURL_BOUNDS[@]}" -o "${body}" -w '%{http_code}' -X POST "${url}/publish" \
    -H "Content-Type: application/json" \
    -d "${payload}" 2>>"${body}")
  rc=$?
  if [[ ${rc} -ne 0 || -z "${status}" || "${status}" == "000" ]]; then
    echo "${PAW_SCRIPT_NAME}: publish to ${url}/publish failed — no response from the broker" >&2
    cat "${body}" >&2
    rm -f "${body}"
    return 1
  fi
  if [[ "${status}" != 2* ]]; then
    echo "${PAW_SCRIPT_NAME}: broker rejected the publish (HTTP ${status})" >&2
    cat "${body}" >&2
    rm -f "${body}"
    return 1
  fi
  cat "${body}"
  rm -f "${body}"
}

# Slugify a branch name into the broker agent_id the Rust side derives
# (lowercase, non [a-z0-9] -> '-' with underscores included, collapse runs,
# strip ends; empty -> 'agent-unnamed'; a single word gets an 'agent-' prefix
# so the two-segment id the broker's /publish validator requires is always
# produced). Byte-for-byte identical to slugify_branch in
# src/broker/messages.rs -- tests/slugify_parity.rs pins the two together.
#
# The substitution runs before lowercasing and matches ASCII [A-Za-z0-9] only,
# so a non-ASCII branch cannot take Python's Unicode-aware str.lower() path and
# diverge from Rust's to_ascii_lowercase.
#
# The branch reaches Python through the environment, never argv, so a branch
# name can never be read as an interpreter option.
slugify() {
  AGENT_BRANCH="$1" "${PY}" -c "$(cat <<'PY'
import os, re
b = os.environ.get("AGENT_BRANCH", "")
s = re.sub(r"[^A-Za-z0-9]", "-", b).lower()
s = re.sub(r"-+", "-", s).strip("-")
if not s:
    print("agent-unnamed")
elif "-" in s:
    print(s)
else:
    print("agent-" + s)
PY
)"
}
