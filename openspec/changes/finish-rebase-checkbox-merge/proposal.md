## Why

Dogfooding git-paw 0.22.0 on a Spec Kit feature showed that `git paw finish --rebase` could not rebase the later branches of a wave by itself:

- Every worker ticks its own `- [ ]` box in the shared `specs/<feature>/tasks.md`, as the prompts and the coordination skill tell it to.
- So every branch changes `tasks.md`, and so does the target after the first merge.
- The shared-path rule refuses any path changed on both sides. After the first branch landed, the T020 branch and the phase branch were each skipped for `tasks.md`.
- The T019 and T020 ticks are on adjacent lines, which git's three-way merge treats as a conflict. So leaving the path out of the shared-path rule would not be enough: `git merge-tree` and the rebase would still stop.

The broker already exempts `tasks.md` from overlap detection (`src/broker/conflict.rs`, `is_shared_task_tracking_path`). It treats the ticks as expected coordination, not a collision. `finish --rebase` does not.

## What Changes

- A `tasks.md` file (Spec Kit or OpenSpec) changed on both sides is no longer a reason to skip when, on each side, the only change since the merge base is `- [ ]` turning into `- [x]` on lines that otherwise match.
- During the rebase, a conflict in such a file is resolved as the union of ticks: a line is ticked if either side ticked it. Then the rebase continues.
- Any other change to that file, or any other conflicted path, still refuses or aborts exactly as today.
- The rebased branch still runs the test command before the target moves. Every restore-on-failure guarantee is kept.

## Impact

- `src/commands/finish/plan.rs`: a pure classifier and union function for checkbox-only task files, and filtering of `overlap` and `conflicts` before `decide_rebase`.
- `src/commands/finish/rebase.rs` and `src/git.rs`: `rebase_worktree_onto_with` resolves checkbox-only `tasks.md` conflicts and continues, and aborts on anything else.
- Spec `git-branch-finish`: the mechanical-rebase requirement is modified, and a union requirement is added.
- Docs: the `--rebase` paragraph in `docs/src/cli-reference.md` names the `tasks.md` exception.
- `CHANGELOG.md` and lockfiles still count as shared paths.
