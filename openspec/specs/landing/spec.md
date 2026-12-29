# landing Specification

## Purpose

Landing finished branches safely: which branches, onto what, in what order, rebased and gated
once on the commit that lands, then fast-forwarded (local mode) or pushed and followed through
their requests until they merge (host mode), with every failure put back where it was.

## Requirements

### Requirement: Which branches

`git paw land <branch>...` SHALL land the named branches in that order; `--all` SHALL take, in local
mode, every branch with a worktree git-paw set up or adopted or of a configured type, and in host
mode every branch git-paw pushed or follows a request for (another branch is taken by naming it); a
bare `land` SHALL take the same set, show the plan and ask at a terminal, and off one SHALL refuse,
exiting 2, naming branch names or `--all`. A named branch built on an unlanded branch that isn't
taken SHALL say in the plan whose commits go along, unless its request goes into that branch. In a
repository with no git-paw config, a real `land` that names no branch SHALL refuse, exiting 2 and
naming the branches ahead of the base, since nothing says which are the person's; a `--dry-run`
SHALL show them all.

#### Scenario: Bare land off a terminal

- **WHEN** `git paw land` runs with stdin not a terminal
- **THEN** it exits 2 and its message names `--all`

#### Scenario: No config yet

- **GIVEN** a repository with no git-paw config and `feat/x` ahead of `main`
- **WHEN** `git paw land --all` runs, then `git paw land --all --dry-run`, then `git paw land feat/x`
- **THEN** the first exits 2 naming `feat/x`, with `main` unchanged; the second plans it; the third lands it

#### Scenario: Whose commits go along

- **GIVEN** `feat/child` made by hand from `feat/parent`, which hasn't landed
- **WHEN** `git paw land feat/child --base main` runs
- **THEN** the plan says that `feat/parent`'s commits go along

### Requirement: Whose commits land

The plan SHALL list, for each branch, the commits that land and those that stay out. A branch SHALL
land without a question when git-paw knows where it started (it was made from its target or from the
branch its type starts from, or `git paw provision` noted the commit and the branch it started from),
git's own log of the branch shows that every commit was made on it, and nothing else came in but the
target. An amend, a squash of its own commits and a rebase onto the target SHALL NOT change that. A
branch others land on SHALL need no question for what it holds.

A child git-paw made SHALL land only its own commits, as long as its parent or the target has the ones
it was built on, and so SHALL a branch git-paw itself put on another target first. One with no commit
of its own SHALL NOT count as landed. In local mode a yes and `--base` SHALL be remembered for the target
they were given for, until something else comes into the branch; for another target git-paw SHALL ask
again. What was said of a deleted branch SHALL NOT count for a new one with its name.

Of any other branch, local mode SHALL list the commits, say what came in, and ask once at a terminal,
also with `--all`. On a no, and off a terminal, it SHALL leave out that branch and the ones built on it;
off a terminal the reason SHALL name the command that lands all of it and the one that lands a part, on
the target the branch goes to in this landing. A merge commit made elsewhere that holds changes of its
own SHALL be listed with the commits that land and named as a reason.
`--base <commit>` SHALL land what the one named branch has after that commit, `--base <target>` all of
it, and SHALL refuse, exiting 2, a commit that isn't there, isn't in the branch or its target, or
leaves nothing of it. A branch here or a commit of that branch SHALL go before a tag or a branch only the
remote has of the same name, and `HEAD` SHALL be the one where the command runs; the
command a plan prints SHALL name that commit by its id. Host
mode SHALL show the reasons in the plan and SHALL NOT ask. git-paw SHALL NOT guess whose a commit is from
its content.

#### Scenario: Made on the branch

- **GIVEN** `feat/a` made from `main`, with two commits squashed into one, then rebased on a newer `main`
- **WHEN** `git paw land feat/a` runs off a terminal
- **THEN** it lands

#### Scenario: Another branch merged in

- **GIVEN** `feat/a` that merged `staging`, which has a commit `main` lacks
- **WHEN** `git paw land --all` runs off a terminal, then `git paw land feat/a` at one, answered with no
- **THEN** neither moves `main`, both list the commits, and the reason says that it merged `staging`

#### Scenario: Squashed after a merge

- **GIVEN** `feat/a` that merged `staging`, then `git reset --soft main` and one commit of it all
- **WHEN** `git paw land feat/a` runs off a terminal
- **THEN** it is left out, and the reason says that it merged `staging`

#### Scenario: Work the target undid, merged in

- **GIVEN** `feat/a` that landed and was reverted on `main`, and `feat/b`, which has a commit of its own
  and then merged it
- **WHEN** `git paw land feat/b` runs off a terminal
- **THEN** it is left out, and the reason says that it holds work that `main` undid

#### Scenario: A child moved onto a commit its parent dropped

- **GIVEN** `feat/b` made from `feat/a` and rebased by hand onto its newer commit, which `feat/a` then
  dropped with `git reset`
- **WHEN** `git paw land feat/a feat/b` runs off a terminal
- **THEN** `feat/a` lands and `feat/b` is left out

#### Scenario: A `--base` the branch doesn't hold

- **GIVEN** `feat/b` built on `feat/a`, whose commit was amended since
- **WHEN** `git paw land feat/b --base feat/a` runs
- **THEN** it exits 2 and says that `feat/a` isn't in `feat/b`

#### Scenario: A yes is remembered

- **GIVEN** that `feat/a`, held by its gate after a yes
- **WHEN** it gets a commit that fixes the gate and lands again, off a terminal
- **THEN** it lands without a question

#### Scenario: A yes for another target

- **GIVEN** `feat/a` on `staging`, on top of a commit `main` lacks, that landed there after a yes
- **WHEN** `git paw land feat/a --into main` runs off a terminal
- **THEN** `main` doesn't move, and the reason comes with the list of commits `main` would get

#### Scenario: The command for a branch sent elsewhere

- **GIVEN** `feat/a`, which git-paw can't say was all made on it
- **WHEN** `git paw land feat/a --into staging` runs off a terminal, then either command it printed
- **THEN** `feat/a` lands on `staging`, and `main` doesn't move

#### Scenario: The command after an earlier `--into`

- **GIVEN** `feat/a`, held by its gate on the way to `staging`, that has since got a commit somebody else made
- **WHEN** `git paw land feat/a --into main` runs off a terminal, then either command it printed
- **THEN** `feat/a` lands on `main`, and `staging` doesn't move

#### Scenario: Only what `--base` left out

- **GIVEN** `feat/a`, whose first commit `--base` left out in a landing its gate held, and whose others were dropped with `git reset --hard`
- **WHEN** `git paw land feat/a` runs, then `git paw clean`
- **THEN** it is left out as having nothing to land, with the command that lands that commit, and `clean` keeps it

#### Scenario: `HEAD` as the start

- **GIVEN** a clone with `feat/a` checked out, in the main checkout or in a worktree made by hand, on top of a commit somebody else made
- **WHEN** `git paw land feat/a --base HEAD~1` runs there
- **THEN** `main` gets the last commit of `feat/a` and not the other one

#### Scenario: A plan's command in another folder

- **GIVEN** a plan made with `--base HEAD~1` in a worktree made by hand
- **WHEN** the command it prints runs in the main checkout
- **THEN** it lands the commits the plan listed

#### Scenario: A name used again

- **GIVEN** a yes for `feat/a`, deleted since, and a new `feat/a` made from `staging`
- **WHEN** `git paw land feat/a` runs off a terminal
- **THEN** it is left out

#### Scenario: A part of a branch

- **GIVEN** `feat/b` made by hand from `feat/a`, which hasn't landed
- **WHEN** `git paw land feat/b --base feat/a` runs
- **THEN** `main` has the commits of `feat/b` and none of `feat/a`

#### Scenario: A child git-paw made

- **GIVEN** `feat/b` made with `git paw provision feat/b --from feat/a`
- **WHEN** only `feat/b` is landed
- **THEN** it lands without a question, and the plan lists the commits of `feat/a` as staying out

#### Scenario: A child put on its landed parent

- **GIVEN** that `feat/b`, put on the rebased `feat/a` with `git rebase feat/a`, and `feat/a` landed in an earlier run
- **WHEN** `git paw land feat/b` runs off a terminal
- **THEN** it lands with only its own commits

#### Scenario: A child nobody has worked on

- **GIVEN** that `feat/b`, with no commit of its own yet
- **WHEN** `git paw land feat/b` runs, then `git paw clean`
- **THEN** it is left out as having nothing to land, in host mode it gets no request, and `clean` keeps it

#### Scenario: A branch landed on `staging` first

- **GIVEN** `staging` with a commit `main` lacks, and `feat/a` landed there with `--into staging`
- **WHEN** `git paw land feat/a` runs off a terminal
- **THEN** `main` has the commit of `feat/a` and not the one of `staging`

#### Scenario: Made from the branch its type starts from

- **GIVEN** a type that starts from `develop` and lands on `main`, and `release/1` made from `develop`
- **WHEN** it is landed
- **THEN** it lands on `main` with what `develop` had, without a question

### Requirement: What is left out

A `land` that names no branch SHALL leave out, listing each with the reason and the way on: a branch
unchanged since a failed gate or a conflict held it; a branch built on one left out; a branch whose
remote copy git-paw neither made nor pushed first, unless it knows that the person opened its
request; and, once git-paw knows who opens its own requests, a branch whose request someone else
opened. git-paw SHALL remember the person's login from the requests it opened, also once those
branches are cleaned away. Naming such a branch SHALL land it. A branch held for any other reason
SHALL be tried again. A named branch left out although it has work, because its target is missing or
its name matches two types, SHALL make the run exit 3 when the others land.

#### Scenario: A held branch is left out

- **GIVEN** a branch held by a failed gate and unchanged since
- **WHEN** `git paw land --dry-run --json` runs
- **THEN** the plan has no items, and `left_out` gives the hold as the reason

#### Scenario: A branch built on a held one

- **GIVEN** `feat/child` built on `feat/parent`, which a failed gate holds
- **WHEN** `git paw land --all` runs
- **THEN** both are left out, `feat/child` as waiting on `feat/parent`, and the target is unchanged

#### Scenario: A named branch with no target

- **GIVEN** a type whose branches land on `release`, which doesn't exist
- **WHEN** `git paw land feat/a fix/b` runs, with `fix/b` of that type
- **THEN** `feat/a` lands, `fix/b` is left out with the command that makes `release`, and it exits 3

#### Scenario: A hold no commit would fix

- **GIVEN** a branch held because `[land] request` failed after its push
- **WHEN** `git paw land --all` runs once the host answers again
- **THEN** its request is opened

#### Scenario: Host mode's bare set

- **GIVEN** host mode, `feat/a` pushed by git-paw and `feat/private` never pushed
- **WHEN** `git paw land --all` runs
- **THEN** only `feat/a` is taken, and the plan lists `feat/private` among the other branches

#### Scenario: A branch someone else pushed

- **GIVEN** local mode and `feat/theirs`, whose remote copy git-paw didn't push
- **WHEN** `git paw land --all` runs, then `git paw land feat/theirs`
- **THEN** the first exits 2 with `feat/theirs` left out, saying to name it to land it; the second lands it

#### Scenario: A request someone else opened

- **GIVEN** host mode, a request git-paw opened for `feat/mine`, and one that `them` opened for `feat/theirs`
- **WHEN** `git paw land --all` runs
- **THEN** it takes `feat/mine` and leaves out `feat/theirs`, saying that `them` opened its request

### Requirement: Targets

Each branch SHALL land on its type's `land` branch, or else on the default branch; in host mode a
stacked branch's request SHALL target its parent. `--into <branch>` SHALL replace the target of a
single named branch, and with several branches only the target of those that would land on the
default branch; in host mode a stacked branch SHALL keep its parent, and a request already sent to a
branch SHALL stay there in later runs until another `--into` moves it. A branch whose target doesn't
exist SHALL be left out, named or not, saying what to do about it, and the others SHALL still land.
The default branch, and each branch a type lands on or starts from, SHALL never be rebased: naming
one SHALL land it only when its target can move forward to it, and hold it otherwise, never telling
to merge that target into the default branch. Branch names SHALL match exactly, also on a disk that
ignores case.

#### Scenario: A fix cut from the wrong branch

- **GIVEN** a fix whose type lands on `release`, made from `main`, which has commits `release` lacks
- **WHEN** the plan is shown
- **THEN** it says that the fix takes along the commits of `main`

#### Scenario: A child sent past its parent

- **GIVEN** a child landed with `--into main` while its parent's request is open
- **WHEN** it gets another commit and is landed by name
- **THEN** its request stays on `main`

#### Scenario: Landing into another branch

- **GIVEN** `feat/a`, which lands on `main`, and `fix/b`, whose type lands on `release`
- **WHEN** `git paw land feat/a fix/b --into next --dry-run` runs, then `git paw land fix/b --into next --dry-run`
- **THEN** the first plan lands `feat/a` on `next` and `fix/b` on `release`; the second lands `fix/b` on `next`

#### Scenario: Into another branch, over several days

- **GIVEN** host mode and a request that `git paw land feat/a --into release` opened
- **WHEN** `git paw land --all` runs later
- **THEN** the request still targets `release`

#### Scenario: Held on the way into another branch

- **GIVEN** `git paw land feat/x --into release`, which held `feat/x`
- **WHEN** it is fixed and `git paw land feat/x` runs
- **THEN** it lands on `release`

#### Scenario: The branch an earlier `--into` chose is gone

- **GIVEN** that request, and `release` deleted on the remote since
- **WHEN** `git paw land` runs
- **THEN** the branch goes where its type lands, and its merge there is recorded

#### Scenario: A target that doesn't exist

- **GIVEN** `fix/b`, whose type lands on `release`, and no branch `release`
- **WHEN** `git paw land feat/a fix/b` runs
- **THEN** `feat/a` lands, and `fix/b` is left out with the command `git branch release main`

### Requirement: Dry run

`git paw land --dry-run` SHALL print the plan (order, each branch's tip, targets, parents, forecast
collisions) and change nothing; with no config it SHALL take every branch ahead of the base. The
plan SHALL say when a branch changes `.git-paw/config.toml`, which counts only once it landed. In
host mode the plan SHALL list each push, force-push with the remote tip it replaces, new request,
retarget and merge to record, and mark a force-push that rewrites an approved request.

#### Scenario: Old tips and git-paw's own config

- **GIVEN** a branch that changes `.git-paw/config.toml`
- **WHEN** `git paw land <branch> --dry-run` runs
- **THEN** the plan names the branch's tip and says that it changes `.git-paw/config.toml`

#### Scenario: Host mode's steps

- **GIVEN** a parent whose request merged and a child whose request is approved
- **WHEN** `git paw land --dry-run` runs
- **THEN** the plan records the parent's merge, force-pushes the child marked as rewriting an approved request, and retargets it, and nothing is pushed

#### Scenario: No config

- **GIVEN** a repository with no git-paw config and two branches ahead of `main`
- **WHEN** `git paw land --dry-run --json` runs
- **THEN** it exits 0, lists both branches, says no branch type matched, and `main` is unchanged

### Requirement: Order and stacking

Branches SHALL land in the order named, or else ordered so that branches without conflicts go
first; a branch built on another branch in the set (its parent) SHALL land after it and SHALL NOT
replay the parent's commits. A branch built on several SHALL land after all of them, and wait when one
of them doesn't land. A child git-paw made and lands in a later run than its parent SHALL NOT replay
the parent's commits either. A branch is built on another when that one's tip is in its history, or when
it was made from that one or rebased onto it and that one still has the commits; the parent is the
nearest such branch: never one that another of them is built on.

#### Scenario: The bottom of a stack that went on

- **GIVEN** `feat/c` built on `feat/b`, built on `feat/a`, which got two commits since
- **WHEN** all three are landed in host mode
- **THEN** the request of `feat/c` goes into `feat/b`

#### Scenario: A parent that went on and was rebased

- **GIVEN** a parent that changed a file of its own again after a child was made, and that was rebased by `land` or by hand
- **WHEN** both are landed
- **THEN** the child lands with only its own commit, without a conflict

#### Scenario: A child some days later

- **GIVEN** a parent that was rebased as it landed, a later change on `main` to the same lines, and a child git-paw made from the parent's old tip
- **WHEN** `git paw land <child>` runs
- **THEN** it lands with only its own commit

#### Scenario: A branch built on two

- **GIVEN** `feat/c` built on `feat/a` with `feat/b` merged in, and a gate `feat/b` fails
- **WHEN** all three are landed
- **THEN** `feat/a` lands, `feat/b` and `feat/c` are held, and `main` has none of `feat/b`

#### Scenario: A stacked child

- **GIVEN** `feat/child` built on `feat/parent`, both named child first
- **WHEN** `git paw land feat/child feat/parent` runs
- **THEN** `feat/parent` lands first, and `main`'s history holds the parent's commit once

### Requirement: Forecast

Before landing, git-paw SHALL forecast, without touching any worktree, which branches conflict
with the target or with each other, and mark a branch that collides with an earlier one to
restack after it.

#### Scenario: Two branches change one file

- **GIVEN** `feat/a` and `feat/b` both write `same.txt`
- **WHEN** both are landed in that order
- **THEN** the plan shows `feat/b` colliding with `feat/a`, `feat/a` lands, and `feat/b` is held naming `same.txt`, its tip unchanged

#### Scenario: Two branches move a submodule

- **GIVEN** `feat/a` and `feat/b`, which put one submodule on different commits
- **WHEN** both are landed in that order, together with another branch
- **THEN** the plan shows `feat/b` colliding with `feat/a`, `feat/b` is held, and the other two land

#### Scenario: A file with an odd name

- **GIVEN** a branch and its target that both write a file whose name has a space, quotes and an `å`
- **WHEN** `git paw land <branch> --json` runs
- **THEN** the forecast and the hold name the file as it is, without git's quoting

### Requirement: Tick merges

git-paw SHALL resolve a rebase conflict in a `[land] ticks` file (default every `tasks.md`) that is
made only of checkbox ticks by keeping every tick.

#### Scenario: Two branches tick different boxes

- **GIVEN** `feat/one` ticks the first box of `tasks.md` and `feat/two` the second
- **WHEN** both land
- **THEN** `tasks.md` on `main` has both boxes ticked

### Requirement: The gate runs once on the commit that lands

Each branch SHALL be rebased onto its target, then gated on the rebased commit with the gate the
target's side configures, never one the branch brings. On a conflict the branch SHALL stay on its
old tip; on a failed gate it SHALL be put back there, the rebased commit kept as
`refs/paw/held/<branch>`, and the hold recorded with the failed checks and their saved output. A
branch that gained commits or uncommitted changes meanwhile SHALL NOT land and SHALL never be reset:
it stays as it is, and the hold names both tips. Neither SHALL a rebase that git-paw didn't run be
undone, whether the person did it while the gate ran or after a kill.

#### Scenario: A rebase by hand while the gate ran

- **GIVEN** a person who rebases the branch and resolves a conflict while its gate runs and fails
- **WHEN** the landing ends
- **THEN** the branch stays at the person's result, and the hold names it and the tip from before

#### Scenario: A failed gate

- **GIVEN** a branch that fails the gate after rebasing
- **WHEN** `git paw land <branch> --json` runs
- **THEN** it exits 3, the branch is back on its old tip, the target is unchanged, `refs/paw/held/<branch>` is the rebased commit, and the outcome names the check and its output file

#### Scenario: A commit made while the gate ran

- **GIVEN** an agent that commits in the branch's worktree while its gate runs and fails
- **WHEN** the landing ends
- **THEN** the branch is on the agent's commit, and the hold names it and the tip from before the landing

#### Scenario: A branch that loosens the gate

- **GIVEN** a branch that sets `gate = []` in `.git-paw/config.toml`, and a gate on the base that fails for it
- **WHEN** the branch is landed
- **THEN** it is held

#### Scenario: Files the checks leave behind

- **GIVEN** a check that passes and leaves a file git neither tracks nor ignores
- **WHEN** `git paw land <branch>` runs, then, with the file deleted, `git paw land <branch> --force`
- **THEN** the first holds the branch naming the file, its tip unchanged, and keeps no result; the second runs the check again and lands the branch

### Requirement: Nothing is lost by the rebase

A merge commit on the branch that holds changes neither side made SHALL hold the branch naming the
files, since a rebase would drop them; any other merge commit SHALL be dropped by the rebase. When
git refuses a rebase without a conflict, the hold SHALL say what git said. Only a commit whose exact
change the target still holds SHALL drop out: one that differs in spacing, or that the target
reverted, SHALL be applied, unless that very commit is in the target's history or a landing put it
there under another id, and of two alike commits only as many as the target holds. A rebase or fast-forward SHALL NOT write over a file git
ignores: the branch SHALL be held naming it. One branch that can't be rebased or compared, such as
one with no history in common or with a `git am` stopped in its worktree, SHALL be held and the
others SHALL still land.

#### Scenario: A fix to the spacing only

- **GIVEN** `main` with an early copy of a commit, and a branch that amended it to change its indentation
- **WHEN** the branch is landed
- **THEN** it is held on the conflict, its tip unchanged

#### Scenario: A parent that went on

- **GIVEN** a child made from its parent, which got another commit since and is held
- **WHEN** both are landed
- **THEN** the child is held too, and nothing of the parent reaches the target

#### Scenario: A parent rebased since

- **GIVEN** a child made from its parent, which `land` or the person rebased since and which is held
- **WHEN** both are landed
- **THEN** both are held, and nothing of the parent reaches the target

#### Scenario: A parent that landed and went on

- **GIVEN** a parent that landed, got another commit and is held, and a child made from that commit
- **WHEN** both are landed
- **THEN** the child is held too, and nothing of the parent's new work reaches the target

#### Scenario: A commit moved to a branch of its own

- **GIVEN** a branch whose first commit was given a branch of its own, and which was rebased onto a newer `main` without it
- **WHEN** the plan for the new branch is shown
- **THEN** it lands on `main`, stacked on nothing

#### Scenario: Work landed again after a revert

- **GIVEN** a branch that was rebased as it landed, reverted on `main`, and a new branch made from its old tip with a commit of its own
- **WHEN** the plan for the new branch is shown
- **THEN** it says that the reverted commits stay out

#### Scenario: Work reverted under its own id

- **GIVEN** a branch that landed as it was, `git revert` of its commit on `main`, and a commit on the branch since
- **WHEN** the plan for it is shown
- **THEN** it says that the reverted commit stays out, and no longer once that revert is reverted
- **AND** it says the same when `git revert -m 1` took back the merge that landed it, and nothing on a branch cut from `main` in between, but the same on one built on the branch that landed

#### Scenario: Somebody's merge in the target

- **GIVEN** a merge commit with a resolved conflict in `main`, and a branch started after it
- **WHEN** `main` moves on and the branch is landed
- **THEN** that merge doesn't hold it

#### Scenario: A commit in the middle of a stack

- **GIVEN** three stacked branches with requests, the middle one with a new commit
- **WHEN** all three are landed
- **THEN** the top one is rebased onto the middle one, and its request stays there

#### Scenario: A target merged into a stacked branch

- **GIVEN** a stacked branch that `main` was merged into, and a commit of `main` from before that, reverted since
- **WHEN** the stack lands
- **THEN** the reverted change stays out

#### Scenario: A change the target reverted

- **GIVEN** `main` that took and reverted the first of a branch's two commits
- **WHEN** the branch is landed
- **THEN** `main` has both commits' changes

#### Scenario: An ignored file in the way

- **GIVEN** an ignored `.env` in the branch's worktree, and `main` that tracks `.env` now
- **WHEN** the branch is landed
- **THEN** it is held naming `.env` before its gate, and the file is as it was

#### Scenario: A merge with changes of its own

- **GIVEN** a branch that merged `main` and added a file in the merge commit
- **WHEN** the branch is landed
- **THEN** it exits 3 naming the file, and the branch keeps its tip

#### Scenario: A merge with changes of its own on an amended parent

- **GIVEN** `feat/b` made from `feat/a`, with such a merge, and `feat/a` amended since to take out a file
- **WHEN** `feat/b` is held, made one commit as the hold says, and landed
- **THEN** `main` has what the merge held, and not that file, nor what `main` undid since that merge

#### Scenario: A plain merge

- **GIVEN** a branch that merged `main` with nothing added
- **WHEN** the branch is landed
- **THEN** it lands, and `main` has no merge commit

#### Scenario: A hook that refuses the rebase

- **GIVEN** a `pre-rebase` hook that fails with a message
- **WHEN** the branch is landed
- **THEN** it is held with that message and no conflicted files, its tip unchanged

### Requirement: Local mode moves the target by fast-forward only

In local mode a gated branch SHALL land by fast-forwarding its target; when the target is checked
out with uncommitted changes to files the landing changes, the branch SHALL be held naming them. While
a rebase or bisect of the target is stopped halfway, or its worktree's folder is gone, the branch SHALL
be held saying so.

#### Scenario: Uncommitted changes in the main checkout

- **GIVEN** `main` checked out with an uncommitted edit to `README.md`, and a branch that changes it
- **WHEN** the branch is landed
- **THEN** it exits 3, `main` is unchanged, and the outcome names `README.md`

#### Scenario: The target edited while the gate ran

- **GIVEN** `main` checked out, and `README.md` edited there while the gate of a branch that changes it runs
- **WHEN** the gate passes
- **THEN** the branch is held naming `README.md`, `main` is unchanged and the edit is still there

### Requirement: Worktrees in use

A branch whose worktree has a process working in it or changes in the last two minutes SHALL be
skipped as in use, unless named, when it SHALL land with a warning naming what is there; git's index
lock, and a rebase or bisect stopped halfway there, SHALL skip a named one too. One with uncommitted
changes SHALL be held naming the files, even with `--force`, and one with untracked files that git
doesn't ignore SHALL be held naming them, unless named with `--force`. A branch that isn't at the
commit the plan had SHALL be skipped, named or not, unless an earlier step of the same landing
moved it there. `land` SHALL refuse to run
from a task worktree, and a bare land whose branches were all skipped as in use SHALL exit 2.

#### Scenario: A process working in the worktree

- **GIVEN** a process whose working directory is the branch's worktree
- **WHEN** `git paw land --all --json` runs
- **THEN** the outcome is `skipped` and it exits 2; named, the branch lands with a warning

#### Scenario: A rebase stopped halfway

- **GIVEN** a branch whose worktree has a rebase stopped at a conflict
- **WHEN** `git paw land <branch>` runs
- **THEN** the outcome is `skipped`, and the branch and the stopped rebase are as they were

#### Scenario: Untracked files

- **GIVEN** a branch whose worktree has a file git neither tracks nor ignores
- **WHEN** `git paw land <branch>` runs, then with `--force`
- **THEN** the first exits 3 naming the file, with no check run; the second lands the branch and leaves the file

#### Scenario: Uncommitted changes in the branch's worktree

- **GIVEN** a provisioned branch with an uncommitted edit
- **WHEN** `git paw land <branch> --force --json` runs
- **THEN** it exits 3 and the outcome names the edited file

#### Scenario: Landing from a task worktree

- **WHEN** `git paw land <branch>` runs inside a worktree git-paw provisioned
- **THEN** it exits 2 saying to run it from the main checkout

### Requirement: Signals put back what was rebased

On Ctrl-C, `SIGTERM` or `SIGHUP`, at a question too, `land` SHALL put every branch it rebased back
on its old tip and exit 128 plus the signal number; after a signal or an error it SHALL still
report and record what landed before. A journal written before each rebase SHALL let the next
`land` or `doctor --fix` restore after a kill and remove its scratch worktrees; neither SHALL touch
a landing that still runs.

#### Scenario: Interrupted during the gate

- **GIVEN** a gate check that sends `SIGINT` to `land`
- **WHEN** the branch is landed
- **THEN** it exits 130, the branch and target are unchanged and no journal is left

#### Scenario: Killed during the gate

- **GIVEN** a `land` killed while a check ran in a scratch worktree
- **WHEN** the next `land` runs
- **THEN** it first puts the branch back on its old tip and removes the scratch worktree

#### Scenario: Killed, and the worktree deleted since

- **GIVEN** a `land` killed after it rebased a branch in its worktree, whose folder was then deleted
- **WHEN** the next `land` or `doctor --fix` runs
- **THEN** the branch is back on its old tip

### Requirement: Host mode pushes and follows requests

A branch whose changes its target already has SHALL be held, not pushed. In host mode git-paw SHALL
fetch, push each gated branch with its upstream set, open one request per branch with `[land]
request` (a child's targeting its parent), and on later runs read each request with `[land] state`:
a merged request marks the branch landed, a closed one holds it. A request from a fork, whose branch
only shares the name, SHALL NOT count as the branch's unless git-paw followed it, or the person's
own login opened it from a commit git-paw pushed. Commits made since a request merged SHALL get a
request of their own; when nothing tells which commits a merge took in, the branch SHALL be held and
nothing deleted. With `[land] checks = "none"` no check SHALL run, the request's CI being the gate.
A host command that fails or gives no answer in two minutes, and a refused push, SHALL hold the
branch with the reason: what the command said on stderr, or else on stdout, or that it said nothing;
after one host command gave no answer, the rest of the run SHALL NOT wait for another. A push git
reports as failed SHALL count as pushed when the remote has the commit; while that can't be seen,
its commits SHALL NOT be taken for merged. A git command that waits on a remote or on a program of
the project's SHALL stop on a signal, except the fast-forward of the target's own checkout, and
after 10 minutes for a fetch or 60 for the rest.

#### Scenario: Running again changes nothing

- **GIVEN** two branches pushed with open requests
- **WHEN** `git paw land --all` runs again
- **THEN** the outcomes are `up_to_date` and `waiting`, and no second request is opened

#### Scenario: A closed request

- **GIVEN** a branch whose request was closed unmerged
- **WHEN** `git paw land <branch>` runs
- **THEN** it exits 3, naming reopening the request as the way on

#### Scenario: A request someone replaced

- **GIVEN** a closed request, and another opened by hand from the same commit
- **WHEN** `git paw land <branch>` runs
- **THEN** it follows the other one, and opens none

#### Scenario: Unpushed commits on a branch others land on

- **GIVEN** host mode and a commit on the local `main` that `origin/main` lacks
- **WHEN** `git paw land main --into develop` runs
- **THEN** `main` is held, and `origin/main` hasn't moved

#### Scenario: New commits on a branch that took another

- **GIVEN** `feat/a` with an open request, which took `feat/b` through `--into feat/a`, and a commit on it since
- **WHEN** `git paw land feat/a` runs
- **THEN** it is gated and pushed to its own request

#### Scenario: A second target for a branch that landed

- **GIVEN** host mode, `feat/a` squash-merged into `main`, a commit on it since, and a `release` that has none of it
- **WHEN** `git paw land feat/a --into release` runs
- **THEN** its request into `release` holds all of its commits

#### Scenario: An amended branch after a revert

- **GIVEN** host mode and a branch of two commits that was squash-merged and reverted, and whose last commit was amended
- **WHEN** `git paw land <branch>` runs
- **THEN** both changes are pushed

#### Scenario: A child in a clone that never landed it, its parent rewritten

- **GIVEN** a request from `feat/b` into `feat/a`, and a clone that never landed either, where `feat/a` was amended on the host since
- **WHEN** `git paw land feat/b --rewrite-remote` runs
- **THEN** the request still goes into `feat/a`, and `feat/b` sits on the amended commit

#### Scenario: A child rebased off its parent

- **GIVEN** `feat/b` stacked on `feat/a`, both with requests, and `git rebase --onto main feat/a feat/b` run by hand
- **WHEN** `git paw land feat/b` runs
- **THEN** its request goes into `main`

#### Scenario: A child rebased with its parent's commits

- **GIVEN** `feat/b` stacked on `feat/a`, which hasn't landed, and `git rebase main` run in `feat/b`
- **WHEN** `feat/b` is landed
- **THEN** in host mode its request stays on `feat/a`, and in local mode git-paw lists the commits and asks

#### Scenario: A child squashed with its parent's commits

- **GIVEN** host mode, `feat/b` stacked on `feat/a`, squashed into one commit with a new message and rebased onto `main`
- **WHEN** both are landed and `feat/a` is held
- **THEN** `feat/b` waits for it

#### Scenario: A child moved onto another branch

- **GIVEN** `feat/b` stacked on `feat/a`, and `git rebase --onto feat/x feat/a` run in it, where `feat/x` has a request of its own
- **WHEN** `git paw land feat/b` runs
- **THEN** its request goes into `feat/x`

#### Scenario: A request somebody else sent elsewhere

- **GIVEN** a clone that never landed `feat/a`, whose request somebody opened into `release`, which no branch type names
- **WHEN** `git paw land feat/a` runs
- **THEN** its request stays there, and `--into main` moves it

#### Scenario: A request into a branch released before

- **GIVEN** a clone that never landed `feat/a`, whose request goes into `epic`, which no branch type names, was merged into `main` once and got commits since
- **WHEN** `git paw land feat/a` runs
- **THEN** its request stays in `epic`

#### Scenario: A child of an amended parent

- **GIVEN** `feat/b` made from `feat/a`, whose commit was amended since to take out a file
- **WHEN** both are landed, together or `feat/a` first
- **THEN** that file isn't on the target

#### Scenario: A child put by hand on a parent that was amended since

- **GIVEN** `feat/b`, put on `feat/a` with `git rebase feat/a`, and `feat/a` amended since to take out a file
- **WHEN** both are landed off a terminal
- **THEN** `feat/a` lands, `feat/b` is left out with the old commit listed, and `--base` with that commit lands `feat/b` without the file

#### Scenario: An amend the parent gave up

- **GIVEN** host mode, `feat/b` made from `feat/a` after an amend that added a file, and `feat/a` reset since to what it was before that
- **WHEN** `feat/b` is landed
- **THEN** its request holds that file

#### Scenario: A landed branch after a pull

- **GIVEN** `feat/a` landed on `main`, whose commit got another id by a `git pull --rebase` there, and a later commit that takes its file out
- **WHEN** `git paw land --all` runs
- **THEN** `feat/a` is left out as having nothing to land, and the file stays out

#### Scenario: Work given up by its parent

- **GIVEN** `feat/b` that git-paw made from `feat/a`, whose last commit was dropped by a `git reset` since
- **WHEN** both are landed in local mode off a terminal
- **THEN** `feat/b` is left out, and the reason says that `feat/a` doesn't have that commit any more

#### Scenario: A branch whose amended copy landed first

- **GIVEN** `feat/part` made from `feat/a`, its commit amended there to have one of two files, and landed
- **WHEN** `feat/a`, which has another commit by now, is landed
- **THEN** both files and that commit are on the target

#### Scenario: A conflict in a child of a squashed parent

- **GIVEN** `feat/a` squash-merged, and `feat/b`, stacked on it, held on a conflict
- **WHEN** its command is run, the conflict resolved and `feat/b` landed
- **THEN** its request has only its own commits

#### Scenario: A child moved down its stack

- **GIVEN** `feat/c` on `feat/b` on `feat/a`, and `git rebase --onto feat/a feat/b` run in `feat/c`
- **WHEN** `git paw land feat/c` runs
- **THEN** its request goes into `feat/a`

#### Scenario: A clone behind the request's branch

- **GIVEN** a clone that never landed `feat/a` and has it one commit behind the remote copy its request is from
- **WHEN** `git paw land feat/a` runs
- **THEN** it is fast-forwarded to the remote copy and follows that request

#### Scenario: Releasing a branch others land on

- **GIVEN** `develop`, whose remote copy gained merged features the local one lacks
- **WHEN** `git paw land develop` runs
- **THEN** it is fast-forwarded first, and held rather than rebased when `main` has commits it lacks

#### Scenario: A fork's branch of the same name

- **GIVEN** a branch with no request, and an open one from a fork whose branch has the same name
- **WHEN** git-paw picks the branch's request
- **THEN** it finds none

#### Scenario: The request's CI is the gate

- **GIVEN** `[land] checks = "none"`
- **WHEN** a branch is landed
- **THEN** it is pushed and no check runs

#### Scenario: A host that doesn't answer

- **GIVEN** a `[land] state` command that runs past two minutes
- **WHEN** a branch is landed
- **THEN** it is held saying there was no answer, and nothing is pushed

#### Scenario: A failed push that arrived

- **GIVEN** a push that reaches the remote although git reports a failure
- **WHEN** a branch is landed
- **THEN** its request is opened, and it exits 0

#### Scenario: A push nobody saw arrive

- **GIVEN** a request at a branch's first commit, and a push of its second that was cut off with the remote out of reach
- **WHEN** the request merges and `git paw clean` runs
- **THEN** the branch stays at its second commit

#### Scenario: Commits after the merge

- **GIVEN** a branch whose request was squash-merged and that gained a commit since
- **WHEN** `git paw land --all` runs, then `git paw land <branch>`
- **THEN** the first records it as landed and says it has a commit since; the second opens a new request with only that commit

### Requirement: Restacking after a parent merges

When a parent's request merges, a child SHALL be rebased with `--onto` the target from its recorded
parent tip, so a squash merge leaves no parent commits in it, force-pushed with a lease on the tip
git-paw pushed, and its request retargeted. That SHALL also hold for a parent that was cleaned away,
removed with `provision --remove --delete`, or deleted by hand before git-paw saw its merge, and at
each level of a deeper stack. A child whose request merged into its parent's branch after a branch
it was stacked on had merged, or was given up, SHALL get a new request, with the reason, also when
`land` names only the child; one that went along with its parent SHALL count as landed, whatever
changed on the same lines since. When that merge held commits this clone lacks and the child's
remote copy is gone, or when the parent's own request can't be read or was closed, the child SHALL
be held. A child's request that was closed, with its parent merged, SHALL get a new one when the
child is named, and be held otherwise.

#### Scenario: A child merged into a landed parent

- **GIVEN** `feat/a` merged into `main`, then `feat/b`'s request merged into `feat/a`'s old branch
- **WHEN** `git paw land feat/b` runs
- **THEN** it says so and opens a request into `main` with only `feat/b`'s commit

#### Scenario: A reviewer's commit in a late merge

- **GIVEN** a commit a reviewer added to `feat/b` on the host, merged late, and `feat/b` deleted there
- **WHEN** `git paw land feat/b` runs
- **THEN** it exits 3, saying that the merge has commits this clone lacks and how to go on

#### Scenario: Moved down a stack of three

- **GIVEN** `feat/c` on `feat/b` on `feat/a`, `feat/b` merged into `feat/a`, and `git paw land --all` run
- **WHEN** `feat/a` merges, then `feat/c` into `feat/a`'s old branch, and `git paw clean` runs
- **THEN** `feat/c` stays, and the next `land` opens a request into `main`

#### Scenario: A stack in a second clone

- **GIVEN** a stack another clone pushed, and a clone with only the child, which has a new commit
- **WHEN** `git paw land <child>` runs there
- **THEN** it pushes the child and leaves the request on its parent

#### Scenario: A late merge seen from a second clone

- **GIVEN** a clone that has both branches and pushed neither, whose child merged late into its landed parent
- **WHEN** `git paw clean` runs there
- **THEN** the child stays

#### Scenario: A late merge into a branch only the host knows

- **GIVEN** a request someone moved onto a colleague's branch, whose own request merged with a commit never fetched here
- **WHEN** it merges into that branch and `git paw clean` runs
- **THEN** the branch stays

#### Scenario: The host can't be asked

- **GIVEN** a child merged late into its landed parent, and a `[land] state` that fails
- **WHEN** `git paw clean` runs
- **THEN** the child stays, though its commits are in its parent's branch

#### Scenario: A closed parent

- **GIVEN** `feat/a`'s request closed, and `feat/b` stacked on it
- **WHEN** `git paw land feat/b` runs, and again after `git paw clean feat/a`
- **THEN** the first holds it naming that command, and the second moves its request to `main`

#### Scenario: A child that went along

- **GIVEN** `feat/b` squash-merged into `feat/a`, `feat/a` into `main`, and a later edit of the same lines
- **WHEN** `git paw land feat/a feat/b` runs
- **THEN** both are `landed`

#### Scenario: A request closed with its parent's branch

- **GIVEN** `feat/a` merged and deleted on the host, which closed `feat/b`'s request
- **WHEN** `git paw land --all` runs, then `git paw land feat/b`
- **THEN** the first holds `feat/b` naming the second, which opens a request into `main`

#### Scenario: Squash-merged parent

- **GIVEN** `feat/a` squash-merged on the host and `feat/b` stacked on it
- **WHEN** `git paw land --all` runs
- **THEN** `feat/a` is `landed`, `feat/b` is `pushed` with only its own commit above `main`, and its request targets `main`

#### Scenario: The host merges and deletes the branch while the gate runs

- **GIVEN** a branch with an open request and a new commit, which the host merges and deletes during the gate
- **WHEN** the gate passes
- **THEN** the push is refused and it exits 3, and a later `clean` keeps the branch with its new commit

#### Scenario: A parent deleted by hand

- **GIVEN** a merged parent whose local branch the person deleted, and a child stacked on it
- **WHEN** `git paw land <child>` runs
- **THEN** the child is `pushed` with only its own commit above `main`, and its request targets `main`

#### Scenario: Three levels

- **GIVEN** three stacked branches with a request each
- **WHEN** they merge one at a time, with `git paw land --all` and `git paw clean` after each
- **THEN** each next one is left with only its own commits, and at the end no record is left

#### Scenario: A retarget the host refuses

- **GIVEN** a merged parent and a `[land] retarget` command that fails
- **WHEN** `git paw land --all` runs, then again once the command works
- **THEN** the first exits 3 with what the command said; the second retargets the child's request

### Requirement: Commits git-paw didn't push

Commits the remote copy has and the local branch lacks SHALL never be overwritten: a branch with
none of its own SHALL be fast-forwarded to them first, and any other held, naming the
`git pull --rebase` command. A push that rewrites other commits git-paw didn't push SHALL be
skipped, unless the person says yes at a terminal or passes `--rewrite-remote`. A branch that still
has commits git-paw pushed and someone took out of the remote copy since SHALL be held, unless
`--rewrite-remote` is passed. When the target has all of the commits the local branch lacks and no request
is open, the hold SHALL name the command that deletes the old copy instead. A merge of the
target the host added to the remote copy SHALL count as nothing new, and SHALL be dropped, saying
so, by the next push, unless the local branch has it too.

#### Scenario: Commits taken out of the remote copy

- **GIVEN** a branch `land` pushed, and a remote copy that somebody moved back by a commit since
- **WHEN** a bare `git paw land --all` runs
- **THEN** the branch is held and the remote copy stays as it is

#### Scenario: A copy the person pushed

- **GIVEN** a branch the person pushed, behind a target that moved
- **WHEN** `git paw land <branch>` runs off a terminal, then with `--rewrite-remote`
- **THEN** the first skips it, exiting 3, leaving the remote copy; the second replaces it

#### Scenario: Commits on both sides

- **GIVEN** a reviewer's commit on the remote copy and a new local commit
- **WHEN** `git paw land <branch> --rewrite-remote` runs
- **THEN** it exits 3 naming the `git pull --rebase` command, and the remote copy is unchanged

#### Scenario: A push while the gate ran

- **GIVEN** someone who pushes to the remote copy while the branch's gate runs
- **WHEN** the gate passes
- **THEN** it exits 3, the remote copy keeps their commit, and the branch is back on its old tip

#### Scenario: The host's update-branch merge

- **GIVEN** a host that merged the target into the remote copy
- **WHEN** `git paw land --all` runs, then again after a new local commit
- **THEN** the first pushes nothing; the second pushes the branch's own commits without that merge

### Requirement: Exit codes

`land` SHALL exit 0 when every branch is done or waits on a parent's request, 3 when any is held
or skipped, 2 when nothing was attempted, and 1 on an error. A refusal after a branch was landed or
tried SHALL count as an error, and the output SHALL still list what was done before it.

#### Scenario: Nothing left to land

- **WHEN** `git paw land --all` finds no branch ahead of its target
- **THEN** it exits 2

#### Scenario: Another land holds the only target

- **GIVEN** a `land` onto `main` that still runs
- **WHEN** a second `git paw land feat/x` onto `main` runs
- **THEN** it exits 2, with no check run and `main` unchanged

#### Scenario: Another land holds the second target

- **GIVEN** `feat/a`, which lands on `main`, `fix/b`, which lands on `release`, and another `land` onto `release` that still runs
- **WHEN** `git paw land feat/a fix/b` runs
- **THEN** `feat/a` is reported as `landed`, and it exits 1
