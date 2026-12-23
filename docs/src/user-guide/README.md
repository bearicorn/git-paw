# User Guide

git-paw lands the branches agents built, sets up worktrees for them, and runs your checks. These
pages go deeper than [The First Hour](../first-hour.md):

- [Landing Branches](landing.md): how `git paw land` picks, orders, rebases, gates, lands and
  holds branches, in local mode and over days in host mode.
- [Host Presets](host-presets.md): what `host = "github"` and `host = "gitlab"` set, and how to
  write the commands for another host.
- [Harness Hooks](harness-hooks.md): wiring git-paw into the harness your agents run in.
- [Tiered-Model Workflow](tiered-model-workflow.md): a capable model plans and lands, cheaper ones
  build.
- [Moving from v0.23.0](migration.md): what was removed, who should wait for v0.25.0, and the
  steps to move.

Every key is in the [Configuration](../configuration/README.md) reference, and every command and
flag in the [CLI Reference](../cli-reference.md).
