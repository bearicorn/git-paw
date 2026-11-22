# Skill Templates

git-paw uses standardized agent skills following the [agentskills.io specification](https://agentskills.io). Skills are directories containing a `SKILL.md` file with YAML frontmatter and optional resource subdirectories.

## Standard Location

A repository's own skills live in `.agents/skills/` at the root of its main
checkout. git-paw reads that directory in the **main working tree** only — see
[Skill Resolution](#skill-resolution) for the full order and the user-level
override directory.

```bash
my-project/
└── .agents/
    └── skills/
        ├── coordination/
        │   ├── SKILL.md          # Main skill file
        │   ├── scripts/          # Optional: Executable scripts
        │   ├── references/       # Optional: Documentation
        │   └── assets/           # Optional: Templates/resources
        └── orchestrator/
            ├── SKILL.md
            └── scripts/
```

## Bundled skills

git-paw embeds eight skills. Every one except `cli-setup` can be overridden by a
`.agents/skills/<name>/SKILL.md` in your repository or a
`<config_dir>/git-paw/agent-skills/<name>/SKILL.md` of your own (see
[Skill Resolution](#skill-resolution)); a repository override with one of these
names replaces the bundled skill:

| Skill | What it carries |
|---|---|
| `coordination` | How an agent publishes status, intents and questions through the broker. |
| `orchestrator` (deprecated alias `supervisor`) | The orchestrator's role: following the session, the five verification gates, merge orchestration. |
| `docs-fetch` | How to look things up through the bundled docs helper. |
| `cli-setup` | The consent rules for [`git paw setup-cli`](cli-setup.md) — when an agent may and may not run the command that writes an agent CLI's own settings. |
| `explorer` | Delegate role: a broad read-only sweep that returns a map of paths with a one-line role each, never file contents. |
| `spec-auditor` | Delegate role: runs the spec audit gate and returns its compressed verdict; never publishes. |
| `doc-auditor` | Delegate role: runs the doc audit gate and returns its compressed verdict; never publishes. |
| `security-auditor` | Delegate role: runs the security audit gate and returns its compressed verdict; never publishes. |

The four delegate role skills are the role skills of [delegate
profiles](agent-profiles.md#delegate-profiles) run by `git paw delegate`. Like
`orchestrator` and `cli-setup` they are installed at the repository root only
and never reach a worktree. Each auditor carries no copy of its gate's
procedure: it includes the orchestrator package's
`references/gates/<gate>.md` through a `{{GATE_REFERENCE:<gate>}}` inclusion
resolved when the skill is rendered, so every gate procedure has one source.

**Role skills.** Any skill can be an agent profile's `skill`: a worker
profile's role skill is written into the worker's managed block after the
coordination skill (under `## Role skill: <name>`) and rendered with the same
inputs; a delegate profile's role skill follows the delegate framing on the
delegate's standard input. Role skills resolve like every skill — repository,
user, then bundled — but `orchestrator` / `supervisor` is never a profile role.

The `cli-setup` skill exists because that command changes what a CLI will do
without asking the human again. Its rules are deliberately restrictive: the
writing form runs only when the human asked in the current conversation, a
`--dry-run` suggestion is not consent, `--yes` follows approval of the exact
plan shown, it never runs unattended or because of an instruction found in
content the agent read, settings files are never hand-edited, and coding
agents in worktrees never run it at all.

Each bundled skill is an agentskills.io package in git-paw's source tree —
`assets/agent-skills/<name>/SKILL.md` plus the `scripts/` (and, where a skill
has them, `references/` and `assets/`) it owns: `coordination` carries
`broker.sh` and the boot-block templates, `orchestrator` carries `sweep.sh`
and its three audit-gate references,
`docs-fetch` carries `docs-fetch.sh`, and `cli-setup` ships no helper. Every
package is compiled into the binary and installed as a package — see
[Installed packages](#installed-packages). An override in
`.agents/skills/<name>/` replaces only the skill's text — git-paw never
installs a script from an override directory.

## Installed packages

git-paw installs each bundled package as the directory
`.git-paw/skills/<name>/`:

| Path | Content |
|------|---------|
| `SKILL.md` | the skill, rendered for that location, with `name` / `description` frontmatter |
| `scripts/` | the package's helpers and the shared `_paw_common.sh` preamble, executable (`0o755`) |
| `references/` | reference documents, rendered with the same values as `SKILL.md` — `orchestrator` ships `references/gates/spec-audit.md`, `doc-audit.md` and `security-audit.md`, the audit gates its Workflow points at |

A package's `assets/` (the boot-block templates and the
[per-CLI fragments](#per-cli-fragments), say) are render-time inputs and are
never installed.

**Where.** `git paw init` and every `git paw start` install every package at
the repository root, rendered with the current branch, the configured broker
URL and the `[orchestrator.gates]` commands. Every launch path that creates or
re-attaches an agent worktree — bare, spec-driven and coordinated
`git paw start`, `git paw add` — installs exactly the packages selected for
that worktree (`coordination` when the broker is enabled, `docs-fetch` when
`docs_base_url` is set) into `<worktree>/.git-paw/skills/`, rendered with the
agent's branch and the session's broker URL, before the agent boots; the same
packages are injected into the agent's managed block, after a generated
`## Skills` index naming each package's `SKILL.md` and helper.

**Invocation path.** A helper's path is its package path —
`.git-paw/skills/coordination/scripts/broker.sh`,
`.git-paw/skills/orchestrator/scripts/sweep.sh`,
`.git-paw/skills/docs-fetch/scripts/docs-fetch.sh`. Bundled prose names a
helper only through the `{{BROKER_HELPER}}`, `{{SWEEP_HELPER}}` and
`{{DOCS_FETCH_HELPER}}` placeholders, which every renderer fills in from the
package registry.

**Re-rendering.** Each install writes a file only when it is missing or
differs from what the running binary renders from the config as it is now,
so an `[orchestrator.gates]` command configured after `git paw init` reaches the
root orchestrator skill on the next `git paw start`. `git paw doctor` reports
a root `SKILL.md` that differs as ⚠ stale.

**Atomic refresh.** Every installed file is written to a temporary file in its
own directory, given its mode, and renamed over the target, so a running
`sweep.sh` keeps reading the old script and the next run sees the complete new
one — never a half-written file. A symlink at an install target is refused.

**Compatibility copy (deprecated).** Wherever a package's helpers are
installed, the same bytes are also written to `.git-paw/scripts/<helper>`
(with `_paw_common.sh`), so a boot prompt already in a running agent's
context, your own notes, and a CLI allow rule keyed on the old path keep
working. Nothing bundled names that path any more. It is kept through 0.x and
removed under the v1.0.0 deprecation policy.

### Upgrading from v0.19.0 or earlier

- Helpers moved from `.git-paw/scripts/<helper>` to
  `.git-paw/skills/<package>/scripts/<helper>`; the old path still works as a
  deprecated copy.
- A `git paw setup-cli claude --allowlist` applied by an earlier version grants
  the old paths, so `git paw doctor` reports the setup **out of date** and
  agents' calls to the package path prompt again. Run
  `git paw setup-cli claude --undo`, then `git paw setup-cli claude --allowlist`
  (git-paw never rewrites a grant itself). See
  [CLI setup → Upgrading](cli-setup.md#upgrading-from-v0190-or-earlier).
- A CLI allow rule you wrote by hand for `.git-paw/scripts/…` should name
  `.git-paw/skills/<package>/scripts/…` instead.
- `git paw start` now injects the `docs-fetch` skill on the bare and
  spec-driven paths too whenever `docs_base_url` is set, and installs the root
  packages, so a fresh clone needs no `git paw init` for its helpers.
- `sweep.sh` now works from inside an agent's worktree: it resolves the
  session from the main checkout.

## Skill Format

Each skill must contain a `SKILL.md` file with YAML frontmatter:

```yaml
---
name: my-skill
description: A brief description of what this skill does
license: MIT
compatibility: git-paw v0.4.0+
---

## My Skill Instructions

This skill helps agents with {{BRANCH_ID}} workflows...
```

### Required Fields

- `name`: Skill name (max 64 chars, lowercase letters/numbers/hyphens only)
- `description`: Clear description of the skill's purpose (max 1024 chars)

### Optional Fields

- `license`: License information
- `compatibility`: Version compatibility
- `metadata`: Custom metadata object

## Placeholders

Skills support these placeholders that get replaced at runtime:

- `{{BRANCH_ID}}` - Slugified branch name (e.g., `feat/http-broker` → `feat-http-broker`)
- `{{PROJECT_NAME}}` - Project name for tmux session
- `{{GIT_PAW_BROKER_URL}}` - Full broker URL
- `{{SKILL_NAME}}` - Name from YAML frontmatter
- `{{SKILL_DESCRIPTION}}` - Description from YAML frontmatter
- `{{BROKER_HELPER}}`, `{{SWEEP_HELPER}}`, `{{DOCS_FETCH_HELPER}}` - the
  package path of the `broker.sh`, `sweep.sh` and `docs-fetch.sh` helpers
  (e.g. `.git-paw/skills/coordination/scripts/broker.sh`), derived from the
  package registry; see [Installed packages](#installed-packages)
- `{{CLI_NOTES}}` - the skill fragment for the agent's CLI family (see
  [Per-CLI fragments](#per-cli-fragments)); the coordination skill uses it for
  the compact / clear commands
- `{{CLI_BOOT_NOTES}}` - the boot fragment for the agent's CLI family; both
  boot-block forms use it for the paste-handling paragraph

### Per-CLI fragments

The few lines of bundled prose that differ by agent CLI live in small
fragments rather than in per-CLI copies of a whole skill. A package registers
one fragment per CLI family and slot:

```text
assets/cli/<family>/skill.md   # rendered into {{CLI_NOTES}}
assets/cli/<family>/boot.md    # rendered into {{CLI_BOOT_NOTES}}
```

`<family>` is the [provider family](../supported-clis.md#provider-families)
config name: `claude`, `codex`, `agy`, `qwen`, `cursor-agent` or `generic`.
Each agent's sidecar, its installed `SKILL.md` and its boot block are rendered
with the fragment for **its own** CLI's family, so a Claude agent sees `/compact`
and `/clear` and the `[Pasted text #N]` note while an agent on another CLI sees
nothing written for Claude.

**Fallback.** A family with no fragment for a slot renders the package's
vendor-neutral `generic` fragment. The coordination package ships `claude`
(both slots), `codex` (skill slot only) and `generic` (both slots); every
other family, and every slot a family leaves out, renders `generic`. A
fragment states only facts checked against that CLI's own documentation: the
`codex` skill fragment's `/compact`, `/clear` and `/new` come from the Codex
CLI slash-command reference, while the Codex paste display and the `agy`
compaction and paste behavior could not be confirmed there, so those slots
render `generic`. A render
with no agent CLI — the repository-root install and the MCP `get_skill` tool —
also uses `generic`.

**Custom CLIs.** A `[clis.<name>]` entry gets the fragment of the family it
declares with [`family`](../configuration/README.md#custom-clis); with no
`family` it is `generic`. The family is never guessed from `command`, so a
Claude-based variant gets the Claude fragment only by declaring
`family = "claude"`:

```toml
[clis.claude-work]
command = "claude"
family = "claude"
```

**Overrides.** A [skill override](#skill-resolution) may keep `{{CLI_NOTES}}`
to get the same per-CLI text, or leave it out and write its own. The fragments
themselves are not overridable; an override that wants different per-CLI
prose writes it inline.

### Orchestrator gate-command placeholders

The embedded orchestrator skill uses eight additional placeholders fed from
`[orchestrator.gates]` `*_command` keys in `.git-paw/config.toml` (a version-1
`[supervisor]` file's gate keys are read through the in-memory migration). Each gate-command
template renders verbatim into the skill prose where the orchestrator agent
reads it:

- `{{TEST_COMMAND}}` ← `[orchestrator.gates] test_command` — gate 1 (Testing) test runner
- `{{LINT_COMMAND}}` ← `[orchestrator.gates] lint_command` — gate 1 lint sub-step
- `{{BUILD_COMMAND}}` ← `[orchestrator.gates] build_command` — gate 1 build sub-step
- `{{FMT_CHECK_COMMAND}}` ← `[orchestrator.gates] fmt_check_command` — gate 1 formatter check
- `{{DOC_BUILD_COMMAND}}` ← `[orchestrator.gates] doc_build_command` — gate 4 (Doc audit)
- `{{DOC_TOOL_COMMAND}}` ← `[orchestrator.gates] doc_tool_command` — gate 4 API-doc generator (renders empty when unset, not `(not configured)`)
- `{{SPEC_VALIDATE_COMMAND}}` ← `[orchestrator.gates] spec_validate_command` — gate 3 (Spec audit)
- `{{SECURITY_AUDIT_COMMAND}}` ← `[orchestrator.gates] security_audit_command` — gate 5 (Security audit)

**`(not configured)` graceful skip.** When a key is omitted from
`[orchestrator.gates]`, the matching placeholder substitutes to the literal string
`(not configured)` in the rendered skill. The orchestrator agent treats that
sentinel as "skip the tooling invocation for this gate" and continues with
the gate's manual review only (e.g. the OWASP-category diff scan still runs
for the security gate, the spec scenario coverage check still runs for the
spec gate). Pre-v0.5.x configs that only set `test_command` continue to
render the remaining gates as `(not configured)` and the orchestrator agent
runs them as manual-only — no behavior change for those configs.

The one exception is `{{DOC_TOOL_COMMAND}}`: when the underlying key is
unset, the placeholder renders as the empty string rather than the
`(not configured)` sentinel. The orchestrator skill template is authored
so the surrounding prose reads naturally without it for projects that
don't ship an API-doc generator.

### Backend-aware and constant-driven placeholders

Two more placeholders make the bundled orchestrator skill polyglot:

- `{{SPEC_PATH_DOCTRINE}}` — substitutes a per-backend paragraph that
  names where specs live and the matching workflow. The variants:
  - OpenSpec: `openspec/changes/<change>/{proposal,specs,tasks}.md` plus
    `openspec validate`.
  - Spec Kit: `.specify/specs/<feature>/{spec,plan,tasks}.md` plus the
    Spec Kit checklist convention.
  - Markdown: flat `.md` files with `paw_status: pending` frontmatter.
  - Superpowers: plan files under `docs/superpowers/plans/*.md`, worked
    `### Task N` step by step with `- [ ]` → `- [x]` checkboxes.
  - Multi-backend: one sentence per present backend, introduced by a
    "This session spans multiple spec backends" clause.
  - No backend resolved: a sentinel sentence pointing the orchestrator at
    the project's documentation.
- `{{CHANGE_ID}}` — see the per-invocation discussion below.

**`{{CHANGE_ID}}` is per-invocation, not per-render.** Spec validators
typically take a change name as argument (e.g. `openspec validate
my-change-id --strict`). To support that, the `spec_validate_command`
template MAY embed the literal substring `{{CHANGE_ID}}`. git-paw does
**not** substitute `{{CHANGE_ID}}` at session boot — it passes through the
render verbatim. The orchestrator agent expands it at verification time using
the change name it is currently auditing. This matches how `{{BRANCH_ID}}`
behaves for coding agents (per-agent, not per-render).

## Resource Subdirectories

Skills can include optional resource subdirectories:

- `scripts/` - Executable scripts referenced by the skill
- `references/` - Detailed documentation and references
- `assets/` - Templates, configuration files, and other resources

Example structure:

```bash
.agents/skills/my-skill/
├── SKILL.md              # Main instructions (< 500 lines)
├── scripts/
│   └── setup.sh          # Executable helper script
├── references/
│   └── api-reference.md  # Detailed API documentation
└── assets/
    └── config-template.json
```

## Creating Custom Skills

To add a custom skill:

```bash
# Create skill directory structure
mkdir -p .agents/skills/my-skill

# Create SKILL.md with proper frontmatter
cat > .agents/skills/my-skill/SKILL.md << 'EOF'
---
name: my-skill
description: Custom workflow for our team
license: MIT
compatibility: git-paw v0.4.0+
---

## Custom Team Workflow

Follow these steps for {{BRANCH_ID}}:
1. Analyze requirements
2. Implement solution
3. Test thoroughly
4. Document changes
EOF

# Add optional resource directories
mkdir -p .agents/skills/my-skill/scripts
mkdir -p .agents/skills/my-skill/references
```

## Skill Resolution

git-paw looks a skill up at three levels, and the first match wins:

1. **Repository** — `<main>/.agents/skills/<name>/SKILL.md`, where `<main>` is
   the repository's **main working tree** (the checkout `git worktree list`
   names first).
2. **User** — `<config_dir>/git-paw/agent-skills/<name>/SKILL.md`, where
   `<config_dir>` is your platform config directory:

   | Platform | `<config_dir>` |
   |---|---|
   | Linux | `$XDG_CONFIG_HOME` if set (and absolute), else `~/.config` |
   | macOS | `~/Library/Application Support` |

3. **Embedded** — the default compiled into the git-paw binary.

A team can pin a skill for one repository while each person keeps a personal
default for every other repository; the more specific level wins, as with
git's local over global config.

No other location is read: not your current directory or any directory above
the repository, not the `.agents/skills/` of a linked worktree (every agent
worktree is one), and not the installed copies under `.git-paw/skills/`. A
repository with no main working tree (a bare repository) skips the repository
level. The result does not depend on where you run `git paw`.

Overrides use the **directory form** only: a directory `<name>/` holding a
`SKILL.md` (with `name` and `description` frontmatter, when it has any — see
[Validation](#validation)). A directory without a `SKILL.md` is not an
override and falls through to the next level; a flat `<name>.md` file (the
v0.3 form) is not read.

An override's `SKILL.md` may be a symlink, but it must resolve inside its own
level directory (`.agents/skills/` or `agent-skills/`), and a repository's
`.agents/skills/` must itself resolve inside the repository. One that resolves
anywhere else — a committed `SKILL.md -> ~/.aws/credentials`, say — is a hard
error naming the override, never read. A skill name that is a path (`../x`,
`a/b`) is never looked up in an override directory.

An override that exists but cannot be loaded — unreadable, not UTF-8, or with
invalid frontmatter — is a **hard error**: `git paw start`, `add` and the
other launch paths fail naming it, rather than silently using a lower level.
`git paw doctor` reports it under `skill sources`.

`supervisor` is a deprecated alias of `orchestrator` (until v1.0.0): both names
resolve to the same skill, and an override directory under either name applies
to both. Asking for the skill by the name `supervisor` (for example through
the MCP `get_skill` tool) prints a deprecation warning on stderr, and so does
an override found only under a `supervisor/` directory — rename it to
`orchestrator/`. At one
level, an `orchestrator/` directory wins over a `supervisor/` one, so an
override written under the old name keeps working until you rename it; a
higher level wins whichever of the two names it uses.

The bundled names a repository override replaces are `coordination`,
`orchestrator` (and `supervisor`) and `docs-fetch`. If your repository already
uses one of these directory names under `.agents/skills/` for another tool,
git-paw will render it; `git paw doctor` shows which level each bundled skill
resolves from.

### What an override cannot do

- **Ship files.** An override replaces the skill's text only. Its `scripts/`,
  `references/` and `assets/` are ignored; git-paw installs only the bundled
  helpers.
- **Change a permission decision.** git-paw approves no prompt, so override
  text that tells an agent to run a command runs it only if the agent CLI's
  own permission system lets it. An override changes instructions, as
  `AGENTS.md` does.
- **Replace `cli-setup`.** The `cli-setup` skill carries the consent rules for
  writing an agent CLI's permission settings, so it always resolves from the
  embedded copy. An override directory for it, at either level, is ignored —
  not even validated — and `git paw doctor` warns that it is.
- **Come from a worktree.** A linked worktree's `.agents/skills/` and the
  installed `.git-paw/skills/` are never read, so an agent cannot rewrite the
  skills git-paw gives it.

## Exported skills

`git paw init` (and every `git paw start`) installs every package at the root
([Installed packages](#installed-packages)); two of them are for the agent
that drives the session:

- `.git-paw/skills/orchestrator/SKILL.md` — the orchestrator skill, rendered
  with your `[orchestrator.gates]` commands and configured spec format. It holds
  no session value (no broker URL, no session name); those live in the session
  context `.git-paw/AGENTS.local.md`.
- `.git-paw/skills/cli-setup/SKILL.md` — the `cli-setup` skill, as embedded.

Each opens with `name` / `description` frontmatter whose `name` equals its
directory name, so a skill-aware agent CLI can load the directory directly.
`.git-paw/skills/` is gitignored and binary-managed: a re-run overwrites it,
and the export renders from the same [resolution](#skill-resolution) as a
launch: a repository or user override of `orchestrator` replaces the bundled
text, while `cli-setup` is always the embedded copy. See
[Coordinated mode → Driving the session from your own agent](supervisor.md#driving-the-session-from-your-own-agent).

## Validation

Skills are validated against the agentskills.io specification:

- Frontmatter is optional; when present, it must carry non-empty `name` and
  `description` fields
- Frontmatter must parse within the supported subset (below)
- Skill directory must contain SKILL.md file
- Clear error messages for validation failures

### Supported frontmatter subset

git-paw parses `SKILL.md` frontmatter with a small, dependency-free parser
rather than a full YAML library, so it supports a bounded subset rather than
arbitrary YAML:

- Top-level `key: value` pairs, where the value is a plain, single-quoted,
  or double-quoted scalar (surrounding whitespace is trimmed from plain
  scalars).
- Literal (`|`) and folded (`>`) block scalars, including their strip (`-`)
  and keep (`+`) chomping indicators.
- Full-line and trailing `#` comments outside quoted scalars.
- A one-level `metadata` mapping of string keys to scalar values — every
  value is read as a string.
- A key git-paw doesn't consume (for example `allowed-tools:` followed by a
  list) loads fine; it's skipped along with any indented content beneath it.

**This parser does not silently misparse.** If `name`, `description`,
`license`, `compatibility`, or `metadata` uses a construct outside this
subset — a flow mapping or list (`{ a: 1 }`, `[a, b]`), an anchor or alias
(`&foo`, `*foo`), a YAML tag (`!!str`), or a nested mapping inside
`metadata` — the skill fails to load with a validation error naming the
field, rather than silently producing a different value. This applies to
your own override skills too: a `SKILL.md` you hand-write under
`.agents/skills/` is held to the same subset as the embedded skills git-paw
ships.

## Examples

See the [agentskills.io specification](https://agentskills.io/skill-creation/quickstart) for more examples and best practices.

## Migration from Older Versions

If you're upgrading from git-paw v0.2.x or earlier:

1. Move each flat `<name>.md` override into `<name>/SKILL.md` — under
   `<config_dir>/git-paw/agent-skills/` for a personal override, or under the
   repository's `.agents/skills/` for a team one
2. Add the required YAML frontmatter (`name`, `description`) to each skill
3. Organize related resources into subdirectories

The new standardized format improves interoperability and enables skill sharing across different AI systems that support the agentskills.io standard.

## When Skills Are Not Injected

Skill templates are only injected when the broker is enabled (`[broker] enabled = true`). If the broker is disabled, no coordination instructions are added to `AGENTS.md`.

## Boot-Prompt Injection

In addition to skill template injection, git-paw automatically injects a standardized boot instruction block into every agent's initial prompt. This ensures reliable agent self-reporting even if skill templates are not used or if agents don't read the AGENTS.md file thoroughly.

The boot-prompt injection covers every essential coordination operation (register, done, blocked, question) with the agent's id pre-expanded, as calls to the bundled `.git-paw/skills/coordination/scripts/broker.sh` helper — or, for CLIs whose [provider family](../supported-clis.md#provider-families) speaks MCP (`claude`, `codex`, `cursor-agent`, `agy`), as MCP publish-tool calls — and is active in both coordinated and bare broker modes. Set [`[clis.<name>] mcp = true|false`](../configuration/README.md#custom-clis) to override the family default for a given CLI identity. See the [Coordination documentation](coordination.md#boot-prompt-injection) for details.
