## 1. Classifier and union

- [ ] 1.1 Pure `is_checkbox_only(base, side) -> bool` in `src/commands/finish/plan.rs`: same line count, every differing line only `[ ]` to `[x]`/`[X]` on a `- `/`* ` checklist line
- [ ] 1.2 Pure `union_ticks(base, ours, theirs) -> String` keeping the base's line endings and final newline
- [ ] 1.3 A `tasks.md` file-name check shared with, or matching, the broker's `is_shared_task_tracking_path`

## 2. Prediction

- [ ] 2.1 In `rebase_and_integrate`, drop a `tasks.md` path from `overlap` and from `conflicts` when it is checkbox-only from the merge base to both the branch tip and the target tip
- [ ] 2.2 `decide_rebase` unchanged; it receives the filtered lists

## 3. Resolution during the rebase

- [ ] 3.1 `rebase_worktree_onto_with`: on a stop, if every unmerged path is a `tasks.md` whose stages 2 and 3 are checkbox-only against stage 1, write the union, `git add`, `git -c core.editor=true rebase --continue`; loop, bounded by the replayed commit count
- [ ] 3.2 Any other stop: `git rebase --abort` and return the error, as today
- [ ] 3.3 Before the test command, check each exempted `tasks.md` at the rebased tip equals the union of branch-tip and target-tip ticks; on mismatch `restore()` and skip

## 4. Docs

- [ ] 4.1 `docs/src/cli-reference.md` `--rebase` paragraph: a `tasks.md` changed on both sides only by ticked boxes is merged as the union; `CHANGELOG.md` and lockfiles still count
- [ ] 4.2 `CHANGELOG.md` entry

## 5. Tests

- [ ] 5.1 Unit, table-driven: `is_checkbox_only` for tick, `[X]` tick, untick, reword, added line, removed line, reordered lines, line-ending change
- [ ] 5.2 Unit: `union_ticks` for adjacent ticks, the same line ticked on both sides, and a file without a final newline
- [ ] 5.3 Unit: the prediction filter keeps `CHANGELOG.md` and a non-checkbox `tasks.md` in `overlap`, and drops a checkbox-only one
- [ ] 5.4 E2E `tests/finish_queue_e2e.rs`: two branches tick adjacent lines of a shared `tasks.md` and both integrate, the second after rebase, with both ticks on the target
- [ ] 5.5 E2E: a branch that ticks and rewords a line in `tasks.md` is skipped with `tasks.md` named
- [ ] 5.6 E2E: a checkbox-only `tasks.md` conflict with a failing test command restores the branch and leaves the target unmoved
- [ ] 5.7 Unit or E2E: a rebase that stops on a checkbox `tasks.md` and a source-file conflict aborts and restores
- [ ] 5.8 Existing `overlapping_paths_are_skipped_even_when_merge_tree_is_clean` and the restore tests still pass unchanged
- [ ] 5.9 Add `Test:` lines for the new scenarios in the synced spec
