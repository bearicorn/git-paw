# Landing branches

`git paw land` takes branches your agents finished and lands them on their targets, one at a
time, safely. This page explains each step, what a hold means and what to do about it, and how host
mode follows requests over several days.

Every flag is in the [CLI reference](../cli-reference.md). The config keys named here
are in the [configuration reference](../configuration/README.md).

## What a landing does

1. **Choose** the branches: the ones you name, or the ones git-paw follows.
2. **Plan** where each lands, which branch each is built on, and the order.
3. **Forecast** which branches conflict with their target or with each other, without touching a
   worktree.
4. **Rebase** each branch onto its target, keeping every tick when two branches tick boxes in the
   same `tasks.md`.
5. **Gate** the rebased commit: your checks run once, on the commit that will land.
6. **Land or hold.** In local mode the target is fast-forwarded. In host mode the branch is pushed
   and one request is opened for it. A conflict or a failed check puts the branch back where it was
   and says what to do next.

Run it again later and it picks up where it left off: held branches you fixed, requests that
merged, branches stacked on them.

## Choosing branches

Name the branches to land them in that order:

```sh
git paw land feat/login fix/typo
```

With no names, git-paw takes the branches it follows:

- in local mode, each branch with a worktree `git paw provision` set up or adopted, and each branch
  whose name matches a `[branches.<type>] name` template, such as `feat/{name}`;
- in host mode, each branch git-paw already pushed or follows a request for, until it lands. A push
  shows the branch to other people, so name a branch the first time;
- with no git-paw config at all, `git paw land --dry-run` shows every local branch ahead of the
  default branch. A real `land` refuses and names them, since nothing says which are yours: name the
  ones to land.

At a terminal, a bare `git paw land` shows the plan and asks `Land these N branches? [y/N]`. Off a
terminal it refuses with exit 2, because nobody can answer. Pass `--all` to take the same set
without that question:

```sh
git paw land --all
```

A bare land leaves out:

- the default branch, and the branches your types land on;
- a branch with nothing to land: `nothing to land: main already has its commits`, or for a child that
  nobody has worked on yet, `nothing to land: all it has that main lacks is what it was built on`. When
  you left out all it has with `--base`, the reason names the command that lands it;
- a branch that follows its own copy on the remote, when git-paw neither made it nor pushed it first:
  a colleague's branch you checked out, or one you pushed yourself with `git push -u`. The reason is
  `git-paw didn't make it or push origin/feat/theirs first; name it to land it`. One whose request you
  opened counts as yours;
- in local mode, a branch you gave up with `git paw clean`, until it gets another commit or a worktree
  from `git paw provision`;
- a branch whose request someone else opened: `octo opened its request; name it to land it`. git-paw
  learns your login from the first request it opens itself, so this starts after that one;
- a branch whose target doesn't exist. The reason names the way out: the `git branch` command that
  makes the target in local mode, or `push it first, or land with --into` in host mode;
- a branch whose gate failed, or whose rebase conflicted, and that hasn't changed since: `held,
  unchanged since: <the reason>; name it to try again`. Any other hold, such as a failed host
  command or uncommitted changes, is tried again;
- a branch built on one that is left out: `waits on feat/search, which it is built on and which is
  left out too`. Landing it would land that branch's commits as well;
- in local mode and off a terminal, a branch that git-paw can't say was all made on it: the reason
  says what came in, with its commits and the two commands to choose from. At a terminal git-paw
  [asks instead](#whose-commits-land);
- in host mode, a branch that landed and has nothing new: `already landed on main`, with the
  `git paw clean` command that removes what it left, or, when it landed only on another branch such as
  `staging`, the command that lands it on its own target;
- a branch whose name matches two types: land it with `--into <branch>`.

Name a branch to land it although it is someone else's or held unchanged. A branch you name is still
left out when its target is missing, its name matches two types or, in local mode, git-paw can't say that
[all of it was made on it](#whose-commits-land) and nobody is there to ask; the other branches land, and the
run exits 3.

After the plan, git-paw lists the other branches ahead of the base and the command that names them.
In host mode this matters on the first day: git-paw follows no branch yet, so name the ones to push.

## The plan and `--dry-run`

`--dry-run` prints the plan and changes nothing. It also works before you have a config, so it is a
good first command in your own repository.

In host mode it isn't free of side effects in a repository you don't trust: `--dry-run`, `status`,
`git paw` alone, `clean` and `provision --remove` run the `[land] state` command, and `doctor` runs
`login`, from the repository's committed config. Read that config first.

```text
$ git paw land --dry-run
land plan, local mode:
  1. feat/login at 0a0472fb36 -> main (type feature): gate: lint, test, fast-forward
     lands:
       0a0472fb36  Add the login form  (you, 2 hours ago)
     changes files feat/search, feat/search-ui also changes; they merge cleanly
  2. feat/search at d18d5c7d8e -> main (type feature): gate: lint, test, fast-forward
     lands:
       d18d5c7d8e  Search by title  (you, 1 hour ago)
     collides with fix/typo
     changes files feat/login also changes; they merge cleanly
  3. feat/search-ui at c73c1f2e83 -> main (stacked on feat/search, which lands first): rebase onto main once feat/search lands, gate: lint, test, fast-forward
     lands:
       c73c1f2e83  Show the results in a list  (you, 40 minutes ago)
     collides with fix/typo
     changes files feat/login also changes; they merge cleanly
  4. fix/typo at 71ae4bd4cb -> main (type fix): gate: lint, test, fast-forward
     lands:
       71ae4bd4cb  Fix a typo in the README  (you, 5 minutes ago)
     collides with feat/search, feat/search-ui
     needs a restack once feat/search merges
to land exactly this set: git paw land feat/login feat/search feat/search-ui fix/typo
```

Each numbered line reads: the branch, its tip now (the commit it goes back to when it is held), `->`
its target, why that target, then the steps: a rebase
when the branch is behind or stacked, the gate, and how it lands. The indented lines are the
forecast. The last line is the command that lands exactly this set, in this order. Once git-paw
has timed a gate, the first line also says how long the longest one took, as a guide.

Here `feat/login` and `feat/search` each tick a different box in `tasks.md`; git-paw merges ticks,
so they `merge cleanly`. `feat/search` and `fix/typo` both rewrite the first line of `README.md`,
so the later of the two, `fix/typo`, will need its conflict resolved.

Under each line the plan lists the commits that land (`lands:`), and those that stay out:

- `leaves out, as it was only built on them`: its parent's commits, for a child git-paw made, or what
  `staging` had when git-paw put the branch there.
- `leaves out, as its own work starts after them by --base`: what you left out yourself.
- `leaves out, as they landed on main and were undone or changed there since`: if they were reverted,
  revert that to bring them back. git-paw knows a revert by the line `This reverts commit …` that git
  writes in its message.

When a branch holds the commits of another branch that hasn't landed, and this landing doesn't take
that one, the plan names it: `takes along the commits of feat/search, which it is built on and which
haven't landed`. So it does with the branch its type starts from, such as `main` for a fix that lands on
`release`.

A branch that changes git-paw's own config is marked `changes .git-paw/config.toml, which counts only
once it has landed`: this landing still goes by the copy on the base branch, so a branch can't loosen
the gate it has to pass.

In host mode git-paw reads each branch's request before it prints the plan, so each line says what
this landing will do: push it or force-push it (with the remote tip it replaces), open or retarget
a request, or record a merge. A force-push that rewrites a request someone approved is marked
`(rewrites an approved request)`.

Left-out branches follow the numbered lines (`left out: feat/one — nothing to land: main already
has its commits`), then the other branches ahead of the base.

With `--json`, the plan is the `plan` key of one document: see the
[CLI reference](../cli-reference.md).

### Whose commits land

git-paw lands a branch without a question when all of its work was made on it. That is so when:

1. git-paw knows where the branch started: it was made from its target, or `git paw provision` made it
   and noted the commit and the branch it started from;
2. git's own log of the branch (`git reflog <branch>`) shows that each commit was made on it;
3. nothing else came in. Taking in the target is fine, with `git merge main` or `git rebase main`, and
   so is amending or squashing your own commits.

Otherwise git-paw doesn't try to work out whose commit is whose. In local mode it lists the commits and
asks once, also with `--all`:

```text
not all of feat/search is known to be made on it: it merged staging. It would put these on main:
  1f3c2aa90b  Add the staging banner  (Kim, 3 days ago)
  9be04d1c22  Search by title  (you, 1 day ago)
Land all 2 commits of feat/search? [y/N]
```

- **Yes** lands them all.
- **No** leaves out that branch and the ones built on it; the others land.
- **Only a part:** `git paw land feat/search --base 1f3c2aa90b` lands what comes after that commit, and
  `--base main`, its target, lands all of it. The commit has to be in the branch: one its parent amended
  since is refused. The plan lists what stays out, and `git paw clean` prints
  how to bring that back.

git-paw remembers the answer until something else comes into the branch, and for that target only: a yes for
`staging` says nothing about `main`, which may lack more of what the branch holds. When your commits and others'
are mixed so that no single start fits, put them in order first with `git rebase -i main`, or answer yes.

With nobody at a terminal, also in `--dry-run`, such a branch is left out, and the reason holds both
commands. In host mode git-paw doesn't ask: the plan says what came in, and the request shows every
commit before anyone merges it.

It asks about more than others' work, since it can't tell the difference: after a merge you took back
with `git reset`, which may have kept its files, after a pull from your other computer, a merge of a
helper agent's branch, a cherry-pick or a revert, for a branch in a new clone, a copy of a branch, a
branch made by hand from another one, one you made to move commits off `main`, and a child you rebased
onto `main` yourself. git throws log lines away after 30 to 90 days; without them it asks too. It
doesn't ask about the branch a type starts from, so a release made from `develop` lands as usual, nor
about a long-lived branch itself.

One thing it can't see: others' work copied in as files and then committed on the branch, such as with
`git merge --squash`, `git apply`, `git checkout <branch> -- <file>` or a stash another agent made, and
one made part of a commit of yours with `fixup` in `git rebase -i`. git keeps no trace of where that
came from, so it counts as the branch's own. All worktrees of a repository share one list of stashes:
have agents make a commit instead of a bare `git stash`.

The plan, and your answer, are about the commits a branch had then. One that gets new commits
before its turn is skipped, and lands the next time.

### A plan every morning

`--dry-run` asks nothing, so it can run on a schedule: cron, a CI job or your harness's own timer.
This crontab line writes the plan each weekday at 8:

```text
0 8 * * 1-5  cd /home/you/src/app && git paw land --dry-run --json > "$HOME/land-plan.json"
```

Cron starts with a short `PATH`: name the folder git-paw is in, and in host mode the host's CLI, with
a `PATH=` line above it. This prints what is ready and what was left out:

```sh
jq -r '.plan.items[] | "\(.branch) -> \(.target)"' ~/land-plan.json
jq -r '.plan.left_out[] | "left out: \(.branch): \(.reason)"' ~/land-plan.json
```

Leave the landing itself to a person, or to a session a person asked to land.

## Targets

A branch lands on its type's `land`, else its type's `base`, else the default branch. A branch that
matches no type lands on the default branch; the plan says `matches no branch type: the default
branch`.

`--into <branch>` lands on that branch instead. With one branch it always applies. With several it
moves only those that would land on the default branch: a fix whose type lands on `release` still
goes there. In host mode a stacked branch's request still targets its parent, except that `--into`
with only the child named goes past a parent git-paw hasn't recorded for it yet. git-paw refuses
when the `--into` branch doesn't exist, and names the `git branch` command to make it. A branch held
on the way, or that a stopped run never reached, goes there too when you land it again without the
flag; another `--into` moves it.

A branch `land` put on `staging` first sits on top of everything `staging` had by then. git-paw knows
that, since it did it: landing the branch on `main` next leaves `staging`'s commits out, and the plan
lists them. After a second trip there, with new commits on both, the two are mixed, and git-paw
[asks](#whose-commits-land). So it does when you merged `staging` into the branch yourself.

A branch that landed only on `staging` still has to reach its own target: `status` names the
command, `git paw land <branch> --into main`, and `git paw clean` without names keeps the branch
until its own target or the default branch has the work. In local mode a `git paw land` without
names takes it to its own target too. To have `clean` remove such branches at once, set `keep_until_target = false` under
`[land]`. That only decides what is cleaned up: until the branch is cleaned, `git paw land` without
names still takes it on in local mode.

In host mode a request somebody else opened for a branch your clone never landed stays where it goes,
until `--into` moves it. Into the default branch, or one your config names, it moves to the branch's
own target. When it goes into a branch with an open request, that one is its parent; one that was
released before and got commits since isn't.

## Order and stacking

A branch is **stacked** on another, its **parent**, when:

- the other's tip is in its history, and the other has commits the base lacks;
- it was made from the other, by `git paw provision --from` or by hand, or you rebased it onto the
  other, which has more commits since;
- git-paw recorded that parent, in host mode, and you haven't rebased the branch off it.

Of several, the nearest one is the parent. Make a child with git-paw, so it knows where the child's own
work starts:

```sh
git paw provision --name search-ui --type feature --from feat/search
```

A child always lands after its parent. One that git-paw made lands only its own commits: its parent's
stay out, also when the parent was rebased, amended or squash-merged since, as long as the parent or the
target has them. When neither has, the child may need them, and git-paw [asks](#whose-commits-land). So
it does for a child you made by hand, unless its parent lands before it in the same run. A branch built
on several others, by merging them in, lands after all of them, and is held when one of them is.

The order:

- Named branches land in the order you named them, moved only to keep a child after its parent.
- Otherwise, branches with no conflict with their target go first, then those that collide with
  fewer other branches, then those with fewer conflicting paths, then by name.

In host mode a child's request targets its parent, not the base, also when you name only the child
and git-paw opened the parent's request before. Built on a branch that only the remote has, such as a
colleague's, it goes to its own target, and the plan says what it was made from and lists the commits. A
child you name alone that is built on several branches with a request, none of them on top of the
others, goes to its own target too, and the plan names whose commits it takes along. git-paw remembers
the parent across days until the parent lands. In local mode a child that lands on another branch than
its parent, such as a fix for `release` built on a feature for `develop`, leaves the parent's commits
out when both land together.

## The forecast

Before it touches anything, git-paw merges in memory, with `git merge-tree --write-tree`, each
branch with its target and each pair of branches. The plan shows:

| Line | Means |
|---|---|
| `conflicts with main in README.md` | Rebasing onto the target will conflict in these files. |
| `collides with fix/typo` | Landing both will conflict: the later one will need its conflict resolved. |
| `changes files feat/login-page also changes; they merge cleanly` | Both change a file, but git merges them. Shown, not counted. |
| `needs a restack once feat/search merges` | The later of two colliding branches. |

A parent and its child are never counted as colliding.

## Tick merges

Agents often tick boxes in a shared checklist, such as an OpenSpec `tasks.md`. Two branches that
tick different boxes in neighbouring lines conflict in git. git-paw resolves that conflict by
keeping every tick, both in the forecast and in the rebase.

It does this only in files `[land] ticks` names (by default every file called `tasks.md`), and only
when each side's only change is turning `- [ ]` or `* [ ]` into `[x]` or `[X]`. Unticking,
rewording, adding, removing or moving a line is a real change, and the conflict holds the branch as
any other would.

```toml
[land]
ticks = ["openspec/changes/*/tasks.md"]
```

## Rebase, then the gate once

Each branch is rebased onto its target's tip:

- in its own worktree, when that has no uncommitted changes;
- in a scratch worktree, set up like any other and removed afterwards, when the branch is checked
  out nowhere.

A branch whose worktree has uncommitted changes is held: `uncommitted changes in <path>: commit or
discard them, then land again`. So is one with untracked files that git doesn't ignore: the checks
would see them, and the commit that lands wouldn't have them. Commit, ignore or delete them. When
you know they don't matter, `git paw land <branch> --force` lands the branch without them. `--force`
means only that, "despite untracked files": it never overrides another hold.

A checkout with a rebase or bisect stopped halfway is skipped, even when you name its branch: finish
it or abort it first.

A branch is also held before its rebase when the target now tracks a file that git ignores in the
branch's worktree, such as a `.env`: the rebase would write over it. Move the file away first. When a
rebase moves a submodule to another commit, the hold names it: run `git submodule update` in the
worktree, then land again.

**Commits the target has already.** A commit whose change is on the target under another id drops
out of the rebase, unless a later commit there changed the same lines, which conflicts. The commits of
a branch git-paw landed that this one was built on stay out too, also when those lines changed since.
One that differs, even only in its
spacing, stops at a conflict rather than being taken for the same.

**Work the target undid.** What `land` put on the target, from this branch or from the one it was made
from, stays out once it is reverted there: revert the revert to bring it back. The plan lists it. What
you amended or squashed since lands again, and so does a commit that reached the target without `land`,
such as by a cherry-pick, and was reverted there. When you merged such undone work into a branch that has
commits of its own before it, no start leaves it out, and git-paw [asks](#whose-commits-land).

**Branches others land on.** The default branch and the ones your types name as `land` or `base` are
never rebased. `git paw land main --into release` lands when `release` only has to move forward, and
holds `main` otherwise: merge `main` into `release` then, not the other way round. In host mode such
a branch is held too while it has commits here that its remote copy lacks, since pushing them would
put them there unreviewed: land those from a branch of their own, or push them yourself. So is one
that `--into` was used on, unless its own request is open.

**Merge commits.** A rebase leaves merge commits out. When one holds changes of its own, such as a
conflict someone resolved in it, git-paw holds the branch rather than lose them: `its merge commit
3f1c9a2b4d holds changes of its own, which rebasing onto main would drop`. The hold shows how to see
them, and how to fold the branch into one plain commit. Use the commit it names: folded further
back, a branch built on another takes in that one's old commits, and what was taken out of them
since. When other branches are built on the one you fold, the hold gives the `git rebase --onto` for
them too. A merge that only combined ticks is fine.

Then the **gate** runs on the rebased commit: the checks the branch's type names in its `gate`, or
else the checks `[verify] gate` names. Each check is a named argument list under `[verify.checks]`.
`[verify] setup` runs first in a worktree that needs it, and again when the rebase changed a file
`setup_on` names. A check that runs longer than `[verify] timeout` (30 minutes by default) is
stopped with its whole process group and counts as failed.

The checks must leave the worktree as they found it. When one leaves a file git neither tracks nor
ignores, the branch is held, naming the files: a check may have needed them, and the commit wouldn't
have them. Ignore them, in the branch's own `.gitignore` or in `.git/info/exclude` for this clone, or
commit them. A line added to `.gitignore` on `main` doesn't reach a branch that lacks that commit.
`--force` on a named branch lands it anyway. A check that changes files git tracks, such as a
formatter, holds the branch too: run it on the branch and commit what it changes, or give the gate the
form of it that only checks.

Worktrees live inside the repository by default, under `.git-paw/worktrees/`. git ignores that folder,
but a test runner or linter started in the main checkout may still walk into it and run every
branch's tests too. Leave the folder out in that tool's own settings, or put worktrees beside the
repository with `[worktree] location = "../{repo}-{id}"`.

Results are kept per commit, as long as the check's argument list and `setup`'s stay the same. A
check that already passed on this commit doesn't run again, for example after you cleared a blocked
target. A bare `land` also reuses a failure kept for the same commit; a branch you name runs its
failed checks again.

Two settings change what lands:

- **No gate configured** (no `gate` anywhere): a branch already on its target's tip lands with no
  checks, and a branch that needs a rebase is held with `no gate configured, so a rebased commit
  can't land`. Set `gate = []` to land without checks on purpose.
- **`gate = []`**: no checks run.

To run the same checks without landing, use `git paw verify <branch>`: it runs them on the
branch's current tip and tells you when the target fails them too.

## Holds

When a branch can't land, git-paw holds it: it puts the branch back on its old tip, leaves the
target unchanged, and says why and what to do next.

git-paw never throws work away to do that. When the branch gained commits or you rebased it while its checks
ran, or someone changed files in its worktree, it stays as it is, and the hold names both tips: `feat/x
was moved or gained commits meanwhile, so it stays as it is: now at <new tip>, before landing at <old tip>`. A
branch that was worked on like that doesn't land even when its checks passed: land it again.

```text
feat/export: held — the gate failed on the rebased commit (test); the branch is back on its old tip, b428edbc94
  test failed; output: /home/you/.local/state/git-paw/app-3a79fcda/verify/139a4b2193…/test.log
  the rebased commit, 139a4b2193, is kept as refs/paw/held/feat/export; inspect it with: git log 139a4b2193…
  fix it (check it out with: git switch feat/export), commit, then: git paw land feat/export
  prompt for its agent: "git paw's gate failed for feat/export on checks test; read their output in the files above, fix the code, run the quick checks, and commit"
fix/typo: held — rebasing onto main conflicts
  conflicted: README.md
  resolve by hand in a checkout of fix/typo: git rebase main, fix the files, git add them, git rebase --continue
  then: git paw land fix/typo
  prompt for its agent: "rebase fix/typo onto main with `git rebase main` and resolve the conflicts in README.md, keeping both sides' intent; run the quick checks and commit"
```

For a branch built on one that landed, the command is `git rebase --onto main <commit>`: run it as
printed, since a plain `git rebase main` can bring that branch's old commits back.

When the branch has a worktree, the hold names it: `resolve by hand in <worktree>: ...` and
`fix it in <worktree>, commit, then: git paw land feat/export`.

A hold gives you:

- **The reason**, and for a conflict the conflicted files.
- **Each failed check's saved output**, a file in git-paw's state folder
  (`~/.local/state/git-paw/` unless `XDG_STATE_HOME` is set).
- **The commit the gate ran on**, after a failed gate, as `refs/paw/held/<branch>`, so you can look at
  exactly what failed, or check it out. The hold prints its id too: any process can move a ref, and
  `status` says so when something other than git-paw did.
- **What to do**: the commands to fix it by hand, and a prompt to hand to the branch's agent.

To move on, fix the branch (or pass the prompt to its agent), commit, then land it by name:

```sh
git paw land feat/export
```

`git paw status` shows the same hold until then:

```text
$ git paw status
local mode, base main
HELD feat/export: -> main; 1 ahead, 3 behind; gate failed (test), not on its current tip
  held: the gate failed on the rebased commit (test); the branch is back on its old tip, b428edbc94
  test failed; output: /home/you/.local/state/git-paw/app-3a79fcda/verify/139a4b2193…/test.log
  next: fix what the hold names, commit, then: git paw land feat/export
HELD fix/typo: -> main; 1 ahead, 3 behind
  held: rebasing onto main conflicts
  conflicted: README.md
  conflicts with main in README.md
  collides with feat/search-ui
  next: fix what the hold names, commit, then: git paw land fix/typo
feat/search-ui: -> main; 2 ahead, 3 behind
  collides with fix/typo
  next: git paw land feat/search-ui
feat/login: -> main; 0 ahead, 1 behind; gate passed; landed
  next: git paw clean feat/login
...
```

`git paw status <branch>` shows one branch in full: the hold's own steps and prompt again, and each
check's result with its saved output, the ones that passed too.

A hold stays on the board until the branch's tip moves or it lands. Until then `git paw status`
shows the branch first, marked `HELD`, with the branches waiting on it. After a failed gate or a
conflict a bare `land` leaves it out until it changes. Naming it tries again at once. A
branch stacked on a held branch is held too: `waits on feat/search, which is held`. One stacked on
a branch skipped as in use is skipped with it (`waits on feat/search, which was skipped as in
use`), so its parent's commits never reach the target through it.

`git paw verify <branch>` runs the gate on the branch as it is now, which is a quick way to check a
fix before you land again.

## Local mode: fast-forward only

In local mode (`[land] mode = "local"`, the default) a gated branch lands by fast-forwarding its
target. git-paw never makes a merge commit. A branch stacked on one that landed in an earlier run is
rebased without that parent's commits, as [whose commits land](#whose-commits-land) says.

When you amend a commit on a parent, its old version stays out of a child git-paw made, and the plan
lists it under `leaves out`. When you drop one there, such as with `git reset`, the child may need it, so
git-paw asks. It also asks about a child you rebased yourself, such as with `git rebase main`, since that
has its own copies of the parent's commits.

How the target moves depends on whether it is checked out:

- When the target is checked out, git-paw fast-forwards it there.
- When it is checked out nowhere, git-paw moves the branch ref.

When the target is checked out with uncommitted changes to files this landing changes, git-paw
refuses to touch them, before it runs any check:

```text
fix/typo: held — main is checked out in /home/you/src/app with uncommitted changes to files this landing changes; commit or set them aside, then land again
  files: README.md
```

Commit or stash those changes and land again. When you make such a change while the checks run, the
branch is held after them: it stays rebased and its gate result is kept, so the second run lands it
without running the checks again. Uncommitted changes to other files don't block a landing. A file git ignores there is
never written over either: when the branch brings a file of that name, the branch is held. So is every
branch while a rebase or bisect of the target is stopped halfway, or the target's worktree is gone.

When the branch has a copy on a remote, the output says so: the copy is behind it, or is now stale
because it has the commits from before the rebase.

## Worktrees in use

In v0.24.0 your harness starts the agents, so git-paw can't see them. It treats a worktree as in
use when:

- another process of yours (not git-paw) has its working folder in the worktree, including a
  shell you left there;
- the worktree's index, its `HEAD` log or a changed or untracked file was modified in the last two
  minutes, not counting git-paw's own rebases and checks;
- git's index lock is there.

A bare or `--all` landing skips a branch whose worktree looks in use:

```text
feat/login: skipped — its worktree looks in use (changed 0s ago); land it when its agent is done, or name it: git paw land feat/login
```

So after an agent's last commit, wait two minutes, or name the branch once you know the agent has
stopped. A branch you name lands with a warning that says what is still there, since an idle agent
session, an editor or a dev server often is. Three things skip a named branch too: git's index lock
(a git command is running there, or one crashed and left the lock), a rebase or bisect stopped
halfway, and commits it got after the plan was made.

A bare land that skipped every branch exits 2, because it did nothing; otherwise a skip exits 3.

`land` also refuses to run inside a worktree git-paw provisioned, so an agent can't land its own
branch. Run it from the main checkout.

## Signals and journals

Only one landing runs per target at a time. A second `land` onto the same target waits two
seconds, then refuses, naming the process that holds the lock. It exits 2 when it had done nothing
yet, and 1 when it had already landed or tried a branch onto another target; what landed before is
reported either way.

Before its first rebase onto a target, git-paw writes a journal of each branch's old tip. If you
press Ctrl-C, or `land` gets `SIGTERM` or `SIGHUP`, it puts every rebased branch back on its old
tip and exits 130, 143 or 129. What landed before that stays landed, and the output lists it. If
`land` is killed outright, the next `git paw land` puts the branches back before it plans (`a land
was killed: feat/x is back on its old tip, 1b2c3d4e5f`) and removes its scratch worktrees, and so
does `git paw doctor --fix`. A branch it can't put back yet is tried again the next time. One that
gained commits or was rebased by hand since is left as it is, with both tips named, and so is one that
had landed just before. A stopped rebase whose conflicts you already resolved and staged (`git add`) is
left for you to finish.

## Host mode

In host mode git-paw doesn't move your target. It pushes each gated branch and opens one request
(a pull request or merge request) per branch, then follows the requests across days. Turn it on
with a host preset:

```toml
[land]
mode = "host"
host = "github"   # or "gitlab"
```

The preset fills in the four commands git-paw needs: `request` opens a request, `state` prints a
branch's requests as JSON, `retarget` changes a request's target, and `login` checks you are logged
in. See [host presets](host-presets.md) for what each runs, the JSON `state` must print, how to
override one, and how to write them for another host.

What changes from local mode:

- git-paw fetches first, and rebases onto the remote's copy of the target (`origin/main`). Your
  local `main` is never moved: the plan says `the local base is never moved`.
- Each gated branch is pushed with its upstream set.
- Each branch gets one request. A stacked child's request targets its parent. A clone that never
  landed the stack goes by that target: it keeps the request there and follows the parent, also when
  it has no local branch of it.
- When the remote's target already has all of a branch's changes, git-paw holds the branch instead of
  pushing an empty one.
- `[land] checks` picks what runs before a push: `"gate"` (the default), `"quick"` (the
  `[verify] quick` checks), or `"none"` when the request's CI is the gate of record.

### Running again

Each later `land` runs `state` for every branch it follows and acts on what it finds:

| The request | git-paw |
|---|---|
| Open, nothing new | `up_to_date`, or `waiting` when the branch waits for its parent's request to merge. |
| Open, with new local commits | Runs the checks and pushes them: `pushed`. |
| Merged, by any merge method | Records the branch as landed: `landed`. When it has commits since, it says so: land it again and they get a request of their own. When nothing here tells which commits the merge took in, it holds the branch and says what to do. |
| Closed without merging | Follows the one you opened instead, from the same commits into the same branch or the one it lands on now, if there is one. Else holds it: `reopen it on the host, or give it up with git paw clean <branch>`. Some hosts close a request when the branch it targets is deleted: once that parent merged, naming the branch opens a new one into the parent's target. A branch stacked on one whose request was closed waits, unless its own request merged into its target, until you reopen that one or give it up with `git paw clean <parent>`; then its request goes into the target, with the given-up commits it is built on, and the plan names them. In a clone with no record of that parent, `git paw land <branch> --into <target>` does that. |
| The one git-paw recorded is gone | Holds it, naming the request. |
| Several open, none git-paw's | Holds it and lists them: close the extra ones, or take in the remote copy's commits first if one is this branch's, then land again. |
| From a fork, with the same branch name | Ignores it: it is somebody else's branch, unless your own login opened it from a commit git-paw pushed. |

How git-paw tells which request is the branch's, including one you opened by hand, is in
[host presets](host-presets.md).

A branch you name is rebased when it lacks its target's latest commit. A bare run leaves an open
request's branch where it is, unless its parent merged or moved, or the host says it conflicts.

`git paw status` shows each request's state, checks and link, and the next step. That is `git paw
land <branch>` with what it will do, such as `(pushes its new commits)` or `(rebases it and
pushes)`, or `(moves its request to main)`, whenever there is something to push or a request to
move, and with `--rewrite-remote` when that would replace commits git-paw didn't push. Otherwise it
is `fix the failing checks (test), commit, then: git paw land <branch>`, `address the review,
commit, then: git paw land <branch>`, `waits for feat/search, which is held`, or `waiting for review
and merge on the host`.

### Restacking after a merge

When a parent's request merges, git-paw restacks each child onto the target:

1. It rebases the child with `--onto` the target, starting after the parent tip it recorded when it
   stacked the child. Even after a squash merge, which leaves the parent's commits out of `main`,
   the child is left with only its own commits.
2. It runs the checks, then force-pushes with a lease, so the push fails if the remote copy moved
   since the fetch.
3. It retargets the child's request to the parent's target, with `[land] retarget`. Without that
   command, it tells you to retarget it on the host.

So run `git paw land` before you delete a merged parent's branch yourself: a host may close the
requests that still target it (see [host presets](host-presets.md#deleting-pushed-branches-delete_remote)
for GitHub and GitLab). `git paw clean` waits for that by itself. When the parent is already gone,
here and on the host, git-paw asks the host about it and restacks the child all the same. So it does
in a clone that still has the parent but never landed it.

Merging a child's request into its parent after the parent itself merged takes the child's commits
nowhere: only the parent's old branch gets them. git-paw sees that, and the next `land` opens a new
request for the child into the parent's target, saying why. When that merge also took in commits you
don't have, such as a reviewer's, and the child's remote copy is gone, it holds the child until you
bring them in. After a merge into a branch whose request was closed, the child waits until you
reopen that request or give the branch up with `git paw clean <parent>`.

A merge counts as landed only where the work was meant to go: on the default branch, on one your
config names, on the one you chose with `--into`, or on one that is there with no request of its
own. In any other branch, git-paw looks whether the work went on from there, and keeps the child
when it can't tell.

After any force-push it prints the tip it replaced and the command that puts it back.

The same restack runs when the parent's tip moved since git-paw stacked the child, for example
after the parent's agent addressed a review: the child is rebased `--onto` the parent's new tip,
again starting after the recorded one.

### Commits git-paw didn't push

The remote copy of a branch can have commits git-paw didn't push: you pushed it yourself, a
reviewer committed a suggestion, or the host merged the target in.

- **Commits the local branch lacks are never overwritten**, whatever flags you pass. When the local
  branch has none of its own, git-paw fast-forwards it to the remote copy first and says so. When
  both have commits the other lacks, it holds the branch and names the
  `git -C <path> pull --rebase origin <branch>` command that brings them in, after a `git switch
  <branch>` when it is checked out nowhere. When the target has all of those already, such as from an
  earlier branch of that name, it names the command that deletes the old copy instead.
- **Rewriting them needs your yes.** When the local branch has them all but landing would rebase
  them, git-paw asks at a terminal. Off one it skips the branch (exit 3): `landing would rewrite
  origin/feat/login, which has commits git-paw didn't push; land it with --rewrite-remote to allow
  that`. `--rewrite-remote` says yes in advance; the push still goes with a lease.
- **Commits someone took out of it stay out.** When the remote copy no longer has commits git-paw
  pushed, and the local branch still does, the branch is held: take them out of it too, or push them
  again with `--rewrite-remote`.
- **A merge of the target the host added** (its "update branch" button) counts as nothing new.
  git-paw leaves it there, and drops it the next time it pushes your commits, saying `without the
  merge the host added`. Once you pulled it, your commits go on top of it.

### When the host doesn't answer

A host command that fails, or takes longer than two minutes, holds the branch with the reason. A
push the remote refuses does too. Nothing is lost, and the next `land` that names the branch tries
again; a bare one does too once the branch has a request.
After one host command got no answer in that time, the rest of the run doesn't wait for the host again.

git's own commands have a limit too: 10 minutes for a fetch, and 60 for a push, a rebase or making a
worktree, which can run your own hooks or wait for a signing key. Ctrl-C stops any of them earlier.
When the limit stops git, a program its hook started may still be running; the hold, or the error that ends the landing, names the command.

When a push fails, git-paw fetches to see what became of it. A push that arrived although the
connection broke counts as pushed; for one that didn't, the branch goes back to its old tip. When the
fetch fails too, git-paw doesn't take those commits for pushed until it has seen them on the remote.

## A worked example over two days

This example runs in host mode with a stand-in host, so the links look like
`https://host.example/r/1`; with `host = "github"` they are your pull requests. Both worktrees were
made with `git paw provision`, and `feat/profile` was built on `feat/login`.

**Day one.** Both agents are done. git-paw has pushed neither branch before, so they are named, in
order:

```text
$ git paw land feat/login feat/profile
land plan, host mode (from origin; the local base is never moved):
  1. feat/login at 11c6b7a8bc -> main (type feature): gate: test, push, open a request into main
     lands:
       11c6b7a8bc  Add the login form  (you, 2 hours ago)
  2. feat/profile at 04e1340749 -> feat/login (stacked on feat/login): gate: test, push, open a request into feat/login
     lands:
       04e1340749  Show the profile page  (you, 1 hour ago)
to land exactly this set: git paw land feat/login feat/profile
feat/login: requested — pushed 11c6b7a8bc to origin/feat/login; opened a request into main
  request: https://host.example/r/1
feat/profile: requested — pushed 04e1340749 to origin/feat/profile; opened a request into feat/login
  request: https://host.example/r/2
```

The check lines (`check test: passed in 0s`) go to stderr and are left out here. `feat/profile`'s
request targets `feat/login`, so reviewers see only its own commit.

Later that day, running it again changes nothing and opens no second request:

```text
$ git paw land --all
...
feat/login: up_to_date — request open
  request: https://host.example/r/1
feat/profile: waiting — request open; waits for feat/login's request to merge
  request: https://host.example/r/2
```

**Overnight**, a reviewer squash-merges `feat/login` into `main`.

**Day two.** `git paw` shows what happened:

```text
$ git paw
host mode, base main
feat/login: -> main; 1 ahead, 1 behind; gate passed; request merged, https://host.example/r/1
  worktree: /home/you/src/app/.git-paw/worktrees/feat-login (git-paw)
  next: git paw land (records the merge and restacks what needs it)
feat/profile: -> feat/login; 1 ahead, 0 behind; gate passed; request open, https://host.example/r/2
  worktree: /home/you/src/app/.git-paw/worktrees/feat-profile (git-paw)
  next: git paw land feat/profile (rebases it and pushes)
merged since the last land: feat/login — their next step records that
next: `git paw land --dry-run`, then `git paw land`
Agent sessions: point them at `git paw help agents`.
```

Land again:

```text
$ git paw land --all
land plan, host mode (from origin; the local base is never moved):
  1. feat/login at 11c6b7a8bc -> main (type feature): its request merged: record it as landed
  2. feat/profile at 04e1340749 -> feat/login (stacked on feat/login): rebase onto origin/main, gate: test, force-push over origin/feat/profile at 04e1340749, update its request, retarget its request to main
     lands:
       04e1340749  Show the profile page  (you, 1 day ago)
     leaves out, as it was only built on them:
       11c6b7a8bc  Add the login form  (you, 1 day ago)
to land exactly this set: git paw land feat/login feat/profile
feat/login: landed — its request merged into main
  request: https://host.example/r/1
feat/profile: pushed — pushed 431a3ba17e to origin/feat/profile
  request: https://host.example/r/2
  force-pushed over origin/feat/profile at 04e1340749…; to put it back: git push --force-with-lease=feat/profile:431a3ba17e… origin 04e1340749…:refs/heads/feat/profile
  retargeted its request to main
```

`feat/profile` now holds only its own commit on top of the squash merge, and its request targets
`main`. Your local `main` hasn't moved; pull it when you like. Clean up after `feat/login`; git-paw
created the branch, so it deletes it:

```text
$ git paw clean
feat/login: removed its worktree; deleted the branch; deleted its remote copy; for 30 days `git branch feat/login 11c6b7a8bc` brings it back
```

When `feat/profile`'s request merges, the next `git paw land` records it, and `git paw clean`
removes it too.

## Afterwards: `git paw clean`

`git paw clean` removes what landed branches leave behind: the worktree git-paw made, the branch
when git-paw created it, in host mode the remote copy it pushed (with a lease, while it is still at a
commit git-paw pushed), and the held ref. It never deletes a branch that hasn't landed, and one with
commits since it landed counts as not landed. Without names it also keeps one that landed only on
another branch than its own target, such as `staging`, until that target or the default branch has the
work too ([`keep_until_target`](../configuration/README.md) turns that off). So it does when you solved a
conflict in a branch `main` already had, since git's log says the same of new work: `git paw clean
<branch>` removes it. A branch others land on, such as `develop`, stays here and on the remote when it
lands itself. Files git ignores go with their worktree without a question.

What it keeps, it names, with the reason: a worktree with a process working in it, a rebase or bisect
under way or uncommitted changes; a branch you made yourself; a remote copy with commits git-paw
didn't push; a worktree with a commit on no branch, with another branch checked out, or with commits in
a submodule, now or earlier, that none of its remotes has, even with `--force`; everything of a branch whose request it can't read; and a remote copy it couldn't
delete, or what is left of a branch whose cleaning failed, such as at its `on_remove` hook. The next
`clean` tries those last three again. While a branch stacked on the landed one still has to land, git-paw keeps its own record
of where the parent landed, since the child's rebase needs it, and the parent's remote copy, which the
child's request may still target. A later `clean` drops both.

When you deleted a worktree's folder yourself, it runs the `on_remove` hook, frees the port slot and
keeps the branch. To stop following a branch that won't land, name it: `git paw clean feat/spike`
removes its worktree and keeps the branch, and a `git paw land` without names leaves it out.

For 30 days after it deletes a branch, the branch's last commit stays in the repository, and the output
names the command that brings it back, such as `git branch feat/x 1f3c2aa90b`, and one for what you left
out of it with `--base`. For a branch it leaves to you to delete, such as one git-paw didn't create, `clean`
names that part as well and keeps it for 30 days after it finds the branch gone.
[`keep_deleted_days`](../configuration/README.md) changes how long; `0` keeps nothing.

It also drops check results and their saved output once they are 30 days old, except those of the
last gate of a branch git-paw follows.

See the [CLI reference](../cli-reference.md) for its flags.
