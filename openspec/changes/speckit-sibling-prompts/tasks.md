## 1. Prompt data

- [ ] 1.1 `EntryKind::Consolidated` carries the phase's `[P]` siblings (id, description, branch) from `decompose_feature`
- [ ] 1.2 `EntryKind::Single` carries the phase's consolidated entry (branch and tasks) when one exists
- [ ] 1.3 `your_task_section` renders the consolidated worker's `[P]` list and the `[P]` worker's phase-entry section, each only when non-empty

## 2. Prompt prose

- [ ] 2.1 New asset `assets/task-prompts/speckit/phase-parallel-entries.md`: the listed tasks belong to other workers on unmerged branches; do not implement, re-declare or extend them; ask the orchestrator
- [ ] 2.2 New asset `assets/task-prompts/speckit/phase-entry.md`: the listed tasks run beside yours on the named `phase/` branch; do not build them

## 3. Orchestrator skill

- [ ] 3.1 Merge sequencing in `assets/agent-skills/orchestrator/SKILL.md` gains the Spec Kit `[P]` provider-first line, with `agent.advanced-main` after the merge

## 4. Tests

- [ ] 4.1 `src/specs/speckit.rs` unit test: a consolidated prompt lists both `[P]` entries with branches and the no-build rule, and keeps its task list and sequential instruction
- [ ] 4.2 Unit test: a phase with no `[P]` entry has no `[P]` list in the consolidated prompt
- [ ] 4.3 Unit test: a `[P]` task that is not parallel-ready appears in the consolidated task list, not in the `[P]` list
- [ ] 4.4 Unit test: a `[P]` prompt names the consolidated branch and its tasks; a phase with only `[P]` tasks has no such section
- [ ] 4.5 Existing sibling and lone-`[P]` tests still pass unchanged
- [ ] 4.6 `tests/orchestrator_skill_content.rs`: the provider-first line is present, mentions `agent.advanced-main`, and holds no project-specific names
- [ ] 4.7 Add `Test:` lines for the new scenarios in the synced specs
