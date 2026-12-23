---
name: export-agnosticism
description: Keep everything git-paw writes into a consumer's repository, or prints for its agents, project-agnostic and vendor-neutral — the init config template, the AGENTS.md line, the help agents page, a hold's prompt, the guard hooks, the .env.local block and the host presets. Use whenever a change adds or edits one of them. Lists the export surfaces, how to keep each agnostic, what checks them, and the review checklist.
license: MIT
compatibility: git-paw
---

# Export Agnosticism

Use this **whenever a change adds or edits anything git-paw writes into a consumer's repository or
prints for the people and agents who work there**.

## Exported vs internal

"Exported" means it reaches the **consumer's** environment. git-paw's own code, docs for contributors
and CI are not exports. Ask: *would someone who uses git-paw receive this, run it or have it written
into their repository?* If yes, this skill applies.

## The rule

An export names no project's stack, tools or conventions, and favours no agent vendor. A consumer's
checks, branch names and commit format come from their config. git-paw's OWN conventions (Conventional
Commits, cargo, just, OpenSpec) live only in its `AGENTS.md`, `cliff.toml` and CI.

## The export surfaces: check every one

| Surface | Where |
|---|---|
| The config `git paw init` writes | `src/app/init.rs` |
| The line for `AGENTS.md` and the commit to make, printed by `init` | `src/app/init.rs` |
| The page `git paw help agents` prints | `src/app/help_agents.md` |
| A hold's next steps and the prompt for the branch's agent | `src/app/land/` |
| The hooks of a guarded worktree | `src/app/guards.rs` |
| The managed block in `.env.local`, and ignore lines | `src/core/provision.rs`, `src/app/worktree.rs`, `src/app/init.rs` |
| Host presets | `presets/hosts/*.toml` |
| Homebrew's caveats | `packaging/` |

## How to stay agnostic

- **The template** works in any repository as written: `gate = []`, no active check, and examples in
  comments. Never an active default that names a toolchain.
- **Prose for agents** says "your harness", "the quick checks" and "the gate". It names no vendor, model
  or CLI, and no commit format.
- **Hooks** refuse only what `[guards]` says, then run the project's own hook of the same name.
- **Host presets** are the one place a host's CLI is named. A person can write the same keys for
  another host, so the code never asks which preset it is.
- **Vendor caveats** go in the user guide, each with what was seen and on which version.

## What checks it

- `the_template_is_a_clean_version_3_config` in `src/app/init.rs`: the template has no findings.
- `host_presets_parse_and_fill_every_command` in `src/config/load.rs`.
- `help_agents_and_completions_print` in `tests/commands.rs`.
- For words, nothing but review: read the diff of each surface against the rule.

A **new** export surface goes in the table above and gets a test for what must hold in it.

## Review checklist

- [ ] Does the diff touch a surface in the table, or add one?
- [ ] Does it name a stack, tool, commit format, spec tool or agent vendor?
- [ ] Does everything specific to the consumer come from their config?
- [ ] Is there a test for a new surface?

---

This skill governs git-paw's OWN exports. It is itself for this repository only.
