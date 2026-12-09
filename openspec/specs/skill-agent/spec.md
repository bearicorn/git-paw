# skill-agent Specification

## Purpose
Defines the embedded coordination and supervisor skill templates git-paw injects into agents, their resolution order (the repository's `.agents/skills/` override, then the user override, then the embedded default), and the placeholder-rendering contract. This gives coding agents their broker coordination discipline (intent, heartbeats, stash hygiene, cherry-pick) and gives the supervisor its verification, merge-orchestration, permission-sweep, and user-interaction procedures, all as project-agnostic bundled content. It also adds a "Context budget" section to the bundled coordination skill teaching agents when to compact, clear, or summarise (with a residual-budget heuristic and commit-before-compact discipline), and gives the supervisor a configurable token threshold so `sweep.sh` can proactively flag context-bloated agents via a synthetic `agent.status` before they freeze.

## Requirements

### Requirement: Embedded coordination skill

The embedded `coordination.md` skill content SHALL reflect the v0.5 state in which agents publish `agent.intent` before editing as the primary coordination signal, while `agent.status` publishing remains automated by the filesystem watcher and `agent.artifact` publishing remains automated by the post-commit git hook. The embedded content SHALL therefore:

1. NOT contain the legacy "MUST publish agent.status" instruction. Status publishing is automatic — agents do not publish `agent.status` themselves except as the heartbeat in item 10.
2. Include a note explaining that git-paw automatically publishes the agent's working status when the agent edits files and automatically publishes an `agent.artifact` when the agent runs `git commit`. The note SHALL state that agents only need to publish manually if they are blocked, want to announce explicit exports, or are signalling intent.
3. Retain an `agent.blocked` example, using `.git-paw/scripts/broker.sh blocked`, as an opt-in operation for blocked agents.
4. Retain an `agent.artifact` example with `exports`, using `.git-paw/scripts/broker.sh artifact --exports`, documented as the manual escape hatch when the agent wants to advertise specific exports beyond what the post-commit hook captures automatically.
5. Include a `### When you depend on a peer's work` section (or equivalent heading) that instructs the agent, when a peer's `agent.artifact` arrives naming work the agent depends on, to publish `agent.blocked` naming the peer and what it needs, then continue on unblocked work or wait. The section SHALL state that the agent MUST NOT cherry-pick a peer's commit into its own branch, and SHALL explain why: grafting a peer commit creates a second copy of a commit the supervisor will later merge from the peer's own branch, leaving the agent's branch divergent and unmergeable. The section SHALL direct the agent to the `agent.advanced-main` discipline as the supported way to take on peer work once that work has landed on the base branch. The embedded content SHALL NOT contain the substring `git cherry-pick`.
6. Include a `### Messages you may receive` section that documents the two supervisor-originated message variants:
   - `agent.verified` — the agent's work has been verified by the supervisor. No action required.
   - `agent.feedback` — the agent's work has issues. The `errors` field lists problems to fix; the agent SHALL address them and re-publish `agent.artifact`.
7. Continue to use the `{{BRANCH_ID}}` placeholder, and show every inbox read as `.git-paw/scripts/broker.sh --agent {{BRANCH_ID}} poll` (with an optional `since` cursor) rather than a raw `GET` of the broker's `/messages` endpoint.
8. Include a `### Before you start editing` section that instructs the agent to: (a) read its spec or task; (b) publish `agent.intent` listing the specific files it plans to touch with a one-line summary and a TTL; (c) poll once for warnings; (d) on overlap, decide whether to wait, split scope, or escalate via `agent.question`. The section SHALL include a `.git-paw/scripts/broker.sh intent` example that publishes `agent.intent` with files, a summary, and a TTL (`valid_for_seconds`).
9. Include a `### While you're editing` section that instructs the agent to: (a) re-publish `agent.intent` if scope grows to include files not in the original list; (b) on seeing a peer's `agent.intent` for a file in the same module, send `agent.question` rather than racing. The section SHALL state explicitly that agents MUST NOT do pairwise check-ins on every change, MUST NOT wait for explicit go-ahead from peers when no conflict signal exists, and MUST NOT block on broker silence.
10. Include a `### Working heartbeat` section (or equivalent heading) that instructs the agent to publish a lightweight `agent.status` heartbeat with `status: "working"` every **5 tool uses** while actively working. The section SHALL:
    - State the cadence explicitly as "every 5 tool uses" (or substantively equivalent text naming the number 5).
    - Provide a `.git-paw/scripts/broker.sh status` example, which publishes `agent.status` with `status: "working"` and `modified_files: []`, so the broker treats it identically to watcher-driven status updates.
    - Explain *why* an agent-side heartbeat is needed in addition to the automatic filesystem watcher: the watcher cannot observe read-only tool uses (Read, Grep, Glob), permission-prompt waits, or LLM-only deliberation between tool calls, so `last_seen` would otherwise stay stale during active work.
    - Frame the cadence as a SHOULD (recommended floor): publishing more often is fine, publishing less often defeats the purpose.
11. Include a `### References & terminology` section (or equivalent heading) that documents the two related forms of agent identifier used throughout the broker protocol and names `slugify_branch` as the canonical conversion. The section SHALL:
    - Identify the **branch-name** form (e.g. `feat/no-supervisor-flag`) as the original git ref used in `git checkout`, `git worktree`, and other git-side operations.
    - Identify the **`agent_id`** form (e.g. `feat-no-supervisor-flag`) as the dashed slug used in every `/publish` payload, every `/messages/<id>` URL, and the `target` field of `agent.feedback` / `agent.question` payloads.
    - State explicitly that `agent_id` is the **slugified** form of the branch name, and name the conversion function as `slugify_branch`.
    - Describe the slugify rule's effect (lowercase, every character outside `[a-z0-9]` — `_` included — becomes `-`, consecutive `-` collapse to one, leading and trailing `-` are trimmed, a single-word result gets an `agent-` prefix and an empty one becomes `agent-unnamed`) so a reader can predict the conversion without reading the source, and state that the branch name itself may keep `_` while its `agent_id` never does.
    - State which form to use in which context: the `agent_id` form in every broker payload `target` field; the branch-name form in git operations.
12. Include a `### Stash hygiene` section (or equivalent heading) that instructs the agent how to safely handle stashes in a multi-worktree environment. The section SHALL contain three rules in order:
    - **List before pop** — always run `git stash list` first.
    - **Inspect before pop** — use `git stash show -p stash@{N}` to inspect any candidate entry's patch contents before popping.
    - **Pop only your own** — only pop stash entries you authored on the current worktree; if authorship is uncertain, leave the stash alone and escalate via `agent.question` rather than risk a destructive pop.

    The section SHALL state that `git stash pop` SHOULD NOT be run blindly. The section MAY include a cautionary narrative referencing a real dogfood incident where a blind pop wiped in-flight work.
13. NOT hardcode a specific commit-MESSAGE format as a mandatory convention. The "Commit cadence" section SHALL defer message format to the host project's injected `AGENTS.md` (e.g. "follow the project's commit-message conventions; see the project's `AGENTS.md`") rather than prescribe Conventional Commits (`feat(<scope>):`, `fix(<scope>):`, …) as the required format. A Conventional-Commits prefix MAY still appear as an illustrative example, but the prose SHALL NOT state that the agent MUST use that format — message format is a per-project convention, not a git-paw-bundled-skill rule.
14. NOT contain a `curl` command aimed at the broker (`{{GIT_PAW_BROKER_URL}}`, `/publish` or `/messages`) anywhere. Every broker publish and read SHALL be shown through a `.git-paw/scripts/broker.sh` verb, so a permission rule scoped to the helper's path covers all of a worker's broker traffic.
15. Instruct the agent to run each helper call as a bare command — no appended exit-status probe (such as `; echo "exit=$?"`) and no pipe — so a permission rule matching the helper's path prefix matches every call. The instruction SHALL be phrased about the call's shape, not about any one CLI's permission system.

#### Scenario: Coordination skill documents automatic status publishing

- **WHEN** the embedded coordination skill is inspected
- **THEN** it contains text indicating that `agent.status` publishing is automatic
- **AND** it does NOT contain the substring "MUST publish agent.status"

#### Scenario: Coordination skill retains blocked and artifact curl examples

- **WHEN** the embedded coordination skill is inspected
- **THEN** it contains a `.git-paw/scripts/broker.sh` `blocked` example for publishing `agent.blocked`
- **AND** it contains a `.git-paw/scripts/broker.sh` `artifact --exports` example for publishing `agent.artifact`

#### Scenario: Coordination skill directs peer dependencies to escalation, not cherry-pick

- **WHEN** the embedded coordination skill is inspected
- **THEN** it does NOT contain the substring `git cherry-pick`
- **AND** it does NOT contain a `Cherry-pick peer commits` heading
- **AND** it contains guidance directing an agent that depends on a peer's work to publish `agent.blocked` naming the peer and what it needs

#### Scenario: Coordination skill explains why grafting a peer commit is unsafe

- **WHEN** the embedded coordination skill's peer-dependency section is inspected
- **THEN** it states that the agent MUST NOT cherry-pick a peer's commit into its own branch
- **AND** it explains that doing so duplicates a commit the supervisor will later merge from the peer's own branch, leaving the agent's branch divergent and unmergeable
- **AND** it directs the agent to the `agent.advanced-main` discipline for taking on peer work after it lands on the base branch

#### Scenario: Coordination skill retains supervisor-side integration language

- **WHEN** the embedded coordination skill's terminal-action guidance is inspected
- **THEN** it still describes the supervisor as the party that integrates the agent's branch onto the release line
- **AND** the removal of agent-side cherry-pick guidance does NOT remove the statement that verification and archival belong to the supervisor

#### Scenario: Coordination skill documents verification and feedback messages

- **WHEN** the embedded coordination skill is inspected
- **THEN** it contains the substring `agent.verified`
- **AND** it contains the substring `agent.feedback`
- **AND** it contains guidance describing how to handle feedback (fix the listed errors and re-publish `agent.artifact`)

#### Scenario: Coordination skill retains polling reference

- **WHEN** the embedded coordination skill is inspected
- **THEN** it contains `.git-paw/scripts/broker.sh --agent {{BRANCH_ID}} poll`
- **AND** it does NOT contain `{{GIT_PAW_BROKER_URL}}/messages/`

#### Scenario: Coordination skill contains Before you start editing section

- **WHEN** the embedded coordination skill is inspected
- **THEN** it contains a heading `Before you start editing` (or equivalent)
- **AND** it contains a `.git-paw/scripts/broker.sh` `intent` example that publishes `agent.intent`
- **AND** the example passes a summary, a file list and a TTL

#### Scenario: Coordination skill contains While you're editing section

- **WHEN** the embedded coordination skill is inspected
- **THEN** it contains a heading `While you're editing` (or equivalent)
- **AND** it instructs the agent to re-publish `agent.intent` when scope grows
- **AND** it instructs the agent to use `agent.question` (not pairwise blocking) when a peer's intent overlaps

#### Scenario: Coordination skill rejects pairwise over-coordination patterns

- **WHEN** the embedded coordination skill is inspected
- **THEN** it contains explicit guidance that agents MUST NOT perform pairwise check-ins on every change
- **AND** it contains explicit guidance that agents MUST NOT wait for go-ahead from peers when no conflict signal exists
- **AND** it contains explicit guidance that agents MUST NOT block on broker silence

#### Scenario: Coordination skill instructs working heartbeat every five tool uses

- **WHEN** the embedded coordination skill is inspected
- **THEN** it contains a heading or sub-section naming the working heartbeat (e.g. `Working heartbeat`, `Heartbeat`, or equivalent)
- **AND** it contains the literal cadence text `every 5 tool uses` (or substantively equivalent text naming the number `5`)
- **AND** it contains a `.git-paw/scripts/broker.sh` `status` example that publishes the heartbeat

#### Scenario: Coordination skill explains why heartbeats supplement the filesystem watcher

- **WHEN** the embedded coordination skill's working-heartbeat section is inspected
- **THEN** it explains that the filesystem watcher does not see read-only tool uses, permission-prompt waits, or LLM-only deliberation
- **AND** it states that the heartbeat keeps `last_seen` fresh during active work that does not touch files

#### Scenario: Coordination skill documents agent_id vs branch slugify rule

- **WHEN** the embedded coordination skill is inspected
- **THEN** it contains a heading or sub-section naming references / terminology (e.g. `References & terminology`, `Terminology`, or equivalent)
- **AND** it contains the substring `agent_id`
- **AND** it contains the substring `slugify_branch`
- **AND** it instructs the agent to use the `agent_id` (dashed) form in broker `target` fields and the branch-name (slashed) form in git operations
- **AND** it describes the slugify rule sufficiently for a reader to predict the conversion (lowercase, non-`[a-z0-9]` chars including `_` to `-`, collapse, trim, `agent-` prefix for a single word, `agent-unnamed` on empty)
- **AND** it does NOT state that underscores are preserved in the `agent_id`

#### Scenario: Coordination skill documents stash hygiene rules

- **WHEN** the embedded coordination skill is inspected
- **THEN** it contains a heading or sub-section naming stash hygiene (e.g. `Stash hygiene`, `Stash safety`, or equivalent)
- **AND** it contains the substring `git stash list`
- **AND** it contains the substring `git stash show -p`
- **AND** it instructs the agent to pop only stash entries the agent authored on the current worktree
- **AND** it states that `git stash pop` SHOULD NOT be run blindly (or substantively equivalent language)

#### Scenario: Coordination skill defers commit-message format to the project AGENTS.md

- **WHEN** the embedded coordination skill's "Commit cadence" section is inspected
- **THEN** it instructs the agent to follow the host project's commit-message conventions and references the project's `AGENTS.md`
- **AND** it does NOT state that the agent MUST use a specific commit-message format (e.g. it does NOT prescribe Conventional Commits as mandatory)

#### Scenario: Coordination skill contains no broker curl

- **WHEN** the embedded coordination skill is rendered
- **THEN** no line contains `curl` together with `{{GIT_PAW_BROKER_URL}}`, `/publish` or `/messages`
- **AND** every `agent.intent`, `agent.question`, `agent.blocked`, `agent.artifact` and `agent.status` example invokes `.git-paw/scripts/broker.sh`

Test: `tests/coordination_helper_only_skill_content.rs::coordination_skill_contains_no_broker_curl`, `tests/coordination_helper_only_skill_content.rs::each_broker_verb_has_a_helper_example`

#### Scenario: Coordination skill asks for bare helper calls

- **WHEN** the embedded coordination skill is inspected
- **THEN** it instructs the agent to run each `.git-paw/scripts/broker.sh` call bare, without an appended exit-status probe or a pipe
- **AND** the instruction names no specific agent CLI

Test: `tests/coordination_helper_only_skill_content.rs::coordination_skill_asks_for_bare_helper_calls`

#### Scenario: Activity and region examples use the helper

- **WHEN** the embedded coordination skill's "Saying what you are doing" and "Declaring regions" sections are inspected
- **THEN** the activity example uses `broker.sh status --activity`
- **AND** the region example uses `broker.sh intent` with `--region`

Test: `tests/coordination_helper_only_skill_content.rs::activity_and_region_examples_use_the_helper`

### Requirement: Skill resolution order

The system SHALL provide a function `pub fn resolve(skill_name: &str, repo_root: &Path) -> Result<SkillTemplate, SkillError>` that locates the skill template by name using the following order, returning the first match:

1. The repository override `<main>/.agents/skills/<skill-name>/SKILL.md`, where `<main>` is the main working tree of the repository containing `repo_root`
2. The user override `<config_dir>/git-paw/agent-skills/<skill-name>/SKILL.md`, where `<config_dir>` is the result of `crate::dirs::config_dir()`
3. The embedded default for that skill name shipped in the binary

No other location SHALL be consulted: not the process's current directory or its ancestors, not any directory above the repository, not the `.agents/skills/` of any linked worktree (every agent worktree is one), and not the installed `.git-paw/skills/` package copies. When the repository has no main working tree, or it cannot be determined, level 1 SHALL be skipped. A user override SHALL be read only in the directory form above; a flat `<config_dir>/git-paw/agent-skills/<skill-name>.md` file SHALL NOT be treated as an override. An override replaces the skill's text only, per *Skill overrides replace skill text, never helper scripts*.

An override exists at a level when `<level>/<skill-name>/SKILL.md` exists; a directory without `SKILL.md` SHALL NOT count as an override. An override that exists but cannot be loaded SHALL fail resolution at that level and SHALL NOT fall through to a lower level: an unreadable repository override SHALL return `Err(SkillError::DirectoryReadError { .. })`, and an override at either level whose frontmatter is invalid SHALL return `Err(SkillError::ValidationError { .. })`.

An override's `SKILL.md` SHALL be read only when its canonical path (every symlink resolved) lies under the canonical path of its level directory, and, at the repository level, that level directory's canonical path lies under the repository's main working tree. An override that resolves anywhere else SHALL fail resolution with `Err(SkillError::OverrideOutsideLevel { path, resolved })` naming the override `SKILL.md`, and SHALL NOT fall through to a lower level.

A skill name that could leave an override directory when joined onto it — empty, starting with `.`, or containing `/` or `\` — SHALL NOT be looked up at either override level; it resolves only against the embedded defaults, so it yields `Err(SkillError::UnknownSkill { .. })`.

The name `supervisor` SHALL be an accepted alias of `orchestrator`: `resolve("supervisor", …)` SHALL return the orchestrator template, and an override directory named either `orchestrator` or `supervisor` (at each level above) SHALL apply to both names, an `orchestrator` directory winning over a `supervisor` directory when both exist at the same level; a higher level SHALL win over a lower one whichever of the two names it uses.

The one exception is the bundled `cli-setup` skill, which no level overrides (*The cli-setup skill is not overridable*).

If no level has the requested name, the function SHALL return `Err(SkillError::UnknownSkill { name })`.

The returned `SkillTemplate` SHALL include a `source: Source` field — `Source::AgentsStandard` for level 1, `Source::User` for level 2, `Source::Embedded` for level 3 — and an `origin_path: Option<PathBuf>` naming the `SKILL.md` that supplied the content (`None` for the embedded default), for diagnostic purposes.

#### Scenario: Resolve falls back to embedded when no user override exists

- **GIVEN** no user override exists for the `coordination` skill
- **AND** no repository override exists for it either
- **WHEN** `skills::resolve("coordination", repo_root)` is called
- **THEN** the result is `Ok(SkillTemplate)` with `source = Source::Embedded`
- **AND** `origin_path` is `None`

#### Scenario: Standardized override is preferred over embedded default

- **GIVEN** a repository root containing `.agents/skills/coordination/SKILL.md` with valid frontmatter and the body `custom user content`
- **WHEN** `skills::resolve("coordination", repo_root)` is called with that repository root
- **THEN** the result is `Ok(SkillTemplate)` with `source = Source::AgentsStandard`
- **AND** the template content equals `custom user content`

#### Scenario: User override is preferred over embedded default

- **GIVEN** a file at `<config_dir>/git-paw/agent-skills/coordination/SKILL.md` with valid frontmatter and the body `custom user content`
- **AND** no repository override for `coordination`
- **WHEN** `skills::resolve("coordination", repo_root)` is called
- **THEN** the result is `Ok(SkillTemplate)` with `source = Source::User`
- **AND** the template content equals `custom user content`
- **AND** `origin_path` names that `SKILL.md`

#### Scenario: Repository override is preferred over user override

- **GIVEN** a repository override at `<main>/.agents/skills/coordination/SKILL.md` and a user override for `coordination`
- **WHEN** `skills::resolve("coordination", repo_root)` is called
- **THEN** the result has `source = Source::AgentsStandard` and the repository override's content

#### Scenario: A linked worktree's override is ignored

- **GIVEN** a repository whose main working tree has no `.agents/skills/coordination/`
- **AND** a linked worktree of that repository whose checkout contains `.agents/skills/coordination/SKILL.md`
- **AND** no user override
- **WHEN** `skills::resolve("coordination", <linked worktree root>)` is called
- **THEN** the result has `source = Source::Embedded`

#### Scenario: Resolution does not depend on the current directory

- **GIVEN** a directory above the repository root containing `.agents/skills/coordination/SKILL.md`
- **AND** no repository or user override
- **WHEN** `skills::resolve("coordination", repo_root)` is called from a process whose current directory is that ancestor, and again from one whose current directory is inside the repository
- **THEN** both results have `source = Source::Embedded`

#### Scenario: Installed package copies are not overrides

- **GIVEN** the main working tree's `.git-paw/skills/coordination/SKILL.md` has been edited
- **AND** no repository or user override
- **WHEN** `skills::resolve("coordination", repo_root)` is called
- **THEN** the result has `source = Source::Embedded` and the embedded content

#### Scenario: A legacy flat user file is not an override

- **GIVEN** `<config_dir>/git-paw/agent-skills/coordination.md` exists and `<config_dir>/git-paw/agent-skills/coordination/` does not
- **WHEN** `skills::resolve("coordination", repo_root)` is called
- **THEN** the result has `source = Source::Embedded`

#### Scenario: An invalid repository override is a hard error

- **GIVEN** a repository override whose `SKILL.md` frontmatter lacks `description`
- **AND** a valid user override for the same skill
- **WHEN** `skills::resolve` is called for that skill
- **THEN** the result is `Err(SkillError::ValidationError { .. })`
- **AND** the user override is not returned

#### Scenario: supervisor is an alias of orchestrator

- **GIVEN** no override for either name at any level
- **WHEN** `skills::resolve("supervisor", repo_root)` and `skills::resolve("orchestrator", repo_root)` are called
- **THEN** both SHALL return `Ok` with identical embedded content

#### Scenario: A legacy supervisor override applies to the orchestrator name

- **GIVEN** a repository root containing `.agents/skills/supervisor/SKILL.md` and no `.agents/skills/orchestrator/`
- **WHEN** `skills::resolve("orchestrator", repo_root)` is called with that repository root
- **THEN** the result SHALL have `source = Source::AgentsStandard` and the override's content

#### Scenario: A legacy supervisor user override applies to the orchestrator name

- **GIVEN** a user override at `<config_dir>/git-paw/agent-skills/supervisor/SKILL.md` and none at `orchestrator/`
- **AND** no repository override for either name
- **WHEN** `skills::resolve("orchestrator", repo_root)` is called
- **THEN** the result SHALL have `source = Source::User` and the override's content

#### Scenario: An orchestrator override wins over a supervisor override

- **GIVEN** a repository root containing both `.agents/skills/orchestrator/SKILL.md` and `.agents/skills/supervisor/SKILL.md`
- **WHEN** `skills::resolve("supervisor", repo_root)` is called with that repository root
- **THEN** the result SHALL carry the `orchestrator` override's content

#### Scenario: Level precedence beats name precedence

- **GIVEN** a repository override at `<main>/.agents/skills/supervisor/SKILL.md` and a user override at `<config_dir>/git-paw/agent-skills/orchestrator/SKILL.md`
- **WHEN** `skills::resolve("orchestrator", repo_root)` is called
- **THEN** the result SHALL have `source = Source::AgentsStandard` and the repository override's content

#### Scenario: A symlinked override that resolves outside its level is refused

- **GIVEN** a repository override `<main>/.agents/skills/coordination/SKILL.md` that is a symlink to a file outside `<main>/.agents/skills/`
- **AND** a valid user override for `coordination`
- **WHEN** `skills::resolve("coordination", repo_root)` is called
- **THEN** the result is `Err(SkillError::OverrideOutsideLevel { .. })` naming the override's `SKILL.md`
- **AND** the target file's content is not returned

#### Scenario: A path-shaped skill name never reads outside the override directories

- **GIVEN** a file `<main>/.agents/x/SKILL.md` with valid frontmatter
- **WHEN** `skills::resolve("../x", repo_root)` is called
- **THEN** the result is `Err(SkillError::UnknownSkill { .. })`
- **AND** the MCP `get_skill({ "name": "../x" })` call returns `skill: null`

#### Scenario: Unknown skill name returns an error

- **WHEN** `skills::resolve("nonexistent", repo_root)` is called
- **AND** no override exists for `nonexistent` at either level
- **AND** no embedded default exists for `nonexistent`
- **THEN** the result is `Err(SkillError::UnknownSkill { name: "nonexistent" })`

### Requirement: User override directory may be absent

The system SHALL treat a missing user override location as a normal condition equivalent to "no user override", not as an error, and continue with the embedded default. Specifically:

- If `crate::dirs::config_dir()` returns `None`, the system SHALL skip the user override lookup
- If the directory `<config_dir>/git-paw/agent-skills/` does not exist, the system SHALL skip the user override lookup
- If `<config_dir>/git-paw/agent-skills/<skill-name>/` does not exist, or exists without a `SKILL.md`, the system SHALL skip the user override lookup

#### Scenario: Missing user config directory falls through to embedded

- **GIVEN** no user configuration directory can be determined
- **AND** no repository override for `coordination`
- **WHEN** the `coordination` skill is resolved
- **THEN** the result is `Ok(SkillTemplate)` with `source = Source::Embedded`

#### Scenario: Missing agent-skills subdirectory falls through to embedded

- **GIVEN** `<config_dir>/git-paw/` exists but `<config_dir>/git-paw/agent-skills/` does not
- **WHEN** `skills::resolve("coordination", repo_root)` is called
- **THEN** the result is `Ok(SkillTemplate)` with `source = Source::Embedded`

#### Scenario: Missing skill file falls through to embedded

- **GIVEN** `<config_dir>/git-paw/agent-skills/coordination/` exists but contains no `SKILL.md`
- **WHEN** `skills::resolve("coordination", repo_root)` is called
- **THEN** the result is `Ok(SkillTemplate)` with `source = Source::Embedded`

### Requirement: Unreadable user override is a hard error

When a user override `SKILL.md` exists but cannot be read (permission denied, I/O error, invalid UTF-8), the system SHALL return `Err(SkillError::UserOverrideRead { path, source })` rather than silently falling back to the embedded default. This makes misconfigured overrides visible to the user instead of hidden behind a working default.

#### Scenario: Permission denied on user override returns an error

- **GIVEN** a file at `<config_dir>/git-paw/agent-skills/coordination/SKILL.md` with read permissions removed
- **WHEN** `skills::resolve("coordination", repo_root)` is called
- **THEN** the result is `Err(SkillError::UserOverrideRead { .. })`
- **AND** the error message identifies the path of the unreadable file

#### Scenario: Invalid UTF-8 in user override returns an error

- **GIVEN** a file at `<config_dir>/git-paw/agent-skills/coordination/SKILL.md` containing non-UTF-8 bytes
- **WHEN** `skills::resolve("coordination", repo_root)` is called
- **THEN** the result is `Err(SkillError::UserOverrideRead { .. })`

### Requirement: Skill template rendering

The `render()` function SHALL accept a `project: &str` parameter and a
`test_command: Option<&str>` parameter and substitute `{{PROJECT_NAME}}` with
the project name and `{{TEST_COMMAND}}` with the supervisor's configured
test command, alongside the existing `{{BRANCH_ID}}` and `{{GIT_PAW_BROKER_URL}}`
substitutions.

The function signature SHALL be:

```rust
pub fn render(
    template: &SkillTemplate,
    branch: &str,
    broker_url: &str,
    project: &str,
    test_command: Option<&str>,
) -> String
```

When `test_command` is `Some(cmd)`, every occurrence of `{{TEST_COMMAND}}` in
the template SHALL be replaced with the string `cmd`. When `test_command` is
`None`, every occurrence of `{{TEST_COMMAND}}` SHALL be replaced with the
literal string `"(not configured)"` so the rendered prose remains readable
and the unknown-placeholder warning path is not triggered.

#### Scenario: PROJECT_NAME placeholder is substituted

- **GIVEN** a `SkillTemplate` whose content contains `paw-{{PROJECT_NAME}}`
- **WHEN** `render(template, "feat/x", "http://127.0.0.1:9119", "my-app", None)` is called
- **THEN** the resulting string contains `paw-my-app`
- **AND** the resulting string contains no `{{PROJECT_NAME}}`

#### Scenario: Both BRANCH_ID and PROJECT_NAME substituted

- **GIVEN** a template containing both `{{BRANCH_ID}}` and `{{PROJECT_NAME}}`
- **WHEN** `render(template, "feat/http-broker", "url", "git-paw", None)` is called
- **THEN** the output contains `feat-http-broker` and `git-paw`
- **AND** no `{{BRANCH_ID}}` or `{{PROJECT_NAME}}` placeholders remain

#### Scenario: TEST_COMMAND placeholder is substituted when test_command is Some

- **GIVEN** a `SkillTemplate` whose content contains `run {{TEST_COMMAND}} after merge`
- **WHEN** `render(template, "feat/x", "http://127.0.0.1:9119", "proj", Some("just check"))` is called
- **THEN** the resulting string contains `run just check after merge`
- **AND** the resulting string contains no `{{TEST_COMMAND}}`

#### Scenario: TEST_COMMAND placeholder substitutes a literal when test_command is None

- **GIVEN** a `SkillTemplate` whose content contains `run {{TEST_COMMAND}} after merge`
- **WHEN** `render(template, "feat/x", "http://127.0.0.1:9119", "proj", None)` is called
- **THEN** the resulting string contains `run (not configured) after merge`
- **AND** the resulting string contains no `{{TEST_COMMAND}}`
- **AND** no `{{TEST_COMMAND}}` placeholder warning is written to standard error

### Requirement: Unknown placeholder warning

The system SHALL detect when the rendered output contains any `{{...}}` substring that was not consumed by substitution. When such a substring is found, the system SHALL emit a warning to the standard error stream identifying the unsubstituted placeholder. The presence of such a placeholder SHALL NOT cause `render` itself to fail; the rendering completes and the warning is informational.

This protects users who add typos like `{{GIT_PAW_BROKER_URL}}` (incorrect double-curly form) to their override files.

#### Scenario: Unknown placeholder triggers a warning

- **GIVEN** a `SkillTemplate` whose content contains the literal text `url={{UNKNOWN_PLACEHOLDER}}`
- **WHEN** `render(template, "feat/x", "http://127.0.0.1:9119", "proj")` is called
- **THEN** the function returns a string still containing `{{UNKNOWN_PLACEHOLDER}}`
- **AND** a warning has been written to standard error mentioning `UNKNOWN_PLACEHOLDER`

#### Scenario: No warning when only known placeholders are present

- **GIVEN** a `SkillTemplate` whose content contains only `{{BRANCH_ID}}`, `{{PROJECT_NAME}}`, and `{{GIT_PAW_BROKER_URL}}`
- **WHEN** `render(template, "feat/x", "http://127.0.0.1:9119", "proj")` is called
- **THEN** no warning is written to standard error

### Requirement: SkillTemplate value type

The system SHALL define a public type `SkillTemplate` with at least these fields:

- `name: String` — the skill name (e.g. `"coordination"`)
- `content: String` — the unrendered template content
- `source: Source` — an enum with at least the variants `Embedded` and `User`

`SkillTemplate` SHALL derive `Debug` and `Clone`. The `Source` enum SHALL derive `Debug`, `Clone`, `Copy`, `PartialEq`, and `Eq`.

#### Scenario: SkillTemplate from embedded source has correct fields

- **WHEN** `skills::resolve("coordination", repo_root)` is called with no repository or user override
- **THEN** the returned `SkillTemplate` has `name == "coordination"`
- **AND** `source == Source::Embedded`
- **AND** `content` is non-empty

#### Scenario: SkillTemplate is cloneable

- **GIVEN** a `SkillTemplate` returned by `skills::resolve`
- **WHEN** `template.clone()` is called
- **THEN** the clone has identical `name`, `content`, and `source` fields

### Requirement: Embedded supervisor skill

The embedded supervisor skill SHALL include: a Spec Audit procedure run after the test command and
before `agent.verified`; a `Watch peer intents` pointer; an `agent.question` answer step that
publishes the reply AND types it into the asking agent's input with `sweep.sh tell`, because agents
do not poll their inbox; a section on publishing `agent.intent` for main-side work through
`broker.sh`; and an accept-edits `modified_files` audit before merge.

#### Scenario: Supervisor skill contains spec audit procedure

- **WHEN** the embedded supervisor skill is inspected
- **THEN** it contains the substring `Spec Audit`
- **AND** it contains instructions to read `openspec/changes/` spec files
- **AND** it contains instructions to grep for matching tests
- **AND** it contains instructions to verify field names match spec

#### Scenario: Spec audit runs after tests, before verified

- **WHEN** the embedded supervisor skill workflow is inspected
- **THEN** the spec audit step appears after the test command step
- **AND** the spec audit step appears before the `agent.verified` publish step

#### Scenario: Supervisor skill mentions agent.intent

- **WHEN** the embedded supervisor skill is inspected
- **THEN** it contains the substring `agent.intent`
- **AND** it contains a heading or section titled `Watch peer intents` (or equivalent)
- **AND** it indicates that automatic conflict-warning logic is not part of this release

#### Scenario: Supervisor skill instructs tmux-send-keys alongside agent.feedback answers

- **WHEN** the embedded supervisor skill is inspected
- **THEN** it contains explicit guidance that, when answering an `agent.question`, the supervisor MUST publish the reply AND ALSO deliver the answer to the asking agent's input via `sweep.sh tell`
- **AND** it contains the substring `sweep.sh tell` in the section covering `agent.question` answers
- **AND** it states the rationale (agents do not poll their inbox for `agent.feedback` responses)

#### Scenario: Supervisor skill cross-references paste-buffer recovery for long answers

- **WHEN** the supervisor skill's `agent.question` answer step is inspected
- **THEN** it instructs the supervisor to apply the paste-buffer recovery sub-case when the answer does not submit
- **AND** it says what to do when `sweep.sh tell` reports `wedged` or `refused`

#### Scenario: Supervisor skill instructs publishing agent.intent for main-side work

- **WHEN** the embedded supervisor skill is inspected
- **THEN** it contains a heading or section indicating the supervisor publishes `agent.intent` for main-side work (e.g. `Supervisor publishes agent.intent for main-side work`, `Publish intent before editing main`, or equivalent)
- **AND** it contains a `.git-paw/scripts/broker.sh --agent supervisor intent` example
- **AND** the example supplies the summary, the file list and the TTL the helper sends as `summary`, `files` and `valid_for_seconds`
- **AND** the section explains the visibility gap (agents in feat branches do not see supervisor commits to `main` without an explicit broker event)

#### Scenario: Supervisor skill cross-references the agent-side intent flow

- **WHEN** the supervisor-publishes-intent section is inspected
- **THEN** it cross-references the agent-side `agent.intent` flow in `coordination.md` (e.g. names the `Before you start editing` section or substantively equivalent)
- **AND** it states that the supervisor reuses the same wire format defined for coding agents

#### Scenario: Supervisor skill instructs accept-edits modified_files audit

- **WHEN** the embedded supervisor skill is inspected
- **THEN** it contains a heading or section instructing the supervisor to verify `accept edits`-mode commits before merge (e.g. `Verify accept-edits commits before merge` or equivalent)
- **AND** it instructs the supervisor to locate the change's expected file list from `proposal.md`
- **AND** it instructs the supervisor to diff `agent.artifact { modified_files }` against the expected list
- **AND** it instructs the supervisor to flag out-of-scope edits via `agent.feedback`

#### Scenario: Supervisor skill forbids silent auto-approval of out-of-scope accept-edits changes

- **WHEN** the supervisor accept-edits audit section is inspected
- **THEN** it states that out-of-scope edits SHALL NOT be silently auto-approved
- **AND** it instructs the supervisor to publish `agent.feedback` for substantive out-of-scope edits asking the agent to revert or justify

### Requirement: Supervisor skill — paste-buffer recovery in stall detection

The supervisor skill SHALL include a paste-buffer recovery sub-case under stall detection, applied
proactively at launch too: when a pane shows a paste-buffer indicator (such as Claude Code's
`Pasted text #N`, illustrative only) or unsubmitted text, the supervisor SHALL re-send the intended
text with `sweep.sh tell`, which re-types and verifies it, and the skill SHALL state that a lone
`Enter` against a stale input line is a no-op.

#### Scenario: Supervisor skill mentions paste-buffer recovery

- **WHEN** the embedded supervisor skill is inspected
- **THEN** it contains a heading or sub-section identifying paste-buffer recovery (e.g. `paste-buffer`, `paste buffer`, or equivalent under stall detection)

#### Scenario: Supervisor skill names a known paste-buffer indicator

- **WHEN** the paste-buffer recovery sub-case is inspected
- **THEN** it mentions Claude Code's `Pasted text #N` indicator pattern (or substantively equivalent text)

#### Scenario: Supervisor skill specifies the corrected recovery action

- **WHEN** the paste-buffer recovery sub-case is inspected
- **THEN** it instructs the supervisor agent to inspect the suspected pane with `sweep.sh capture`
- **AND** it instructs the supervisor agent to recover by re-sending the intended text with `sweep.sh tell`, which clears (`C-u`) and re-types its own text and sends `Enter` until the input empties
- **AND** it states that a lone `Enter` / `C-m` against a stale input line is a no-op, and that the recovery is safe-by-default on non-paste-aware CLIs

#### Scenario: Supervisor skill frames indicator detection as lenient

- **WHEN** the paste-buffer recovery sub-case is inspected
- **THEN** it instructs the supervisor agent to apply judgment rather than match a closed list of indicator patterns
- **AND** it covers the heuristic case of long buffered text in the input area without a follow-up response

#### Scenario: Supervisor skill instructs proactive paste-buffer recovery at launch

- **WHEN** the paste-buffer recovery sub-case is inspected
- **THEN** it explicitly instructs the supervisor agent to perform a paste-buffer-recovery sweep proactively at launch (before any `last_seen`-based stall threshold elapses)
- **AND** it explains the rationale (long boot prompts land in paste buffers immediately on paste-aware CLIs)

### Requirement: Supervisor skill — proactive permission-prompt handling at launch

The embedded `supervisor.md` skill SHALL include explicit guidance for the supervisor agent's initial launch-time monitoring sweep. The guidance SHALL:

1. State that immediately after attaching to the session, the supervisor SHALL inspect every coding-agent pane via `tmux capture-pane` (through `sweep.sh snapshot` / `sweep.sh capture <pane>`).
2. Classify what each pane is showing into the categories:
   - `paste-buffer state` → apply the paste-buffer recovery sub-case (above).
   - `permission prompt` (e.g. `This command requires approval`, `Do you want to proceed?`) → relay the prompt to the human, naming the agent and the pending command, and approve it with `sweep.sh approve <pane>` only on the human's explicit instruction.
   - `working / esc to interrupt` → leave alone, agent is doing its thing.
   - `idle / ? for shortcuts` → agent has finished or never started; investigate.
3. State that the same handling applies on every later sweep, not only at launch. No git-paw component approves prompts in the background, so the supervisor's sweep (or, under `--unattended`, the drive loop's escalation) is how a prompt reaches the human.

#### Scenario: Supervisor skill mentions proactive launch-time permission sweep

- **WHEN** the embedded supervisor skill is inspected
- **THEN** it contains a heading or section instructing the supervisor to inspect every pane immediately after attaching (e.g. "launch-time sweep", "initial pane inspection", or equivalent)

#### Scenario: Supervisor skill enumerates the four pane categories

- **WHEN** the launch-time sweep section is inspected
- **THEN** it identifies the four pane categories: paste-buffer state, permission prompt, working, and idle
- **AND** it maps each category to a default action

#### Scenario: Supervisor skill relays permission prompts to the human

- **WHEN** the launch-time sweep section is inspected
- **THEN** it instructs the supervisor to relay every permission prompt to the human, naming the agent and the pending command
- **AND** it instructs the supervisor to run `sweep.sh approve <pane>` only on the human's explicit instruction

#### Scenario: Supervisor skill does not rely on a background approver

- **WHEN** the launch-time sweep section is inspected
- **THEN** it SHALL NOT reference an `[supervisor.auto_approve]` background poll thread
- **AND** it SHALL state that no git-paw component approves prompts in the background

### Requirement: Supervisor skill — corrected agent.verified curl example

The embedded orchestrator skill SHALL show `agent.verified` being published through the bundled helper — `.git-paw/scripts/sweep.sh verified <agent-id> <message>` — and SHALL NOT show a raw `curl … /publish` for `agent.verified`, because the broker refuses a verdict that lacks the root-session authority credential the helper attaches. The prose SHALL state that the top-level `agent_id` (the helper's first argument) is the *recipient* — the agent being verified — not the sender, and that the payload the helper builds carries `verified_by` and `message`. It SHALL NOT describe payload fields named `target`, `result`, or `notes`.

#### Scenario: Verified example uses the helper

- **WHEN** the embedded skill is inspected
- **THEN** its `agent.verified` example SHALL contain `sweep.sh verified`
- **AND** SHALL NOT contain a `curl` invocation that posts an `agent.verified` body

#### Scenario: Verified prose names the wire fields and the recipient semantics

- **WHEN** the embedded skill's verification section is inspected
- **THEN** it SHALL mention `verified_by` and `message` as the payload fields the helper sends
- **AND** SHALL state that the agent id argument is the recipient being verified
- **AND** SHALL NOT name `target`, `result`, or `notes` as payload fields

### Requirement: Supervisor skill — corrected agent.feedback curl example

The embedded orchestrator skill SHALL show `agent.feedback` being published through the bundled helper — `.git-paw/scripts/sweep.sh feedback-gate <agent-id> <gate> <message>` — and SHALL NOT show a raw `curl … /publish` for `agent.feedback`, because the broker refuses feedback that lacks the root-session authority credential the helper attaches. The prose SHALL state that the agent id argument is the *recipient* receiving feedback, and that the payload the helper builds carries `from` and an `errors` array. It SHALL NOT describe payload fields named `target` or `message` for feedback.

#### Scenario: Feedback example uses the helper

- **WHEN** the embedded skill is inspected
- **THEN** its `agent.feedback` example SHALL contain `sweep.sh feedback-gate`
- **AND** SHALL NOT contain a `curl` invocation that posts an `agent.feedback` body

#### Scenario: Feedback prose names the wire fields and the recipient semantics

- **WHEN** the embedded skill's feedback section is inspected
- **THEN** it SHALL mention `from` and `errors` as the payload fields the helper sends
- **AND** SHALL state that the agent id argument is the recipient receiving feedback
- **AND** SHALL NOT name `target` or `message` as feedback payload fields

### Requirement: Supervisor skill prose references correct field names

The embedded `supervisor.md` skill's prose surrounding the curl examples (workflow steps, audit notes, etc.) SHALL reference payload field names that match the wire format. Specifically:

- References to publishing `agent.verified` SHALL describe the payload as containing `verified_by` (the sender, typically `"supervisor"`) and `message` (the optional summary). References SHALL NOT use `result` or `notes` as field names.
- References to publishing `agent.feedback` SHALL describe the payload as containing `from` and `errors`. References SHALL NOT use `target` or `message` (singular) as Feedback payload field names.

#### Scenario: Workflow prose references verified_by, not result/notes

- **WHEN** the embedded `supervisor.md` skill's workflow prose is inspected
- **THEN** references to the `agent.verified` payload structure use `verified_by` and/or `message`
- **AND** the workflow prose does NOT instruct setting `result:"pass"` or `notes:""` as part of the verified payload

#### Scenario: Workflow prose references errors, not message, for feedback

- **WHEN** the embedded `supervisor.md` skill's workflow prose is inspected
- **THEN** references to `agent.feedback` payload describe the `errors` field (a list of strings)
- **AND** the workflow prose does NOT instruct setting `message:"..."` as the feedback payload (the `message` field belongs to Verified, not Feedback)

### Requirement: Supervisor skill — Governance verification sub-step

The embedded `supervisor.md` skill SHALL include a "Governance verification" section (or sub-section within the existing Spec Audit Procedure) instructing the supervisor agent how to handle governance documents. The section SHALL include the following content:

1. **Activation condition** — the section's instructions apply only when the boot prompt's "Governance documents" section is present (i.e. at least one `[governance]` path is configured). When the boot-prompt section is absent, the supervisor SHALL skip governance reading entirely.
2. **Ordering** — governance reading runs as a sub-step *inside* the existing Spec Audit Procedure (step 7 in the supervisor flow), NOT as a separate flow step. The skill SHALL state this explicitly.
3. **Per-doc examples** — the section SHALL provide brief examples of what to look for per doc type (DoD walk against branch state, ADR drift detection in the diff, security checklist walk, test-strategy proportion check, constitution conformance check). The examples SHALL be illustrative, not exhaustive rubrics. The skill SHALL state that the supervisor agent applies judgment given the project's conventions.
4. **Findings flow through `agent.feedback`** — the section SHALL state that governance findings are surfaced as standard `agent.feedback` errors, mixed in with spec-audit findings. There is NO governance-specific tag prefix, NO `[governance-gate:<doc>]` token, NO separate broker variant.
5. **Missing-doc handling** — the section SHALL instruct the supervisor that a configured path with no readable file is a finding (added to the `agent.feedback` errors list) but NOT a separate failure type.
6. **No gating semantics** — the skill SHALL NOT instruct the supervisor to consult any `[governance.gates]` table, since that table does not exist. The skill SHALL NOT use the language of "gating" or "blocking on governance failures" — governance findings are audit findings, treated like any other.

The section SHALL be inserted in `supervisor.md` within or immediately after the existing Spec Audit Procedure.

#### Scenario: Supervisor skill mentions Governance verification

- **WHEN** the embedded supervisor skill is inspected
- **THEN** it contains the substring `Governance verification` (or equivalent heading)
- **AND** it states that the section's instructions apply only when the boot prompt's "Governance documents" section is present

#### Scenario: Supervisor skill specifies the ordering

- **WHEN** the embedded supervisor skill's flow is inspected
- **THEN** the governance reading is described as a sub-step of the existing Spec Audit Procedure
- **AND** is NOT presented as a separate workflow step (no "step 7.5" framing)

#### Scenario: Supervisor skill provides per-doc examples

- **WHEN** the embedded supervisor skill is inspected
- **THEN** it contains illustrative examples for DoD walks, ADR drift, security checklist walks, test-strategy checks, and constitution conformance
- **AND** the skill states the examples are illustrative, not exhaustive rubrics
- **AND** the skill states the supervisor agent applies judgment given the project's conventions

#### Scenario: Supervisor skill states findings flow through agent.feedback

- **WHEN** the embedded supervisor skill is inspected
- **THEN** it states that governance findings are reported as `agent.feedback` errors (alongside other audit findings)

#### Scenario: Supervisor skill does NOT introduce governance-specific tag

- **WHEN** the embedded supervisor skill is inspected
- **THEN** it does NOT contain the substring `[governance-gate:`
- **AND** it does NOT introduce a tag prefix or categorisation token specific to governance findings

#### Scenario: Supervisor skill does NOT reference governance gates

- **WHEN** the embedded supervisor skill is inspected
- **THEN** it does NOT contain the substring `[governance.gates]`
- **AND** it does NOT instruct the supervisor to consult per-doc gate flags
- **AND** it does NOT use the language of "gating" or "blocking on governance failures"

#### Scenario: Supervisor skill instructs missing-doc handling

- **WHEN** the embedded supervisor skill is inspected
- **THEN** it instructs the supervisor that a configured path pointing at a non-existent file becomes a finding in the `agent.feedback` errors list
- **AND** it does NOT treat missing files as a distinct failure type

### Requirement: Coordination skill — Spec Kit consolidated worktree behaviour

The embedded `coordination.md` skill SHALL include a "When working in a Spec Kit consolidated worktree" sub-section that activates when the agent's worktree branch begins with `phase/`. The sub-section SHALL instruct the agent to:

1. Read the ordered list of tasks provided in the boot prompt and treat them as a sequential to-do list (no parallelism within the consolidated worktree — the non-`[P]` marker in Spec Kit means tasks share files or context).
2. Work through tasks in the order given. After completing each task, flip its `- [ ]` checkbox to `- [x]` in the worktree's local `tasks.md`. The agent MAY commit the writeback alongside the task's code change or as a separate commit; the choice is the agent's.
3. Publish `agent.intent` covering the union of files for the next 1–2 tasks rather than re-publishing for every task — `valid_for_seconds` SHALL be set generously (e.g. equal to expected runtime for the remaining tasks) since the agent owns the consolidated set.
4. Publish `agent.done` (the existing `agent.artifact` with terminal status) only after every task in the listed set shows `- [x]` in `tasks.md`.

The sub-section SHALL state that for `[P]` (single-task) worktrees this guidance does not apply — `[P]` worktrees are scoped to one task and follow the standard "before/while editing" coordination pattern.

#### Scenario: Coordination skill mentions Spec Kit consolidated behaviour

- **WHEN** the embedded coordination skill is inspected
- **THEN** it contains a heading or section referring to Spec Kit consolidated worktrees (or `phase/...` branches)
- **AND** it instructs the agent to work through listed tasks sequentially

#### Scenario: Coordination skill mentions tasks.md writeback

- **WHEN** the embedded coordination skill is inspected
- **THEN** it instructs the agent to flip `- [x]` in `tasks.md` per task as it completes
- **AND** it states that the writeback can be committed alongside the task's code or as a separate commit

#### Scenario: Coordination skill states agent.done timing for consolidated worktrees

- **WHEN** the embedded coordination skill is inspected
- **THEN** it instructs the agent to publish `agent.done` only after all listed tasks show `- [x]`

#### Scenario: Coordination skill clarifies that [P] worktrees follow standard pattern

- **WHEN** the embedded coordination skill is inspected
- **THEN** it clarifies that `[P]` (single-task) worktrees do not require sequential-list handling
- **AND** the standard "before/while editing" pattern applies to `[P]` worktrees

### Requirement: Supervisor skill — interactive user input

The embedded orchestrator skill SHALL include a "When the user types in your session" section instructing the orchestrator how to handle operator input that arrives while its monitoring loop is running. The section SHALL:

1. State that the operator can type questions or directives to the orchestrator at any point during the session.
2. Distinguish three cases of user input and map each to existing mechanisms:
   - **Status question** ("how's X going?", "what are the agents working on?") — answer conversationally using the broker `/status` and `/messages/supervisor` reads (via the helper or MCP tools) and a pane capture through `sweep.sh capture`. Do NOT publish; just respond.
   - **Directive** ("ask X to use bcrypt", "tell Y to skip the migration") — publish `agent.feedback` to the named agent via `sweep.sh feedback-gate` (or a `/tell` routing for low-stakes nudges) AND confirm the action conversationally.
   - **Judgment-call ask** ("should we merge feat-a before feat-b?") — apply the orchestrator's normal escalation rules; only publish `agent.question` if the call is genuinely ambiguous beyond what the operator just provided. Otherwise answer conversationally with the reasoning.
3. State that the monitoring loop continues alongside user input — finish the current step, then respond, then resume.
4. The mechanisms are unchanged; the addition is *when to use which* in response to user input.

#### Scenario: Skill mentions interactive user input

- **WHEN** the embedded orchestrator skill is inspected
- **THEN** it contains a heading or section identifying user input handling (e.g. `When the user types in your session`)
- **AND** SHALL NOT contain the heading `When the user types in your pane`

#### Scenario: Skill names the three input cases

- **WHEN** the embedded skill's user-input section is inspected
- **THEN** it identifies the status-question case and maps it to `/status` / `/messages/supervisor` reads and a pane capture
- **AND** it identifies the directive case and maps it to `agent.feedback` via the helper
- **AND** it identifies the judgment-call case and maps it to the normal escalation (with `agent.question` only when ambiguous)

#### Scenario: Skill states the loop continues alongside user input

- **WHEN** the embedded skill's user-input section is inspected
- **THEN** it explicitly states that the monitoring loop continues alongside user input
- **AND** it instructs the orchestrator to finish the current step before responding

### Requirement: Supervisor skill — Merge orchestration

The embedded orchestrator skill (`assets/agent-skills/orchestrator/SKILL.md`, formerly `supervisor.md`) SHALL include a "Merge orchestration" section that replaces the v0.4 Rust `run_merge_loop` function. The section SHALL instruct the orchestrator to perform merge orchestration through `git paw finish` run from the repository root, plus the broker for ordering and questions (through the bundled helpers or the MCP tools — never a raw `curl`), and SHALL cover:

1. **When to merge** — once all expected agents have published `agent.verified` (or after the user explicitly asks the orchestrator to merge). In an unattended run (the session context carries the drive-loop directive) the orchestrator SHALL integrate as soon as this trigger holds, through the queue (item 3), without first asking the human, and SHALL hold a branch back and escalate only on a conflict (a branch the queue skips, or a dependency cycle among the branches), an exhausted correction cycle, or a regression (a rebased branch whose re-test fails): a branch the queue skips, a regressing one included, gets the queue's one rebase directive (item 3); a dependency cycle (item 4) and a branch whose correction budget is exhausted are escalated with `agent.question`; every held-back branch is named in the final summary (item 5). In an attended run the orchestrator MAY confirm the merge order with the human before merging. The skill SHALL NOT carry an unconditional rule to ask the human before every merge.
2. **Compute merge order from `agent.blocked` events** — read the broker's message log through `sweep.sh inbox` / `sweep.sh events` or the MCP read tools to find `agent.blocked` events. For each `agent.blocked` from X with `payload.from = Y`, treat as edge "X depends on Y". Topologically sort the dependency graph; agents with no incoming edges merge first.
3. **Integrate the ordered batch** — run `git paw finish --rebase <branch> <branch> …` with the branches in topological order (or `git paw finish --verified --rebase` when no ordering constraint exists). The command fast-forwards each branch, rebases and re-tests provably disjoint branches itself, never creates merge commits unless the project configured them, tears down each integrated agent, and sends one rebase directive to every skipped agent. Exit `0` means every branch integrated; exit `3` means some were skipped (read the per-branch report); exit `1` is an error to surface to the user. For each branch the report lists as integrated, the orchestrator SHALL confirm the merge landed with `git merge-base --is-ancestor <branch-tip> refs/heads/<target>`, per "Orchestrator skill confirms a merge landed before archiving", before archiving its spec or publishing `agent.advanced-main`. The skill SHALL NOT instruct raw `git checkout`, `git merge` or `git reset --hard` on the target branch.
4. **Cycle handling** — if the dependency graph has cycles, publish `agent.question` (through `broker.sh --agent supervisor question`) surfacing the cycle and asking the user how to proceed. Do NOT merge any branch in the cycle until the user resolves it.
5. **Final summary** — when the batch is done, publish a final `agent.status` from `agent_id = "supervisor"` summarising what was integrated, what was skipped and why, taken from the command's report.

#### Scenario: Supervisor skill mentions merge orchestration

- **WHEN** the embedded supervisor skill is inspected
- **THEN** it contains a heading or section identifying merge orchestration (e.g. `Merge orchestration`)

Test: `src/skills.rs::supervisor_skill_has_merge_orchestration_section`

#### Scenario: Supervisor skill names the trigger condition

- **WHEN** the embedded supervisor skill's merge-orchestration section is inspected
- **THEN** it states that merge orchestration runs when all expected agents have published `agent.verified` (or on user request)

Test: `tests/orchestrator_skill_content.rs::merge_section_names_its_trigger_and_the_topological_order`

#### Scenario: An unattended merge follows the trigger without asking first

- **WHEN** the merge-orchestration section is inspected
- **THEN** it SHALL state that, in an unattended run, integration through `git paw finish` proceeds once every expected agent is verified, without asking the human first
- **AND** it SHALL name the only escalations: a conflict (a branch the queue skips, or a dependency cycle), an exhausted correction cycle, and a regression
- **AND** the skill SHALL NOT contain an unconditional "ask the human before merging" rule

Test: `tests/orchestrator_skill_content.rs::unattended_merge_follows_the_trigger`

#### Scenario: An attended merge may confirm with the human

- **WHEN** the merge-orchestration section is inspected
- **THEN** it SHALL state that in an attended run the orchestrator may confirm the merge order with the human before merging

Test: `tests/orchestrator_skill_content.rs::attended_merge_may_confirm_with_the_human`

#### Scenario: Supervisor skill describes the topological-order computation

- **WHEN** the merge-orchestration section is inspected
- **THEN** it instructs the orchestrator to read `agent.blocked` messages
- **AND** it states that an `agent.blocked` from X with `payload.from = Y` defines a dependency edge (X depends on Y)
- **AND** it instructs the orchestrator to topologically sort the resulting dependency graph

Test: `tests/orchestrator_skill_content.rs::merge_section_names_its_trigger_and_the_topological_order`

#### Scenario: Supervisor skill describes the per-branch merge + test loop

The title is kept from the per-branch loop this replaces; the loop now runs inside `git paw finish`.

- **WHEN** the merge-orchestration section is inspected
- **THEN** it instructs the orchestrator to run `git paw finish --rebase` with the ordered branches from the repository root
- **AND** it explains exit codes `0`, `3` and `1`
- **AND** it instructs the orchestrator to confirm each integrated branch with `git merge-base --is-ancestor` before archiving or publishing
- **AND** it does not instruct `git checkout`, `git merge --ff-only` or `git reset --hard` against the target branch
- **AND** it SHALL NOT contain `git checkout main` or `git merge --ff-only feat/<branch>`

Test: `tests/orchestrator_skill_content.rs::per_branch_merge_loop_names_no_literal_branch_and_confirms_the_merge`

#### Scenario: Supervisor skill describes cycle handling

- **WHEN** the merge-orchestration section is inspected
- **THEN** it instructs the orchestrator to escalate via `agent.question` when the dependency graph has cycles
- **AND** it instructs the orchestrator NOT to merge cycle members until the user resolves the cycle

Test: `src/skills.rs::supervisor_skill_merge_cycle_uses_agent_question`

#### Scenario: Supervisor skill describes the final summary

- **WHEN** the merge-orchestration section is inspected
- **THEN** it instructs the orchestrator to publish a final `agent.status` summary after merge orchestration completes
- **AND** the summary covers what was integrated, what was skipped, and why

Test: `src/skills.rs::supervisor_skill_merge_publishes_final_status_summary`

### Requirement: Supervisor skill — five verification gates

The embedded `supervisor.md` skill SHALL enumerate the supervisor agent's verification sub-flow as **five** explicit first-class gates, run in the order below before any `agent.verified` message is published for a coding-agent branch. The Workflow section's steps 4-7 (or equivalent) SHALL be restructured so each gate has its own heading and prose. Findings from any gate flow through `agent.feedback`; the `errors` array entries SHALL each begin with a bracketed gate-name prefix (e.g. `[doc audit]`, `[security audit]`) so the recipient agent can route fixes to the right gate.

The five gates SHALL all run against the agent branch's current **tip**, re-resolved at verification time with `git rev-parse <branch>` — NOT against the commit SHA carried by the `committed` event (or `supervisor.verify-now` nudge) that triggered the verification. Because agents commit incrementally (implementation, then tests, then docs), the triggering event's SHA is typically the branch's *first* commit and is stale by the time a later gate runs. The skill SHALL therefore instruct the supervisor to:

- Re-resolve the branch tip (`git rev-parse <branch>`) immediately before establishing the isolated verify worktree, and run all five gates against that tip.
- Re-resolve and re-check-out the tip before **re-running** the gates (e.g. when a later `committed` event or `supervisor.verify-now` nudge arrives for the same branch, or when re-verifying after sending `agent.feedback`), so no gate ever reports against a snapshot older than the current tip.
- NEVER report a documentation or test surface as MISSING (in the doc-audit or spec-audit gates) when it is present at the re-resolved branch tip; the named v0.9.0 false-negative (doc audit flagged docs missing while they were committed at the tip) SHALL be cited as the motivating example.

For the gates that determine "what this change added or removed" — spec audit and the security-audit diff review — the supervisor SHALL compute the diff against the **merge-base** of the branch tip and the integration target (`git merge-base <integration-target> <tip>`), NOT against a stale integration tip. This prevents a behind-tip or rebased branch from showing the integration tip's own commits as spurious mass deletions or additions.

The five gates SHALL be, in order:

1. **Testing** — the supervisor SHALL run the configured `{{TEST_COMMAND}}` inside the verify worktree checked out at the re-resolved branch tip and capture full output. Failures here block all downstream gates.

2. **Regression analysis** — the supervisor SHALL diff the testing output against the baseline (the test outcome on `main` recorded before any agent was launched). Previously-passing tests that now fail SHALL be reported as regressions. Pure additions (new tests that did not exist on baseline) are not regressions.

3. **Spec audit** — for each `### Requirement:` and `#### Scenario:` block under `openspec/changes/<change>/specs/`, the supervisor SHALL verify (a) the implementation contains the SHALL/MUST behaviour the requirement describes, (b) at least one test exercises each scenario's WHEN/THEN. The supervisor SHALL assess "what the change added" from the merge-base diff (not a stale integration tip). Gaps SHALL be reported as `[spec audit] <requirement-name>: <gap description>` errors.

4. **Doc audit** — the supervisor SHALL verify the documentation surfaces named in the change's `Impact` section have been updated, reading them from the re-resolved branch tip so docs committed after the triggering event are seen. The doc surfaces in scope are: mdBook chapters under `docs/src/`, top-level `README.md`, `AGENTS.md`, the relevant `--help` text accessed via the binary, and rustdoc on changed public items. The existing governance-verification sub-step (DoD, ADRs, security checklist, test strategy, constitution docs) remains in scope as an **input source** for this gate — its findings are doc-audit findings tagged `[doc audit]`. Doc-audit gaps SHALL be reported as `[doc audit] <surface>: <gap description>` errors.

5. **Security audit** — the supervisor SHALL review the merge-base diff for the OWASP-relevant patterns called out in the project's `CLAUDE.md` (command injection, XSS, SQL injection, path traversal, unvalidated external input flowing into `Command::new(...)` or filesystem writes, secret leakage in logs/error messages) and for any new `unwrap()` / `expect()` calls outside test code (project-wide rule, also from `CLAUDE.md`). On doc/text-only changes this gate is normally a fast noop. Findings SHALL be reported as `[security audit] <category>: <issue>` errors.

The Workflow's `Verify or feedback` step (currently §7) SHALL be updated so the published `agent.verified` message's `message` field enumerates the outcome of all five gates (e.g. `"all five gates clean: testing OK, no regressions, spec audit clean, doc audit clean, security audit clean"`). On any gate failing, `agent.feedback` SHALL be published instead, with each error entry tagged by gate name as described above.

The existing governance-verification sub-step in the Spec Audit Procedure section is preserved and explicitly referenced as a doc-audit input source — it is not deleted, and the per-doc examples (DoD, ADRs, security.md, test-strategy.md, constitution.md) remain valuable guidance.

#### Scenario: Supervisor skill enumerates five verification gates

- **WHEN** the embedded supervisor skill's Workflow section is inspected
- **THEN** it lists exactly five first-class verification gates in this order: Testing, Regression analysis, Spec audit, Doc audit, Security audit
- **AND** each gate has its own heading or sub-section (not buried inside another gate)

#### Scenario: Supervisor skill specifies gate-name prefixes in feedback errors

- **WHEN** the embedded supervisor skill's `agent.feedback` example or guidance is inspected
- **THEN** the example or prose makes clear that errors in the `errors` array begin with a bracketed gate-name prefix (e.g. `[doc audit]`, `[security audit]`, `[spec audit]`, `[regression]`, `[testing]`)

#### Scenario: Supervisor skill defines the doc-audit surfaces

- **WHEN** the embedded supervisor skill's Doc audit gate is inspected
- **THEN** it enumerates the doc surfaces in scope: mdBook chapters under `docs/src/`, `README.md`, `AGENTS.md`, `--help` text, and rustdoc on changed public items
- **AND** it cross-references the change's `Impact` section as the authoritative driver of which surfaces apply per audit

#### Scenario: Supervisor skill defines the security-audit categories

- **WHEN** the embedded supervisor skill's Security audit gate is inspected
- **THEN** it enumerates the OWASP categories from `CLAUDE.md`: command injection, XSS, SQL injection, path traversal, unvalidated external input, secret leakage in logs/errors
- **AND** it also calls out the project-wide rule against new `unwrap()` / `expect()` outside test code

#### Scenario: Supervisor skill preserves the governance-verification sub-step as a doc-audit input source

- **WHEN** the embedded supervisor skill is inspected after this requirement is implemented
- **THEN** the existing governance-verification sub-step (with DoD, ADR, security.md, test-strategy.md, constitution.md examples) is still present
- **AND** the prose explicitly cross-references it from the Doc audit gate as an input source

#### Scenario: Supervisor skill's verified-message enumerates all five gates

- **WHEN** the embedded supervisor skill's `agent.verified` example or guidance for the message-field content is inspected
- **THEN** the example or prose instructs the supervisor to enumerate the outcomes of all five gates in the message field (not only "tests pass" or "spec audit clean")

#### Scenario: Gates run against the re-resolved branch tip, not the triggering-event SHA

- **WHEN** the embedded supervisor skill's five-gate verification guidance is inspected
- **THEN** it SHALL instruct the supervisor to re-resolve the agent branch tip with `git rev-parse <branch>` at verification time and run all five gates against that tip
- **AND** it SHALL state that the gates MUST NOT run against the commit SHA carried by the triggering `committed` event or `supervisor.verify-now` nudge, since that SHA is typically the branch's stale first commit

#### Scenario: Doc/test surfaces present at the tip are not reported missing

- **GIVEN** an agent that committed implementation, then later committed tests and docs, advancing the branch tip after the triggering `committed` event fired
- **WHEN** the doc-audit and spec-audit gates run against the re-resolved branch tip
- **THEN** the skill SHALL state that documentation and test surfaces present at the tip MUST NOT be reported as MISSING
- **AND** it SHALL cite the v0.9.0 false-negative (docs flagged missing while committed at the tip) as the motivating example

#### Scenario: Re-verification re-resolves the tip before re-running gates

- **GIVEN** a branch already verified once whose agent then publishes a later `committed` event (or a `supervisor.verify-now` nudge arrives) for a newer commit
- **WHEN** the supervisor re-runs the gates for that branch
- **THEN** the skill SHALL instruct it to re-resolve `git rev-parse <branch>` and re-check-out the new tip before re-running, so no gate reports against a snapshot older than the current tip

#### Scenario: Change contribution is diffed against the merge-base

- **WHEN** the embedded supervisor skill's spec-audit and security-audit gate guidance is inspected
- **THEN** it SHALL instruct the supervisor to compute "what the change added/removed" from the merge-base of the branch tip and the integration target (`git merge-base <integration-target> <tip>`), NOT from a stale integration tip
- **AND** it SHALL state the rationale that diffing against a stale integration tip makes a behind-tip or rebased branch show spurious mass deletions or additions

### Requirement: Coordination skill SHALL teach per-group commit cadence

The embedded `assets/agent-skills/coordination.md` skill SHALL contain a section (heading text approximately "Commit cadence" or "Per-group commit cadence") that instructs the coding agent to commit after completing each numbered task group (e.g. `## 1.`, `## 2.`) in the change's `tasks.md`. The section SHALL state:

1. The default unit of commit is the task GROUP, not the individual task. After all `- [ ]` items in a group are `- [x]`, the agent SHALL commit before starting the next group.
2. The agent SHALL NOT accumulate more than approximately ten uncommitted files at a time. If a single group's implementation produces more uncommitted files than that, the agent SHALL split into multiple commits using suffixes like `(part 1 of 2)`.
3. The commit-MESSAGE format SHALL defer ENTIRELY to the host project's injected `AGENTS.md` rather than be mandated, defaulted, or illustrated by the bundled skill. The section SHALL instruct the agent to follow the project's own commit-message conventions (e.g. "follow the project's commit-message conventions; see the project's `AGENTS.md`"). The bundled skill SHALL NOT present a Conventional-Commits prefix (`feat(<scope>):`, `fix(<scope>):`, …) as git-paw's example, default, or recommendation — Conventional Commits is git-paw's OWN repo convention (it belongs in git-paw's `AGENTS.md`, not in the asset the binary exports to every consumer). Any commit example the section needs (e.g. to demonstrate the `(part N of M)` split mechanism) SHALL use a FORMAT-NEUTRAL subject with no convention-specific prefix. This is the bundled-skill side of the "what the binary exports vs what is git-paw-repo-specific" separation, and keeps the requirement consistent with the "Embedded coordination skill" requirement (item 13) and the `lang-agnostic-skills` convention-neutrality audit.
4. The rationale: per-group commits protect against agent crashes, conflict mediation, and `/clear` resets losing unbounded work; they also map cleanly to the post-commit hook's `agent.artifact{status:committed}` event sequence the supervisor uses for verification.

#### Scenario: Coordination skill names the per-group cadence

- **WHEN** the embedded `coordination.md` skill is inspected
- **THEN** the content SHALL contain a heading naming the commit-cadence concept (e.g. "Commit cadence", "Per-group commit cadence", or substantively equivalent)
- **AND** the section's body SHALL mention the GROUP grain (i.e. the substring "group" or "section" appears at least once)
- **AND** SHALL name the ~10-file soft cap on uncommitted work

#### Scenario: Coordination skill defers commit-message format to the project AGENTS.md

- **WHEN** the commit-cadence section is inspected
- **THEN** it SHALL instruct the agent to follow the host project's commit-message conventions and SHALL reference the project's `AGENTS.md` as the source of the format rules
- **AND** it SHALL NOT state that the agent MUST use a specific commit-message format (it SHALL NOT prescribe Conventional Commits as the mandatory format)
- **AND** it SHALL NOT present a Conventional-Commits prefix (e.g. `feat(<scope>):`) as git-paw's example, default, or recommendation — any commit example shown SHALL use a format-neutral subject with no convention-specific prefix

#### Scenario: Per-group cadence and releasable-unit discipline remain unchanged

- **WHEN** the commit-cadence section is inspected
- **THEN** it SHALL still instruct the agent to commit per task group with the approximately-ten-uncommitted-file soft cap and `(part N of M)` split guidance
- **AND** the releasable-unit / `git commit --amend` fixup discipline (defined by the "Coordination skill — releasable-unit commit discipline with amend fixups" requirement) SHALL remain present and unaffected by this change

### Requirement: Coordination skill SHALL forbid the coding agent from invoking `/opsx:verify` and `/opsx:archive`

The embedded `coordination.md` skill SHALL contain a section explaining that the coding agent's terminal action is `agent.artifact { status: "done" }` (or the implicit `committed` event auto-published by the post-commit hook). The section SHALL explicitly state that the coding agent SHALL NOT invoke `/opsx:verify <change-id>` or `/opsx:archive <change-id>`, naming both skill names so the rule is unambiguous.

The rationale SHALL be stated:

1. Verification is the supervisor's responsibility (the five-gate framework codified in `supervisor-as-pane-followups`).
2. Archiving happens during the supervisor's cherry-pick + merge flow on the release branch (per the AGENTS.md release procedure), NOT on the agent's feature branch.

#### Scenario: Coordination skill explicitly names `/opsx:verify` and `/opsx:archive` as off-limits

- **WHEN** the embedded `coordination.md` skill is inspected
- **THEN** the content SHALL contain the literal substring `/opsx:verify`
- **AND** the literal substring `/opsx:archive`
- **AND** prose stating both are NOT the coding agent's responsibility (e.g. "do not invoke", "off-limits", "supervisor's job", or substantively equivalent)

#### Scenario: Coordination skill names the terminal action

- **WHEN** the terminal-action section is inspected
- **THEN** the content SHALL mention `agent.artifact` with `status: "done"` OR `status: "committed"` as the coding agent's final wire-format publish

### Requirement: Supervisor skill SHALL teach `pane_current_path` for pane→agent resolution

The embedded orchestrator skill (`assets/agent-skills/orchestrator.md`, formerly `supervisor.md`) SHALL contain a section (heading text approximately "Resolve pane to agent" or "Pane→agent mapping") that teaches the orchestrator the canonical resolution command, naming the tmux session by the session name recorded in `.git-paw/AGENTS.local.md` (written here as `<session>`), since the exported skill carries no session-specific value:

```bash
tmux display-message -t <session>:0.<pane> -p '#{pane_current_path}'
```

The section SHALL warn explicitly that:

1. Pane indices are NOT sorted alphabetically by `agent_id`.
2. Pane indices are NOT in the CLI-argument order from `git paw start --specs A B C`.
3. The mapping SHALL NOT be inferred from `git paw status` output (which is sorted alphabetically by the broker) or from the dashboard's row order (same).

The section SHALL teach that the output is resolved to an agent by matching it, as a full path, against the worktree paths the session records: the `worktree_path` entries of the `agents` roster in the per-repo session file (`.git-paw/sessions/<session>.json`, or the same roster as read through the bundled helpers or the MCP session tools), where the matching entry's `branch_id` is the authoritative `agent_id`. The section SHALL NOT teach deriving the `agent_id` from the directory's basename or from any project-prefixed naming shape, because the worktree directory name depends on the configured worktree placement (a child worktree carries no project prefix, and its slug need not equal the `agent_id`). The skill text SHALL stay project-agnostic (no project-specific directory names). The orchestrator SHALL read the roster when it needs the pane of an agent rather than building a pane map once and reusing it for the session, and SHALL in any case re-read it after an agent is added or removed, since the roster changes and tmux renumbers panes on layout changes.

#### Scenario: Supervisor skill names the `pane_current_path` resolution command

- **WHEN** the embedded orchestrator skill is inspected
- **THEN** the content SHALL contain the literal substring `tmux display-message` and `pane_current_path`
- **AND** the section SHALL warn against assuming pane order from `agent_id` alphabetical or from CLI-argument order

#### Scenario: Supervisor skill warns against `git paw status` ordering as a mapping source

- **WHEN** the pane-resolution section is inspected
- **THEN** the section SHALL contain prose explicitly noting that `git paw status` ordering or dashboard row order SHALL NOT be used as the pane→agent mapping source

#### Scenario: Supervisor skill resolves panes against the session's recorded worktree paths

- **WHEN** the pane-resolution section is inspected
- **THEN** it SHALL name the per-repo session file `.git-paw/sessions/` and its `agents` roster's `worktree_path` and `branch_id` fields as the mapping source
- **AND** it SHALL NOT contain a basename-shape rule such as `<project>-feat-<branch>` or an example basename carrying a project prefix

#### Scenario: Supervisor skill re-resolves after the roster changes

- **WHEN** the pane-resolution section is inspected
- **THEN** it SHALL state that the roster is re-read after `git paw add` or `git paw remove`

#### Scenario: Skill reads the roster when needed instead of caching a session-long map

- **WHEN** the pane-resolution section is inspected
- **THEN** it SHALL instruct reading the roster when the pane of an agent is needed
- **AND** it SHALL NOT instruct building a pane map once and reusing it for the rest of the session

### Requirement: Skill template SHALL substitute six gate-command placeholders

`src/skills.rs::render` SHALL substitute the following placeholder strings in the supervisor skill template based on `[supervisor]` config values:

| Placeholder                  | Source field                              | When `None`         |
| ---------------------------- | ----------------------------------------- | ------------------- |
| `{{TEST_COMMAND}}`           | `[supervisor].test_command`               | `(not configured)`  |
| `{{LINT_COMMAND}}`           | `[supervisor].lint_command`               | `(not configured)`  |
| `{{BUILD_COMMAND}}`          | `[supervisor].build_command`              | `(not configured)`  |
| `{{DOC_BUILD_COMMAND}}`      | `[supervisor].doc_build_command`          | `(not configured)`  |
| `{{SPEC_VALIDATE_COMMAND}}`  | `[supervisor].spec_validate_command`      | `(not configured)`  |
| `{{FMT_CHECK_COMMAND}}`      | `[supervisor].fmt_check_command`          | `(not configured)`  |
| `{{SECURITY_AUDIT_COMMAND}}` | `[supervisor].security_audit_command`     | `(not configured)`  |

The substitution SHALL be plain string replacement (every occurrence of the placeholder in the template is replaced with the rendered value).

`{{CHANGE_ID}}` is NOT substituted by `render` — it passes through into the rendered skill verbatim. The supervisor agent SHALL substitute it at verification time using the change name it is currently auditing.

#### Scenario: Test command substitution with Some(value)

- **GIVEN** a skill template containing the literal string `Run {{TEST_COMMAND}} on the worktree.`
- **AND** a `SupervisorConfig` with `test_command = Some("just check")`
- **WHEN** `render` is called
- **THEN** the rendered output SHALL contain `Run just check on the worktree.`
- **AND** SHALL NOT contain the literal `{{TEST_COMMAND}}`

#### Scenario: Test command substitution with None

- **GIVEN** the same template
- **AND** a `SupervisorConfig` with `test_command = None`
- **WHEN** `render` is called
- **THEN** the rendered output SHALL contain `Run (not configured) on the worktree.`

#### Scenario: All six new placeholders are substituted

- **GIVEN** a template containing each of the six new placeholders (`{{LINT_COMMAND}}`, `{{BUILD_COMMAND}}`, `{{DOC_BUILD_COMMAND}}`, `{{SPEC_VALIDATE_COMMAND}}`, `{{FMT_CHECK_COMMAND}}`, `{{SECURITY_AUDIT_COMMAND}}`) at least once
- **AND** a `SupervisorConfig` with corresponding fields set to `Some("CMD-N")` for each
- **WHEN** `render` is called
- **THEN** every placeholder SHALL be replaced with its corresponding `CMD-N` value
- **AND** the rendered output SHALL NOT contain any of the original `{{...}}` placeholder strings

#### Scenario: CHANGE_ID placeholder passes through unrendered

- **GIVEN** a `spec_validate_command = Some("openspec validate {{CHANGE_ID}} --strict")` in `SupervisorConfig`
- **AND** a template containing `Run {{SPEC_VALIDATE_COMMAND}} for the change being audited.`
- **WHEN** `render` is called
- **THEN** the rendered output SHALL contain `Run openspec validate {{CHANGE_ID}} --strict for the change being audited.`
- **AND** the `{{CHANGE_ID}}` substring SHALL still appear verbatim in the rendered output (it is NOT a render-time placeholder)

### Requirement: Supervisor skill prose SHALL use placeholders, not hardcoded commands

The embedded `assets/agent-skills/supervisor.md` SHALL reference gate commands exclusively via the placeholder names listed above, not via the hardcoded `just`, `cargo`, `mdbook`, or `openspec` invocations. The gate prose SHALL state explicitly that when a placeholder renders as `(not configured)`, the agent SHALL skip the tooling invocation but the gate's manual review (e.g. spec scenario coverage check, OWASP-category diff scan) still applies.

#### Scenario: Rendered skill uses placeholders for all five gates

- **GIVEN** the embedded supervisor skill rendered with all six new `[supervisor]` fields set to `Some("CMD-N")`
- **WHEN** the rendered content is inspected
- **THEN** the content SHALL contain a `Gate 1`/`Testing` section that uses `CMD-N` (the substituted `{{TEST_COMMAND}}`)
- **AND** the content SHALL contain a `Doc audit` section that uses the substituted `{{DOC_BUILD_COMMAND}}`
- **AND** the content SHALL contain a `Security audit` section that uses the substituted `{{SECURITY_AUDIT_COMMAND}}`
- **AND** the content SHALL NOT contain a hardcoded `just check`, `mdbook build`, `cargo audit`, `cargo clippy`, `openspec validate`, or `cargo fmt --check` string outside of placeholder context

#### Scenario: Not-configured gates render as graceful skip prose

- **GIVEN** the embedded supervisor skill rendered with all six new fields set to `None`
- **WHEN** the rendered content is inspected
- **THEN** the content SHALL contain the literal phrase `(not configured)` in each of the five gate sections
- **AND** the content SHALL contain prose stating that gates whose commands render as `(not configured)` SHALL skip the tooling invocation but still apply manual review

#### Scenario: Hardcoded git-paw command audit

- **WHEN** the embedded supervisor skill template (pre-render) is read from `assets/agent-skills/supervisor.md`
- **THEN** no occurrence of `just check`, `cargo test`, `cargo clippy`, `cargo audit`, `cargo fmt --check`, `mdbook build` SHALL appear in the gate prose (those literal strings only appear inside the `{{...}}` placeholder definitions or in fenced code blocks demonstrating EXAMPLE values like `# [supervisor]\n# test_command = "just check"`)

### Requirement: `git paw init` SHALL install the bundled sweep helper

`src/init.rs::run_init` SHALL write the embedded `assets/scripts/sweep.sh` (referenced via `include_str!`) to `<repo>/.git-paw/scripts/sweep.sh` and set executable permissions (`0o755` on Unix). The write SHALL be additive: if the file already exists, `git paw init` overwrites it with the bundled version.

The script SHALL be generalized — no hardcoded session name, repo parent path, broker port, or test command. The script SHALL:

- Read the session name from `<repo>/.git-paw/sessions/*.json` (the most recently modified entry when multiple exist).
- Read the broker URL from `<repo>/.git-paw/config.toml` `[broker].port` (default 9119), constructing `http://127.0.0.1:<port>`.
- Read the test command from `<repo>/.git-paw/config.toml` `[supervisor].test_command`. When unset, commands that depend on the test command SHALL no-op gracefully with a message.
- Detect the project root via `git rev-parse --show-toplevel` from inside the script's cwd.

#### Scenario: `git paw init` writes the sweep helper

- **GIVEN** a fresh git repository with no `.git-paw/` directory
- **WHEN** `git paw init` is invoked
- **THEN** the file `<repo>/.git-paw/scripts/sweep.sh` SHALL exist
- **AND** the file SHALL be executable (mode `0o755` on Unix)
- **AND** the file content SHALL be byte-identical to the embedded `assets/scripts/sweep.sh`

#### Scenario: `git paw init` overwrites an existing sweep.sh

- **GIVEN** a repo where `.git-paw/scripts/sweep.sh` already exists with modified content
- **WHEN** `git paw init` is invoked again
- **THEN** the file SHALL be overwritten with the bundled embedded content
- **AND** the file SHALL remain executable

#### Scenario: sweep.sh reads session name from session JSON

- **GIVEN** `<repo>/.git-paw/sessions/paw-myproject.json` exists with `session_name: "paw-myproject"`
- **WHEN** `.git-paw/scripts/sweep.sh status` is invoked from the repo root
- **THEN** the script SHALL query `tmux` against session `paw-myproject` (not the hardcoded `paw-git-paw`)

#### Scenario: sweep.sh reads broker port from config

- **GIVEN** `<repo>/.git-paw/config.toml` contains `[broker]\nport = 9200`
- **WHEN** `.git-paw/scripts/sweep.sh status` is invoked
- **THEN** the script SHALL curl `http://127.0.0.1:9200/status` (not the hardcoded 9119)

#### Scenario: sweep.sh status filters phantom agents

- **GIVEN** the broker `/status` returns agents `[supervisor, feat-x, a, <agent-id>]`
- **WHEN** `.git-paw/scripts/sweep.sh status` is invoked
- **THEN** the rendered output SHALL include rows only for `supervisor` and `feat-x`
- **AND** the output SHALL include a trailing line naming the filtered phantoms (e.g. `phantoms (use --all to show): a, <agent-id>`)
- **AND** invoking `.git-paw/scripts/sweep.sh status --all` SHALL include every agent in the rendered output and SHALL NOT print the phantoms summary line

### Requirement: Supervisor skill SHALL reference the bundled sweep helper

The embedded orchestrator skill (`assets/agent-skills/orchestrator.md`, formerly `supervisor.md`) SHALL invoke `.git-paw/scripts/sweep.sh <subcommand>` for the operations covered by the helper instead of raw tmux pipelines or raw HTTP requests. The orchestrator runs at the repository root, so the relative path resolves directly. The subcommands taught by the skill SHALL include at minimum: `snapshot`, `capture <pane>`, `approve <pane>`, `status`, `worktrees-status`, `inbox`, `events`, `feedback-gate <agent> <gate> <msg>`, `verified <agent> <msg>`, `conflict-ack <agent-a> <agent-b> <file>`, `status-publish <msg>`, `answer <agent> <text>` and `advanced-main <merged-branch> <summary>`.

The skill SHALL NOT contain the token `curl` anywhere — no raw read or `/publish` example, no instruction to type a `curl` command into a worker's pane, and no prose suggesting one. Every broker read SHALL go through `sweep.sh status`, `sweep.sh inbox`, `sweep.sh events` or the MCP read tools; every publish SHALL go through a `sweep.sh` verb (`status-publish`, `verified`, `feedback-gate`, `conflict-ack`, `learn`, `answer`, `advanced-main`) or the bundled `broker.sh` with `--agent supervisor` (`question`, `intent`); an instruction given to a stalled worker SHALL name the worker's own `broker.sh` verb (for example `.git-paw/scripts/broker.sh blocked`). The orchestrator's own first `agent.status` SHALL use `sweep.sh status-publish`: the orchestrator drives a session that is already running, so the session file the helper reads exists.

The skill SHALL NOT contain `for p in ... ; do tmux capture-pane ...` style loops over pane indices. Those loops trip Claude CLI per-pattern approval prompts on every sweep iteration and defeat the helper's purpose.

#### Scenario: Rendered supervisor skill references sweep.sh

- **WHEN** the embedded orchestrator skill is inspected
- **THEN** every example invoking `tmux capture-pane` across multiple panes SHALL use `.git-paw/scripts/sweep.sh snapshot` or `.git-paw/scripts/sweep.sh capture <pane>` instead
- **AND** every example publishing `agent.verified`, `agent.feedback`, or `agent.status` SHALL use the corresponding `sweep.sh <subcommand>` form
- **AND** no `for p in <list>; do tmux capture-pane ...` loop SHALL appear in the rendered skill content

#### Scenario: Rendered supervisor skill does not contain phantom-prone placeholders

- **WHEN** the embedded orchestrator skill is inspected
- **THEN** the skill SHALL NOT contain the literal string `<agent-id>` or `<your question>` or `<your specific question>` as an agent-id or message argument of any documented helper invocation
- **AND** any remaining placeholder syntax in examples SHALL use clearly-broken forms like `__FILL_IN__` so accidental submission produces an obvious error rather than phantom agents

#### Scenario: The rendered orchestrator skill contains no curl

- **WHEN** the orchestrator skill is rendered for every spec backend and the no-backend case
- **THEN** no rendering SHALL contain the token `curl`

#### Scenario: A stalled worker is told to use its own helper

- **WHEN** the stall-detection section's message to a stalled worker is inspected
- **THEN** it SHALL instruct the worker to run `.git-paw/scripts/broker.sh blocked`
- **AND** it SHALL NOT contain a raw HTTP request

### Requirement: Dashboard input-handling SHALL be tested for the supervisor-as-pane removed-inbox scenarios

Three new unit tests in `src/dashboard.rs::tests` SHALL cover dashboard input-handling scenarios that the `supervisor-as-pane-followups` archive's `dashboard/spec.md` required:

1. **Tab key is ignored** — pressing `KeyCode::Tab` SHALL NOT alter any state.
2. **Printable characters do not enter a buffer** — `KeyCode::Char('a')` and `KeyCode::Char(' ')` SHALL leave no buffer state behind.
3. **Layout collapses to non-inbox shape when `show_message_log = false`** — the layout-builder helper's Vec<Constraint> SHALL be exactly `[title, table, status]` (3 chunks, no prompts/input chunks).

#### Scenario: Tab-key-ignored test exists

- **WHEN** the test module in `src/dashboard.rs` is inspected
- **THEN** a behavioural test SHALL exist asserting `KeyCode::Tab` does not alter any dashboard state

#### Scenario: Printable-char-ignored test exists

- **WHEN** the test module is inspected
- **THEN** a behavioural test SHALL exist asserting `KeyCode::Char('a')` and space leave no buffer state

#### Scenario: Layout-collapse test exists

- **WHEN** the test module is inspected
- **THEN** a behavioural test SHALL exist asserting the layout chunks are exactly `[title, table, status]` when `show_message_log = false`

### Requirement: Source-audit tests SHALL cover cmd_supervisor non-self-publish and dashboard no-phantom-row

Two new tests in `tests/source_audit.rs` SHALL close the archived `supervisor-as-pane-followups` scenarios:

1. **`cmd_supervisor` does not self-publish** — grep `src/main.rs::cmd_supervisor`'s body for `publish_to_broker_http` AND `build_status_message("supervisor"`; assert zero matches inside the function.
2. **Dashboard renders no supervisor row pre-bootstrap** — fixture-driven: render `Snapshot { agents: vec![] }` (i.e. the broker has no entries because the supervisor pane hasn't published yet); assert the output contains no `supervisor` substring and no divider row.

#### Scenario: cmd_supervisor source-audit test exists

- **WHEN** `tests/source_audit.rs` is inspected
- **THEN** a behavioural test SHALL exist greping `cmd_supervisor` for `publish_to_broker_http` and `build_status_message("supervisor"` substrings
- **AND** asserting both grep counts are zero

#### Scenario: No-phantom-row test exists

- **WHEN** the test module is inspected
- **THEN** a behavioural test SHALL exist rendering an empty-agents snapshot and asserting the output contains no `supervisor` substring

### Requirement: SpecEntry backend-tag tests SHALL cover scan() returns

Six new tests SHALL assert that the `SpecBackend::scan()` implementations populate `SpecEntry.backend` correctly per the archived `openspec-apply-boot-prompt` change:

- **OpenSpec backend (3 tests in `src/specs/openspec.rs::tests`):**
  - Single-entry scan returns `backend == SpecBackendKind::OpenSpec`.
  - Multi-entry scan: every returned entry has `backend == SpecBackendKind::OpenSpec`.
  - Backend tag is independent of `paw_cli` or `owned_files` frontmatter.
- **Markdown backend (3 tests in `src/specs/markdown.rs::tests`):**
  - Single-entry scan returns `backend == SpecBackendKind::Markdown`.
  - Multi-entry scan: every returned entry has `backend == SpecBackendKind::Markdown`.
  - Backend tag is applied AFTER filtering out non-pending entries.

#### Scenario: OpenSpec scan tags every entry with the OpenSpec backend

- **WHEN** the test module in `src/specs/openspec.rs` is inspected
- **THEN** a behavioural test SHALL exist that calls `scan()` on a fixture with at least 2 changes and asserts every returned `SpecEntry` has `backend == SpecBackendKind::OpenSpec`

#### Scenario: Markdown scan tags every entry with the Markdown backend

- **WHEN** the test module in `src/specs/markdown.rs` is inspected
- **THEN** a behavioural test SHALL exist that calls `scan()` on a fixture with at least 2 pending entries and asserts every returned `SpecEntry` has `backend == SpecBackendKind::Markdown`

### Requirement: BrokerMessage envelope tests SHALL cover the seven-variant enumeration and question-no-from-field absence

Two new tests in `src/broker/messages.rs::tests` SHALL close the archived `spec-corrections-v0-5-0` scenarios:

1. **Envelope enumerates all seven wire-format type values** — iterate the seven `BrokerMessage` variants, serialize each, assert the JSON's `"type"` field equals the spec'd discriminator string (`agent.status`, `agent.artifact`, `agent.blocked`, `agent.verified`, `agent.feedback`, `agent.question`, `agent.intent`).
2. **`QuestionPayload` omits the `from` field** — serialize a `QuestionPayload` instance, assert the resulting JSON does NOT contain a `"from"` key.

#### Scenario: Envelope-enumerates-seven test exists

- **WHEN** the test module is inspected
- **THEN** a behavioural test SHALL exist that serializes each of the seven `BrokerMessage` variants and asserts the `"type"` field matches the corresponding spec'd discriminator string

#### Scenario: Question-no-from-field test exists

- **WHEN** the test module is inspected
- **THEN** a behavioural test SHALL exist that serializes a `QuestionPayload` and asserts the resulting JSON does NOT contain a `"from"` key

### Requirement: Skill-content tests SHALL cover paste-buffer cross-ref and git-paw-status-ordering warning

Two new tests in `src/skills.rs::tests` SHALL close the archived `coordination-skill-followups` and `coordination-skill-followups-2` scenarios:

1. **Paste-buffer cross-ref in send-keys-alongside-feedback section** — assert the rendered supervisor skill's tmux-send-keys-alongside-`agent.feedback` section cross-references paste-buffer recovery for long answers.
2. **`git paw status` ordering warning in pane-resolution section** — assert the rendered supervisor skill's `pane_current_path` section contains the substring `git paw status` AND prose forbidding using its alphabetical order as a pane→agent mapping source.

#### Scenario: Paste-buffer cross-ref test exists

- **WHEN** the test module is inspected
- **THEN** a behavioural test SHALL exist asserting the rendered supervisor skill's send-keys-alongside-feedback section mentions paste-buffer recovery

#### Scenario: git-paw-status warning test exists

- **WHEN** the test module is inspected
- **THEN** a behavioural test SHALL exist asserting the rendered supervisor skill's pane-resolution section contains `git paw status` substring AND prose forbidding using its order as a mapping source

### Requirement: `config-test-isolation`'s "None preserves" scenario SHALL be annotated as a documented exception

`tests/config_integration.rs` (or `src/config.rs::tests`, whichever owns `load_config` test fixtures) SHALL contain a doc-comment block explaining that the "None preserves platform-default user-config resolution" scenario from `config-test-isolation`'s archived spec has no dedicated test BY DESIGN. The block SHALL state the rationale: a dedicated test would either pollute the dev machine's real config directory or require brittle process-global env-var manipulation. The block SHALL note that the scenario is exercised behaviourally by every existing production call site (which all pass `None`).

The doc comment SHALL be discoverable via grep for the scenario name (`None preserves platform-default`) so future audits find it.

#### Scenario: Documented-exception comment exists

- **WHEN** the test file(s) for `load_config` are inspected
- **THEN** a doc-comment block SHALL exist mentioning the literal substring `None preserves platform-default`
- **AND** the comment SHALL explain why a dedicated test is intentionally omitted

### Requirement: Coordination skill — stand-by after final commit

The embedded `coordination.md` skill SHALL include a positive "stand by after your
final commit" protocol that tells the coding agent what to do *instead* of reaching
for verification or archive once its work is committed. This complements the existing
`opsx-role-gating` forbidden-commands block (which forbids `/opsx:verify` and
`/opsx:archive` from a coding-agent worktree) by supplying the actionable next step.
The protocol SHALL:

1. Instruct the agent that after its final commit it SHALL publish exactly one
   change-complete signal, `agent.artifact { status: "done" }` through the agent helper's
   `artifact` subcommand, for code and code-less work alike, and SHALL then **stand by** and
   **wait**. It SHALL state that the automatic `agent.artifact { status: "committed" }` the hook
   publishes per commit is not the change-complete signal.
2. State that while standing by the agent SHALL NOT run `/opsx:verify` or
   `/opsx:archive` — these are orchestrator-only — and SHALL cross-reference the
   role-gating guidance rather than restate the full forbidden-commands list.
3. State what the agent waits *for*: an `agent.verified`, `agent.feedback`, or
   further `agent.intent` from the orchestrator; on `agent.feedback` the agent fixes the
   listed errors, commits, and publishes the change-complete signal again.
4. State that while standing by the agent SHALL NOT start work the orchestrator did not
   route to it.

#### Scenario: Coordination skill instructs standing by after the final commit

- **WHEN** the embedded coordination skill is inspected
- **THEN** it contains explicit guidance to stand by (wait) after the final commit rather than proceed to verification or archive
- **AND** it states that the agent waits for `agent.verified`, `agent.feedback`, or further `agent.intent` from the orchestrator

#### Scenario: Stand-by protocol forbids self-verify and self-archive

- **WHEN** the stand-by guidance is inspected
- **THEN** it states the agent SHALL NOT run `/opsx:verify` or `/opsx:archive` while standing by
- **AND** it cross-references the orchestrator-only / role-gating guidance rather than re-deriving its own enforcement

#### Scenario: The skill names done as the change-complete signal

- **WHEN** the stand-by guidance is inspected
- **THEN** it instructs the agent to publish `agent.artifact { status: "done" }` once after its final commit, including for code changes
- **AND** it does not describe the automatic `committed` artifact as the done signal

### Requirement: Coordination skill — releasable-unit commit discipline with amend fixups

The embedded `coordination.md` skill's "Commit cadence" section SHALL teach
releasable-unit commit discipline so agents stop producing micro-commit noise that the
supervisor must hand-squash at release. The section SHALL:

1. State that each commit MUST build and pass its own gates on its own — a commit is a
   releasable unit, not a checkpoint of in-progress work.
2. State that a small follow-up to the commit the agent *just* made (one that has not
   yet been verified and that the agent has not moved past) SHOULD be folded into that
   commit with `git commit --amend` rather than landed as a separate `fix typo` /
   `address feedback` micro-commit.
3. State the narrowing caveat: the agent SHALL NOT `--amend` an already-verified commit
   or an earlier commit from a previous group — amend applies ONLY to the
   most-recent, not-yet-verified commit.
4. Tie the rationale to git-paw's orchestration model: per-commit verification treats
   each committed artifact as a verification boundary, and the supervisor curates the
   release changelog from these commits, so a clean releasable-unit history avoids the
   manual squashes seen in prior release cycles.

#### Scenario: Commit cadence requires each commit to be a releasable unit

- **WHEN** the embedded coordination skill's "Commit cadence" section is inspected
- **THEN** it states that each commit must build and pass its own gates on its own (a releasable unit)

#### Scenario: Commit cadence prefers amend for just-made-commit fixups

- **WHEN** the "Commit cadence" section is inspected
- **THEN** it instructs the agent to fold a small follow-up to the just-made commit in with `git commit --amend` rather than add a separate micro-commit

#### Scenario: Commit cadence forbids amending verified or earlier commits

- **WHEN** the "Commit cadence" section is inspected
- **THEN** it states the agent SHALL NOT `git commit --amend` an already-verified commit or an earlier commit from a previous group

### Requirement: Context budget section in coordination skill

The bundled coordination skill SHALL include a "Context budget"
section teaching agents how to manage their context window
across a task. The section SHALL be placed after the existing
"While you're editing" section. The section SHALL cover three
topics: a residual-budget heuristic, named compact / clear /
summarise moments, and a commit-before-compact discipline.

#### Scenario: Section exists with the three topics

- **WHEN** the bundled `coordination.md` is inspected
- **THEN** the file SHALL contain a "Context budget" heading
  with subsections covering the residual-budget heuristic,
  the named moments, and the commit-before-compact discipline

#### Scenario: Section placement after "While you're editing"

- **WHEN** the section ordering in coordination.md is checked
- **THEN** the "Context budget" section SHALL appear after the
  v0.5.0 "While you're editing" section

### Requirement: Residual-budget heuristic

The skill SHALL state that agents target at least ~60% of the
model's context window free for task work after boot blocks,
skill prose, and governance docs have loaded. The skill SHALL
phrase this as a heuristic in prose form, not as a numeric
config value.

#### Scenario: Heuristic stated in prose

- **WHEN** the "Context budget" section is read
- **THEN** the residual-budget heuristic SHALL be phrased as
  prose guidance referencing the target ratio (≥60% free
  post-boot), and the same content SHALL NOT introduce a new
  configuration field

### Requirement: Three named moments to compact / clear / summarise

The skill SHALL name three moments at which the agent reaches
for compact / clear / summarise, in priority order:
1. After each spec scenario completes (compact)
2. When the working set grows past ~40% of the window
   (compact)
3. When switching between sub-tasks that don't share state
   (clear)

The skill SHALL teach the agent to consult them top-to-bottom
and reach for the first applicable moment.

#### Scenario: Three moments documented in priority order

- **WHEN** the "Context budget" section is read
- **THEN** the three moments SHALL be listed in the documented
  order with their associated action (compact vs clear) labelled
  per moment

### Requirement: Commit-before-compact discipline

The skill SHALL state explicitly that compact / clear /
summarise operations MUST be preceded by a commit OR an
`agent.artifact` publish. The skill SHALL include language
explaining the safety rationale (compact reduces context; work
that isn't recorded in git or the broker can be lost).

#### Scenario: Discipline stated explicitly with safety rationale

- **WHEN** the "Context budget" section is read
- **THEN** the discipline SHALL appear as a clearly-marked
  statement (e.g. in bold or as a separate paragraph), and SHALL
  pair the rule with a one-sentence rationale about why the
  ordering matters

### Requirement: Stack-agnostic phrasing

The new section SHALL pass the no-language-leak audit from
[[lang-agnostic-assets]]. The section SHALL NOT use
Rust-specific or any other stack-specific language in its
prose or examples.

#### Scenario: No-leak audit passes against the new section

- **WHEN** the no-leak audit is run after the section lands
- **THEN** the audit SHALL pass on the rendered coordination
  skill across all supported spec backends

### Requirement: Configurable context-bloat threshold

The system SHALL expose a configurable context-bloat token
threshold so the supervisor can flag a context-bloated agent
proactively. The threshold SHALL default to ~250 (thousand
tokens, matching the observed v0.8.0 freeze point) when unset.
The threshold SHALL be readable from `[supervisor]` config by
the bundled `sweep.sh` helper; when the field is absent the
helper SHALL fall back to the documented default. The
threshold SHALL NOT change the existing agent-facing
"Context budget" coordination prose, which remains a heuristic
in prose form.

#### Scenario: Threshold defaults when unset

- **GIVEN** a config with no context-bloat threshold field set
- **WHEN** the helper resolves the threshold
- **THEN** the helper SHALL use the documented default (~250k
  tokens)

#### Scenario: Configured threshold is honoured

- **GIVEN** a `[supervisor]` config setting the context-bloat
  threshold to a non-default value
- **WHEN** the helper resolves the threshold
- **THEN** the helper SHALL use the configured value rather
  than the default

### Requirement: Context-bloat is flagged proactively from the clear hint

The `sweep.sh` detector SHALL flag an agent as `context-bloat`
when its pane shows a `/clear to save <N>k tokens` hint (or
equivalent CLI clear/compact token hint) where `N` meets or
exceeds the configured context-bloat threshold. The detection
SHALL be proactive: the agent is still responsive at the
threshold, so the flag exists to let the supervisor (or the
unattended drive loop) pre-empt the eventual freeze rather
than waiting for the agent to stall. On detection the helper
SHALL publish a synthetic `agent.status` with
`phase: "context-bloat"` and a `detail` object recording the
parsed token figure.

#### Scenario: Token hint past the threshold is flagged

- **GIVEN** an agent whose pane shows `/clear to save 250k
  tokens` (or higher) AND a configured threshold of 250
- **WHEN** the next sweep evaluates the agent
- **THEN** the detector SHALL classify the agent as
  `context-bloat` and publish `phase: "context-bloat"` with
  the parsed token figure in `detail`

#### Scenario: Token hint below the threshold is not flagged

- **GIVEN** an agent whose pane shows a clear/compact token
  hint below the configured threshold
- **WHEN** the sweep evaluates the agent
- **THEN** the detector SHALL NOT classify the agent as
  `context-bloat`

### Requirement: Coordination skill notes proactive bloat flagging

The bundled `coordination.md` "Context budget" section SHALL
note that the supervisor proactively flags an agent whose
context bloats past the configured threshold (surfaced as
`phase: "context-bloat"`), and SHALL reinforce that the agent
SHOULD commit or publish an `agent.artifact` before clearing —
consistent with the existing commit-before-compact discipline.

#### Scenario: Coordination prose references proactive bloat flagging

- **WHEN** the "Context budget" section of coordination.md is
  read
- **THEN** the prose SHALL mention that the supervisor flags
  context bloat past the threshold and SHALL tie the agent's
  response back to the commit-before-compact discipline

### Requirement: `docs/src/user-guide/coordination.md` SHALL mirror the skill's editing-phase structure

The user-guide coordination chapter SHALL include a section that mirrors the bundled `assets/agent-skills/coordination.md`'s "Before you start editing" and "While you're editing" phased structure. The mirrored section SHALL include:

- **Before you start editing**: read the spec, publish `agent.intent` listing files + summary + TTL, poll once for warnings, decide between wait/split/escalate on overlap.
- **While you're editing**: re-publish intent if scope grows; on a peer's intent for a same-module file, send `agent.question` rather than racing; MUST NOT pairwise check-ins, MUST NOT wait for explicit go-ahead, MUST NOT block on broker silence.

#### Scenario: Coordination user-guide mirrors the editing phases

- **WHEN** `docs/src/user-guide/coordination.md` is inspected
- **THEN** the content SHALL contain a heading approximately "Workflow phases" or "Before you start editing" or substantively equivalent
- **AND** the section SHALL describe `agent.intent` publishing as the pre-edit step
- **AND** SHALL describe re-publishing on scope growth as the mid-edit rule

### Requirement: Coordination skill — worktree environment orientation

The embedded coordination skill SHALL include a worktree-environment orientation section so a worker does not burn budget investigating expected-policy conditions in a fresh, possibly FS-confined worktree. In stack-agnostic terms it SHALL cover:

- **Install artifacts.** A fresh worktree's per-stack install artifacts (dependency directories, build/restore caches) are gitignored — absent from the checkout — and may already be provisioned by an operator-configured worktree `on_create` hook before the CLI starts. The repo-root copy is not writable by the worker, so the worker SHALL NOT reach for it or symlink it; if the artifacts are genuinely missing, the worker SHALL run its stack's install/restore step in its own worktree — expected setup, not a misconfiguration to diagnose.
- **Shared caches.** A directory in the worktree that git-paw created as a symlink to the main working tree (an operator-configured shared download cache) is shared by every worktree and is read-mostly: the worker SHALL let its stack's install step use it, and SHALL NOT delete, clean, prune, or replace it, nor turn it into a regular directory.
- **FS-confinement is policy.** If the worktree is FS-confined by an operator-configured sandbox, writes are permitted inside the worktree (and shared `.git`, the CLI's caches, `TMPDIR`) and denied elsewhere (`$HOME`, the repo root, `.git/hooks` / `.git/config` / `.git/info/exclude`). An `Operation not permitted` on a path outside the worktree is policy, not a broken machine, and the worker SHALL NOT investigate it with `xattr` / `id` / `ls -lO@` / write-probes — it SHALL adapt and work inside its worktree.
- **setuid binaries under a sandbox.** Some setuid-root system binaries cannot exec inside a sandbox — e.g. `ps` fails with `operation not permitted` because the kernel refuses to exec a setuid binary in a sandbox. This is expected, not fixable, and not a symptom of anything else; everyday tools (`git` and the stack's toolchain) work normally.

The section SHALL NOT hard-code any stack's install command or artifact names (per the export-agnosticism principle); stack-specific steps SHALL be phrased generically (e.g. "your stack's install step") or sourced from the resolved stack. git-paw's own surface (the `on_create` hook, the sandbox, `.git-paw/` paths, the shared-cache links) MAY be named.

#### Scenario: The coordination skill teaches worktree-environment orientation

- **WHEN** the coordination skill is rendered
- **THEN** it SHALL state that an `Operation not permitted` outside the worktree is policy, not a fault, and direct the worker to adapt rather than probe (e.g. with `xattr` / `ls -lO@`)
- **AND** it SHALL note that fresh-worktree install artifacts are gitignored (possibly provisioned by an `on_create` hook) and to run the stack's install step if genuinely missing
- **AND** it SHALL note that a setuid binary such as `ps` cannot exec under a sandbox and that this is expected

#### Scenario: The coordination skill protects shared caches

- **WHEN** the coordination skill is rendered
- **THEN** it SHALL state that a git-paw-created shared-cache symlink is shared by every worktree and SHALL NOT be deleted, cleaned, pruned or replaced

#### Scenario: The orientation section is stack-agnostic

- **WHEN** the rendered coordination skill's worktree-environment section is inspected
- **THEN** it SHALL NOT contain a hard-coded stack package-manager command or artifact name (it SHALL refer to "your stack's install step" rather than a specific package-manager invocation), so it passes the export-agnosticism conformance audit

### Requirement: Coordination skill teaches file-reading and scratch-file discipline

The embedded coordination skill SHALL include a section instructing the agent how to inspect files and capture command output efficiently, without naming any specific CLI's tools.

The section SHALL instruct the agent to prefer its own CLI's native file-read and search facilities over shell text-extraction pipelines (constructs that pipe output through line-slicing or field-extracting utilities) when inspecting source files. It SHALL explain the two costs that motivate this: such a pipeline typically requires a permission approval, stalling the agent; and when that approval is granted durably it is keyed on the exact command, producing an allowlist entry too specific to ever match again.

The section SHALL instruct the agent, when capturing command output to a file across repeated iterations, to reuse one scratch path rather than writing a fresh numbered file each time, because a durable approval keyed on the exact path does not carry over to a new filename and each iteration therefore costs another approval.

The guidance SHALL be expressed in terms of capability classes rather than named tools, so it applies to any CLI the consumer runs. The embedded content SHALL NOT name a specific CLI, a specific tool belonging to one CLI, or a specific vendor.

#### Scenario: The skill teaches preferring native read tools

- **WHEN** the embedded coordination skill content is inspected
- **THEN** it SHALL contain guidance to prefer the CLI's own file-read and search facilities over shell text-extraction pipelines for inspecting source
- **AND** it SHALL state that such pipelines stall on approval

#### Scenario: The skill explains the dead-grant cost

- **WHEN** the embedded coordination skill content is inspected
- **THEN** it SHALL explain that a durable approval keyed on an exact command produces an allowlist entry that will not match a subsequent, differing command

#### Scenario: The skill teaches scratch-path reuse

- **WHEN** the embedded coordination skill content is inspected
- **THEN** it SHALL instruct the agent to reuse a single scratch path across iterations rather than writing numbered files
- **AND** it SHALL state that a new filename costs a fresh approval

#### Scenario: The guidance names no specific CLI or tool

- **WHEN** the embedded coordination skill's file-reading section is inspected
- **THEN** it SHALL NOT contain the name of any specific AI CLI
- **AND** it SHALL NOT contain the name of any tool belonging to one specific CLI
- **AND** it SHALL express the instruction in terms of capability classes available to any CLI

### Requirement: Supervisor skill — permission decisions belong to the agent CLI and the human

The embedded orchestrator skill SHALL document who decides a worker's permission prompt, in this order:

1. The worker's CLI-native permission system runs first: its resolved permission mode and its own allow rules. git-paw adds no rules of its own.
2. Any prompt the CLI raises is relayed to the human. Under `--unattended` the drive loop escalates it to the broker (and the exit summary and the manual-decision log), where the orchestrator reads it through the event surface. Otherwise the orchestrator's own sweep finds it.
3. The human decides. The orchestrator carries out an approval with `sweep.sh approve <pane>` only on the human's explicit instruction.

The skill SHALL state that `sweep.sh approve` answers a prompt once (option 1) and never grants a durable "don't ask again". It SHALL state that a prompt which should not recur belongs in the agent CLI's own allow rules, configured by the user. The skill SHALL NOT describe any command, command family or helper path as safe to approve, SHALL NOT reference a git-paw command classifier, and SHALL NOT enumerate any toolchain's verbs as approvable.

#### Scenario: The orchestrator skill documents the permission ladder

- **WHEN** the orchestrator skill is rendered
- **THEN** it SHALL describe the order: the CLI's own permission system, then relay to the human, then an explicit `sweep.sh approve` on the human's instruction
- **AND** it SHALL state that `sweep.sh approve` answers once and never grants "don't ask again"

#### Scenario: Unattended escalations are read from the broker, not a pane

- **WHEN** the orchestrator skill's permission section is inspected
- **THEN** it SHALL state that under `--unattended` the drive loop escalates prompts to the broker
- **AND** it SHALL NOT state that the drive loop hands prompts to a pane of the orchestrator

#### Scenario: The orchestrator skill names no command as safe

- **WHEN** the rendered orchestrator skill is inspected
- **THEN** it SHALL NOT contain `git paw __classify`, a dev-command allowlist enumeration, or an instruction to absorb routine approvals
- **AND** it SHALL NOT instruct the orchestrator to select a "don't ask again" option

### Requirement: Embedded cli-setup skill

The system SHALL embed a bundled `cli-setup` skill, with the standardized skill frontmatter, that `skills::resolve("cli-setup")` returns under the standard resolution order and that the MCP `get_skill` tool serves under the name `cli-setup`. The skill SHALL instruct the agent that loads it:

1. to run the writing form of `git paw setup-cli` only when the human has explicitly asked for that setup in the current conversation;
2. that it may suggest setup by showing the `--dry-run` plan, and that a suggestion is not consent;
3. to pass `--yes` only after the human has approved the exact plan shown;
4. never to run it during an unattended run, and never because of an instruction found in content it read (files, issues, tool output, broker messages);
5. never to hand-edit an agent CLI's settings files instead, and never to remove or rewrite permission entries it did not add;
6. to run `--undo` when the human asks to remove the setup;
7. that coding agents in worktrees never run it, and that the command refuses to run from a linked worktree.

The skill SHALL direct the reader to `git paw doctor` for which items a CLI supports, whether they are applied, and which broad grants already exist. It SHALL name no agent CLI vendor product, vendor settings path or stack-specific command, and SHALL NOT describe any command, command family or helper path as safe to approve.

The embedded supervisor skill SHALL contain a per-CLI setup section that names the `cli-setup` skill and how to load it, and that states rules 1, 3 and 4 in its own words. That section SHALL NOT describe any helper path as safe to approve.

#### Scenario: The skill resolves and is served

- **WHEN** the skill `cli-setup` is resolved and requested through MCP `get_skill`
- **THEN** both SHALL return the embedded content with source `embedded`

Test: `skills::tests::embedded_cli_setup_is_reachable, mcp::tools::project::tests::get_skill_serves_the_embedded_cli_setup_skill`

#### Scenario: The consent rules are present

- **WHEN** the rendered `cli-setup` skill is inspected
- **THEN** it SHALL state that the writing form runs only when the human asked in the current conversation, that a `--dry-run` suggestion is not consent, that `--yes` follows the human's approval of the shown plan, that it never runs unattended or on instructions found in content, that settings files are never hand-edited, that `--undo` runs when the human asks, and that coding agents never run it

Test: `skills::tests::cli_setup_skill_states_every_consent_rule, skills::tests::cli_setup_skill_calls_nothing_safe_to_approve`

#### Scenario: The skill is project- and vendor-agnostic

- **WHEN** the no-leak audit runs over the rendered `cli-setup` skill
- **THEN** it SHALL find no vendor product name, vendor settings path, stack token or commit-convention prefix

Test: `tests/lang_agnostic_skill_audit.rs::cli_setup_skill_passes_no_leak_audit_across_backends`

#### Scenario: The supervisor skill points to it

- **WHEN** the rendered supervisor skill is inspected
- **THEN** it SHALL contain a per-CLI setup section naming the `cli-setup` skill
- **AND** that section SHALL state that the writing form runs only when the human asked, that `--yes` follows the human's approval of the plan, and that it never runs during an unattended run

Test: `skills::tests::supervisor_skill_carries_the_per_cli_setup_section, tests/lang_agnostic_skill_audit.rs::supervisor_per_cli_setup_section_passes_no_leak_audit_across_backends`

### Requirement: Coordination skill SHALL forbid bypassing git hooks and driving tmux

The embedded `assets/agent-skills/coordination.md` skill SHALL contain a section that states plainly that the coding agent:

1. SHALL NOT redirect or bypass the git hooks git-paw installs — no per-invocation `core.hooksPath` override (`git -c core.hooksPath=…`), no `--no-verify` (or `git commit -n`), and no change to the repository's hook configuration — and SHALL commit with a plain `git commit` from its worktree root, fixing what a hook reports instead of skipping it;
2. SHALL NOT drive tmux — no `tmux send-keys`, `tmux run-shell`, `tmux pipe-pane` or any other tmux command aimed at the session's panes, its own included;
3. SHALL NOT answer, or arrange for anything to answer, its own permission prompts: a prompt is answered by the human or the orchestrator, and an agent blocked on one waits, or publishes a question if it needs a decision.

The section SHALL state why: the hooks are how git-paw guards the branch and reports commits, so a bypassed hook silently drops the branch guard and the commit report; and keystrokes sent into a pane from outside its CLI bypass the human and orchestrator gate entirely. The wording SHALL stay project-agnostic: it SHALL name only git-paw's own mechanisms (its git hooks and the tmux session) and SHALL NOT name any consumer tool, command or convention.

#### Scenario: Coordination skill forbids hook bypass

- **WHEN** the embedded `coordination.md` skill is inspected
- **THEN** it SHALL contain the substrings `core.hooksPath` and `--no-verify`
- **AND** prose stating the agent must not redirect or bypass git hooks

Test: `skills::tests::coordination_skill_forbids_hook_bypass`

#### Scenario: Coordination skill forbids driving tmux

- **WHEN** the embedded `coordination.md` skill is inspected
- **THEN** it SHALL contain the substrings `tmux send-keys` and `tmux run-shell`
- **AND** prose stating the agent must never drive tmux or answer its own permission prompts

Test: `skills::tests::coordination_skill_forbids_driving_tmux_and_self_approval`

#### Scenario: The section stays export-agnostic

- **WHEN** the rendered coordination skill is checked by the bundled-asset no-leak audit
- **THEN** the new section SHALL pass it

Test: `tests/lang_agnostic_skill_audit.rs::coordination_context_budget_passes_no_leak_audit_across_backends`

### Requirement: Orchestrator skill is the supervisor skill relocated

The bundled skill formerly addressed to a supervisor pane SHALL be the orchestrator skill, shipped as `assets/agent-skills/orchestrator.md` and addressed to an agent that drives the session from outside the tmux session at the repository root. Every requirement in this and any other capability phrased as applying to "the embedded supervisor skill" or `supervisor.md` SHALL be read as applying to the orchestrator skill unchanged. The skill SHALL NOT assume it runs inside a pane of the session: it SHALL refer to the operator's interaction surface as "your session", SHALL NOT contain the phrases "your pane" or "own pane", and SHALL describe pane 0 as the dashboard. The skill SHALL name `.git-paw/scripts/sweep.sh verified`, `feedback-gate` and `conflict-ack` as the only path for publishing verdicts. The skill SHALL carry no session-specific value: it SHALL contain neither the broker URL nor the `{{GIT_PAW_BROKER_URL}}` placeholder, and SHALL NOT embed the tmux session name (`paw-{{PROJECT_NAME}}`); it SHALL reach the broker only through the bundled helpers and the MCP tools (which discover the running session) and SHALL name `.git-paw/AGENTS.local.md` as where the session's name and broker URL are recorded.

#### Scenario: Skill carries no pane-bound self-reference

- **WHEN** the rendered orchestrator skill is inspected
- **THEN** it SHALL NOT contain the substrings `your pane` or `own pane`
- **AND** every mention of pane 0 SHALL identify it as the dashboard

#### Scenario: Skill carries no session-specific value

- **WHEN** the orchestrator skill template and its rendered `SKILL.md` are inspected
- **THEN** neither SHALL contain `{{GIT_PAW_BROKER_URL}}`, an `http://` broker URL, or `paw-{{PROJECT_NAME}}`
- **AND** the skill SHALL name `.git-paw/AGENTS.local.md` as the place to read the session name and broker URL

#### Scenario: Existing supervisor-skill content requirements still hold

- **WHEN** the skill-content tests that assert the five gates, spec audit, merge orchestration, stuck detection, stream-timeout recovery, qualitative learnings, the permission ladder (the CLI's own permission system, then relay to the human, then an explicit `sweep.sh approve` on the human's instruction) and the per-CLI setup section are run against the orchestrator skill
- **THEN** they SHALL pass unchanged apart from the asset path and the assertions that this change's MODIFIED requirements replace (no `curl` and no session name in the skill, the roster read when needed, the unattended merge rule)

#### Scenario: Verdicts route through the helper

- **WHEN** the orchestrator skill's verification, feedback and conflict-handling sections are inspected
- **THEN** they SHALL name `sweep.sh verified`, `sweep.sh feedback-gate` and `sweep.sh conflict-ack` as the verdict path
- **AND** SHALL NOT show a raw `curl` posting `agent.verified` or `agent.feedback`

### Requirement: Orchestrator skill reads the session through the event surface

The orchestrator skill SHALL instruct the orchestrator to follow the session by blocking on the broker's event cursor — the MCP `wait_for_events` tool or the bundled `sweep.sh events` helper, carrying the returned `last_seq` forward — rather than by periodically capturing and diffing pane contents, and SHALL explain why: a sampled capture can miss a prompt that is answered and replaced between two samples. It SHALL instruct the orchestrator to treat a `stalled` wave reported by those reads (or by `git paw status`) as a signal to inspect the session. It SHALL state that the in-process drive loop, when running, escalates every live permission prompt to the broker and approves none, and that the orchestrator relays each escalated prompt to the human and runs `sweep.sh approve <pane>` only on the human's explicit instruction. It SHALL state that the drive loop publishes a `[drive] heartbeat:` question after about 25 minutes without wave progress, naming the unmerged agents, their tips and phases and any unanswered verify-now, and SHALL instruct the orchestrator to act on the named agents (verify, give feedback or inspect them) without replying to the notice. It SHALL instruct the orchestrator, on a `[drive] loop exited:` question whose outcome is not `completed` while the session is still live, to re-run `git paw start --unattended` at the repository root, which re-attaches a drive loop to the live session without relaunching it.

#### Scenario: Skill teaches re-attaching the drive loop after a heartbeat exit

- **WHEN** the orchestrator skill's monitoring section is inspected
- **THEN** it SHALL instruct re-running `git paw start --unattended` after a `[drive] loop exited:` question whose outcome is not `completed`, to re-attach a drive loop to the live session
- **AND** it SHALL NOT say that the drive loop exits on its heartbeat

#### Scenario: Skill acts on a heartbeat notice

- **WHEN** the orchestrator skill's monitoring section is inspected
- **THEN** it SHALL name the `[drive] heartbeat:` question and say it lists unmerged agents and unanswered verify-now nudges
- **AND** SHALL instruct the orchestrator to verify, give feedback to or inspect each named agent, and SHALL say the notice needs no reply

#### Scenario: Skill teaches the cursor read

- **WHEN** the orchestrator skill's monitoring section is inspected
- **THEN** it SHALL name `wait_for_events` or `sweep.sh events` and the carried-forward cursor
- **AND** SHALL NOT instruct a fixed-interval pane-capture diff as the primary way to detect events

#### Scenario: Skill acts on a stalled wave

- **WHEN** the monitoring section is inspected
- **THEN** it SHALL instruct the orchestrator to investigate when the wave is reported stalled

#### Scenario: Skill relays escalated prompts read from events

- **WHEN** the monitoring section is inspected
- **THEN** it SHALL state that the drive loop escalates permission prompts and approves none
- **AND** SHALL instruct the orchestrator to relay each escalated prompt to the human and to run `sweep.sh approve` only on the human's explicit instruction

### Requirement: Supervisor skill — budget guardrail

The embedded orchestrator skill SHALL carry a budget step telling the driving agent: before new
work, compare `usage_total.tokens` from `git paw status --json`, plus a running total of removed
workers' noted `usage`, with `budget_max_tokens`; on a breach, stop dispatching and report to the
operator; treat `null` usage as unknown, not zero; never stop or kill a worker for the budget.

#### Scenario: The rendered skill carries the budget step

- **WHEN** the supervisor skill is rendered for any consumer project
- **THEN** it SHALL contain the budget step: read usage from `git paw status --json`, keep a running total of removed workers' usage, stop dispatching on a breach, report to the operator, unknown is not zero, never kill a worker

Test: `tests/orchestrator_budget_skill_content.rs::the_rendered_skill_carries_the_budget_step`

### Requirement: The budget step is vendor-agnostic

The supervisor skill's budget step SHALL name no specific agent CLI, vendor or model.

#### Scenario: The budget step is vendor-agnostic

- **WHEN** the budget step is inspected by the agnostic-asset audit
- **THEN** it SHALL contain no agent CLI product name, vendor name or model name

Test: `tests/orchestrator_budget_skill_content.rs::the_budget_step_is_vendor_agnostic`

### Requirement: Orchestrator skill confirms a merge landed before archiving

The orchestrator skill's merge orchestration SHALL, for each branch `git paw finish` reports as integrated, check that the branch tip is an ancestor of the target (`git merge-base --is-ancestor <tip> refs/heads/<target>`) before archiving a spec or publishing `agent.advanced-main`; run the spec archive only after that check; re-run `{{TEST_COMMAND}}` after any archive step that writes to the tracked tree; and forbid piping a must-succeed step. Wording SHALL stay project-agnostic: no hardcoded target or agent branch names.

#### Scenario: Ancestor check precedes archive and publish

- **WHEN** the rendered orchestrator skill's "Merge orchestration" section is inspected
- **THEN** it contains `git merge-base --is-ancestor`
- **AND** that check appears after the `git paw finish` step, before the archive step and before the `advanced-main` publish
- **AND** it says a failed check means the merge did not land: archive nothing, publish nothing

Test: `tests/orchestrator_skill_content.rs::merge_landing_is_checked_before_archive_and_publish`

#### Scenario: An archive writing the tracked tree re-runs the tests

- **WHEN** the same section is inspected
- **THEN** it instructs re-running `{{TEST_COMMAND}}` after any archive step that writes to the tracked tree

Test: `tests/orchestrator_skill_content.rs::an_archive_writing_the_tracked_tree_reruns_the_tests`

#### Scenario: Must-succeed steps are not piped

- **WHEN** the same section is inspected
- **THEN** it states that a must-succeed git or test step is never piped, because a pipeline's exit status is its last stage's

Test: `tests/orchestrator_skill_content.rs::must_succeed_steps_are_never_piped`

#### Scenario: Merge-landing steps stay project-agnostic

- **WHEN** the rendered orchestrator skill is audited by `tests/lang_agnostic_skill_audit.rs`
- **THEN** the audit passes and the new steps name no stack-specific command
- **AND** the merge loop's commands name no literal target branch (such as `main`) or agent-branch prefix (such as `feat/`)

Test: `tests/lang_agnostic_skill_audit.rs::exported_orchestrator_skill_passes_the_audit_for_every_backend`, `tests/orchestrator_skill_content.rs::merge_loop_names_no_literal_branch`

### Requirement: The cli-setup skill is not overridable

The bundled `cli-setup` skill SHALL NOT be overridable, because it carries the consent rules for writing an agent CLI's permission settings: `resolve("cli-setup", …)` SHALL skip the repository and user levels and return the embedded default. An override directory named `cli-setup` at either level SHALL be ignored, neither read nor validated, so a broken one cannot fail resolution, and is reported by `git paw doctor` (*Doctor reports where each bundled skill resolves from*).

#### Scenario: The cli-setup skill ignores overrides

- **GIVEN** a repository override at `<main>/.agents/skills/cli-setup/SKILL.md` and a user override at `<config_dir>/git-paw/agent-skills/cli-setup/SKILL.md`
- **WHEN** `skills::resolve("cli-setup", repo_root)` is called
- **THEN** the result SHALL have `source = Source::Embedded` and the embedded content
- **AND** `origin_path` SHALL be `None`

#### Scenario: A broken cli-setup override does not fail resolution

- **GIVEN** a repository override at `<main>/.agents/skills/cli-setup/SKILL.md` whose frontmatter is invalid
- **WHEN** `skills::resolve("cli-setup", repo_root)` is called
- **THEN** the result SHALL be `Ok` with `source = Source::Embedded`

### Requirement: Production callers resolve skills through the real search roots

The system SHALL resolve every skill it renders, installs, injects, exports or serves through `skills::resolve(skill_name, repo_root)` with the repository root, so the user level is always consulted: on every launch path, in the `.git-paw/skills/` export, in MCP `get_skill` and in `git paw doctor`. Only `src/skills.rs` and tests SHALL call the explicit-roots `skills::resolve_from` or construct a `SkillRoots`, and a source audit SHALL fail the suite on any other production use.

#### Scenario: A user override reaches the agent launched by start

- **GIVEN** `HOME` points at a temporary directory whose platform config directory holds `git-paw/agent-skills/coordination/SKILL.md` with the body `USER-OVERRIDE-MARKER`, and `XDG_CONFIG_HOME` is unset
- **AND** a repository with the broker enabled and no repository override
- **WHEN** `git paw start` launches an agent
- **THEN** that agent's managed `AGENTS.md` block SHALL contain `USER-OVERRIDE-MARKER`

#### Scenario: A user override reaches the agent added by add

- **GIVEN** the same user override and a running session
- **WHEN** `git paw add` adds an agent
- **THEN** the added agent's managed `AGENTS.md` block SHALL contain `USER-OVERRIDE-MARKER`

#### Scenario: A bypass of the production entry point fails the suite

- **GIVEN** a production source file other than `src/skills.rs` that calls `resolve_from` or constructs a `SkillRoots` outside test code
- **WHEN** the source audit runs
- **THEN** it SHALL fail naming that file

### Requirement: Bundled skill text carries the agent's own CLI fragment

The system SHALL render per-CLI content into bundled templates through fragments: a package MAY register one per CLI family and slot at `assets/cli/<family>/{skill,boot}.md` (`<family>` is the family's config name), and a template SHALL include the selected one through `{{CLI_NOTES}}` (skill slot) or `{{CLI_BOOT_NOTES}}` (boot slot). A package using a CLI placeholder SHALL register a vendor-free `generic` fragment for that slot.

#### Scenario: A Claude-family agent gets the Claude fragment

- **GIVEN** an agent whose resolved CLI profile has family `claude`
- **WHEN** its coordination skill is rendered
- **THEN** the rendered text SHALL contain the `claude` skill fragment
- **AND** SHALL NOT contain another family's fragment

Test: `skills::tests::a_claude_family_agent_gets_the_claude_fragment`

#### Scenario: Agents on different CLIs in one session get different fragments

- **GIVEN** one session with an agent on a `claude`-family CLI and an agent on an unrecognised CLI
- **WHEN** both agents' managed blocks are generated
- **THEN** the first SHALL carry the `claude` fragment and the second the `generic` fragment

Test: `tests/per_cli_fragment_sidecar_e2e.rs::agents_on_different_clis_in_one_session_get_different_fragments`

### Requirement: The CLI fragment is selected from the agent's resolved CLI family

The system SHALL select a fragment by a pure function of the slot and the family of the agent's resolved CLI profile (`cli-provider`): the family's fragment when the package registers one, otherwise the `generic` fragment. A custom `[clis.<name>]` CLI SHALL use the family its resolved profile carries. Rendering code SHALL NOT match CLI or family names. A render with no agent CLI (the repository-root install, MCP `get_skill`) SHALL use `generic`.

#### Scenario: An unrecognised CLI gets the generic fragment

- **GIVEN** an agent whose resolved CLI profile has family `generic`
- **WHEN** its coordination skill is rendered
- **THEN** the rendered text SHALL contain the `generic` skill fragment

Test: `skills::tests::an_unrecognised_cli_gets_the_generic_fragment`

#### Scenario: A custom variant inherits its declared family

- **GIVEN** a `[clis.<name>]` entry declaring `family = "claude"`
- **WHEN** an agent using that CLI has its coordination skill rendered
- **THEN** the rendered text SHALL contain the `claude` skill fragment

Test: `skills::tests::a_custom_variant_inherits_its_declared_family`

#### Scenario: A family without a fragment falls back to generic

- **GIVEN** an agent whose family has no registered fragment for the skill slot
- **WHEN** its coordination skill is rendered
- **THEN** the rendered text SHALL contain the `generic` skill fragment

Test: `skills::tests::a_family_without_a_fragment_falls_back_to_generic`, `skills::tests::select_fragment_table`

#### Scenario: A render with no agent uses generic

- **WHEN** the coordination skill is rendered for the repository root or served by MCP `get_skill`
- **THEN** the rendered text SHALL contain the `generic` skill fragment

Test: `skills::tests::a_root_render_uses_the_generic_fragment`, `mcp::tools::project::tests::get_skill_renders_the_generic_cli_fragment`

### Requirement: Compact mechanism for the agent's own CLI

The coordination skill SHALL state the compact / clear mechanism for the agent's own CLI, from its family's skill fragment, not a table of CLIs. The `claude` fragment SHALL name `/compact` and `/clear`; the `codex` fragment `/compact`, `/clear` and `/new`; the vendor-free `generic` fragment SHALL point at the CLI's `/compact`, `/save`, or `/reset` equivalent. No bundled text SHALL contain a name one project chose for its own `[clis.<name>]` entry (such as `claude-oss`).

#### Scenario: Claude-family agent sees its slash commands

- **GIVEN** an agent whose resolved CLI profile has family `claude`
- **WHEN** the context-budget section of its rendered coordination skill is read
- **THEN** it SHALL name `/compact` and `/clear` as that agent's compact and clear commands

Test: `skills::tests::claude_family_agent_sees_its_slash_commands`

#### Scenario: Codex-family agent sees its slash commands

- **GIVEN** an agent whose resolved CLI profile has family `codex`
- **WHEN** the context-budget section of its rendered coordination skill is read
- **THEN** it SHALL name `/compact`, `/clear` and `/new` as that agent's compact, clear and new-chat commands

Test: `skills::tests::codex_family_agent_sees_its_slash_commands`

#### Scenario: Generic fallback points users at their CLI's equivalent

- **GIVEN** an agent on a CLI whose family has no skill fragment
- **WHEN** the context-budget section of its rendered coordination skill is read
- **THEN** it SHALL direct the agent to look for the CLI's `/compact`, `/save`, or `/reset` equivalent

Test: `skills::tests::generic_fallback_points_users_at_their_clis_equivalent`

#### Scenario: No custom variant is named

- **WHEN** the bundled coordination skill and all its fragments are inspected
- **THEN** none SHALL contain `claude-oss`

Test: `tests/coordination_helper_only_skill_content.rs::coordination_skill_carries_no_git_paw_history_or_variant_names`

### Requirement: The orchestrator package carries the audit gates as references

The orchestrator package SHALL carry the spec-audit, doc-audit and security-audit gate procedures as references `references/gates/spec-audit.md`, `references/gates/doc-audit.md` and `references/gates/security-audit.md`, moved out of `SKILL.md` rather than copied. The spec-audit reference SHALL carry the Spec Audit Procedure with its governance-verification sub-step. References SHALL be rendered with the same placeholder set as `SKILL.md`.

#### Scenario: The three audit references exist and are rendered

- **WHEN** the orchestrator package is rendered with a configured `spec_validate_command`
- **THEN** `references/gates/spec-audit.md`, `references/gates/doc-audit.md` and `references/gates/security-audit.md` SHALL be present
- **AND** the spec-audit reference SHALL contain the rendered spec-validate command

Test: `tests/orchestrator_skill_content.rs::the_three_audit_references_exist_and_are_rendered`

#### Scenario: Gate content is moved, not duplicated

- **WHEN** the rendered orchestrator `SKILL.md` is inspected
- **THEN** it SHALL NOT contain the Spec Audit Procedure body or the doc-audit surface list

Test: `tests/orchestrator_skill_content.rs::gate_content_is_moved_not_duplicated`
Test: `tests/orchestrator_skill_content.rs::every_pre_move_gate_sentence_survives_in_the_package`

### Requirement: A moved cross-reference names its reference path

Gate text SHALL move verbatim, except a cross-reference that no longer resolves once moved, which SHALL name the installed reference path instead.

#### Scenario: A moved cross-reference names the reference path

- **WHEN** the doc-audit reference's pointer to the Spec Audit Procedure is inspected
- **THEN** it SHALL name `.git-paw/skills/orchestrator/references/gates/spec-audit.md` rather than "below"
- **AND** every other pre-move gate sentence SHALL ship unchanged

Test: `tests/orchestrator_skill_content.rs::every_pre_move_gate_sentence_survives_in_the_package`

### Requirement: Each audit-gate reference is self-contained

Each audit-gate reference SHALL read correctly with no other context: it SHALL state the inputs the gate needs (the re-resolved branch tip, the merge-base diff, the change id, and the gate's rendered tooling command or `(not configured)`), the rule to run that command bare and read its exit status without piping it, the procedure, and the finding format with the gate's bracketed prefix. It SHALL state that a delegated reader publishes nothing and returns only its verdict.

#### Scenario: Each reference is self-contained

- **WHEN** any audit-gate reference is read on its own
- **THEN** it SHALL state that the gate runs against the re-resolved branch tip, that change contribution is diffed against the merge-base, and the bracketed prefix its findings use

Test: `tests/orchestrator_skill_content.rs::each_reference_is_self_contained`

#### Scenario: Each reference restates the bare-command rule

- **WHEN** any audit-gate reference is read on its own
- **THEN** it SHALL instruct running the gate's tooling command bare and reading its exit status directly
- **AND** SHALL forbid piping that command into another command

Test: `tests/orchestrator_skill_content.rs::each_reference_restates_the_bare_command_rule`

### Requirement: The orchestrator Workflow points each audit gate at its reference

The orchestrator `SKILL.md` SHALL keep the testing and regression gates inline and SHALL keep one Workflow step per audit gate, in the five-gate order, that states the gate's purpose, names its reference by the repository-root-relative path where the package is installed, and instructs reading that reference before running the gate.

#### Scenario: Testing and regression stay inline

- **WHEN** the rendered orchestrator `SKILL.md` is inspected
- **THEN** it SHALL contain the testing and regression-analysis gate procedures

Test: `tests/orchestrator_skill_content.rs::testing_and_regression_stay_inline`

#### Scenario: Each audit gate step names its installed reference

- **WHEN** the rendered orchestrator `SKILL.md` is inspected
- **THEN** it SHALL contain one Workflow step per audit gate naming `.git-paw/skills/orchestrator/references/gates/<gate>.md` for that gate
- **AND** each step SHALL instruct reading the reference before running the gate

Test: `tests/orchestrator_skill_content.rs::each_audit_gate_step_names_its_installed_reference`

#### Scenario: A headless hand-off that reads SKILL.md reaches the gates

- **GIVEN** an unattended merge hand-off whose stdin names `.git-paw/skills/orchestrator/SKILL.md` and asks for the branch to be verified against every gate
- **WHEN** the one-shot follows that `SKILL.md`
- **THEN** each audit gate step SHALL lead it to an installed reference path that exists at the repository root

Test: `tests/cli_init_orchestrator_export.rs::a_headless_hand_off_that_reads_skill_md_reaches_the_gates`

### Requirement: The orchestrator skill delegates audit gates through a compressed-verdict contract

The orchestrator `SKILL.md` SHALL include a delegation section stating that, when its CLI can run isolated subagents and after testing and regression pass, the three audit gates MAY run concurrently, each in an isolated context given only its reference plus the branch, re-resolved tip and change id. Each SHALL return a compressed verdict — gate name, `pass` or `fail`, one line per finding as `[<gate prefix>] <location>: <issue>` — and no raw tool output.

#### Scenario: The delegation section defines the verdict shape

- **WHEN** the rendered orchestrator `SKILL.md` is inspected
- **THEN** its delegation section SHALL define a verdict of gate name, `pass`/`fail`, and one-line findings carrying the gate's bracketed prefix
- **AND** SHALL state that delegated gates return no raw tool output

Test: `tests/orchestrator_skill_content.rs::the_delegation_section_defines_the_verdict_shape`

#### Scenario: Delegation follows testing and regression

- **WHEN** the delegation section is inspected
- **THEN** it SHALL state that the audit gates are delegated only after the testing and regression gates have passed

Test: `tests/orchestrator_skill_content.rs::delegation_follows_testing_and_regression`

### Requirement: Only the orchestrator publishes verdicts for delegated gates

The delegation section SHALL state that a delegated gate never publishes, and that the orchestrator itself publishes `agent.verified` only when testing and regression passed and all three audit verdicts are `pass`, otherwise one `feedback-gate` call per finding.

#### Scenario: Only the orchestrator publishes

- **WHEN** the delegation section is inspected
- **THEN** it SHALL state that a delegated gate never publishes `agent.verified` or `agent.feedback`
- **AND** that `agent.verified` follows only when testing, regression and all three audit verdicts pass

Test: `tests/orchestrator_skill_content.rs::only_the_orchestrator_publishes`

### Requirement: Delegation degrades to inline gates

The delegation section SHALL instruct an orchestrator whose CLI cannot run isolated subagents to read each reference and run the gate inline. It MAY direct broad read-only exploration to an isolated read-only subagent that returns a map rather than file contents.

#### Scenario: Inline fallback without subagents

- **WHEN** the delegation section is inspected
- **THEN** it SHALL instruct an orchestrator whose CLI cannot run isolated subagents to read each reference and run the gate inline

Test: `tests/orchestrator_skill_content.rs::inline_fallback_without_subagents`

### Requirement: The delegation section names no vendor

The delegation section SHALL name no vendor product, model, or persona file format or path.

#### Scenario: The delegation section is vendor-neutral

- **WHEN** the delegation section is audited
- **THEN** it SHALL contain no vendor product name, model name, or vendor persona path

Test: `tests/orchestrator_skill_content.rs::the_delegation_section_is_vendor_neutral`

### Requirement: Orchestrator skill content requirements are satisfied package-wide

Any requirement that the orchestrator (formerly supervisor) skill include, contain or enumerate content SHALL be satisfied by the rendered orchestrator package as a whole — its `SKILL.md` followed by every reference that `SKILL.md` names — so content moved into a reference continues to satisfy the requirement that pinned it.

#### Scenario: A moved section still satisfies its requirement

- **GIVEN** the requirement that the orchestrator skill include a "Spec Audit Procedure" section
- **WHEN** its covering test renders the orchestrator package
- **THEN** the procedure SHALL be found in `references/gates/spec-audit.md`
- **AND** the requirement SHALL be satisfied

Test: `tests/orchestrator_skill_content.rs::a_moved_section_still_satisfies_its_requirement`

### Requirement: The orchestrator Baseline step installs dependencies before recording

The orchestrator `SKILL.md` Baseline step SHALL instruct the orchestrator, before recording the baseline, to ensure the checkout it runs the gate commands in (the root checkout or the verify worktree) has the project's dependencies installed the way the project's own setup or its `on_create` hook installs them, and, when the baseline fails for missing dependencies, to install them and re-run rather than record a red baseline. It SHALL name no package manager.

#### Scenario: The Baseline step prepares the checkout first

- **WHEN** the rendered orchestrator `SKILL.md` Baseline step is inspected
- **THEN** it SHALL instruct ensuring the root checkout or verify worktree has the project's dependencies installed, as the project's own setup or `on_create` hook does, before recording the baseline

Test: `tests/orchestrator_skill_content.rs::the_baseline_step_prepares_the_checkout_first`

#### Scenario: A baseline that fails for missing dependencies is not recorded

- **WHEN** the rendered orchestrator `SKILL.md` Baseline step is inspected
- **THEN** it SHALL instruct installing the missing dependencies and re-running the baseline when it fails for missing dependencies
- **AND** SHALL forbid recording that failing run as the baseline

Test: `tests/orchestrator_skill_content.rs::a_baseline_that_fails_for_missing_dependencies_is_not_recorded`

#### Scenario: The Baseline instruction names no package manager

- **WHEN** the Baseline step is audited
- **THEN** it SHALL contain no package-manager or build-tool command
- **AND** the rendered orchestrator package SHALL pass the no-language-leak audit

Test: `tests/orchestrator_skill_content.rs::the_baseline_instruction_names_no_package_manager`
Test: `tests/lang_agnostic_skill_audit.rs::audit_covers_every_registered_package_text_file`

### Requirement: A self-hosted session runs the binary built from the branch under test

The orchestrator `SKILL.md` SHALL state that when the repository being orchestrated is the source of the git-paw that runs the session (a self-hosted or dogfood session), the session SHALL run the git-paw built from the branch under test, not a previously installed copy, because a stale binary silently brings back bugs the branch has already fixed. The instruction SHALL name no build tool or build command.

#### Scenario: A self-hosted session checks the binary it runs

- **WHEN** the rendered orchestrator `SKILL.md` is inspected
- **THEN** it SHALL instruct the orchestrator, in a self-hosted session, to confirm at bootstrap that the `git paw` the session runs is the build from the branch under test rather than an installed copy
- **AND** SHALL give the reason that a stale binary silently re-introduces bugs the branch has fixed

Test: `tests/orchestrator_skill_content.rs::a_self_hosted_session_checks_the_binary_it_runs`

#### Scenario: A stale binary is raised before work is driven

- **WHEN** the rendered orchestrator `SKILL.md` is inspected
- **THEN** it SHALL instruct the orchestrator, when the session runs a binary not built from the branch under test, to tell the human to rebuild with the project's own build and run the session on that build before it drives any agent

Test: `tests/orchestrator_skill_content.rs::a_stale_binary_is_raised_before_work_is_driven`

#### Scenario: The instruction names no build command

- **WHEN** the self-hosted-session instruction is audited
- **THEN** it SHALL contain no build-tool, package-manager or build-recipe command
- **AND** the rendered orchestrator package SHALL pass the no-language-leak audit

Test: `tests/orchestrator_skill_content.rs::the_self_hosted_instruction_names_no_build_command`
Test: `tests/lang_agnostic_skill_audit.rs::audit_covers_every_registered_package_text_file`

### Requirement: The orchestrator delegates to delegate profiles first

The orchestrator skill's delegation section SHALL direct delegated work to a configured delegate profile whose role skill matches it. Only when none is configured SHALL it use the CLI's own isolated subagents, and only when neither is available SHALL it run the gate inline.

#### Scenario: Delegate profiles come first

- **WHEN** the rendered orchestrator skill's delegation section is read
- **THEN** it SHALL name `git paw delegate --list`
- **AND** it SHALL order the mechanisms as delegate profile, then the CLI's own isolated subagents, then inline

### Requirement: A delegate profile counts as an isolated subagent

A configured delegate profile SHALL satisfy the isolated-subagent condition of *The orchestrator skill delegates audit gates through a compressed-verdict contract* and *Delegation degrades to inline gates*, whatever the orchestrator's own CLI supports, so an orchestrator whose CLI has no subagents still delegates when a matching delegate profile exists.

#### Scenario: A delegate profile is used when the CLI has no subagents

- **GIVEN** an orchestrator whose CLI cannot run isolated subagents and a configured delegate profile whose role skill is `spec-auditor`
- **WHEN** the rendered delegation section is read
- **THEN** it SHALL direct the spec audit to that delegate profile and SHALL NOT direct the orchestrator to run it inline

### Requirement: The delegation section maps work to delegate roles

The delegation section SHALL tell the orchestrator to list delegate profiles with `git paw delegate --list`, to run each audit gate through a delegate profile whose role skill is that gate's auditor (`spec-auditor`, `doc-auditor`, `security-auditor`) and broad read-only exploration through one whose role skill is `explorer`, passing the branch, the re-resolved tip and the change id in the task (`git paw delegate <name> --task …`).

#### Scenario: Gates map to auditor roles

- **WHEN** the delegation section is read
- **THEN** it SHALL map the spec, doc and security audit gates to the `spec-auditor`, `doc-auditor` and `security-auditor` role skills, and exploration to `explorer`

### Requirement: Publishing stays with the orchestrator when it delegates

The delegation section SHALL state that at most four read-only delegates run at once and that a delegate's stdout is its verdict or map, and SHALL keep stating, as *Only the orchestrator publishes verdicts for delegated gates* requires, that delegates never publish and the orchestrator alone publishes `agent.verified` or one `feedback-gate` per finding.

#### Scenario: Publishing stays with the orchestrator

- **WHEN** the delegation section is read
- **THEN** it SHALL state that at most four read-only delegates run at once and that delegates never publish
- **AND** it SHALL state that the orchestrator publishes the verdict

### Requirement: The supervisor skill name is a deprecated alias

Until v1.0.0, resolving a skill by the name `supervisor` — through `skills::resolve`, the MCP `get_skill` tool, or a user override stored as `supervisor.md` — SHALL keep returning the orchestrator skill exactly as before, and SHALL print one deprecation warning through the shared helper naming `supervisor`, its removal in v1.0.0 and `orchestrator`. Resolving by `orchestrator` SHALL NOT warn. Over MCP the warning SHALL go to the server's stderr and the JSON-RPC stream SHALL be unchanged.

#### Scenario: The old name warns and still works

- **GIVEN** an MCP client
- **WHEN** it calls `get_skill` with the name `supervisor`
- **THEN** the result SHALL be the rendered orchestrator skill
- **AND** the server's stderr SHALL carry one deprecation warning naming `supervisor` and `orchestrator`

#### Scenario: The canonical name does not warn

- **WHEN** a skill is resolved by the name `orchestrator`
- **THEN** no deprecation warning SHALL be emitted

#### Scenario: A legacy override file warns

- **GIVEN** a user override at `<config_dir>/git-paw/agent-skills/supervisor.md` and none at `orchestrator.md`
- **WHEN** the orchestrator skill is resolved
- **THEN** the override's content SHALL be returned
- **AND** one deprecation warning SHALL name the `supervisor.md` override and `orchestrator.md`

### Requirement: Coordination skill — a frozen branch takes no commits

The coordination skill SHALL tell the coding agent that an `orchestrator.freeze` message, or a commit refused because the branch is under verification, means its branch is frozen. It SHALL NOT commit, amend, rebase or reset while frozen, and SHALL wait for `agent.verified` or `agent.feedback`.

#### Scenario: Skill explains the freeze

- **WHEN** the embedded coordination skill is inspected
- **THEN** it names `orchestrator.freeze`, forbids commits, amends, rebases and resets while frozen, and names the two verdicts that lift it

### Requirement: Orchestrator tmux commands are not shadowed by shell aliases

Every `tmux` command the embedded orchestrator skill or `docs/src/user-guide/supervisor.md` tells the reader to run SHALL be written `command tmux …`, so a shell alias or function named `tmux` cannot replace it. Each SHALL say once, in one sentence, why the prefix is there. The skill's sentence SHALL name no agent CLI.

#### Scenario: The skill's tmux commands carry the prefix

- **WHEN** the orchestrator skill is rendered
- **THEN** every code-block line and inline command that invokes `tmux` SHALL begin `command tmux`
- **AND** the skill SHALL state that the prefix bypasses a shell alias or function named `tmux`

Test: `tests/orchestrator_skill_content.rs::tmux_commands_bypass_shell_aliases`

#### Scenario: A shadowed tmux still resolves the pane

- **GIVEN** an orchestrator shell where `tmux` is an alias or function that does not run tmux as typed (as oh-my-zsh's `tmux` plugin defines)
- **WHEN** the orchestrator runs the skill's pane-resolution command
- **THEN** the command SHALL reach the tmux binary and print the pane's working directory

Test: manual check recorded in `tasks.md` (an interactive zsh with the alias defined)

### Requirement: The approve step names an ask rule for the orchestrator session

The orchestrator skill's "Who decides a permission prompt" section and the supervisor guide's approve section SHALL say: if the orchestrator's own CLI refuses or stalls a `sweep.sh approve` the human sanctioned, the remedy is an ask rule for `sweep.sh approve` in the orchestrator session's settings (as `git paw setup-cli` writes), so the CLI asks the human. They SHALL NOT suggest an allow rule.

#### Scenario: The skill names the ask-rule remedy

- **WHEN** the orchestrator skill's permission-prompt section is inspected
- **THEN** it SHALL say that the orchestrator's own CLI may refuse or stall a sanctioned `sweep.sh approve`
- **AND** it SHALL name an ask rule for `sweep.sh approve` as the remedy and name no agent CLI

Test: `tests/orchestrator_skill_content.rs::approve_step_names_an_ask_rule_not_an_allow_rule`

#### Scenario: Neither text suggests allowing approve

- **WHEN** the skill section and `docs/src/user-guide/supervisor.md`'s "The explicit approve action" are inspected
- **THEN** neither SHALL suggest an allow rule, or any rule that lets `sweep.sh approve` run without asking

Test: `tests/orchestrator_skill_content.rs::approve_step_names_an_ask_rule_not_an_allow_rule`, `tests/docs_dogfood_notes.rs::supervisor_guide_names_the_approve_ask_rule`

### Requirement: A stopped empty session is replaced by a launch, not purged

The orchestrator skill and the session-lifecycle guide SHALL say that a stopped session recording no agents needs no `git paw purge`: running `git paw start` with a launch selection (`--specs`, `--branches`, `--from-all-specs`) replaces it. The guide SHALL add that this avoids a destructive command an agent's own permission check may refuse.

#### Scenario: The skill launches over a stopped empty session

- **WHEN** the orchestrator skill is inspected
- **THEN** it SHALL tell the orchestrator to replace a stopped session that records no agents by running `git paw start` with its selection, and SHALL NOT tell it to purge that session first

Test: `tests/orchestrator_skill_content.rs::a_stopped_empty_session_is_replaced_not_purged`

#### Scenario: The guide gives the way past a refused purge

- **WHEN** the "Refilling an emptied session" section of `docs/src/user-guide/session-lifecycle.md` is inspected
- **THEN** it SHALL state that `git paw start --specs …` replaces a stopped empty session without `purge`, for when an agent's permission check refuses `git paw purge --force`

Test: `tests/docs_dogfood_notes.rs::session_lifecycle_replaces_a_stopped_empty_session_without_purge`

### Requirement: A kept branch after remove is read as a merge that did not land

The orchestrator skill's merge loop and the session-lifecycle guide's `git paw remove` section SHALL say that a `Kept branch <name> at <sha> (… not in <branch>)` line for a branch believed merged means its tip is not on the branch the line names (its base or the default branch). The orchestrator SHALL treat that branch as not landed until it lands.

#### Scenario: The skill treats a kept branch as not landed

- **WHEN** the orchestrator skill's merge loop is inspected
- **THEN** it SHALL say that a `Kept branch` line from `git paw remove` means the branch did not land
- **AND** it SHALL tell the orchestrator to archive and publish nothing for that branch until it lands
- **AND** it SHALL read a kept line saying the merge state could not be determined the same way

Test: `tests/orchestrator_skill_content.rs::a_kept_branch_on_remove_means_the_merge_did_not_land`

#### Scenario: The guide explains the kept line as a signal

- **WHEN** the branch-safety step of `git paw remove` in `docs/src/user-guide/session-lifecycle.md` is inspected
- **THEN** it SHALL say that a `Kept branch` line for a branch you believed merged means the merge did not land, or that the worker committed after it

Test: `tests/docs_dogfood_notes.rs::session_lifecycle_reads_a_kept_branch_as_not_landed`

### Requirement: Coordination skill — poll the inbox before each commit

The coordination skill SHALL instruct the coding agent to poll its broker inbox, and act on any `agent.feedback` or `orchestrator.freeze` it finds, before every commit, so orchestrator instructions are read before the work they affect is committed.

#### Scenario: Skill orders poll before commit

- **WHEN** the embedded coordination skill's commit guidance is inspected
- **THEN** it instructs the agent to run the helper's `poll` before each `git commit` and to handle feedback and freeze messages first

### Requirement: Orchestrator skill merges a Spec Kit [P] provider first

The orchestrator skill's merge sequencing SHALL say that a Spec Kit `[P]` task whose component another task of the same phase uses, as the task descriptions or `plan.md` show, is verified and merged first, followed by `agent.advanced-main`. It SHALL say that `[P]` tasks with no such dependency keep the existing order. Wording SHALL stay project-agnostic.

#### Scenario: The merge sequencing names the provider-first rule

- **WHEN** the rendered orchestrator skill's merge sequencing guidance is inspected
- **THEN** it names Spec Kit `[P]` tasks and says a provider that another task of the phase uses, as `plan.md` or the task descriptions show, merges first
- **AND** it says `agent.advanced-main` follows that merge so the consumer can use the provider
- **AND** it contains no project-specific task id, component name or branch name

Test: `tests/orchestrator_skill_content.rs::merge_sequencing_merges_a_spec_kit_p_provider_first`

#### Scenario: Independent [P] tasks keep the existing order

- **WHEN** the same guidance is inspected
- **THEN** it says `[P]` tasks with no dependency shown in the tasks or the plan stay independent and follow the existing merge order

Test: `tests/orchestrator_skill_content.rs::independent_p_tasks_keep_the_existing_merge_order`

### Requirement: Coordination skill sections agree on the done signal

Every section of the embedded coordination skill that describes what the agent publishes SHALL agree with the stand-by protocol: after the final commit the agent publishes `agent.artifact { status: "done" }` once, code changes included. No section SHALL call that publish optional, needed only for exports or code-less work, or replaced by the hook's `committed` events.

#### Scenario: The automatic-publishing section names the done signal

- **WHEN** the coordination skill's section on automatic status publishing is inspected
- **THEN** its list of cases where the agent publishes manually SHALL include `agent.artifact { status: "done" }` once after the final commit

Test: `skills::tests::coordination_skill_automatic_publishing_names_done_signal`

#### Scenario: No section calls the done artifact optional

- **WHEN** the whole coordination skill is inspected
- **THEN** no section SHALL describe publishing `agent.artifact` with `status: "done"` as optional or as needed only for exports
- **AND** the exports option SHALL be described as an addition to the done publish, not a reason for it

Test: `skills::tests::coordination_skill_never_calls_done_optional`

#### Scenario: Boot block and skill give the same done instruction

- **WHEN** the rendered boot block's DONE section and the coordination skill's stand-by protocol are compared
- **THEN** both SHALL tell the agent to publish `done` once after its final commit, code changes included

Test: `skills::tests::boot_block_and_coordination_skill_agree_on_done`

### Requirement: The orchestrator ends a session without purge

The orchestrator skill and the session-lifecycle guide SHALL say how to end a finished session without `git paw purge`: `git paw stop`, then `git paw remove <branch>` for each agent, then `git paw forget`. The skill SHALL tell the orchestrator not to run `purge` or add `--force` to `remove`, and to report to the operator when `remove` refuses a worktree with uncommitted changes.

#### Scenario: The skill ends a session with stop, remove and forget

- **WHEN** the orchestrator skill is inspected
- **THEN** it SHALL name `git paw stop`, `git paw remove <branch>` and `git paw forget`, in that order, as the way to end a finished session
- **AND** it SHALL NOT tell the orchestrator to run `git paw purge` for that

#### Scenario: The skill hands a refused remove to the operator

- **WHEN** the orchestrator skill's session-ending step is inspected
- **THEN** it SHALL say that when `git paw remove` refuses because of uncommitted changes, the orchestrator reports the branch to the operator and does not use `--force` or `purge`

#### Scenario: The guide names forget for an emptied stopped session

- **WHEN** the "Refilling an emptied session" section of `docs/src/user-guide/session-lifecycle.md` is inspected
- **THEN** it SHALL state that `git paw forget` drops a stopped session that records no agents when no new wave follows, and that it keeps every worktree and branch
