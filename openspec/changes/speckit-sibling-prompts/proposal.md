## Why

Dogfooding git-paw 0.22.0 on a Spec Kit feature showed that workers in one phase do not know enough about each other:

- In one phase, `T019 [P] Create PokerCard component` and `T020 [P] Create CardDeck component for card display` launched side by side. CardDeck renders PokerCard, but neither line names the other, so the split could not see the link. Only `plan.md` lists both components.
- T020 finished first and drew its own card faces.
- The same phase's consolidated worker built a touch helper for the card, which T019 owned.
- Both needed orchestrator feedback to integrate.

Today a `[P]` prompt lists only the other `[P]` entries. The consolidated `phase/` prompt lists only its own tasks: it never says which `[P]` tasks run beside it. A `[P]` prompt never says a phase worker exists.

## What Changes

- The consolidated entry's prompt lists every `[P]` entry of its phase by task id, description and branch. It says the worker must not build or re-declare what those tasks own, and asks the orchestrator instead.
- A `[P]` entry's prompt also names the phase's consolidated entry, its branch and its tasks, when one exists.
- The orchestrator skill says to merge a `[P]` provider first: a task whose component another task builds on, as `plan.md` shows. The orchestrator then publishes `agent.advanced-main`, so the consumer can use the real component.

## Impact

- `src/specs/speckit.rs`: `EntryKind::Consolidated` carries the `[P]` siblings, `EntryKind::Single` carries the consolidated entry, and `your_task_section` renders both.
- `assets/task-prompts/speckit/`: a new prose block for the consolidated worker's sibling list and one for the `[P]` worker's phase-entry note.
- `assets/agent-skills/orchestrator/SKILL.md`: one line under merge sequencing.
- Spec `spec-providers`: the `[P]` sibling requirement is modified, and a consolidated-prompt requirement is added.
- Spec `skill-agent`: an orchestrator-skill requirement is added.
- The split itself does not change: the same tasks still get the same worktrees.
