# core-lang-agnostic Specification

## Purpose
Keeps the bundled supervisor and coordination skills project-agnostic by driving stack- and backend-specific content through config-sourced placeholder substitutions (`{{DOC_TOOL_COMMAND}}`, `{{DEV_ALLOWLIST_PRESET}}`, `{{SPEC_PATH_DOCTRINE}}`) that read naturally when empty, and enforcing a CI no-language-leak audit that flags hardcoded implementation-language tokens or project-specific commit conventions in the exported skills.

## Requirements

### Requirement: New supervisor config keys for doc tooling

The system SHALL accept new `[supervisor]` config fields
`doc_tool_command` (string, optional, default empty) and SHALL
accept additional doc-related fields the apply phase determines
are necessary (e.g. `apidoc_command`). The fields SHALL be loaded
into the supervisor session context for use by skill rendering.

#### Scenario: Default empty value loads cleanly

- **GIVEN** a `.git-paw/config.toml` with no `doc_tool_command`
  field
- **WHEN** the supervisor session loads its configuration
- **THEN** `doc_tool_command` SHALL resolve to an empty string
  with no validation error

#### Scenario: Explicit value is preserved verbatim

- **GIVEN** `[supervisor].doc_tool_command = "sphinx-build -W docs
  docs/_build"`
- **WHEN** the supervisor session loads its configuration
- **THEN** the value SHALL be available to skill rendering verbatim,
  including all whitespace and quoting

### Requirement: New placeholder substitutions in skill rendering

The skill rendering pipeline SHALL substitute two placeholders in the
bundled supervisor skill: `{{DOC_TOOL_COMMAND}}` and
`{{SPEC_PATH_DOCTRINE}}`. Substitutions SHALL be applied via the
existing `{{...}}` substitution machinery used for the v0.5.0
five-gate placeholders. The bundled skills SHALL NOT carry a
`{{DEV_ALLOWLIST_PRESET}}` placeholder or any other enumeration of
commands presented as approvable.

#### Scenario: DOC_TOOL_COMMAND substitutes config value

- **GIVEN** `[supervisor].doc_tool_command = "cargo doc --no-deps"`
- **WHEN** the supervisor skill is rendered for a session
- **THEN** every occurrence of `{{DOC_TOOL_COMMAND}}` SHALL be
  replaced with `cargo doc --no-deps` in the rendered skill body

#### Scenario: No dev-allowlist placeholder remains

- **WHEN** the bundled supervisor and coordination skill templates are inspected
- **THEN** neither SHALL contain `{{DEV_ALLOWLIST_PRESET}}`
- **AND** the rendered supervisor skill SHALL NOT contain a dev-command allowlist enumeration

#### Scenario: SPEC_PATH_DOCTRINE renders per resolved backend

- **GIVEN** a supervisor session resolved to the OpenSpec backend
- **WHEN** the supervisor skill is rendered
- **THEN** `{{SPEC_PATH_DOCTRINE}}` SHALL be replaced with a
  paragraph that references `openspec/changes/<name>/...` paths
  and the `openspec validate` workflow

#### Scenario: SPEC_PATH_DOCTRINE for Spec Kit backend

- **GIVEN** a supervisor session resolved to the Spec Kit backend
- **WHEN** the supervisor skill is rendered
- **THEN** `{{SPEC_PATH_DOCTRINE}}` SHALL be replaced with a
  paragraph that references `specs/<feature>/...` paths (or the
  configured `[specs] dir`) and Spec Kit's checklist convention

#### Scenario: SPEC_PATH_DOCTRINE for Markdown backend

- **GIVEN** a supervisor session resolved to the Markdown backend
- **WHEN** the supervisor skill is rendered
- **THEN** `{{SPEC_PATH_DOCTRINE}}` SHALL be replaced with a
  paragraph that references `paw_status: pending` Markdown files
  and explains the absence of a per-artifact workflow

#### Scenario: Multi-backend session renders a multi-backend doctrine

- **GIVEN** a session whose discovered specs span more than one
  backend (cross-format selection from v0.5.0)
- **WHEN** the supervisor skill is rendered
- **THEN** `{{SPEC_PATH_DOCTRINE}}` SHALL list the present
  backends with their respective path conventions in a single
  paragraph

### Requirement: Backwards-compatible empty-substitution rendering

The supervisor skill template SHALL be authored such that an empty
substitution value still reads naturally. The system SHALL NOT
require `[supervisor].doc_tool_command` (or any new placeholder
source) to be set for the skill to render usefully.

#### Scenario: Empty DOC_TOOL_COMMAND produces readable prose

- **GIVEN** no `doc_tool_command` configured
- **WHEN** the supervisor skill is rendered
- **THEN** the rendered output containing the substitution SHALL
  read as a complete, grammatical sentence (no dangling backticks,
  no broken phrasing)

#### Scenario: Empty SPEC_PATH_DOCTRINE produces a sentinel sentence

- **GIVEN** a session that has not resolved any spec backend
- **WHEN** the supervisor skill is rendered
- **THEN** `{{SPEC_PATH_DOCTRINE}}` SHALL render a sentinel
  sentence explaining that no spec backend has been resolved,
  rather than producing empty whitespace

### Requirement: No language-leak audit

The CI test suite SHALL include a no-leak audit that renders the
supervisor skill against fixture configurations for each spec
backend and SHALL assert no token from a forbidden list appears
in the rendered output outside explicitly-allowed spans. The
forbidden list SHALL include at minimum `cargo` (outside an
explicitly-allowed span), `rustdoc`, `.rs:` (as a hardcoded
source-path marker), `Cargo.toml`, and `rustc`.

The audit SHALL additionally cover every bundled asset carrying agent-facing prose, not
only the supervisor skill, so prose relocated out of compiled code is subject to the same
enforcement as the skills.

The forbidden list SHALL additionally include vendor product names and vendor-specific
paths — at minimum `Claude Code` and `.claude/` — outside an explicitly-allowed span or
that vendor's own CLI fragment. A bundled asset may name a specific CLI only inside such a
span (for example, an enumeration of known CLIs), or inside the per-CLI fragment of that
CLI's own family — a package file under `assets/cli/<family>/`, rendered only for agents of
that family (see *Vendor naming is confined to the matching CLI fragment*) — so that naming
a vendor is a deliberate, reviewable act rather than an accident.

#### Scenario: Audit passes on the v0.6.0 supervisor template

- **WHEN** the no-leak audit runs against the
  v0.6.0-as-shipped supervisor skill rendered for each backend
- **THEN** the audit SHALL pass

Test: `tests/lang_agnostic_skill_audit.rs::audit_passes_for_openspec_backend`, `tests/lang_agnostic_skill_audit.rs::audit_passes_for_speckit_backend`, `tests/lang_agnostic_skill_audit.rs::audit_passes_for_markdown_backend`, `tests/lang_agnostic_skill_audit.rs::audit_passes_for_multi_backend_session`, `tests/lang_agnostic_skill_audit.rs::audit_passes_for_no_backend_session`

#### Scenario: Audit catches a Rust-leak regression

- **GIVEN** a supervisor skill template edited to add a literal
  `cargo test` outside the allowed-span sentinels
- **WHEN** the no-leak audit runs
- **THEN** the audit SHALL fail and SHALL identify the offending
  token plus its location

Test: `tests/lang_agnostic_skill_audit.rs::audit_catches_a_rust_leak_regression`

#### Scenario: Sentinel-comment scope excludes an allowed span

- **GIVEN** a bundled asset whose `<!-- allowlist-prose -->` …
  `<!-- /allowlist-prose -->` span legitimately contains a
  forbidden token
- **WHEN** the no-leak audit runs
- **THEN** that occurrence SHALL be excluded from the audit via
  the sentinel-comment scoping and SHALL NOT cause a failure

Test: `tests/lang_agnostic_skill_audit.rs::audit_excludes_allowlist_prose_via_sentinel`

#### Scenario: Audit covers relocated prose assets

- **GIVEN** prose relocated from compiled code into a bundled asset
- **WHEN** the no-leak audit runs
- **THEN** that asset SHALL be included in the audited set

Test: `tests/lang_agnostic_skill_audit.rs::audit_covers_every_relocated_prose_asset`

#### Scenario: Audit catches a vendor product-name leak

- **GIVEN** a bundled asset edited to add a vendor product name outside an allowed span
- **WHEN** the no-leak audit runs
- **THEN** the audit SHALL fail and SHALL identify the offending name plus its location

Test: `tests/lang_agnostic_skill_audit.rs::audit_catches_a_vendor_product_name_leak`

#### Scenario: Allowed span permits a deliberate CLI enumeration

- **GIVEN** a bundled asset that names specific CLIs inside an explicitly-allowed span
- **WHEN** the no-leak audit runs
- **THEN** those occurrences SHALL NOT cause a failure

Test: `tests/lang_agnostic_skill_audit.rs::allowed_span_permits_the_paste_buffer_cli_enumeration`

#### Scenario: A CLI fragment may name its own vendor

- **GIVEN** the `claude` boot fragment at `assets/cli/claude/boot.md`, which names its vendor
- **WHEN** the no-leak audit reads it as a package file
- **THEN** it SHALL pass as that family's fragment
- **AND** the same text read from a path outside `assets/cli/<family>/` SHALL fail

Test: `tests/lang_agnostic_skill_audit.rs::a_package_file_under_assets_cli_is_read_as_its_familys_fragment`

### Requirement: Tone and example discipline in bundled skills

Bundled skill content SHALL avoid meta-commentary that names an
implementation language. The bundled supervisor and coordination
skills SHALL NOT use Rust as the default illustrative stack across
consecutive examples. Example bodies SHALL rotate through a
stack-agnostic set covering at minimum a test-runner failure, a
lint/format failure, and a type-check or compile failure.

#### Scenario: No meta-commentary names a language

- **WHEN** the bundled supervisor and coordination skills are
  inspected for meta-commentary (e.g. "we removed the X" or
  "the legacy Y" patterns)
- **THEN** no such commentary SHALL name "Rust", "cargo", or any
  other stack-specific term

#### Scenario: Examples cover at least three failure shapes

- **WHEN** the `agent.feedback` examples in supervisor.md and
  coordination.md are enumerated
- **THEN** the examples SHALL collectively cover at least three
  distinct shapes: a test-runner failure, a lint/format failure,
  and a type-check or compile failure

### Requirement: Bundled skills nudge against exit-code-probe wrappers

The bundled supervisor and coordination skills SHALL include guidance
instructing agents to run dev commands **bare** and read the process exit
status directly, rather than wrapping commands in exit-code-probe shells
such as `<cmd> && echo "EXIT $?"`, `<cmd>; echo $?`, or `RC=$?; …`.

The guidance SHALL explain the rationale: the probe text varies per
invocation, which defeats the CLI's command-string permission whitelisting
and forces a fresh permission prompt every run — whereas a bare,
prefix-matchable command is approved once and generalises across runs.

The guidance SHALL be authored as **stack-neutral prose** and SHALL NOT
name a specific implementation language or toolchain, so that it passes the
existing no-language-leak audit (per the "No language-leak audit" and
"Tone and example discipline in bundled skills" requirements).

#### Scenario: Supervisor skill contains the no-exit-probe guidance

- **WHEN** the bundled supervisor skill body is inspected
- **THEN** it SHALL contain guidance directing agents to run dev commands
  bare and read the exit status directly
- **AND** it SHALL contain the rationale that an exit-code-probe wrapper
  varies per run and defeats command-string permission whitelisting

#### Scenario: The nudge is stack-neutral and passes the no-leak audit

- **WHEN** the no-language-leak audit renders the supervisor and
  coordination skills for each spec backend
- **THEN** the exit-probe-nudge prose SHALL NOT introduce any forbidden
  stack-specific token (e.g. `cargo`, `rustc`, `Cargo.toml`) outside the
  explicitly-allowed allowlist-prose span
- **AND** the audit SHALL pass

#### Scenario: Guidance discourages the probe shape, not exit-status reading

- **GIVEN** the bundled supervisor or coordination skill guidance on dev
  commands
- **WHEN** an agent follows the guidance
- **THEN** the guidance SHALL direct the agent to run the command without an
  appended `echo "… $?"` / `$?`-printing wrapper
- **AND** SHALL NOT discourage the agent from observing or acting on the
  command's actual exit status

### Requirement: Bundled skills are convention-agnostic

Bundled skills the binary exports SHALL be project-agnostic with respect to
per-project *conventions*, not only implementation *stack*. This covers the
bundled supervisor and coordination skills and any other asset `git paw init`
installs into a consumer repo. Specifically, a bundled skill SHALL NOT mandate,
default to, or present as its recommendation a project-specific
commit-message convention (e.g. a Conventional-Commits `feat(<scope>):` /
`fix(<scope>):` prefix). Commit-message format, like governance docs and
stack-specific commands, is a property of the *consumer's* project and SHALL
be deferred to the consumer's injected `AGENTS.md`.

This is the general principle behind the separation of "what the binary
exports" (must be generic) from "what is git-paw-repo-specific" (lives in
git-paw's own `AGENTS.md` / `CLAUDE.md` / `cliff.toml`). git-paw's own repo
MAY (and does) require Conventional Commits — but only via its own injected
`AGENTS.md`, never via the bundled skill the binary ships to others.

The bundled-skill leak audit (the same audit that enforces the "No
language-leak audit" and "Tone and example discipline" requirements) SHALL
additionally flag a bundled skill that hardcodes a project-specific
commit-message convention as a mandate, default, or recommendation.

#### Scenario: Leak audit flags a hardcoded commit-convention mandate

- **WHEN** the bundled-skill leak audit renders the supervisor and
  coordination skills with empty substitutions and inspects the output
- **THEN** the audit SHALL fail if a skill mandates, defaults to, or
  presents as its recommendation a Conventional-Commits prefix
  (`feat(<scope>):`, `fix(<scope>):`, …) as the commit-message format
- **AND** the audit SHALL pass when the skill defers commit-message format to
  the consumer's `AGENTS.md` and uses only format-neutral commit examples

#### Scenario: git-paw's own Conventional-Commits convention is not in the exported asset

- **WHEN** the exported `assets/agent-skills/coordination.md` is inspected
- **THEN** it SHALL NOT contain git-paw's Conventional-Commits convention as a
  rule, default, or recommendation
- **AND** git-paw's repo-specific Conventional-Commits convention SHALL remain
  only in git-paw's own injected `AGENTS.md` / `CLAUDE.md` (which the binary
  does not export to consumers)

### Requirement: Spec-path doctrine points Spec Kit workers at the Spec Kit spec location

The rendered spec-path doctrine (the `SPEC_PATH_DOCTRINE` skill substitution) SHALL name a Spec-Kit-specific spec location for a Spec Kit backend — the Spec Kit feature spec directory (`specs/<feature>/`) or the injected per-worktree sidecar — and SHALL NOT direct a Spec Kit worker to the OpenSpec `openspec/changes/<id>/` path, which does not exist under Spec Kit. When multiple backends are active, each backend's doctrine line SHALL name its own correct location.

#### Scenario: Spec Kit doctrine names the Spec Kit spec location

- **WHEN** the spec-path doctrine is rendered for a Spec Kit backend
- **THEN** it SHALL name the Spec Kit spec location (e.g. `specs/<feature>/` or the injected sidecar)
- **AND** it SHALL NOT direct the worker to `openspec/changes/<id>/`

#### Scenario: OpenSpec doctrine is unchanged

- **WHEN** the spec-path doctrine is rendered for an OpenSpec backend
- **THEN** it SHALL still name the OpenSpec `openspec/changes/<change-name>/` path

### Requirement: Spec Kit boot task-prompt does not point at the OpenSpec artifacts path

The per-agent task prompt built by `build_task_prompt` for a `SpecBackendKind::SpecKit` entry SHALL NOT direct the worker to an `openspec/changes/<id>/` sibling directory — the Spec Kit decomposition already embeds the feature spec, implementation plan, and task phase inline in the sidecar, so no such directory exists to read.

#### Scenario: Spec Kit task prompt does not reference the OpenSpec artifacts path

- **WHEN** the per-agent task prompt is built for a `SpecBackendKind::SpecKit` entry
- **THEN** it SHALL still point the agent at the gitignored sidecar
- **AND** it SHALL NOT contain `openspec/changes/`

### Requirement: Agent-facing prose is authored in bundled assets

Agent-facing prose SHALL be authored in bundled asset files rather than assembled from string literals in compiled code. Agent-facing prose means instructions, rules, directives, framing text and task-prompt scaffolding injected into an agent's sidecar, boot prompt, or skill content. Assets SHALL be embedded at compile time so the binary remains self-contained and renders correctly with no accompanying filesystem state.

Compiled code SHALL retain the assembly around that prose: placeholder substitution,
conditional inclusion, per-backend selection, deduplication, and region gating. The
requirement governs where sentences are *authored*, not how they are composed.

#### Scenario: Agent-facing prose lives in an asset

- **WHEN** the sources of agent-facing prose are inspected
- **THEN** the inter-agent rules, drive-loop directive, spec-path doctrine sentences, governance section header, boot-prompt framing, supervisor framing prompt, and task-prompt section scaffolding SHALL be sourced from bundled assets
- **AND** SHALL NOT be assembled from string literals in compiled code

#### Scenario: Assembly logic remains compiled

- **WHEN** prose is rendered from an asset
- **THEN** placeholder substitution, conditional inclusion, per-backend selection, deduplication and region gating SHALL be performed by compiled code

#### Scenario: Relocation does not change rendered output

- **GIVEN** prose relocated from compiled code into a bundled asset
- **WHEN** it is rendered under identical inputs
- **THEN** the rendered text SHALL be byte-identical to the text rendered before relocation

#### Scenario: Single-binary rendering preserved

- **WHEN** the binary runs with no accompanying asset files on disk
- **THEN** all relocated prose SHALL still render from the compile-time embedded copies

### Requirement: Exported skills and the AGENTS.md pointer pass the no-leak audit

The no-language-leak audit (`tests/lang_agnostic_skill_audit.rs`) SHALL cover the rendered orchestrator `SKILL.md` — frontmatter included — for every spec backend, the exported `cli-setup` `SKILL.md`, and the bundled `assets/agents-md-orchestrator-section.md` pointer asset. None SHALL contain a forbidden stack token, a hard-coded commit-message convention, or a vendor product name or path outside an `<!-- allowlist-prose -->` span.

#### Scenario: Rendered SKILL.md passes the audit for every backend

- **WHEN** the orchestrator skill is rendered to the standardized `SKILL.md` for the OpenSpec, Spec Kit, Markdown, Superpowers and no-backend cases
- **THEN** the audit SHALL find no forbidden stack token, commit-convention prefix, or vendor name/path in any rendering

#### Scenario: Exported cli-setup SKILL.md passes the audit

- **WHEN** the exported `.git-paw/skills/cli-setup/SKILL.md` is audited
- **THEN** it SHALL contain no forbidden stack token, commit-convention prefix, or vendor name/path

#### Scenario: Pointer asset passes the audit

- **WHEN** `assets/agents-md-orchestrator-section.md` is audited
- **THEN** it SHALL contain no forbidden stack token, commit-convention prefix, or vendor name/path

#### Scenario: A vendor path regression is caught

- **GIVEN** a copy of the pointer asset with `.claude/skills/` inserted outside an allowlist span
- **WHEN** the audit runs against it
- **THEN** it SHALL fail naming the offending token

### Requirement: Escalation framing prose is a bundled agnostic asset

The framing sentences of the headless escalation context SHALL be authored in the bundled asset `assets/escalation-framing.md` (with placeholders for the escalation body, agent id, repository root, skill and sidecar paths, and broker URL) rather than compiled string literals, and the no-language-leak audit SHALL cover the rendered context for every escalation kind.

#### Scenario: Rendered escalation context passes the audit

- **WHEN** the escalation context is rendered for a question, a merge decision and an exhausted branch
- **THEN** the audit SHALL find no forbidden stack token, commit-convention prefix, or vendor name/path in any rendering

#### Scenario: Framing is not a compiled literal

- **WHEN** the context renderer's source is inspected
- **THEN** its framing prose SHALL be loaded via `include_str!` of the bundled `assets/escalation-framing.md` (from `src/supervisor/escalation.rs`, `include_str!("../../assets/escalation-framing.md")`)

### Requirement: Markdown boot task-prompt does not point at the OpenSpec artifacts path

The per-agent task prompt for a `SpecBackendKind::Markdown` entry SHALL point the worker at the gitignored sidecar, which carries the full spec body, and SHALL state that the single spec file is the whole contract. It SHALL NOT direct the worker to an `openspec/changes/<id>/` directory, which a Markdown spec does not have.

#### Scenario: Markdown task prompt does not reference the OpenSpec artifacts path

- **WHEN** the per-agent task prompt is built for a `SpecBackendKind::Markdown` entry
- **THEN** it SHALL point the agent at the gitignored sidecar
- **AND** it SHALL NOT contain `openspec/changes/`

#### Scenario: No non-OpenSpec task prompt names the OpenSpec artifacts path

- **WHEN** the per-agent task prompt is built for a Markdown, Spec Kit and Superpowers entry
- **THEN** none of the three prompts SHALL contain `openspec/changes/`

### Requirement: The no-leak audit covers every registered package file

The no-language-leak audit SHALL derive its audited set from the bundled package registry, covering every text file of every registered package — `SKILL.md` and every file under `references/` and `assets/`, rendered where templated — so a newly registered package, reference or asset is audited without editing the audit. Shell helpers under `scripts/` SHALL stay covered by their existing convention and stack-neutrality tests instead of the prose audit.

#### Scenario: A newly registered reference is audited automatically

- **GIVEN** a reference file added to a registered package that contains a forbidden stack token outside an allowed span
- **WHEN** the no-leak audit runs with no change to the audit itself
- **THEN** the audit SHALL fail naming that file and token

#### Scenario: Every registered prose file is in the audited set

- **WHEN** the audit's input set is compared with the registry
- **THEN** every registered `SKILL.md`, reference and asset text file SHALL be in the audited set

### Requirement: Vendor naming is confined to the matching CLI fragment

The no-language-leak audit SHALL render every template that uses a CLI placeholder once per registered CLI family and once for `generic`. It SHALL allow a vendor product name or vendor-specific path only in text from that family's own fragment, including when it reads a package's `assets/cli/<family>/` files one by one. Base templates and every `generic` fragment SHALL contain no vendor product name or path outside an explicitly-allowed span.

#### Scenario: Generic rendering is vendor-free

- **WHEN** the coordination skill and both boot-block forms are rendered with the `generic` fragment
- **THEN** the audit SHALL find no vendor product name or vendor path outside an allowed span

Test: `tests/lang_agnostic_skill_audit.rs::generic_rendering_is_vendor_free`, `tests/lang_agnostic_skill_audit.rs::cli_placeholder_templates_pass_the_audit_for_every_family`

#### Scenario: A fragment naming another vendor fails

- **GIVEN** a copy of the `claude` fragment edited to name a different vendor's CLI
- **WHEN** the audit runs
- **THEN** it SHALL fail naming the fragment and the offending token

Test: `tests/lang_agnostic_skill_audit.rs::a_fragment_naming_another_vendor_fails`

#### Scenario: A vendor name in a base template fails

- **GIVEN** a copy of the coordination `SKILL.md` with a vendor product name added outside any fragment and any allowed span
- **WHEN** the audit runs
- **THEN** it SHALL fail naming the offending token

Test: `tests/lang_agnostic_skill_audit.rs::a_vendor_name_in_a_base_template_fails`
