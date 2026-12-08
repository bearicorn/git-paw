## Context

- `rebase_and_integrate` (`src/commands/finish/rebase.rs`) gathers `RebaseFacts`:
  - `overlap`: from `overlapping_paths` over the paths each side changed since the merge base.
  - `conflicts`: from `git merge-tree`.
- `decide_rebase` (`src/commands/finish/plan.rs`) skips the branch when either list is non-empty.
- `land` runs `git::rebase_worktree_onto_with`, which runs `git rebase` in the branch's worktree and aborts on any failure. Then `land` runs the test command and fast-forwards exactly the tested tip. Every failure path calls `restore()`, which returns the branch to its recorded pre-rebase tip.

## Decisions

### A checkbox-only task file

A file qualifies when all of these hold:

- Its basename is `tasks.md`, the same rule the broker uses.
- It exists in both versions being compared.
- Both versions have the same number of lines.
- Every line that differs matches `^(\s*[-*] )\[ \](.*)$` in the older version, and the newer version holds the same line with `[x]` or `[X]` in place of `[ ]`.

Unticking, rewording, adding, removing or reordering a line disqualifies the file. So does a line-ending change. The classifier is a pure function over two strings, with unit tests.

### The union

The union applies to three versions that are each checkbox-only against a common base. Line `i` of the result is the base line, ticked when either side ticked it. Line endings and a final newline follow the base. The union is also a pure function.

### Before the rebase (predicting)

- A path in `overlap` is dropped when it is checkbox-only from the merge base to the branch tip **and** from the merge base to the target tip.
- A path in `conflicts` is dropped on the same test.
- Every other path keeps today's behaviour, so `CHANGELOG.md` and lockfiles still skip.
- `decide_rebase` itself does not change. It receives the filtered lists.

### During the rebase (resolving)

When `git rebase` stops, `rebase_worktree_onto_with` repeats these steps:

1. List the unmerged paths with `git diff --name-only --diff-filter=U`.
2. Check that every path is a `tasks.md` whose stage 2 (the rebased side) and stage 3 (the replayed commit) are both checkbox-only against stage 1.
3. Write the union to the file, `git add` it, and run `git -c core.editor=true rebase --continue`.

The loop is bounded by the number of commits being replayed. On any other stop, the helper runs `git rebase --abort` and returns the error, as today.

### Checking after the rebase

Before the test command runs, the queue checks that each exempted `tasks.md` at the rebased tip equals the union of the branch tip's and the target tip's file. A mismatch is a failed rebase: `restore()` runs and the branch is skipped.

### Guarantees kept

- The pre-rebase tip is recorded and printed before the rebase starts.
- Any abort or mismatch takes the existing restore path.
- The test command runs before the fast-forward.
- The target moves only to the tested tip.
- Interrupt handling is unchanged, because the resolution happens inside the rebase, which `InFlight` already covers.

## Alternatives rejected

- **A custom git merge driver.** It needs `.gitattributes` and config written into the user's repo or worktree, and it would also apply to merges git-paw does not run.
- **Ticking boxes in `finish` or in the orchestrator instead of in workers.** This changes the worker prompts and the coordination skill, and the completion trigger that reads the ticked boxes. It also leaves existing branches with ticks unfixed.
- **Leaving `tasks.md` out of the shared-path rule only.** Adjacent ticks still conflict in `merge-tree` and in the rebase.

## Risks

- **A task line edited by hand on one side.** It is not checkbox-only, so the branch is skipped as today. That is safe but not automatic.
- **Files named `tasks.md` that are not task trackers.** They qualify only if every change is a pure tick, so the union is still the right merge.
