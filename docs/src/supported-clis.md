# Supported AI CLIs

git-paw auto-detects these AI coding CLIs on your PATH. Each row of the
**support matrix** below says how much of git-paw's worker lifecycle has been
checked against a real install of that CLI, at which version, and on which
date:

| CLI | Binary | Description | Install | Tier | Verified version | Verified on |
|-----|--------|-------------|---------|------|------------------|-------------|
| [Claude Code](https://docs.anthropic.com/en/docs/claude-code) | `claude` | Anthropic's AI coding assistant | `npm i -g @anthropic-ai/claude-code` | unaudited | — | — |
| [Codex](https://github.com/openai/codex) | `codex` | OpenAI's coding agent | `npm i -g @openai/codex` | unaudited | — | — |
| Antigravity CLI | `agy` | Google's agentic coding CLI (replaces the retired Gemini CLI) | See project docs | unaudited | — | — |
| [Aider](https://aider.chat) | `aider` | AI pair programming in the terminal | `pip install aider-chat` | unaudited | — | — |
| [Vibe](https://docs.mistral.ai/capabilities/vibe/) | `vibe` | Mistral AI's coding CLI | See project docs | unaudited | — | — |
| [Qwen](https://github.com/QwenLM) | `qwen` | Alibaba's Qwen coding CLI | See project docs | unaudited | — | — |
| [Amp](https://ampcode.com) | `amp` | Sourcegraph's AI coding agent | See project docs | unaudited | — | — |
| opencode | `opencode` | Open-source terminal coding agent | See project docs | unaudited | — | — |
| Cline | `cline` | Cline's coding agent CLI | See project docs | unaudited | — | — |
| Droid | `droid` | Factory's coding agent CLI | See project docs | unaudited | — | — |
| Pi | `pi` | Terminal coding agent | See project docs | unaudited | — | — |
| Junie | `junie` | JetBrains' coding agent CLI | See project docs | unaudited | — | — |
| Cursor Agent | `cursor-agent` | Cursor's agent CLI | See project docs | unaudited | — | — |
| GitHub Copilot CLI | `copilot` | GitHub Copilot in the terminal | See project docs | unaudited | — | — |
| cn | `cn` | Continue's coding agent CLI | See project docs | unaudited | — | — |
| Kilo Code | `kilo` | Kilo Code's coding agent CLI | See project docs | unaudited | — | — |
| Kimi | `kimi` | Moonshot AI's coding agent CLI | See project docs | unaudited | — | — |

`unaudited` means no step has been checked against a real install yet: git-paw
launches the CLI and reads it with the embedded default profile, as it always
has. Rows gain a tier as each CLI is captured (see
[Adding or re-verifying a CLI](contributing.md#adding-or-re-verifying-a-cli)).
`git paw doctor` prints the same tier for each CLI on your PATH, and
`git paw doctor --live --cli <name>` checks one against your installed copy.

### Lifecycle steps

Every row states one status per step: **verified** (backed by a reviewed
capture at the recorded version, plus a hands-on attestation where the step
cannot be captured), **gap** (checked and found missing, with a note), or
**unverified** (not yet checked).

| Step | What is checked |
|------|-----------------|
| `detection` | The binary is found and its `--version` banner parses |
| `launch` | The launch line's flags exist in the CLI's help at that version |
| `readiness` | The launch gate recognises the idle screen and its start-up dialogs |
| `boot-block` | The boot block is delivered and acted on (attested) |
| `prompt-shapes` | Approval, live-prompt, mid-response and stuck shapes read correctly |
| `approval` | A live approval prompt is answered with the right keys |
| `send-submit` | Text sent to the input box is submitted, not left buffered |
| `native-modes` | Each approval level's flags put the CLI in that mode |
| `resume` | Session-id and resume flags restore the conversation |
| `headless` | The one-shot form runs a turn from stdin |
| `usage` | Token usage is read from the CLI's own records |
| `exit` | Interrupt and end-of-input stop it, and the pane reads as not alive |

### Tiers

A tier is derived from the steps, never written by hand:

| Tier | Needs |
|------|-------|
| `launch-only` | `detection` and `launch` verified; some step still unverified |
| `supported` | no step unverified: every step verified or a gap with a note |
| `first-class` | every step verified |

A CLI below `launch-only` once audited leaves the roster; you can still run it
through a [`[clis.<name>]` entry](configuration/README.md#custom-clis). No CLI
has been removed so far.

Cold resume — restoring a CLI's prior conversation when recovering a stopped
session or relaunching a dead pane — is the `resume` step: only `claude` has
built-in session-id and resume flags. See [Per-CLI cold
resume](user-guide/pause.md#per-cli-cold-resume); add `session_id_args` /
`resume_args` to a `[clis.<name>]` override (see [Custom
CLIs](configuration/README.md#custom-clis)) to enable resume for a CLI that
supports it.

The Cursor row names `cursor-agent`, Cursor's agent CLI. The bare `cursor`
binary is the Cursor *editor* launcher on most installations, so git-paw no
longer auto-detects it as an AI CLI. This affects auto-detection only — if
`cursor` is the command you want a pane to launch, any of these still
resolves it unchanged:

- `git paw start --cli cursor`,
- a `[clis.cursor]` entry (see [Custom CLIs](configuration/README.md#custom-clis)),
- a saved session whose recorded `cli` is `cursor`.

Spec-driven selection and `git paw add` validate availability against the
detected list, so there a `[clis.cursor]` entry is the route to take.
`default_cli` is **not** an escape hatch: it only pre-selects a row in the
interactive picker, and the picker is built from the detected list — an
undetected `cursor` has no row to pre-select, so the setting has no effect.

## Provider families

Every agent CLI resolves into one provider **family**, and the family supplies
the facts git-paw has encoded for that CLI. Only five CLIs have encoded facts;
every other CLI — the remaining detected ones and every unrecognised custom
entry — resolves the `generic` family.

| Family | Known CLI | Native approval flags | Session-id / resume | Headless form | MCP boot form |
|--------|-----------|-----------------------|---------------------|---------------|---------------|
| `claude` | `claude` | `accept-edits`, `auto`, `full-auto` | Yes | `-p` | Yes |
| `codex` | `codex` | `accept-edits`, `auto`, `full-auto` | No | `exec` | Yes |
| `agy` | `agy` | `full-auto` | No | No | Yes |
| `qwen` | `qwen` | `full-auto` | No | No | No |
| `cursor-agent` | `cursor-agent` | none | No | No | Yes |
| `generic` | every other CLI | none | No | No | No |

Per-family flags at each [approval level](configuration/README.md#workers)
(`manual` launches no flags for every family). The `claude` rows were
verified against Claude Code 2.1.328's `--permission-mode` enumeration on
2026-11-19:

| Family | `accept-edits` | `auto` | `full-auto` |
|--------|----------------|--------|-------------|
| `claude` | `--permission-mode acceptEdits` | `--permission-mode auto` (Claude Code's auto mode) | `--dangerously-skip-permissions` |
| `codex` | `--sandbox workspace-write` | `--sandbox workspace-write` | `--dangerously-bypass-approvals-and-sandbox` |
| `agy` | none | none | `--dangerously-skip-permissions` |
| `qwen` | none | none | `--yolo` |
| `cursor-agent`, `generic` | none | none | none |

A level with no flags launches the CLI in its own default permission mode;
supply flags with `[clis.<name>].approval_args`.

`generic` is the fallback: git-paw launches the CLI and observes its terminal
with the default prompt-shape profile, exactly as it treats any CLI it knows
nothing about. Nothing fails because a CLI is `generic`.

### Operator isolation

A family can also declare what keeps a worker away from your personal setup.
Only `claude` declares any so far; every other family adds nothing until its
facts are verified (the v0.23.0 per-CLI audit).

| Family | Environment (`env NAME=value …` before the executable) | Arguments after `args` |
|--------|-----------------------------------|------------------------|
| `claude` | `CLAUDE_CODE_DISABLE_AUTO_MEMORY=1 CLAUDE_CODE_PLUGIN_DIRS= CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION=false` | `--setting-sources project,local` |
| every other family | none | none |

So a `claude` worker at `auto` launches as
`env CLAUDE_CODE_DISABLE_AUTO_MEMORY=1 CLAUDE_CODE_PLUGIN_DIRS= CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION=false claude --model opus --setting-sources project,local --permission-mode auto --session-id <id>`.
`git paw start --dry-run` prints the exact line.
`CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION=false` turns off Claude Code's greyed
prompt suggestion, so an idle worker's input box stays empty and a lone Enter
git-paw sends it (buffered-input recovery, `sweep.sh tell`, an approval) cannot
submit a predicted message nobody wrote. A declared variant
(`family = "claude"`) gets the same isolation. The isolation has two parts:
*worker safety* (`CLAUDE_CODE_DISABLE_AUTO_MEMORY=1` and
`CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION=false`), which every claude-family worker
always gets, and *operator config* (`CLAUDE_CODE_PLUGIN_DIRS=` and
`--setting-sources project,local`), which `inherit_operator_config = true` on
its [`[clis.<name>]` entry](configuration/README.md#custom-clis) drops for that
CLI, so its own config folder decides what loads — see
[Customising Workers](user-guide/customising-workers.md). What each part does, and what a worker still inherits, is in
[Security Posture](user-guide/security-posture.md#what-a-worker-inherits-from-you).

### Declaring a variant

A `[clis.<name>]` entry whose key is not a known CLI name is `generic` unless
it says otherwise. To make a Claude Code variant (another config directory, a
pinned model, a wrapper script) behave like Claude Code, declare its family:

```toml
[clis.claude-oss]
command = "/home/me/bin/claude-oss"   # binary or wrapper the pane launches
family = "claude"                     # Claude's flags, templates, MCP form
args = "--model sonnet"               # appended to every launch
```

The family is never guessed from `command`: `[clis.foo] command =
"/usr/local/bin/claude"` stays `generic` until it declares `family = "claude"`.
Any override on the entry (`approval_args`, `session_id_args`, `resume_args`,
`headless_args`, `mcp`) still wins over the family's row. An unknown `family`
value fails the config load and lists the accepted values.

A CLI identity with trailing flags resolves its base CLI's record: the id is
the identity's first word, so `--cli "claude --model x"` is `claude` and gets
`claude`'s approval flags and session ids, appended after `--model x`.

### Migrating from PATH shims

Before v0.17.0 git-paw launched a custom entry by its key, so each entry
needed an executable of that name on `PATH` — often a small shim that set an
environment variable and passed fixed flags. The configured `command` is
launched now, so the shim is no longer needed:

- point `command` at the real binary, or at the wrapper script itself;
- move fixed flags (model, effort) into `args`;
- move permission flags into `approval_args`, not `args`, so they follow the
  session's approval level instead of being repeated;
- add `family` for a variant of a known CLI.

A shim left on `PATH` under the entry's key that is a different file from
`command` makes the launch ambiguous, and git-paw refuses to start that CLI
until you rename the key or set `command` to the full path you mean;
`git paw doctor` flags it too — see [Custom CLIs](configuration/README.md#custom-clis).

## Headless (one-shot) form

The `--unattended` drive loop can hand a judgment call to the orchestrator CLI
as a single non-interactive turn that reads its prompt from stdin — see
[Headless hand-off of judgment calls](user-guide/supervisor.md#headless-hand-off-of-judgment-calls).
git-paw knows the headless form of two CLIs:

| CLI | Headless arguments |
|-----|--------------------|
| `claude` | `-p` |
| `codex` | `exec` |
| Every other CLI | none — set `[clis.<name>].headless_args` |

Any CLI that can run one turn from stdin gains the hand-off through a
`headless_args` override in its [`[clis.<name>]` entry](configuration/README.md#custom-clis);
the override also wins over a built-in row. Without a form, the drive loop
keeps every judgment call on the broker and says so at launch.

## Per-CLI Setup Support

[`git paw setup-cli`](user-guide/cli-setup.md) writes git-paw's setup items
into a CLI's own settings. An item is available only when git-paw's compiled
fact table declares it for that CLI **and** those facts have been verified
against an installed copy of it.

| CLI | `--allowlist` | `--trust` | `--hooks` |
|-----|---------------|-----------|-----------|
| `claude` | Supported, **verified** against Claude Code 2.1.322 (2026-11-12) | Not supported | Not supported |
| Every other CLI | Not supported | Not supported | Not supported |

Nothing is withheld here as a judgement about those CLIs — their settings
formats simply have not been checked yet. The per-CLI audit that adds them is
planned for v0.23.0. Until then `setup-cli` reports the item as not supported
and writes nothing, which is the honest answer rather than a guess at a file
format.

A Claude Code **variant** registered under another name (a wrapper binary in
a `[clis.<name>]` entry) has no row of its own, but is still covered by
`git paw setup-cli claude`: the target settings file belongs to the
repository, not to the binary.

`git paw doctor` reports the current status for your installation.


## How Detection Works

git-paw scans your `PATH` for each known binary name. If found, it records the full path and makes the CLI available for selection.

Detection runs every time you start a session, so newly installed CLIs are picked up automatically.

## Adding Custom CLIs

Any AI CLI not in the list above can be registered as a custom CLI:

```bash
# Register by path
git paw add-cli my-agent /usr/local/bin/my-agent

# Register by binary name (resolved via PATH)
git paw add-cli my-agent my-agent --display-name "My Agent"
```

`git paw add-cli` sets `command` and `display_name` only; set `family` and
`args` in the `[clis.<name>]` entry of the config file.

Custom CLIs appear alongside detected ones in the selection prompt. See [Configuration](configuration/README.md) for more details.

## Deduplication

If a custom CLI has the same binary name as a detected one, the custom definition takes precedence. This lets you override the path or display name of a detected CLI: `[clis.claude] command = "/opt/alt/claude"` launches that install, and keeps the `claude` family because `claude` is a known name.

## Missing CLIs

If a custom CLI's command cannot be found (the binary doesn't exist at the specified path and isn't on PATH), it is excluded from the selection list with a warning. This prevents launching sessions that would immediately fail.

## Prompt-shape detection

The list above is git-paw's *binary* detection — it says which CLIs it can
launch. Separately, the supervisor's prompt detectors recognise a
launched CLI's terminal surface (its ready banner, permission-prompt
wording, and so on) via a **prompt-shape profile**. git-paw ships only the
Claude Code profile, embedded in the binary; no other CLI in the table above
has a shipped profile, because a guessed one would misdetect confidently
rather than falling back visibly. Every CLI — listed or custom — resolves
the embedded Claude default for any field it has no profile override for.

The profile is resolved **per agent**: each pane is read with the profile of
the CLI git-paw launched in it (taken from the session's launch record, not
from anything the agent publishes), so a mixed session reads each worker by
its own CLI's shapes. An agent with no recorded CLI resolves the `generic`
family, whose profile is the embedded default. The compiled families other
than `claude` (`codex`, `agy`, `qwen`, `cursor-agent`) also use Claude Code's
shapes until their real ones are audited (planned for v0.23); per-CLI shapes
come from a `[clis.<name>].prompt_profile` override. The first-run acceptance and
folder-trust dialogs the launch gate answers belong to the CLI's provider
family and are compiled in; no profile can add or change one.

See [CLI Prompt-Shape Profiles](user-guide/cli-prompt-profiles.md) for the
field reference and how to author one.
