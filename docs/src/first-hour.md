# The First Hour

This page takes you from install to your first landed branches. It uses local mode, where git-paw
fast-forwards your base branch itself. For host mode, with one pull or merge request per branch,
read [Landing Branches](user-guide/landing.md) afterwards.

You need git 2.38 or newer.

## 1. Install

```sh
brew install bearicorn/tap/git-paw
```

Other ways to install are in [Installation](installation.md). Check it worked:

```sh
git paw --version
```

## 2. Look before you configure

In a repository of yours with branches ready to land, see what git-paw would do. A dry run needs no
config and changes nothing:

```sh
git paw land --dry-run
```

It lists each branch, where it lands, the order, and which branches will conflict.

## 3. Write the config

```sh
git paw init
```

`init` writes `.git-paw/config.toml`, adds `/.git-paw/worktrees/` to `.gitignore` and prints what
to do next:

```text
writing the repository's file; `git paw init --local` writes this clone's local file instead
wrote .git-paw/config.toml and .gitignore
fill in [verify.checks] and the gate, then commit it on the base branch:
  git add .git-paw/config.toml .gitignore && git commit -m "chore: add the git-paw config"
add this line to AGENTS.md, or the file your harness's agents read:
  Branches in this repository are landed by git-paw: commit your work, run the quick checks, and leave rebasing and pushing to git-paw (`git paw help agents`).
then: git paw land --dry-run
```

To try git-paw without committing anything, run `git paw init --local` instead. It writes a file
only this clone reads, outside the repository.

## 4. Name your checks and the gate

Open `.git-paw/config.toml`. Each check is a name and an argument list, run without a shell. The
**gate** is the checks that must pass on the exact commit that lands; **quick** is what an agent
runs before it stops.

```toml
[verify]
quick = ["lint"]
gate  = ["lint", "test"]

[verify.checks]
lint = ["npm", "run", "lint"]
test = ["npm", "test"]
```

Use your project's own commands. For a pipe or `&&`, write `["sh", "-c", "..."]`. The file `init`
writes starts with `gate = []`, which lands without running any check, so fill it in before your
first real landing.

The two branch types `init` wrote, `feat/{name}` and `fix/{name}`, decide which branches git-paw
picks up on its own. Every key is in the [configuration reference](configuration/README.md).

Check the file:

```sh
git paw config check
```

## 5. Commit it, and tell your agents

Add the line `init` printed to `AGENTS.md`, or the file your harness's agents read. It tells them
to commit and run the quick checks, and to leave rebasing and pushing to git-paw.

Then commit on the base branch:

```sh
git add .git-paw/config.toml .gitignore AGENTS.md
git commit -m "chore: add the git-paw config"
```

`land` reads the config from the base branch, so it refuses to land until the file is committed.

## 6. Set up a worktree per task

```sh
git paw provision --name "Login Page" --type feature
git paw provision --name search --type feature
```

Each makes a branch from the type's template, a worktree for it, and prints the worktree's path
last:

```text
made on feat/login-page: nothing configured to set up
created branch feat/login-page
/home/you/src/app/.git-paw/worktrees/feat-login-page
```

To also copy env files, link caches, assign ports or run a setup script in each worktree, see
`[worktree]` in the [configuration reference](configuration/README.md).

## 7. Let the agents work

Start one agent per worktree in your harness. [Harness hooks](user-guide/harness-hooks.md) shows how
to start one in a worktree, run the quick checks before it stops, and keep it from pushing.

Each agent commits on its own branch. That's all it does: git-paw does the rebasing and landing.

## 8. Plan, then land

Once the agents are done:

```sh
git paw land --dry-run
```

```text
land plan, local mode:
  1. feat/login-page at 5d0f1c8a37 -> main (type feature): gate: lint, test, fast-forward
     lands:
       5d0f1c8a37  Add the login page  (you, 5 minutes ago)
  2. feat/search at 8be24a9c60 -> main (type feature): gate: lint, test, fast-forward
     lands:
       8be24a9c60  Search by title  (you, 3 minutes ago)
to land exactly this set: git paw land feat/login-page feat/search
```

Then land:

```sh
git paw land
```

At a terminal, a bare `land` shows the plan and asks before it starts. In a script, pass `--all`
or name the branches. For each branch git-paw rebases it onto `main`, runs the gate once on the
rebased commit, and fast-forwards `main`:

```text
feat/login-page: landed — main fast-forwarded to 962606587f
feat/search: landed — main fast-forwarded to 38d7cf5025
```

A branch whose worktree changed in the last two minutes is skipped as still in use. Wait, or name
it once you know its agent has stopped: `git paw land feat/search`.

## 9. Read a hold

When a rebase conflicts or a check fails, git-paw holds the branch: it puts the branch back as it
was, leaves `main` alone, and says why and what to do.

```text
feat/search: held — the gate failed on the rebased commit (test); the branch is back on its old tip, 8be24a9c60
  test failed; output: /home/you/.local/state/git-paw/app-3a79fcda/verify/746199aaf9…/test.log
  the rebased commit, 746199aaf9, is kept as refs/paw/held/feat/search; inspect it with: git log 746199aaf9…
  fix it in /home/you/src/app/.git-paw/worktrees/feat-search, commit, then: git paw land feat/search
  prompt for its agent: "git paw's gate failed for feat/search on checks test; read their output in the files above, fix the code, run the quick checks, and commit"
```

Read the check's output, fix the branch yourself or paste the prompt to its agent, commit, and land
it again by name. The other branches land meanwhile; a hold stops only its own branch and the
branches built on it.

## 10. See where things stand

```sh
git paw status
```

It lists held branches first, then each branch's target, its last gate and the next command to
run:

```text
local mode, base main
feat/login-page: -> main; 0 ahead, 1 behind; gate passed; landed
  worktree: /home/you/src/app/.git-paw/worktrees/feat-login-page (git-paw)
  next: git paw clean feat/login-page
feat/search: -> main; 0 ahead, 0 behind; gate passed; landed
  worktree: /home/you/src/app/.git-paw/worktrees/feat-search (git-paw)
  next: git paw clean feat/search
```

`git paw` on its own prints the same, followed by one `next:` line and one for agent sessions.

## 11. Clean up

```sh
git paw clean
```

```text
feat/login-page: removed its worktree; deleted the branch; for 30 days `git branch feat/login-page 962606587f` brings it back
feat/search: removed its worktree; deleted the branch; for 30 days `git branch feat/search 38d7cf5025` brings it back
```

It removes the worktrees of landed branches, and the branches git-paw created for them. It never
deletes a branch that hasn't landed.

## Next

- [Landing Branches](user-guide/landing.md): the plan, holds, stacked branches and host mode.
- [Host presets](user-guide/host-presets.md): push and open requests on GitHub or GitLab.
- [CLI Reference](cli-reference.md): every command, flag, exit code and JSON key.
- Point agent sessions at `git paw help agents`.
