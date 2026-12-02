# Specifications

git-paw uses [OpenSpec](https://github.com/openspec) for formal, testable
specifications: each capability has a dedicated `spec.md` under
[`openspec/specs/`](https://github.com/bearicorn/git-paw/tree/main/openspec/specs)
using RFC 2119 keywords (`SHALL`, `MUST`, `SHOULD`) and GIVEN/WHEN/THEN
scenarios, and every scenario maps to at least one test.

The eight **foundational capabilities** (the original v0.1–v0.2 surface) are
reproduced in full below. The project has since grown to many more capabilities
(broker, coordinated mode, dashboard, MCP, learnings, conflict detection, unattended
operation, agent-friendly docs, …); the **complete index** at the end of this
page links to every capability spec in the repository.

## Foundational capabilities

| Capability | Description |
|------------|-------------|
| [CLI Parsing](#cli-parsing) | Command-line argument parsing and subcommands |
| [CLI Detection](#cli-detection) | Auto-detect AI CLIs on PATH, load custom CLIs |
| [Git Operations](#git-operations) | Validate repos, list branches, manage worktrees |
| [Tmux Orchestration](#tmux-orchestration) | Create sessions, manage panes, apply layout |
| [Session State](#session-state) | Persist and recover session state |
| [Configuration](#configuration) | Parse and merge TOML config files |
| [Interactive Selection](#interactive-selection) | User prompts for mode, branch, and CLI selection |
| [Error Handling](#error-handling) | Unified error types with exit codes |

---

## CLI Parsing

{{#include ../../../openspec/specs/cli-parsing/spec.md}}

---

## CLI Detection

{{#include ../../../openspec/specs/cli-resolution/spec.md}}

---

## Git Operations

{{#include ../../../openspec/specs/git-operations/spec.md}}

---

## Tmux Orchestration

{{#include ../../../openspec/specs/tmux-orchestration/spec.md}}

---

## Session State

{{#include ../../../openspec/specs/session-state/spec.md}}

---

## Configuration

{{#include ../../../openspec/specs/core-configuration/spec.md}}

---

## Interactive Selection

{{#include ../../../openspec/specs/cli-interactive-selection/spec.md}}

---

## Error Handling

{{#include ../../../openspec/specs/core-error-handling/spec.md}}

---

## Complete capability index

Every capability spec in the repository, grouped by its `<namespace>-` prefix
(links go to the canonical `openspec/specs/` source on GitHub). Each entry's
blurb is condensed from that spec's `## Purpose`.

A few entries are **internal process specs** — they govern the test suite,
CI, or the verification workflow itself (e.g. `core-ci-hygiene`,
`core-opsx-role-gating`) rather than a user-facing feature. These intentionally
have no user-guide chapter: the spec itself is their documentation.

### core-

- [`core-configuration`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/core-configuration/spec.md) — parses and merges TOML config from global and per-repo files, with repo config overriding global.
- [`core-deprecation`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/core-deprecation/spec.md) — records every deprecated git-paw surface (flags, configuration keys and values, skill names, wire values, output fields) in one registry, warns once per use on stderr without changing output or exit codes, and keeps deprecated items from outliving their scheduled removal.
- [`core-init`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/core-init/spec.md) — bootstraps a repo for git-paw (`.git-paw/` scaffold, default config, `.gitignore` update), idempotently.
- [`core-error-handling`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/core-error-handling/spec.md) — the central `PawError` type: every variant carries an actionable message and maps to a process exit code.
- [`core-lang-agnostic`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/core-lang-agnostic/spec.md) — keeps bundled skills project-agnostic via config-sourced placeholder substitutions, an authored-in-assets rule for agent-facing prose, and a CI no-language-leak audit.
- [`core-ci-hygiene`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/core-ci-hygiene/spec.md) — isolates the test suite from the live environment and closes the local-vs-CI gap via cold-start smoke recipes and convention-enforcement tests.
- [`core-terminal-output`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/core-terminal-output/spec.md) — no escape sequences in piped or `NO_COLOR` output, `NO_COLOR` honoured by the dashboard and tmux borders and carried into sessions, and a dashboard that stays readable without colour and in small terminals.
- [`core-memory-isolation`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/core-memory-isolation/spec.md) — keeps coding agents from writing outside their worktree into the operator's config and memory territory, carried by the bundled skills' doctrine and the supervisor's violation response.
- [`core-project-conventions`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/core-project-conventions/spec.md) — repo-wide contributor conventions and their doc accuracy: the AGENTS.md dependency table in sync with `Cargo.toml`, the commit-scope list, the mdBook architecture module list and changelog include, and the README's enumeration of the current user-facing surface.
- [`core-governance-config`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/core-governance-config/spec.md) — `PawConfig.governance`: optional root-relative pointers to a project's governance/doc artifacts, paths-only with no gating semantics.
- [`core-opsx-role-gating`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/core-opsx-role-gating/spec.md) — enforces the supervisor-only boundary on `/opsx:verify` and `/opsx:archive`, with a post-commit guard detecting archive activity by coding agents.
- [`core-selftest`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/core-selftest/spec.md) — `git paw selftest` runs an isolated end-to-end session lifecycle against a throwaway repo with a dummy CLI and reports a single pass/fail verdict.
- [`core-security-posture`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/core-security-posture/spec.md) — the consolidated trust-model disclaimer (what the agent CLI's permission system, the sandbox and remote control do and do not guarantee, and that git-paw makes no safety decision and approves no prompt) and the documented FS-scoped sandbox workflow (`sandbox-exec`/`bwrap` via the custom-CLI seam), plus the `git paw doctor` sandbox-availability pointer.

### cli-

- [`cli-parsing`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/cli-parsing/spec.md) — the clap v4 CLI: all subcommands, flags, and argument validation, defaulting to `start` when no subcommand is given.
- [`cli-provider`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/cli-provider/spec.md) — each agent CLI resolves once into a record (identity, executable, launch `args`, provider family, and its approval, session, headless, MCP and prompt-shape facets), with compiled provider families, a generic fallback, the `[clis.<name>] family` declaration and the ambiguous PATH-shim refusal.
- [`cli-resolution`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/cli-resolution/spec.md) — detects AI coding CLIs on PATH, merges user-defined custom CLIs, and resolves which CLI each branch uses via a priority chain.
- [`cli-agent-profiles`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/cli-agent-profiles/spec.md) — named worker and delegate profiles: a CLI pinned to its launch arguments plus a role skill and a stated purpose; worker profiles launch as panes, delegate profiles run headless one-shot through `git paw delegate` with least-privilege bounds.
- [`cli-machine-output`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/cli-machine-output/spec.md) — the contract every `--json` command follows: one JSON object on stdout with a top-level `schema_version`, snake_case keys, `null` for absent values, no escape sequences, additive evolution within a version, and the roster of commands that provide `--json`.
- [`cli-interactive-selection`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/cli-interactive-selection/spec.md) — interactive prompts for choosing branches and CLIs (uniform or per-branch), with logic separated from UI via the `Prompter` trait.
- [`cli-prompt-profiles`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/cli-prompt-profiles/spec.md) — per-CLI prompt-shape profiles: the readiness/approval/mid-response/mode markers and command-header, file-prompt and option-line forms describing how one CLI's terminal surface looks — appearance only, never permission policy, and never able to widen the live-prompt gate or change which option `sweep.sh approve` presses — with the Claude Code profile embedded as the per-field default and shared as the single source of prompt-shape literals for the compiled code and the supervisor helper script.
- [`cli-setup`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/cli-setup/spec.md) — `git paw setup-cli <CLI>`, the only path by which git-paw writes into an agent CLI's settings, run by the user as their consent: a compiled per-CLI fact table with unverified items left plan-only, a printed plan and a confirmation before any write, path-scoped helper allow rules shipped with the rules that guard those helpers against modification, a setup record, and an exact `--undo`.

### code-

- [`code-architecture`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/code-architecture/spec.md) — the enforceable structural and regression contract for behavior-preserving refactors: byte-identical observable surface (CLI/config/wire), injectable process/tmux/git seam, single newtype construction boundary, domain-module organization with preserved re-exports, frozen serde/wire/lock/SIGHUP surfaces untouched, and test-gated waves.

### git-

- [`git-operations`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/git-operations/spec.md) — validates repos, lists branches, creates/removes worktrees, and derives worktree directory names — the git plumbing under parallel sessions.
- [`git-hook-injection`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/git-hook-injection/spec.md) — installs a post-commit dispatcher, a post-rewrite reporter, pre-push block, and per-worktree branch-guard hooks: committing publishes `agent.artifact` (a finished rebase publishes one `rewritten` event), pushes are blocked, and pre-existing user content is preserved.
- [`git-add-remove-branch`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/git-add-remove-branch/spec.md) — `git paw add`/`remove` attach or detach a single agent worktree+pane on a live session, re-tiling the grid without a restart.
- [`git-branch-finish`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/git-branch-finish/spec.md) — `git paw finish` integrates an agent branch into its target (fast-forward only unless a merge commit is asked for), refuses uncommitted or detached work, and tears the agent down safely.

### tmux-

- [`tmux-orchestration`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/tmux-orchestration/spec.md) — orchestrates tmux sessions with per-pane CLIs in worktrees via a testable builder with dry-run and the agent-grid layout.

### safe-

- [`safe-process-invocation`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/safe-process-invocation/spec.md) — safe construction of the tmux/process commands built from untrusted inputs: the tmux session name is sanitized at a single boundary and shell-typed paths/commands are shell-quoted, so names with spaces or shell metacharacters cannot break out of a tmux target or a shell word.

### session-

- [`session-state`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/session-state/spec.md) — persists one JSON file per session for crash recovery, with atomic writes, tmux-liveness stale detection, and per-repo session receipts.
- [`session-logging`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/session-logging/spec.md) — keeps a per-run session record (manifest, broker events, terminal captures) and replays it as a timeline of broker messages, commits and CLI transcript turns, as text or JSON, with `--raw` for the captured bytes.
- [`session-runtime-isolation`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/session-runtime-isolation/spec.md) — per-worktree runtime provisioning: verbatim env-file copy, index-derived port blocks written to a generated `.env.local`, and consumer `on_create`/`on_remove` lifecycle hooks (stdout merged into `.env.local`).

### boot-

- [`boot-block`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/boot-block/spec.md) — the standardized boot-instruction block injected into each agent: its format/content, `{{VARIABLE}}` substitution, and the shared `build_boot_block` renderer.
- [`boot-agents-md`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/boot-agents-md/spec.md) — injects a marker-delimited git-paw section into AGENTS.md and writes per-worktree AGENTS.md combining root content with worktree assignment sections.

### broker-

- [`broker-protocol`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/broker-protocol/spec.md) — the complete wire protocol: the `BrokerMessage` tagged enum, `agent_id` slugification, publish validation, and the delivery layer's per-variant routing, sequencing, and cursor polling.
- [`broker-runtime`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/broker-runtime/spec.md) — the in-process coordination server: `[broker]` config, the tokio/axum lifecycle, HTTP surface (`/publish`, `/messages`, `/status`, `/log`, `/watch`), and session-lifecycle integration.
- [`broker-watcher-and-state`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/broker-watcher-and-state/spec.md) — keeps the `/status` roster honest as worktrees change: filesystem watcher, roster hygiene, working/committed republishing, terminal-status stickiness, and the introspection surface.
- [`broker-agent-helper`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/broker-agent-helper/spec.md) — bundled shell helpers (`broker.sh` for agents, `sweep.sh` for the supervisor) that wrap every broker interaction and detect stuck-agent shapes.
- [`broker-conflict-detection`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/broker-conflict-detection/spec.md) — a broker-internal, supervisor-mode detector that flags forward/in-flight/ownership conflicts across agent intents and modified-file sets (with sub-file regions).
- [`broker-dashboard`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/broker-dashboard/spec.md) — an opt-in ratatui TUI on the broker: a usage panel with attributed token usage against the budget caps, plus a scrolling, filterable broker-log panel.
- [`broker-messages`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/broker-messages/spec.md) — forward-compatible payload deserialization for the wire freeze: no-non-empty-contract list fields default to empty when absent (lean/third-party publishers parse), contracted fields stay required, and serialized output is unchanged.
- [`broker-server`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/broker-server/spec.md) — runtime robustness of the broker HTTP server: blocking subprocess work runs off the tokio worker threads so a publish burst cannot stall other endpoints, and a poisoned state lock is recovered rather than fatal.

### supervisor-

- [`supervisor-launch`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/supervisor-launch/spec.md) — orchestrates the full supervisor session launch via `git_paw::commands::supervisor`: layout, worktrees, pane structure, boot prompts, and the attach vs `--unattended` drive-loop branch.
- [`supervisor-config`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/supervisor-config/spec.md) — defines the `[supervisor]` config schema: the approval level and its per-CLI flag mapping, nested sub-tables, gate-command templates, and the deprecated-but-parsed auto-approval tables.
- [`supervisor-skill-discipline`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/supervisor-skill-discipline/spec.md) — encodes the disciplines the bundled supervisor skill teaches: sweep-driven pane work, isolated verification worktrees, stream-timeout recovery, per-event verification, and the no-fail-fast testing gate.
- [`supervisor-unattended-operation`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/supervisor-unattended-operation/spec.md) — the in-process drive loop under `--unattended` that keeps a wave moving with no human: polling every pane, escalating each live permission prompt for a human decision without blocking, recovering buffered input, detecting completion and CLI unavailability, and exiting with a per-agent summary. It approves nothing.
- [`supervisor-learnings`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/supervisor-learnings/spec.md) — an opt-in, broker-internal aggregator that derives deterministic and qualitative learning signals into `.git-paw/session-learnings.md` (and the `agent.learning` broker variant), performing no telemetry.
- [`supervisor-correction-loop`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/supervisor-correction-loop/spec.md) — the optional `[supervisor.correction]` self-healing loop that re-engages a gate-failed worker's pane with the gate feedback, bounds retries by a per-branch cycle count, and applies an escalate-or-abandon policy when the budget is exhausted.
- [`supervisor-autonomous-orchestrator`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/supervisor-autonomous-orchestrator/spec.md) — the pump-to-brain layer: when a supervisor pane is present, the unattended loop injects each judgment call (risky prompt, `agent.question`, merge decision, non-converging branch) into that pane and nudges its orchestration sweep, instead of parking them in an unread inbox; with no supervisor pane nothing is injected.
- [`supervisor-branch-refresh`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/supervisor-branch-refresh/spec.md) — opt-in, default-off post-merge rebase of a live worker branch onto the default branch, gated on a conjunction of safety preconditions (clean per the watcher, idle, claimed, predicted conflict-free, behind), with conflict prediction, failed-rebase abort-and-restore, exclusion of verified-awaiting-merge branches, and a HEAD-moved notification that is never `agent.advanced-main`.

### approval-

- [`approval-auto`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/approval-auto/spec.md) — the approval-send discipline that remains after the classifier's retirement: the shared live-prompt gate, and approval keystrokes reaching a pane only through an explicit `sweep.sh approve` that re-confirms on a fresh capture, refuses pane 0 and answers once.
- [`approval-pattern-surfacing`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/approval-pattern-surfacing/spec.md) — records every permission prompt the drive loop escalates to per-session JSONL and provides `git paw approvals` to aggregate recurring patterns, hinting which of the agent CLI's own allowlists could absorb each.
- [`approval-command-safety`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/approval-command-safety/spec.md) — detects agent-CLI permission prompts non-invasively via `tmux capture-pane` and the resolved prompt profile, reporting only whether an approval marker is present. git-paw makes no safety decision about an agent's command; the CLI's own permission system or the human decides.

### spec-

- [`spec-providers`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/spec-providers/spec.md) — discovers pending specs and represents them as launchable `SpecEntry` values through a pluggable backend system (OpenSpec, Markdown, Spec Kit, superpowers plans).

### preflight-

- [`preflight-diagnostics`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/preflight-diagnostics/spec.md) — `git paw doctor` runs environment/config/repository/session checks, reporting each as ✓/⚠/✗ with a remedy, a `--json` surface, and an exit code equal to the worst check; read-only unless `--fix` repairs git-paw's own session records.

### mcp-

- [`mcp-server`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/mcp-server/spec.md) — `git paw mcp` runs a stdio JSON-RPC MCP server exposing read-only, deterministically-sourced tools over a resolved repo/worktree root.
- [`mcp-agent-docs`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/mcp-agent-docs/spec.md) — makes the docs site machine-consumable (`llms.txt`, sitemap, robots, per-page metadata) and bundles a path-allowlisted `docs-fetch` helper and skill.
- [`mcp-agent-publish`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/mcp-agent-publish/spec.md) — the agent→broker write path over MCP: a fixed set of publish tools for the four agent boot events (status, artifact, blocked, question), wire-identical to the shell helper, acting as the calling agent only (derived `agent_id`, no impersonation) and excluding the supervisor authority verbs so an agent cannot self-verify.

### skill-

- [`skill-agent`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/skill-agent/spec.md) — defines the embedded coordination and supervisor skill templates git-paw injects, their resolution order (repository override in the main working tree, then user override, then embedded default), and the placeholder-rendering contract.
- [`skill-packages`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/skill-packages/spec.md) — packages each bundled skill as an agentskills.io directory with the scripts, references and assets it owns, behind one compiled registry that every consumer reads; overrides change skill text, never the helpers git-paw installs.
- [`skill-standardized`](https://github.com/bearicorn/git-paw/blob/main/openspec/specs/skill-standardized/spec.md) — supports the agentskills.io standardized skill format (a `SKILL.md` directory): auto-detecting, loading, and schema-validating it with actionable errors.
