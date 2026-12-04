## Why

Dogfooding git-paw 0.21.0 in another repository showed that the orchestrator skill's merge step
cannot be followed after `git paw finish`:

- `finish` integrates a branch, announces the merge on the broker itself (`broker_notified: true`)
  and deletes the merged branch.
- The skill then archives the spec change and tells the orchestrator to run
  `sweep.sh advanced-main <branch> <summary>`, so dependent agents learn the new tip.
- The helper resolves the branch's tip for `merged_sha` and refuses an unresolvable branch, so it
  fails with "cannot resolve the tip of '<branch>'". Dependent agents never hear about the
  archive commit.

## What Changes

- `sweep.sh advanced-main` accepts `--sha <sha>`, as `sweep.sh verified` already does: the merged
  tip to publish as `merged_sha` when the branch is gone. Without `--sha`, it still resolves the
  branch and refuses an unresolvable one.
- The orchestrator skill passes the `target_tip` that `finish` reported for the branch, and says
  that `finish` already announced the merge itself, so the helper is needed only after a commit
  that `finish` did not make, such as the archive.

## Impact

- `assets/agent-skills/orchestrator/scripts/sweep.sh`: the `advanced-main` option and usage text.
- `assets/agent-skills/orchestrator/SKILL.md`: the merge step.
- Spec `broker-agent-helper`: the requirement on the tips `verified` and `advanced-main` send.
