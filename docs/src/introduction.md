# Introduction

**git-paw** lands the branches your agents built.

Coding agents now work in their own worktrees in most harnesses, several at once. The hard part
comes after: five finished branches that touch the same files, each built on a `main` that has
moved, some built on each other, each needing its tests run again before it lands. git-paw does
that part.

## What it does

`git paw land` takes a set of finished branches and, for each one:

1. **Forecasts** which branches conflict with their target or with each other, using
   `git merge-tree` so no worktree is touched, and which are built on another branch in the set.
2. **Orders** them: the order you name, or clean branches first, and a child always after its
   parent.
3. **Rebases** the branch onto its target. A conflict made only of checkbox ticks in a `tasks.md`
   keeps every tick.
4. **Gates** the rebased commit once with your checks, the commit that will land, not the one the
   agent tested.
5. **Lands** it: in local mode by fast-forwarding the target; in host mode by pushing it and
   opening one request per branch, a child's request targeting its parent.
6. **Holds** it when anything fails: the branch goes back to its old tip, and git-paw says what
   failed and what to do next, with a prompt you can hand to the branch's agent. After a failed check
   the rebased commit is kept under `refs/paw/held/<branch>`.

Run `land` again the next day and it records merged requests, restacks branches built on them
(cleanly, even after a squash merge), force-pushes them with a lease and retargets their requests.

Around landing, git-paw also:

- **provisions** worktrees (`git paw provision`): env files copied in, shared caches linked, a
  port slot and your `on_create` hook, with the path printed last for a harness to use;
- **verifies** branches (`git paw verify`): your named checks, where `land` would run them,
  telling a failure the base already has from one the branch caused;
- **cleans up** (`git paw clean`): worktrees of landed branches, branches git-paw created, and
  remote copies it pushed.

## What it doesn't do

git-paw starts no agents and drives no terminal. Your harness starts agents; git-paw is a headless
command they and you call, driven by one config file, with `--json` on every command that reports and
exit codes a script can act on. Agents come back to git-paw in v0.25.0, vendor-neutral, for those who
want git-paw to run the whole batch.

## Where to go next

- [Installation](installation.md)
- [The First Hour](first-hour.md): from `git paw init` to the first landed batch.
- [Landing Branches](user-guide/landing.md): every step of `land` in detail.
- [Tiered-Model Workflow](user-guide/tiered-model-workflow.md): a capable model plans and lands,
  cheaper ones build.
- [Moving from v0.23.0](user-guide/migration.md), if you used git-paw to run agents in tmux.
