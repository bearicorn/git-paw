# cleanup Specification

## Purpose

Removing what landed branches leave behind (worktrees, branches git-paw created, remote copies it
pushed, held refs and records) without ever losing work that hasn't landed.

## Requirements

### Requirement: Clean landed branches

`git paw clean [--json]` SHALL remove the worktree of every branch that has landed, and delete the
branch only when git-paw created it. A branch has landed when git-paw recorded it so, its request
merged, or its tip is in the target and it holds work of its own; commits made since SHALL make it
count as not landed, and so SHALL taking its landing off a local target, as with `git reset`, and a merge
into a parent that had already merged, whether or not `land` recorded either. When the branch it landed on is gone, the one its
type lands on and the default branch SHALL decide, in host mode after asking the remote; what landed before
under the gone branch's name SHALL count only for the work it held then. A branch whose work neither has SHALL
stay with the reason, exiting 3, unless it is named, which gives it up and keeps the branch. A branch that stays SHALL keep
the note that it landed, so it is never landed again as it is. A branch held on its way to where `--into`
sent it SHALL stay until it gets there, wherever it landed before, unless it is named: then where it
landed before counts. A branch given up in local mode SHALL be left out of a bare `land` until it gets another commit or is
provisioned again. A worktree whose folder is already gone SHALL still have `on_remove` run, from
the main checkout, and its port slot freed, and its branch SHALL stay unless it landed. A branch
whose target a running `land` holds SHALL be kept, exiting 3 when it would have been cleaned. The
record of a landed branch SHALL stay while a branch stacked on it hasn't landed, since moving that
one needs it, however it is removed. A merge that `clean` or `provision --remove --delete` is the first to
see SHALL be noted as a landing before the branch goes, for the branches
made on it: on the branch it merged into, and on its own target and the default branch when they have
its work. A branch that gets a commit while `clean` or `provision --remove --delete` runs SHALL stay,
with `clean` exiting 3. When a branch's request can't be read, all of that branch SHALL
stay, exiting 3 with the reason. The record of a branch deleted by hand before it landed SHALL go,
unless a branch stacked on it needs it. A branch whose cleaning fails, such as at its `on_remove`
hook, SHALL be kept with the reason, exiting 3, and the others SHALL still be cleaned. `status` SHALL use the same rule for what has landed.
A branch that landed only on another branch than its own target SHALL stay, with the command that lands it
there, until its own target or the default branch has its work, unless it is named, `--all` is given, or
`[land] keep_until_target` is `false`; `status` SHALL name that command as its next step. When the
folder of such a branch's worktree is gone, the rest of its setup SHALL still be undone.

#### Scenario: Landed on staging only

- **GIVEN** a branch whose type lands on `main`, landed with `--into staging`
- **WHEN** `git paw clean` runs, and again after `git paw land <branch> --into main`
- **THEN** the first keeps its worktree and branch, and the second removes them

#### Scenario: A merge that clean is the first to see

- **GIVEN** `feat/b` that git-paw made from `feat/a`, and `feat/a` merged on the host
- **WHEN** `git paw clean` removes `feat/a`, and `git paw land feat/b` runs
- **THEN** the request of `feat/b` holds only its own commit

#### Scenario: A commit made while clean runs

- **GIVEN** a merged branch, and an agent that commits in its worktree while `git paw clean` asks the host
- **WHEN** `clean` goes on
- **THEN** the branch and its worktree stay, and it exits 3

#### Scenario: Landing on staging is the end

- **GIVEN** `keep_until_target = false` and a branch landed with `--into staging`
- **WHEN** `git paw clean` runs
- **THEN** its worktree and branch are gone

#### Scenario: One landed, one not

- **GIVEN** two provisioned branches, one landed and one with no commits yet
- **WHEN** `git paw clean --json` runs
- **THEN** only the landed one is cleaned, its branch deleted; the other's worktree stays

#### Scenario: A branch given up

- **GIVEN** local mode and `feat/spike`, never landed, after `git paw clean feat/spike`
- **WHEN** `git paw land --all` runs
- **THEN** it stays out, and the plan says it was given up

#### Scenario: Named on its way elsewhere

- **GIVEN** a branch that landed on `main` and was then held on its way to `release`
- **WHEN** `git paw clean <branch>` runs
- **THEN** its worktree and branch are gone

#### Scenario: New work since it landed

- **GIVEN** a landed branch with one more commit
- **WHEN** `git paw clean` runs
- **THEN** its worktree and branch stay

#### Scenario: A child merged too late

- **GIVEN** a parent whose request merged, and a child's request merged into the parent's branch after that
- **WHEN** `git paw clean` runs
- **THEN** the child's worktree and branch stay

#### Scenario: The release branch is gone

- **GIVEN** a branch landed on `release`, which was merged into `main` and deleted
- **WHEN** `git paw clean` runs
- **THEN** the branch and its worktree are gone

#### Scenario: The branch it landed on was given up

- **GIVEN** a branch whose request merged into `epic`, which was deleted without reaching `main`
- **WHEN** `git paw clean` runs
- **THEN** the branch stays, and the reason says that `epic` is gone

#### Scenario: A branch used again after it landed

- **GIVEN** `epic`, which landed on `main` once, then took `feat/b` and was deleted
- **WHEN** `git paw clean` runs
- **THEN** `feat/b` stays

#### Scenario: A branch changed by hand since `main` had it

- **GIVEN** a branch that landed on `main`, was changed with `git rebase -i` and then landed on `staging`
- **WHEN** `git paw clean` runs
- **THEN** the branch stays, and the output names the commands that land it on `main` and that remove it

#### Scenario: A worktree deleted by hand

- **GIVEN** a provisioned, unlanded branch whose worktree folder was deleted
- **WHEN** `git paw clean` runs
- **THEN** `on_remove` has run, git no longer lists the worktree, and the branch stays

#### Scenario: A new branch with nothing on it

- **GIVEN** a provisioned branch with no commit of its own, whose tip `main` contains
- **WHEN** `git paw clean` runs
- **THEN** its worktree and branch stay

#### Scenario: A branch stacked on the one cleaned

- **GIVEN** a parent that landed and a child that a failed gate holds
- **WHEN** `git paw clean` runs, the parent's branch is deleted, and the child is landed after a fix
- **THEN** the child is pushed with only its own commits above `main`

#### Scenario: A request that can't be read

- **GIVEN** a branch whose request merged, and a `[land] state` command that now fails
- **WHEN** `git paw clean` runs
- **THEN** it exits 3 with what the command said, and the worktree, branch and record stay

#### Scenario: A branch deleted by hand

- **GIVEN** a branch held by a failed gate, deleted with `git branch -D`
- **WHEN** `git paw clean --json` runs
- **THEN** its record is gone and `forgotten` is true

#### Scenario: A hook that fails

- **GIVEN** two landed branches, the first with an `on_remove` that fails
- **WHEN** `git paw clean` runs
- **THEN** it exits 3 saying why the first stays, and the second is gone

#### Scenario: A name used again

- **GIVEN** a parent cleaned away, its record kept for a child, and a new branch of the same name with new work
- **WHEN** `git paw clean` runs
- **THEN** the new branch stays, and nothing says it landed

#### Scenario: A landing that still runs

- **GIVEN** a running `land` onto `main`
- **WHEN** `git paw clean <branch>` runs for a branch that lands there
- **THEN** it exits 3 saying so, and the worktree stays

### Requirement: Named and all

`git paw clean <branch>...` SHALL also clean named branches that haven't landed, keeping their
branches and following them no longer, also when others are stacked on them; `--all` SHALL clean every
branch git-paw follows. A worktree with uncommitted changes
SHALL be kept, exiting 3, unless the person says yes at a terminal or passes `--force`; after a yes, and
after the `on_remove` hook, git-paw SHALL look again and keep one with changes it didn't list; a worktree
with a process working in it, or a rebase or bisect stopped halfway, SHALL be kept, even with `--all
--force`; so SHALL one that has another branch checked out, a commit that no branch, tag or remote copy
holds, or submodule commits, a stash among them, that none of its remotes has, also in a submodule the
branch dropped. Edits in a submodule SHALL count as uncommitted changes whatever its `ignore` says. A worktree git-paw only adopted SHALL stay, with its setup undone.

#### Scenario: Uncommitted changes

- **GIVEN** a provisioned, unlanded branch with an uncommitted file
- **WHEN** `git paw clean <branch>` runs off a terminal, then with `--force`
- **THEN** the first exits 3 keeping the worktree; the second removes it and keeps the branch

#### Scenario: A file written while it asks

- **GIVEN** a landed branch with an uncommitted file, and an agent that writes another one while `git paw clean` waits for an answer
- **WHEN** the person says yes
- **THEN** the worktree stays, and it exits 3

#### Scenario: A commit on no branch

- **GIVEN** a landed branch whose worktree is on a detached `HEAD` with a new commit
- **WHEN** `git paw clean --force` runs
- **THEN** the worktree stays, naming the commit, and it exits 3

#### Scenario: Work in a submodule

- **GIVEN** a landed branch whose submodule has an edit under `ignore = all`, a stash, or a commit made before the branch dropped it
- **WHEN** `git paw clean` runs
- **THEN** it exits 3 and the worktree stays

#### Scenario: Someone works in it

- **GIVEN** a landed branch whose worktree has a process working in it
- **WHEN** `git paw clean --all --force` runs
- **THEN** it exits 3 naming the process, and the worktree stays

#### Scenario: A worktree another tool made

- **GIVEN** a worktree git-paw adopted
- **WHEN** `git paw clean <branch>` runs
- **THEN** `on_remove` has run and git-paw's record is gone, and the worktree and its files stay

### Requirement: Remote copies in host mode

In host mode, with `[land] delete_remote` (default true), `clean` SHALL delete a landed branch's
remote copy with a lease, only when git-paw pushed every commit on it; otherwise it SHALL keep the
remote copy and say so. While a branch stacked on it hasn't landed or moved, the remote copy SHALL
stay too, since a host may close a request whose target is deleted; a later `clean` deletes it. A
branch others land on, one a type names as `land` or `base` or a `land --into` used, SHALL stay here
and on the remote when it lands itself. A remote copy that couldn't be deleted SHALL make `clean` exit 3, and the next `clean` SHALL try again.

#### Scenario: After a merge

- **GIVEN** a branch git-paw pushed whose request merged
- **WHEN** `git paw clean <branch> --json` runs
- **THEN** the remote branch is gone and `deleted_remote` is true

#### Scenario: A request that still targets it

- **GIVEN** a merged parent, and a child whose request still targets the parent's remote copy
- **WHEN** `git paw clean` runs, and again after the child landed
- **THEN** the first keeps the parent's remote copy and the second deletes it

#### Scenario: A release

- **GIVEN** features that land on `develop`, and `develop`'s own request into `main` merged and recorded
- **WHEN** `git paw clean` runs
- **THEN** `develop` stays here and on the remote, and the next feature merged into it still counts as landed

#### Scenario: A delete the remote refuses

- **GIVEN** a merged branch and a push that is refused
- **WHEN** `git paw clean` runs, and again once pushes work
- **THEN** the first exits 3 and says so; the second deletes the remote copy and the record

#### Scenario: Someone else's commit on the remote copy

- **GIVEN** a merged branch whose remote copy gained a commit git-paw didn't push
- **WHEN** `git paw clean` runs
- **THEN** the remote copy stays, and the reason names those commits

### Requirement: Deleted branches

When git-paw deletes a branch it SHALL keep the branch's last commit under `refs/paw/deleted/` for `[land]
keep_deleted_days` days (default 30, `0` for not at all) and SHALL print the command that brings the
branch back. Of a branch landed in part with `--base` it SHALL keep the branch as it was before each such
landing as well, from that landing until as many days after the branch is deleted, with a command for each.
Where `clean` or `status` leaves a branch for the person to delete, it SHALL give those commands with how to
delete it. Once the branch is gone, `clean` SHALL give them again and count the days from then.
`clean` SHALL let go of older ones and say of how many.

#### Scenario: Brought back

- **GIVEN** a landed branch that `git paw clean` deleted
- **WHEN** the command it printed runs, after a `git gc`
- **THEN** the branch is back at its last commit

#### Scenario: Two parts left out

- **GIVEN** a branch landed twice with `--base`, each time leaving a commit out
- **WHEN** `git paw clean` deletes it 40 days later, and `git gc` runs
- **THEN** its output has a command for each, and both bring the commit back

#### Scenario: A part left out of a branch made by hand

- **GIVEN** a branch git-paw didn't create, landed with `--base` 40 days ago
- **WHEN** `git paw clean` runs, the person deletes the branch as it says, and `git paw clean` runs again
- **THEN** the first names the command that brings back what was left out, which still works after the second

#### Scenario: A part left out of a branch that is gone

- **GIVEN** a branch landed with `--base` and deleted by the person before any `git paw clean`
- **WHEN** `git paw clean` runs
- **THEN** it names the command that brings back what was left out

#### Scenario: A part that didn't land

- **GIVEN** a branch whose landing with `--base` a gate held, and which then landed whole
- **WHEN** `git paw clean` deletes it
- **THEN** its output names no part that was left out

#### Scenario: After a month

- **GIVEN** a branch deleted 31 days ago
- **WHEN** `git paw clean` runs
- **THEN** its last commit is no longer kept

### Requirement: Old check output

`clean` SHALL drop check results and output older than 30 days, also of checks that never ended, SHALL
keep the last gate of each branch git-paw follows, and SHALL say how many commits' output went.

#### Scenario: After a month

- **GIVEN** saved output of a branch git-paw no longer follows and of one still held, both 31 days old
- **WHEN** `git paw clean` runs
- **THEN** the first is gone and the held branch's stays
