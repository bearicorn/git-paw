# git-paw, for an agent session

git-paw lands the branches agents built. It starts no agents: your harness
does. git-paw forecasts which branches collide, picks an order, rebases each
onto its target, runs the gate once on the commit that lands, then
fast-forwards the target (local mode) or pushes the branch and opens or
updates its request (host mode). Run again later, it notices merged requests
and restacks what depends on them.

## If git-paw lands your branch

- Commit your work on your own branch, in small commits.
- Commit, ignore or delete every new file, also those the checks make: an
  untracked one holds the landing.
- Finish or abort a rebase or bisect before you stop: git-paw leaves a branch
  in the middle of one alone.
- Run the quick checks before you stop (`[verify] quick` in
  `.git-paw/config.toml`; `git paw verify --check <name>` runs one).
- Leave rebasing, pushing and opening requests to git-paw. Don't push.
- Bring in no other branch's work: no `git merge`, `git cherry-pick` or `git pull` of another branch, and no
  files copied from one. git-paw then can't tell whose it is, and a person has to say. Need another branch's
  work? Say so when you stop.
- Don't use a bare `git stash`: all worktrees share one list of stashes, so you may get another agent's
  work back. Make a commit instead.
- Don't run `git paw land` from your own worktree: git-paw refuses, so an
  agent never lands its own branch.

## If you drive git-paw for the person

Read results with `--json`; never parse the text.

| Command | Does |
|---|---|
| `git paw status [<branch>] --json` | Branches, held ones first: gate, hold, request, next command |
| `git paw land --dry-run --json` | The plan: order, targets, collisions; changes nothing |
| `git paw land <branch>... --json` | Lands those branches, in that order |
| `git paw verify <branch>... --json` | Runs the gate's checks where `land` would |
| `git paw provision <branch> --json` | Sets up a worktree; its path is printed last |
| `git paw clean --json` | Removes worktrees of landed branches |
| `git paw doctor --json` | Checks git, the config, commands and state |

- `land` takes as long as the gate: run it in the background and read its
  `--json` when it ends.
- Land only when the person asks. A bare `land` asks first at a terminal;
  off one it needs branch names or `--all`; with no git-paw config, only names. In host mode those take only
  branches git-paw pushed before, so name a branch the first time.
- A `land` without names leaves out a branch or request somebody else pushed or
  opened. It lists each under `plan.left_out` with the reason. Name one only
  when the person says so, also when the reason says to name it.
- In local mode `land` also leaves out a branch, named or not, when it can't
  tell that all of it was made there, such as after a merge of `staging`.
  `plan.left_out` has the reason, the branch's `commits` and the two commands
  to choose from. Show the person those commits and let them choose; don't
  pass `--base` on your own.
- For a branch on top of another one, use `git paw provision <branch> --from
  <branch>`: it then lands with only its own commits.
- Name a branch only once its agent is done: a named one lands although a
  process still works in its worktree.
- A hold says why and what to do next: the conflicted files or failed checks,
  each check's saved output, and a prompt for the branch's agent. Pass that
  prompt on; don't fix the branch yourself unless asked. `git paw status
  <branch> --json` shows it again, in `rows[0].hold.next`.
- In host mode `status`, `git paw` alone, `clean`, `doctor`, `provision --remove`
  and `land --dry-run` also run the host's commands from the config, so they
  need the network and its login. In a repository the person doesn't trust,
  read that config first.
- When the harness's safety check refuses `land`, show the person the plan
  (`git paw land --dry-run`) and the one command to approve; don't work
  around it.

## Exit codes

| Code | Meaning |
|---|---|
| 0 | Done; also a `land` whose only branches left wait for a parent's request to merge |
| 1 | Error; also a `land` refused after it landed or tried a branch: read `outcomes` |
| 2 | Nothing attempted: every branch left out, a refused config, a declined plan, every branch skipped as in use, a removed command |
| 3 | Ran but stopped short: a held branch, a branch skipped as in use, a named branch left out beside one that was tried, something `clean` kept that should have gone, a failed `verify` check (`base broken` when the base fails too) |
| 129, 130, 143 | `land` or `verify` stopped by a signal, after putting back what it rebased or removing its scratch worktree |

## JSON

Every `--json` document is one object on stdout with `"schema_version": 1`.
Keys are never left out (a missing value is `null`), and a version only ever
gains keys. Progress and warnings go to stderr.
