# AGENTS.md — git-paw

## Project Overview

**git-paw** (Parallel AI Worktrees) is a headless Rust CLI that lands the branches agents built: it forecasts collisions, orders branches, rebases each onto its target, gates the rebased commit once, then fast-forwards the target or pushes and follows one request per branch. It also provisions worktrees and runs named checks. It starts no agents (they return, vendor-neutral, in v0.25.0) and is driven by one config file, version 3.

Repository: `bearicorn/git-paw`
Crate: `git-paw`
Binary: `git-paw` (invokable as `git paw` via git subcommand convention)

## General Workflow

This project follows a spec-driven development approach where all changes must be defined in OpenSpec format before implementation. The AGENTS.md file describes the general workflow and standards that apply to all changes, regardless of specific features.

## Behavioral Guidelines

Behavioral guidelines to reduce common LLM coding mistakes. Merge with the project-specific instructions above and below as needed.

**Tradeoff:** these guidelines bias toward caution over speed. For trivial tasks, use judgment.

### 1. Think Before Coding

Don't assume. Don't hide confusion. Surface tradeoffs. Before implementing:

- State your assumptions explicitly. If uncertain, ask.
- If multiple interpretations exist, present them — don't pick silently.
- If a simpler approach exists, say so. Push back when warranted.
- If something is unclear, stop. Name what's confusing. Ask.

### 2. Simplicity First

Minimum code that solves the problem. Nothing speculative.

- No features beyond what was asked.
- No abstractions for single-use code.
- No "flexibility" or "configurability" that wasn't requested.
- No error handling for impossible scenarios.
- If you write 200 lines and it could be 50, rewrite it.

The test: "Would a senior engineer say this is overcomplicated?" If yes, simplify.

### 3. Surgical Changes

Touch only what you must. Clean up only your own mess. When editing existing code:

- Don't "improve" adjacent code, comments, or formatting.
- Don't refactor things that aren't broken.
- Match existing style, even if you'd do it differently.
- If you notice unrelated dead code, mention it — don't delete it.

When your changes create orphans:

- Remove imports/variables/functions that YOUR changes made unused.
- Don't remove pre-existing dead code unless asked.

The test: every changed line should trace directly to the user's request.

### 4. Goal-Driven Execution

Define success criteria. Loop until verified. Transform tasks into verifiable goals:

- "Add validation" → "write tests for invalid inputs, then make them pass"
- "Fix the bug" → "write a test that reproduces it, then make it pass"
- "Refactor X" → "ensure tests pass before and after"

For multi-step tasks, state a brief plan with a verification check per step:

```
1. [Step] → verify: [check]
2. [Step] → verify: [check]
3. [Step] → verify: [check]
```

Strong success criteria let you loop independently. Weak criteria ("make it work") require constant clarification.

These guidelines are working if: fewer unnecessary changes in diffs, fewer rewrites due to overcomplication, and clarifying questions come before implementation rather than after mistakes.

## Design Principles

Durable principles that govern this project.

### What git-paw writes into other projects stays project-agnostic

Everything git-paw writes into a consumer's repository or prints for its agents (the `git paw init`
template, the `help agents` page, the `AGENTS.md` line, the guard hooks, the host presets) MUST be
project-agnostic and vendor-neutral. A consumer's own conventions (its checks, branch names, commit
format) come from its config, never from git-paw's defaults. git-paw's OWN conventions
(Conventional Commits, cargo, just, OpenSpec) live only in this file, `cliff.toml` and the CI
config. Per-host behaviour is preset data (`presets/hosts/*.toml`) or a caveat in the docs, never a
branch in the code. The `export-agnosticism` skill (`.agents/skills/export-agnosticism/SKILL.md`)
has the checklist.

### A pure core behind ports

`src/core/` decides; it never runs a process, touches a file, reads the clock or the environment.
`src/app/` runs one use case per command through the ports in `src/ports.rs` (`Git`, `Files`,
`Procs`, `Store`, `Clock`, `Ask`), handed to it as an `Env`, and prints only through `Output`.
`src/adapters/` implements the ports and `src/cli/wire.rs` builds them, the one place that does.
`tests/architecture.rs` fails when `core/` or `app/` reaches outside. Every command from the config is an argument list, run without a shell.

### Nothing is lost

A command that rewrites history writes a journal first and puts things back on failure or a
signal; the target moves only by fast-forward; a force-push always carries a lease on the tip
git-paw last fetched; a remote branch git-paw didn't push is never replaced without a yes, and
commits the local branch lacks are never overwritten. A change that weakens one of these needs an
explicit decision in its proposal.

## Project Structure

| Path | Holds |
|------|-------|
| `src/main.rs`, `src/cli/` | Parsing (clap), exit codes, removed-command notices; `cli/wire.rs` builds the real adapters |
| `src/args.rs` | Each command's arguments (the clap `*Args` types), which `app/` takes as they are |
| `src/output.rs` | `Output`: text or one `--json` object, colour, control characters stripped from echoed text |
| `src/config/` | Config version 3: types, the three layers, templates, `config check` findings; `config/v2.rs` says what became of each v0.23.0 key, from `presets/v2-keys.toml` |
| `src/core/` | Pure decisions: landing plan and order, forecast, tick merges, request picking, verify classification, provisioning values |
| `src/app/` | One use case per command (`land/`, `verify`, `provision`, `status`, `clean`, `doctor`, `init`), records in the state store, worktree setup, guards |
| `src/ports.rs`, `src/adapters/` | The `Git`, `Files`, `Procs`, `Store`, `Clock` and `Ask` ports and their system implementations |
| `src/testing.rs` | Test-only: a scratch repository with real git, fakes for the other ports, captured output |
| `presets/` | Compiled in: the `github` and `gitlab` host presets (`hosts/`), and the table of v0.23.0's config keys (`v2-keys.toml`) |
| `packaging/` | Text added to a package by hand at release time |
| `tests/` | A few runs of the built binary (`tests/common/`), and the architecture test |

The design, with diagrams, is in `docs/src/architecture.md`.

## Development Tools

The project uses standard Rust development tools along with additional quality assurance tools. Refer to CONTRIBUTING.md for detailed setup instructions and development workflows.

## Conventions

### Code Style

- **Structuring, decoupling, and refactoring code**: follow the `code-standards` agent skill (`.agents/skills/code-standards/SKILL.md`).
- **Architecture**: new code follows `docs/src/architecture.md`: decisions in `core/`, effects through the ports, dependencies pointing inward (`cli → app → core`). Apply it with the `concept-decoupling` agent skill (`.agents/skills/concept-decoupling/SKILL.md`).
- Formatting configured in `rustfmt.toml`
- Clippy pedantic lints enabled (configured in `Cargo.toml` under `[lints.clippy]`)
- All public functions and types must have doc comments (`///`)
- All modules must have module-level doc comments (`//!`)
- No `unwrap()` or `expect()` in non-test code — propagate errors with `?`. Enforced by `just lint`: `clippy::unwrap_used` / `clippy::expect_used` are enabled at the crate roots (`src/lib.rs`, `src/main.rs`), with tests exempt via the repo-root `clippy.toml`.
- Use `PawError` variants from `error.rs` for all error cases
- External programs run only through the `Git` and `Procs` adapters, never from `core/` or `app/` directly

### Linting & Supply Chain

- **rustfmt** — code formatting. Config: `rustfmt.toml`
- **clippy** — pedantic mode, `--all-targets` (lints test code too)
- **deny** — license compliance, duplicate deps, advisory checks. Config: `deny.toml`
- **audit** — vulnerability scanning
- All four run in CI and must pass for PRs to merge
- Run `just lint` for fmt + clippy, `just deny` for supply chain, `just audit` for vulnerabilities

### Commit Conventions

This project follows **Conventional Commits** (Commitizen compatible).

Format: `<type>(<scope>): <description>`

Types: `feat`, `fix`, `docs`, `style`, `refactor`, `test`, `ci`, `chore`, `perf`
Scopes: `land`, `verify`, `provision`, `status`, `clean`, `doctor`, `init`, `config`, `state`, `git`, `cli`, `error`, `docs`, `user-guide`, `architecture`, `specs`, `ci`, `deps`

Compound scopes are written as `(scope1,scope2,...)` when a single change cuts across multiple scopes. Example: `feat(cli,config): add new flag with config wiring`.

Examples:
```
feat(specs): add spec scanning and discovery module
fix(git): prune stale worktree registrations
test(e2e): add integration tests for init and replay
docs(readme): add quick start section
```

**Commit message rules:**
- Do not reference TODO.md, MILESTONE.md, or other project management files
- Focus on the technical change, not the task tracking
- Reference specifications and requirements directly (e.g., "Implements openspec/specs/landing/spec.md:120")
- Keep messages concise and technical

Breaking changes: add `!` after type/scope and `BREAKING CHANGE:` footer.
All commit messages must be lowercase descriptions (no period at end).

### CLI Help Text

Every subcommand needs `about` + `long_about` with examples.
Every flag/option needs a `help` string.
The root command has `after_help` with a quick-start guide.

### Testing

- **Choosing a test's type and writing it behaviorally**: follow the `test-strategy` agent skill (`.agents/skills/test-strategy/SKILL.md`).
- Unit tests in `#[cfg(test)] mod tests {}` at bottom of each module; decisions in `core/` are tested there, as tables
- Use cases in `app/` are tested in-process: `crate::testing::Repo` gives a scratch repository with real git and `Repo::env(&fakes)` an `Env` whose processes, clock and terminal are fakes you script (a check's exit, a busy worktree, a signal after the nth command, the person's answers); read the result from `Output::capture`. Fake git only when git's own behaviour isn't the point
- Integration tests in `tests/` run the built binary only for what needs a real process: argument parsing, exit codes, real signals, timeouts and the activity lookup; `HOME` and the XDG folders are sealed per test
- `tempfile` for filesystem-touching tests
- All tests independent — no shared mutable state
- **All tests must be behavioral** — test observable inputs/outputs and public API contracts, not internal implementation details. Do not test private struct field values, internal function calls, or module-private state.
- **Every OpenSpec scenario maps to at least one test** — if a spec requirement has a WHEN/THEN scenario, there must be a corresponding test asserting that behavior
- **E2E tests required for cross-module features** — any feature that spans multiple modules (e.g. provision → land → status → clean) must have an integration test exercising the full flow

### Dependencies

Only add dependencies listed in the approved set:

| Crate | Purpose |
|-------|---------|
| `clap` v4 | CLI parsing with derive |
| `clap_complete` v4 | Shell completion scripts (`git paw completions`) |
| `serde` + `serde_json` | JSON output and state records |
| `toml` | Config files and host presets |
| `signal-hook` | Ctrl-C, `SIGTERM` and `SIGHUP`, so `land` can put back what it rebased |
| `libc` | `flock`, process-group kills and the awake-time clock |

Dev: `tempfile`

Do not add other dependencies without explicit approval.

#### Notable exclusions

- `dirs` — the config and state folders come from `HOME` and the XDG variables in `src/config/load.rs`, because the upstream crate's license is not FOSS-compatible. Do not re-add.
- `regex` — not needed until v0.25.0's `outcome` and `open` patterns.

## Configuration

git-paw reads config version 3 in three layers (user file, the repository's `.git-paw/config.toml` from the base branch, the clone's local file). Every key is in `docs/src/configuration/README.md`; a new key goes in `src/config/mod.rs`, the `KEYS` table in `src/config/check.rs`, the `init` template when users should see it, and that page.

## External Dependencies

git 2.38 or newer (for `git merge-tree --write-tree`) is the only hard dependency; every command checks it. In host mode the host's CLI (`gh`, `glab` or the configured commands) must be on `PATH`. On macOS, `lsof` finds processes working in a worktree; on Linux, `/proc`.

## Change Checklist

Every change (feature, fix, refactor) must complete ALL of the following before it is considered done. This applies whether the work is done by a human or an AI agent.

This checklist is captured as one skill — follow the `definition-of-done` agent skill (`.agents/skills/definition-of-done/SKILL.md`): a change is done only when every dimension (spec, code, tests, docs, security, safety, export-agnosticism) is satisfied, tied together via the per-dimension standards skills. Use it as the author before you call the change done, and again when reviewing it.

### 1. Specs updated
- If the change adds new behavior: create or update OpenSpec specs under `openspec/changes/` or `openspec/specs/`
- If the change modifies existing behavior: write a MODIFIED requirement in a delta spec referencing the exact existing requirement name
- Every requirement must have at least one WHEN/THEN scenario

### 2. Implementation matches specs
- Every SHALL/MUST requirement in the spec is implemented
- No behavior exists that contradicts a spec requirement
- If the implementation deviates from the spec, update the spec first

### 3. Tests are behavioral
- Every spec scenario has a corresponding test
- Tests assert observable behavior (inputs → outputs, error conditions, public API contracts)
- Tests do NOT assert implementation details (private field values, internal function calls, mock interactions)
- Cross-module features have E2E integration tests exercising the full flow (e.g. provision → land → status → clean)

### 4. Docs updated
- `--help` text updated if CLI surface changed
- README.md updated if user-facing features added
- mdBook chapters updated or created (`docs/src/`)
- Configuration reference updated if config fields added
- Architecture docs updated if module structure changed
- `mdbook build docs/` must succeed

### 5. Quality gates pass
- `just check` — fmt + clippy + all tests
- `just deny` — license/advisory/duplicate-dep checks
- No `unwrap()`/`expect()` in non-test code
- All public items have doc comments
- Coverage >= 80% on logic
- **Verify a gate by its real exit code, not piped output.** A trailing
  `| tail` (or any pipe) makes a command's reported exit status the LAST
  stage's (`tail` = 0), silently hiding a failed build, a `cargo fmt --check`
  diff, or a clippy `-D warnings` error. For a must-pass check run
  `cmd > log 2>&1; echo $?` (or `cmd; echo $?`) and confirm `$?` is 0 — then
  read the log.

### 6. Backward compatibility preserved
- New optional config keys and record fields use `#[serde(default)]`; a version 3 config and version 1 state records written by an earlier v0.24.x still load
- A `--json` document only gains keys within a `schema_version`; removing or renaming one bumps it
- Exit codes keep their meaning (`0`, `1`, `2`, `3`, `128+signal`)
- Existing tests pass unchanged

### 7. Struct-field ripple
Adding a field to a
widely constructed struct breaks every struct-literal construction site, just
as a new variant breaks every exhaustive `match` — including the literals a
concurrent branch adds after you rebase. Grep the struct's literal
sites (`StructName {`) across `src/` and `tests/` and list them in the
proposal's Impact section up front, alongside any enum sites.

## Spec-Driven Development

This project uses OpenSpec-style specifications in `openspec/changes/`.

Specs use RFC 2119 keywords: **SHALL/MUST** (mandatory), **SHOULD** (recommended), **MAY** (optional).
Requirements include GIVEN/WHEN/THEN scenarios. Each scenario maps to at least one test.

**Keeping the spec set clean and coherent**: follow the `spec-organization` agent skill (`.agents/skills/spec-organization/SKILL.md`) — capability granularity (one change ≠ one permanent capability), contract-preserving verbatim reorganization, RFC-2119 + GIVEN/WHEN/THEN authoring (including the SHALL-on-first-line validator trap and the `## Purpose` placeholder guard), the requirement→test traceability doctrine, the docs `{{#include}}` coupling, and the errors a pre-freeze audit must catch. It is the Gate-3 spec audit.

### opsx skills are the canonical interface

Agents MUST drive the OpenSpec workflow through the `opsx:*` slash-command skills, not hand-rolled file writes:

| Stage | Skill | When to invoke |
|---|---|---|
| Start a new change | `/opsx:new <kebab-name>` | Creating a new change directory + scaffold |
| Create next artifact (proposal → specs → design → tasks) | `/opsx:continue <change>` | After the previous artifact lands; ONE artifact per invocation |
| Generate all artifacts in one pass | `/opsx:ff <change>` | When you know the change shape up-front and want to skip the per-artifact prompt cycle |
| Implement tasks | `/opsx:apply <change>` | After tasks.md is complete; walks tasks one at a time and marks `- [ ]` → `- [x]` |
| Verify before archive | `/opsx:verify <change>` | **Reviewer-only.** The author does NOT invoke this; whoever reviews the change does. |
| Archive a complete change | `/opsx:archive <change>` | **Reviewer-only**, on the release branch. The author does NOT invoke this. |

Direct file writes to `openspec/changes/<change>/{proposal,design,tasks}.md` or `specs/<capability>/spec.md` are reserved for amendments to an already-validated change (e.g. folding new findings into an in-flight change) — they SHALL NOT be the primary authoring path. When in doubt, run `/opsx:continue` and let the skill prompt.

## Testing Conventions

### Unit Tests
- In `#[cfg(test)] mod tests {}` at bottom of each module
- Every OpenSpec scenario maps to at least one test
- `tempfile` for filesystem tests
- No system side effects
- Each unit test MUST test behavior and not implmentation

### Integration Tests
- In `tests/` directory
- The built binary against real temporary repositories, through `tests/common/`
- Host mode against a bare remote and a fake host command that keeps requests in files
- E2E tests required for cross-module features (a landing over two days, a hold and its restore)

### Coverage
- Run: `just coverage`
- Target: >= 80% line coverage
- Linux paths (`/proc`) run in CI and locally with `just smoke-container`

## Documentation

### Four Layers
1. `--help` text — comprehensive with examples
2. README.md — landing page with badges, highlights, quick start, command table
3. mdBook site — full user guide at `https://bearicorn.github.io/git-paw/`
4. `just api-docs` / Rustdoc — API docs for contributors

All layers must be consistent.

**Verifying doc completeness**: follow the `doc-completeness` agent skill (`.agents/skills/doc-completeness/SKILL.md`) — the Gate-4 doc audit. It maps each change type (a CLI command/flag, a config field, a capability, a module) to the layers it must update, requires the four layers stay consistent and `mdbook build` passes, and gives the doc-audit checklist.

## Platform Support

- **macOS** (ARM + x86) — fully supported
- **Linux** (x86_64 + ARM64) — fully supported
- **Windows** — WSL only. Native Windows is not supported (git-paw relies on Unix process groups and signals).

## Release & Distribution

Handled by cargo-dist. Config: `[workspace.metadata.dist]` in `Cargo.toml`.

- **Trigger:** push tag `v*`
- **Automatic:** cross-platform binaries, checksums, shell installer, Homebrew formula
- **Homebrew tap:** `bearicorn/homebrew-tap`
- **Manual:** `cargo publish` to crates.io is **not** wired into cargo-dist
  (`dist-workspace.toml` lists only `publish-jobs = ["homebrew"]`). The
  maintainer runs `cargo publish` locally after the tag — see step 8 below.
- **Manual, for 0.24.0:** the Homebrew formula's caveats, which dist has no setting for — see step 7.

### Curating the release history

A feature branch built by dogfood carries a messy history — many `--no-ff`
per-change merges plus per-section/fixup and up-front spec commits. Before
cutting the release, curate it into clean changelog-worthy commits (one
conventional commit per change): follow the `release-history-curation` agent
skill (`.agents/skills/release-history-curation/SKILL.md`) — map the
first-parent backbone, reshape to one commit per change via a
content-preserving `commit-tree` replay (the agent harness has no
`git rebase -i`), gate on an empty `git diff <old-tip> <new-tip>`, and verify
each commit builds.

### Cutting a release

The release flow assumes **every OpenSpec change for this release has
already been applied + archived** on the feature branch (or on `main`
if changes landed continuously). The `chore: prepare vX.Y.Z release`
commit only bumps the version, refreshes `Cargo.lock`, and regenerates
the changelog. Archives are NOT part of the prep commit.

Rationale (changed during v0.5.0 cycle): the v0.2.0-v0.4.0 prep
commits bundled archive moves with the version bump. This made the
commit reviewable as a single release-readiness checkpoint but had
real downsides — archive moves at release time meant validation errors
surfaced under deadline pressure; the commit body had to list every
archived change, which got long; and it gave the false impression that
the work being released was happening now (it was not, it had landed
incrementally). v0.5.0 onwards: archive each change as part of its
own merge into the release branch.

1. **Merge each feature branch into `feat/vX.Y.0-*` (or `main`)** with
   the change's implementation commits. Then in the SAME branch
   immediately archive the change:

   ```bash
   openspec archive <change-name> -y
   git add openspec/
   git commit -m "chore(specs): archive <change-name>; sync deltas to main specs"
   ```

   The archive commit is a sibling of the implementation commits and
   lands well before release prep. If a delta references a requirement
   that doesn't exist in the target spec (or duplicates one), fix the
   delta header (`## ADDED Requirements` vs `## MODIFIED Requirements`)
   before re-running the archive. As a last resort,
   `openspec archive <change> -y --skip-specs` archives the change
   without touching main specs — only use when the implementation is
   already in code and the spec content is informational.

2. **Verify the archive backlog is empty** before starting release
   prep: `openspec list` SHALL show no pending changes for this
   release. If pending changes remain that you intentionally want to
   defer (e.g. spec-only changes that will land in vX.Y.Z+1), move
   their directories out of `openspec/changes/` (or document the
   deferral in `MILESTONE.md`'s v0.5.0 implementation-status table).

3. **Bump the version** in `Cargo.toml`, then `cargo build` to refresh
   `Cargo.lock`.

4. **Regenerate the changelog** with `git cliff`:

   ```bash
   just changelog vX.Y.Z   # writes CHANGELOG.md
   ```

   The justfile recipe expands to
   `git cliff --tag vX.Y.Z -o CHANGELOG.md`. The new section appears
   under a `## [X.Y.Z] - YYYY-MM-DD` header at the top.

   **Not for 0.24.0.** Its section is written by hand, since it describes a
   rebuild and not a list of commits, and the recipe writes the whole file
   anew, so it would replace the section. Put the release date in its header
   instead. Later releases have to keep it: add their generated section above
   it rather than let the recipe rewrite the file.

5. **One commit captures version + changelog only** (NOT archives):

   ```bash
   git add Cargo.toml Cargo.lock CHANGELOG.md
   git commit -m "chore: prepare vX.Y.Z release

   Bump version to X.Y.Z. The changelog summarises what was archived
   into openspec/specs/ across this cycle."
   ```

   `openspec/` SHALL NOT appear in this commit's diff. If `git status`
   shows pending `openspec/specs/` changes here, an archive step was
   skipped earlier — back up and archive it as its own commit before
   continuing.

6. **Open a PR, merge to `main`, then tag and push**:

   Push the release branch and open a PR into `main`. The four CI gates
   (fmt, clippy, deny, audit) must pass and the PR should be reviewed
   before merging. Prefer a fast-forward or rebase merge so the
   `chore: prepare vX.Y.Z release` commit becomes `main`'s tip; a merge
   commit also works as long as `main` ends up containing the prep
   commit. (Releases through v0.5.0 pushed `main` directly without a
   PR — the PR adds a CI + review gate before `main` moves. The PR is
   the default from v0.6.0 onward; a direct push is still acceptable
   for a hotfix.)

   ```bash
   # after the PR is merged and main is updated locally:
   git checkout main && git pull
   git tag vX.Y.Z
   git push origin main vX.Y.Z
   ```

   Pushing the tag triggers cargo-dist on GitHub Actions, which builds
   cross-platform binaries, publishes the release, and updates the
   Homebrew tap. Do **not** push the tag before `main` includes the
   prep commit — the tag MUST be on a `main` commit that carries the
   version bump, or cargo-dist sees a mismatched manifest version and
   the release fails.

7. **Add the Homebrew caveats** (0.24.0 only, by hand). dist writes the
   formula and has no setting for caveats, so `packaging/homebrew-caveats.rb`
   holds them as a `def caveats` block. Once the release's
   `publish-homebrew-formula` job has committed `Formula/git-paw.rb` to
   `bearicorn/homebrew-tap`, paste the block into the formula's class there,
   and commit it to the tap. Check it with `brew info bearicorn/tap/git-paw`,
   which prints the caveats. The next release's job writes the formula anew,
   without them.

8. **Publish to crates.io** (manual — not part of cargo-dist):

   ```bash
   cargo publish --dry-run   # verify package contents
   cargo publish             # upload vX.Y.Z to crates.io
   ```

   Requires `cargo login` with a token from
   `https://crates.io/settings/tokens` (one-time per machine). The
   working tree should be clean and on the prep commit; cargo runs its
   own packaging build, so a stale `target/release/` is fine.

   Publishing is **irreversible**: a published version can only be
   yanked, never deleted, and the same `vX.Y.Z` can never be re-uploaded.
   Always run `--dry-run` first.

9. **Verify** the release on every channel:
   - GitHub: `https://github.com/bearicorn/git-paw/releases` shows the
     new tag with binaries for `aarch64-apple-darwin`,
     `x86_64-apple-darwin`, `aarch64-unknown-linux-gnu`,
     `x86_64-unknown-linux-gnu`, plus checksums and the shell installer.
   - Homebrew tap: `bearicorn/homebrew-tap` has a commit bumping the
     formula to `vX.Y.Z`.
   - crates.io: `https://crates.io/crates/git-paw` shows `vX.Y.Z` as
     `max_version`.

   Then sanity-check each install path resolves to the new version:

   ```bash
   cargo install git-paw                      # crates.io
   curl --proto '=https' --tlsv1.2 -LsSf \
     https://github.com/bearicorn/git-paw/releases/latest/download/git-paw-installer.sh | sh
   brew install bearicorn/tap/git-paw         # Homebrew
   git-paw --version                          # should print X.Y.Z
   ```

If the prep commit needs to be amended (e.g. a missed archive, a typo in
the changelog), do it **before** tagging. Once `vX.Y.Z` is pushed,
treat it as immutable: ship a `vX.Y.Z+1` follow-up rather than
re-tagging. The same applies to `cargo publish` — a botched upload
means cutting `vX.Y.Z+1`, not re-publishing `vX.Y.Z`.

### Historical archives are gitignored, canonical state lives in main specs

`openspec/changes/archive/` and `openspec/changes/_release-notes/` are
**gitignored** from v0.5.0 onwards. The canonical post-archive state
lives in `openspec/specs/` (updated as part of each `openspec archive`
run's delta application). The per-change archive directories carry
only the original proposal/design/tasks — useful as local audit trail
during a cycle but redundant with the merged main specs once the
deltas are in place.

Each developer's local archive view is regenerated by running
`openspec archive <change>` during the cycle. The directories are
not shared via git, so each developer can have a slightly different
local archive view depending on which changes they have archived
locally — this is acceptable because the authoritative state is in
`openspec/specs/`.

The release-prep commit (`chore: prepare vX.Y.Z release`) does not
need to delete these directories any more — they were never tracked
in the first place under the v0.5.0+ convention.

Rationale for the v0.5.0 policy change: tracking-then-pruning meant
the release-prep commit had to list every archived change in its
body (got long), and reviewers saw thousands of archive files in
each release PR even though the deltas were already merged into the
main specs incrementally. Gitignoring the archive directory removes
that churn without losing any information — the merged specs in
`openspec/specs/` and the implementation commits (one per change
scope, per the release commit-shape convention) together capture
the full release.

If you need to refer back to a prior release's archive content:
- During the cycle: check your local `openspec/changes/archive/`
  (it's gitignored but not deleted).
- Post-release: run `openspec archive --list` against an earlier
  checkout, or re-apply the delta locally from the change branch.

## Project Metadata

- License: MIT
- MSRV: 1.96 (`rust-version` in `Cargo.toml`) — keep it at or below the rustc of the cargo-dist release runner; never raise it to current stable

## Commits

Commits should not include any reference to AI assistants. It should also be one clean linear commit. The commit should also resolve the issue that you are working on.

**Every commit must be buildable and releasable.** `just check` must pass at each commit. Do not commit code that breaks the build, fails tests, or deviates from specs with the intent to "fix it later." If your implementation doesn't match the spec, fix it before committing — or update the spec first if the deviation is intentional.

**Match specs exactly.** Field names, function signatures, and wire formats must match the OpenSpec requirements precisely. If the spec says `exports: Vec<String>`, use that name. Read the spec before coding, not after.

## MCP
When you need to search docs, use `context7` tools.

