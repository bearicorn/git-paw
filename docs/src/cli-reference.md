# CLI Reference

You run git-paw as `git paw` (or `git-paw`). This page lists every command and flag in v0.24.0,
what each command does, the top-level keys of its `--json` document and its exit codes.

Two options work everywhere:

| Option | Does |
|---|---|
| `-h`, `--help` | Prints help. `--help` adds examples where a command has them. |
| `-V`, `--version` | Prints the version. |

The config every command reads is described in the [configuration reference](configuration/README.md).
For how landing works from start to finish, read the [landing guide](user-guide/landing.md).

## `git paw`

```text
git paw
```

With no command, git-paw tells you where things stand and what to run next. It has no flags and no
`--json`.

- In a repository with no git-paw config, it names `git paw land --dry-run` (which needs no config)
  and `git paw init`.
- In a repository with a version 2 config, it lists the steps to move (`git paw doctor`,
  `git paw doctor --fix`, `git paw init`, then commit and `git paw doctor --fix` once more) and links
  to why git-paw changed. With a version 3 config and other v0.23.0 leftovers, it says how to clear
  them and goes on with the board. For each tmux session
  v0.23.0 recorded, it prints the `tmux kill-session` command.
- With a version 3 config it can't use (invalid TOML, an error in a value), it names the problem
  and exits with its code.
- Otherwise it prints the same board as `git paw status`, then one `next:` line. In host mode it asks
  the host for each branch's request, as `status` does.

The first and last forms end by pointing agent sessions at `git paw help agents`.

| Exit | When |
|---|---|
| 0 | It printed the status or the steps. |
| 2 | The folder is not in a git repository, or git is older than 2.38. |

## `git paw land`

```text
git paw land [<branch>...] [--all] [--dry-run] [--into <branch>] [--base <commit>] [--force] [--rewrite-remote] [--json]
```

Forecasts which branches collide, orders them, rebases each onto its target and runs the gate once
on the rebased commit. In local mode it then fast-forwards the target. In host mode it pushes the
branch and opens one request per branch; run again later, it notices merged requests and restacks
the branches built on them. The [landing guide](user-guide/landing.md) walks through each step.

| Argument or flag | Does |
|---|---|
| `<branch>...` | The branches to land, in this order. A child still lands after its parent. A name that is not a local branch refuses with exit 2. |
| `--all` | Takes every branch a bare `land` would take, without asking whether to land them. In local mode it still asks at a terminal about a branch git-paw can't say was all made on it. |
| `--dry-run` | Prints the plan and changes nothing. |
| `--into <branch>` | Lands on this branch. With one branch it always applies; with several it moves only those that would land on the default branch, so a fix whose type lands on `release` still goes there. In host mode a stacked branch still targets its parent, unless you name only the child and it has no recorded parent yet. A branch held on the way or not reached before the run stopped, and a request already opened there, keep that target in later runs, until another `--into` moves them. Refuses with exit 2 when the branch doesn't exist (on the remote, in host mode). |
| `--base <commit>` | Lands what the one branch you name has after this commit, and remembers it, in local mode for the target it goes to. That target's name lands all of it. A branch here or a commit of that branch goes before a tag, or a branch only the remote has, of the same name. `HEAD` is the one of the folder you run it in; the command the plan prints has the commit's id instead, so it lands the same from any folder. Refuses with exit 2 without exactly one branch name, for a commit that isn't there or is neither in the branch nor in its target, such as one its parent amended since, and when nothing of the branch would be left. |
| `--force` | Lands a named branch although its worktree has untracked files, or its checks leave some, leaving them out. Tracked files its checks change are left out too when the branch is checked out nowhere; in its own worktree they still hold it. It never overrides another hold or a refusal. |
| `--rewrite-remote` | Allows a force-push, with a lease, that rewrites commits on the remote copy git-paw didn't push, or a push that puts back commits someone took out of it. Without it, git-paw asks at a terminal before such a rewrite and skips the branch off one; a branch whose commits were taken out is held, at a terminal too. Commits the local branch lacks are never overwritten. |
| `--json` | Prints one JSON document on stdout. |

`--strategy` is reserved: it refuses with exit 2, because this release always rebases.

**Which branches.** Named branches are landed in the order named. With no names (a bare `land`),
git-paw takes:

- in local mode, each branch with a worktree `git paw provision` set up, and each branch whose name
  matches a `[branches.<type>] name` template;
- in host mode, each branch git-paw already pushed or follows a request for, until it lands. Name a
  branch the first time;
- with no git-paw config at all, a `--dry-run` shows every local branch ahead of the default branch.
  A real `land` refuses and names them, since nothing says which are yours: name the ones to land.

From that set it leaves out the default branch and the branches types land on or start from, and with a reason in
the plan:

- a branch unchanged since a failed gate or a conflict held it;
- a branch that follows its own copy on the remote, when git-paw neither made it nor pushed it first,
  unless you opened its request;
- a branch whose request someone else opened, once git-paw knows your login from a request it opened;
- a branch whose target doesn't exist, with what to do about it;
- a branch whose name matches two types;
- in local mode, a branch you gave up with `git paw clean`, until it gets another commit or a
  worktree from `git paw provision`;
- a branch with nothing to land, and a branch built on one left out;
- in local mode and off a terminal, a branch git-paw can't say was all made on it, with the reason and
  the two commands to choose from.

Name a branch to land it although it is someone else's or held. After those, the plan lists the other
branches ahead of the base with the command that names them. A bare `land`
shows the plan and asks `Land these N branches? [y/N]` at a terminal; off one, it refuses and names
the command to run.

In local mode, any `land` at a terminal also asks about each branch git-paw can't say was all made on
it, after listing its commits: `Land all 2 commits of feat/x? [y/N]`. A yes is remembered for
that target until something else comes into the branch. A no leaves out that branch and the ones built on
it. See [whose commits land](user-guide/landing.md#whose-commits-land).

**Refusals before anything changes** (exit 2):

- `land` runs inside a worktree git-paw provisioned. Run it from the main checkout, so an agent
  never lands its own branch.
- A real `land` that names no branch in a repository with no git-paw config, `--all` included.
- A real `land` while `.git-paw/config.toml` in the working tree is not committed. It reads the
  copy on the base branch: commit yours, undo the edit to a committed one, or move a new one to your
  local file with `git paw init --local`. A file git ignores counts as not committed.
  A `--dry-run` goes on with a note.
- Another `land` onto the same target is running. git-paw waits two seconds, then names its pid.
  When this `land` already landed or tried a branch onto another target, it stops there, reports
  what it did, with the reason in `stopped_by`, and exits 1.
- Host mode with no `[land] state` command.
- The default branch, or the `--into` branch, doesn't exist where the landing needs it.

In host mode a `--dry-run` fetches and runs `[land] state` for each branch, from the repository's
committed config: read that config first in a repository you don't trust.

**Each branch ends with one result:**

| `result` | Means |
|---|---|
| `landed` | Local mode: the target was fast-forwarded to it, or already had it. Host mode: its request merged. |
| `requested` | Host mode: pushed, and a request opened. |
| `pushed` | Host mode: pushed an update to a branch with an open request. |
| `up_to_date` | Host mode: its request is open and nothing changed. |
| `waiting` | Host mode: up to date, and waits for its parent's request to merge. |
| `held` | Not landed: a conflict, a failed gate, uncommitted changes, a closed request, and so on. The detail says why and what to do. |
| `skipped` | Not attempted: its worktree looks in use and you didn't name it, git's index lock or a rebase or bisect stopped halfway is in its worktree, it got other commits after the plan was made, or you said no to rewriting its remote copy. |

**JSON.** Top-level keys:

| Key | Holds |
|---|---|
| `schema_version` | `1` |
| `dry_run` | Whether this was a dry run. |
| `plan` | `mode` (`local` or `host`), `base`, `items`, `left_out` (each `branch`, `reason` and `commits`: the ones to choose from when that is why it is left out, as in `items`), `others` (other branches ahead of the base), `command` (the command that lands exactly this set) and `bare`. |
| `outcomes` | One per branch, in order: `branch`, `result`, `detail`, `tip`, `request` (its link), `files` (the ones that conflict or block it), `checks` (each failed check and its saved output, as `[name, path]` pairs) and `next` (the commands to run, and a prompt for the branch's agent). Empty for a dry run. |
| `stopped_by` | The error that ended the landing early, with the rest of the plan not tried, or `null`. |

Each item in `plan.items` has `branch`, `tip`, `branch_type`, `target`, `why`, `parent`, `named`,
`ahead`, `behind`, `forecast` (`target_conflicts`, `collides_with`, `overlaps_with`,
`conflict_paths`), `restack_after`, `carries` (branches whose commits go along: unlanded ones it is built
on that this landing leaves out, and the one its type starts from, such as `main` for a fix that lands
on `release`), `commits` (the ones that land, oldest first, each with `sha`, `author`,
`at` in seconds since 1970 and `subject`; in local mode, a merge commit only when it was made elsewhere and
holds changes of its own), `leaves_out` (commits it was only built on or that `--base` left out, which stay out),
`reverted` (its commits that landed there before and were undone or changed since: they stay out too),
`asks` (why git-paw can't say all of it was made on it; empty when it can), `base` (the commit its
landing starts after, or `null` for all of it), `changes_config` (it changes
`.git-paw/config.toml`) and `host`. In host mode `host` says what the landing will do:
`step` (its `action` is `push`, `landed`, `nothing`, `hold`, `fast_forward` or `diverged`, with that
action's own keys, such as `rebase`, `lease` and `open` for a push), `text` (the step in words),
`request` (its link), `retarget` (the branch its request moves to) and `rewrites_approved`. In
local mode it is `null`.

| Exit | When |
|---|---|
| 0 | Every branch landed, was pushed or is up to date, or only waits for a parent's request to merge. A dry run. |
| 1 | An error, such as a failed git command or a config error, or a refusal after a branch was already landed or tried. |
| 2 | Nothing attempted: a refusal above, a declined prompt, nothing to land on a real run, every branch left out, or a bare `land` that skipped every branch as in use. |
| 3 | Ran but stopped short: a branch held, skipped as in use, or skipped at a no to rewriting its remote copy, or, beside a branch that was tried, one you named left out because its target is missing, its name matches two types, or git-paw couldn't say that all of it was made on it, and you said no or there was no terminal to ask at. |
| 129, 130, 143 | Stopped by `SIGHUP`, Ctrl-C or `SIGTERM`, after putting back each branch it had rebased. The output still lists what landed before that. |

## `git paw verify`

```text
git paw verify [<branch>...] [--check <name>] [--json]
```

Runs the gate's checks on each branch's current tip, one branch at a time, where `land` would run
them. It names each check that fails and tells you when the target fails it too.

| Argument or flag | Does |
|---|---|
| `<branch>...` | The branches to check. With none, the branch checked out where you run it. |
| `--check <name>` | Runs only this check, from `[verify.checks]`. |
| `--json` | Prints one JSON document on stdout. |

The gate is the branch type's `gate`, or else `[verify] gate`. Checks run in the branch's own
worktree, or in a scratch worktree git-paw removes afterwards when the branch is checked out
nowhere. `[verify] setup` runs first when the worktree needs it. Every check runs, even after one
fails. A pass is kept per commit and reused while the check's argument list and `setup`'s are
unchanged; the output says `(kept result)`. A result isn't kept when files changed or appeared in the
worktree while the checks ran.

When a check fails, git-paw looks up, or runs, the same check on the target's tip (in host mode,
the remote's copy, as `land` sees it). If it fails
there too, the output says `fails on the base too: base broken`, and the JSON lists it under
`base_broken`.

`verify` refuses (exit 2) before running anything when a branch doesn't exist, when its worktree has
uncommitted changes or untracked files git doesn't ignore (a result must belong to a commit, and the
checks would see files the commit doesn't have), and when a rebase or bisect is stopped halfway there.
It also refuses when no gate is configured
and no `--check` is given, and when a check has no command. With `gate = []`, it passes with no
checks.

**JSON.** Top-level keys:

| Key | Holds |
|---|---|
| `schema_version` | `1` |
| `passed` | Whether every branch passed. |
| `branches` | Per branch: `branch`, `commit`, `worktree`, `target`, `passed`, `checks` (each `name`, `outcome` as `pass`, `fail` or `timeout`, `secs`, `log` and `reused`), `setup_failed` and `base_broken`. |

| Exit | When |
|---|---|
| 0 | Every check passed. |
| 1 | An error. |
| 2 | A refusal above. |
| 3 | A check failed or timed out, or setup failed. |
| 129, 130, 143 | Stopped by a signal; a scratch worktree is removed first. |

## `git paw provision`

```text
git paw provision [<branch> | <path>] [--from <branch>] [--json]
git paw provision --name <slug> --type <type> [--from <branch>] [--json]
git paw provision --remove <path> [--delete] [--json]
```

Sets up a worktree so a branch can run on its own: env files copied in, shared folders linked, a
port slot, your `on_create` hook, and the guards when `[guards] provisioned` is on. The worktree's
path is the last line it prints, so `cd "$(git paw provision feat/login | tail -n 1)"` works.

| Argument or flag | Does |
|---|---|
| `<branch>` | Makes a worktree for this branch, creating the branch when it doesn't exist: from the remote's copy when there is one, saying so, else from its type's `base` or the default branch. When the branch is already checked out in a linked worktree, sets that one up instead. |
| `<path>` | Sets up a worktree another tool made, at this path. With no argument, the worktree you are in. |
| `--name <slug>` | Builds the branch name from a type's `name` template; the name is made lower-case and slugged, so `"Login Page"` gives `feat/login-page`. Refuses a name the remote has a branch of, as of the last fetch. Needs `--type`. |
| `--type <type>` | The branch type for `--name`. Needs `--name`. |
| `--from <branch>` | Starts a new branch from this one, and notes that, so `land` lands only what the new one adds. Refuses when the new branch is there already, or this one isn't. |
| `--remove <path>` | Undoes the setup of the worktree at this path: runs `on_remove`, unlinks shared folders, frees the port slot and drops git-paw's record. |
| `--delete` | With `--remove`: also removes the worktree, refusing when it has uncommitted changes or something `clean` would keep it for, and deletes the branch when git-paw created it, it has landed, on its own target or the default branch too unless `[land] keep_until_target` is `false`, and no others land on it. As with [`clean`](#git-paw-clean), the branch can be brought back, for 30 days by default. |
| `--json` | Prints one JSON document on stdout. |

New worktrees go under `[worktree] location`, by default `.git-paw/worktrees/<id>`, where the id is
the branch name slugged (`feat/login` becomes `feat-login`). git-paw keeps the default folder out of
`git status` through `.git/info/exclude`.

Run it again and it sets up what is missing: a file `env.copy` names that is already in the worktree
stays as it is there. When the worktree's folder was deleted, git-paw undoes what is left of it, with
its `on_remove` hook, and makes the worktree again. It refuses when git keeps the missing worktree,
because it is locked or its disk isn't there, and names `git worktree remove`.

It refuses (exit 2) a branch checked out in the main checkout, a branch with a rebase or bisect
stopped halfway, a copied or linked path that a symlink leads out of the worktree, a type with no `name` template, a
path that is not a worktree of this repository or has a detached `HEAD`, and `--remove` of a path
git-paw has no record of. `--remove` of a path that is already gone does nothing and exits 0, so a
harness can call it twice.

Several `provision` commands can run at once: each gets its own port slot and record. They take turns
at git-paw's records and git's exclude file, waiting up to a minute for theirs.

**JSON.** Top-level keys:

| Key | Holds |
|---|---|
| `schema_version` | `1` |
| `path` | The worktree's path. |
| `branch` | Its branch. |
| `id` | Its id. |
| `branch_type` | Its type, or `null`. |
| `made_worktree` | Whether git-paw created the worktree. |
| `made_branch` | Whether git-paw created the branch. |
| `set_up` | `copied`, `linked`, `env` (the `.env.local` values, as `[key, value]` pairs), `slot` and `hook_ran`. |
| `removed` | Whether this was a `--remove`. |
| `deleted_branch` | Whether `--delete` deleted the branch too. |
| `bring_back` | How to bring that branch back, or `null`. |

| Exit | When |
|---|---|
| 0 | Set up, or removed. |
| 1 | An error, such as a failed hook. |
| 2 | A refusal above, or a config git-paw refuses. |

## `git paw status`

```text
git paw status [<branch>] [--json]
```

Lists the branches git-paw follows or could land, held ones first: each one's target, commits
ahead and behind, last gate (and whether it ran on the current tip), whether its worktree looks in
use, its hold with the failed checks' saved output, its worktree and who made it, and the next
command to run. It also says which branches still to land conflict with their target or collide with
each other. In host mode it fetches first, runs `[land] state` for each branch and shows its request
with its checks and review, or why it can't tell which is the branch's own, and lists requests merged since the last
`land`.

| Argument or flag | Does |
|---|---|
| `<branch>` | Shows only this branch, in full: a hold's steps and the prompt for its agent, and each check's last result with its saved output. |
| `--json` | Prints one JSON document on stdout. |

It shows branches with a worktree git-paw set up, branches it has a record of, and branches whose
name matches a type. A hold shows until the branch's tip moves, its target has all of it, or a later `land` lands it or finds the hold settled, with the branches built
on it, which wait for it. A branch that has commits since it landed no longer shows as landed.

**JSON.** Top-level keys:

| Key | Holds |
|---|---|
| `schema_version` | `1` |
| `mode` | `local` or `host`. |
| `base` | The default branch, or `null`. |
| `rows` | One object per branch; see below. |
| `merged_since_last_land` | Branches whose request merged since the last `land`. |

Each row:

| Key | Holds |
|---|---|
| `branch`, `branch_type`, `target` | Its name, its type or `null`, and where it lands. |
| `worktree`, `made_by` | Its worktree's path, and who made it: `git-paw`, `adopted`, `other` or `main checkout`. |
| `ahead`, `behind` | Commits its target lacks, and commits of the target it lacks. |
| `target_conflicts`, `collides_with` | The files it conflicts with its target in, and the branches it collides with. |
| `gate`, `gate_current` | The last gate (`commit`, `passed`, `failed`, `secs`) and whether it ran on the current tip. |
| `checks` | Each check's result on the commit that gate ran on: `name`, `outcome` (`pass`, `fail` or `timeout`), `secs` and `log`. |
| `hold` | `kind` (`gate`, `conflict` or `other`), `tip`, `reason`, `files`, `checks` (each failed one, as `[name, path]`), `next` (what to do, and a prompt for its agent) and `at`. |
| `held_commit`, `held_ref_moved` | The commit a failed gate ran on, kept as `refs/paw/held/<branch>`, and whether something other than git-paw moved that ref since. |
| `waiting` | For a held branch, the ones built on it. |
| `in_use` | Why its worktree looks in use. |
| `landed`, `to_record` | Whether it landed, and whether its request merged and the next `land` still has to record that. |
| `request`, `request_error` | Its request, in the form `[land] state` prints, or why git-paw can't tell: the host didn't answer, the recorded one is gone, several could be its own, it merged and nothing here tells which commits that took in, or it depends on a parent whose request was closed or can't be read. |
| `no_target` | When the branch it lands on doesn't exist: what to do about it, in words. |
| `next` | The next command and what it does, or in words what the branch waits for; the branch's parent counts, as in `land`, and a branch it is built on that hasn't landed is named. Of a branch you gave up it says that first. |

| Exit | When |
|---|---|
| 0 | Printed. |
| 1 | An error, such as a config error. |
| 2 | A branch git-paw doesn't know, or a config git-paw refuses. |

## `git paw clean`

```text
git paw clean [<branch>...] [--all] [--force] [--json]
```

Removes what landed branches leave behind: the worktree, the branch when git-paw created it, in
host mode the remote copy git-paw pushed, the held ref and git-paw's records. It never deletes a
branch that hasn't landed.

| Argument or flag | Does |
|---|---|
| `<branch>...` | Cleans these branches, landed or not. A branch that hasn't landed keeps its branch, and git-paw stops following it: a bare `land` in local mode leaves it out until it gets another commit or a worktree from `git paw provision`. |
| `--all` | Cleans every branch git-paw follows, landed or not. One that hasn't landed is given up, as when you name it. |
| `--force` | Removes worktrees with uncommitted changes without asking, whatever they hold by then. |
| `--json` | Prints one JSON document on stdout. |

With no names, it cleans every branch git-paw follows that has landed. One that landed only on another
branch than its own target, such as `staging` with `--into`, stays until its own target or the default
branch has the work too; `[land] keep_until_target = false` cleans it at once, and so does naming it,
or `--all`. A branch has landed when git-paw recorded it so, when its request merged (host mode asks `[land] state`, since a squash merge
leaves the tip out of the target), or when its tip is in its target and it has commits of its own. A
branch with commits since it landed has not landed, nor, unless you name it, has one held on its way
to where `--into` sent it, until it gets there. In local mode neither has one whose landing you took
off the target again, such as with `git reset`; one you reverted there has landed, and stays in the
target's history. In host mode neither has one that merged into its parent after the parent itself
had merged: the next `land` opens a new request for it. When the branch it landed on is gone, it has
landed once the branch its type lands on, or the default branch, has its work. Until then `clean`
keeps it, and in host mode says so; name it to give it up, which leaves the branch.

When a worktree's folder is already gone, `clean` still runs its `on_remove` hook, from the main
checkout, frees its port slot and drops its record; the branch stays unless it landed where
`clean` lets it go, as above. A branch whose target a running `land` is landing on is kept.

It removes only worktrees git-paw made, running `on_remove` and unlinking shared folders first. A
worktree it adopted stays: it runs `on_remove`, unlinks the shared folders and drops its record.
It deletes the branch only when git-paw created it and the branch has landed; otherwise the output
says why it kept the branch and how to delete it yourself. In host mode, with
`[land] delete_remote` (on by default), it deletes the remote copy with a lease, and only while it
is still at a commit git-paw pushed. A branch others land on stays, here and on the remote: one that the
config names as a type's `land` or `base`, or that a `land --into` used.

It keeps a worktree with a process working in it, or a rebase or bisect stopped halfway. It also keeps
one that has another branch checked out, a commit on no branch, or submodule commits (a stash too) on
no remote, also in a submodule the branch no longer has. Edits inside a submodule count as uncommitted
changes, also with `ignore` set for it. For
worktrees with uncommitted changes it lists the files and asks at a terminal; off one, it keeps them.
After a yes, and after the `on_remove` hook, it looks again, and keeps a worktree with changes it didn't
list.
Files git ignores go with the worktree.
While an unlanded branch is stacked on a landed one, git-paw keeps its own record of the landed one,
which that branch's rebase needs, and its remote copy, which that branch's request may target; a later
`clean` drops both. It also keeps the record of a landed branch it doesn't delete, so that `land` never
takes it again as it is. In host mode, when a branch's request can't be read, it keeps everything of that
branch. When the remote copy can't be deleted, the next `clean` tries again. The record of a branch you
deleted yourself before it landed is dropped.

`clean` also drops check results older than 30 days with their saved output, except those of the last
gate of a branch git-paw follows, and says how many commits' output went.

The last commit of a branch it deletes stays for 30 days ([`keep_deleted_days`](configuration/README.md)),
as `refs/paw/deleted/<when>/<branch>`, and the output names the command that brings the branch back,
such as `git branch feat/x 1f3c2aa90b`. When you landed only a part of it with `land --base`, the branch
as it was before that stays too, with a command of its own for each time. For a branch `clean` leaves to you to
delete, it prints those commands where it says how, and `status` repeats them once the branch is checked out
nowhere. After you delete it, `clean` prints them once more, and the 30 days start then. A later
`clean` lets go of them.

**JSON.** Top-level keys:

| Key | Holds |
|---|---|
| `schema_version` | `1` |
| `cleaned` | Per branch: `branch`, `worktree`, `removed_worktree`, `deleted_branch`, `bring_back` (how to bring back that branch and what `land --base` left out of it, or `null`), `deleted_remote`, `forgotten` (the branch was already gone, so only git-paw's record of it went) and `kept` (what was kept and why, or `null`). |
| `old_check_output` | How many commits' old check output was dropped. |
| `let_go` | Of how many branches deleted long ago the last commit was let go. |

| Exit | When |
|---|---|
| 0 | Done, or nothing to clean. |
| 1 | An error, such as a state folder it can't write. |
| 2 | A named branch git-paw doesn't know. |
| 3 | Something was kept that should have gone: a process works in the worktree, a rebase or bisect is stopped there, a `land` is running onto its branch's target, or it holds work that is nowhere else, such as uncommitted changes you didn't agree to drop; or a branch got a commit while `clean` ran, its request couldn't be read, the branch it landed on is gone or couldn't be asked for, its `on_remove` hook failed, or its remote copy couldn't be deleted. |

## `git paw doctor`

```text
git paw doctor [--fix] [--json]
```

Checks that git-paw can work here: the git version (2.38 or newer), each config layer and its
findings, that each configured command's program is found, in host mode the host login and which of the
fields git-paw's protections need `[land] state` leaves out, that the worktree folder is ignored by
git, a local file or git-paw records left by a moved clone (with the commands that adopt them),
git-paw's worktree records against git and the disk, what a killed `land` left, landings in each of
the last four weeks for every project, and what v0.23.0 left behind. When the config can't be used,
the commands are marked as not checked.

In host mode it runs `[land] login` from the repository's committed config, for at most 30 seconds.

| Flag | Does |
|---|---|
| `--fix` | Repairs git-paw's own: removes scratch worktrees a killed command left, puts back branches a killed `land` left rebased (a running `land` is left alone), adds the worktree folder to `.git/info/exclude`, and clears what v0.23.0 left (see [Moving from v0.23.0](user-guide/migration.md)). It changes nothing else. A worktree that is gone is named for `git paw clean`, which runs its `on_remove` hook. |
| `--json` | Prints one JSON document on stdout. |

Each line has a level: `ok`, `warning`, `error` or `fixed`. `--live` was removed with the per-CLI
code and refuses with exit 2.

**JSON.** Top-level keys:

| Key | Holds |
|---|---|
| `schema_version` | `1` |
| `checks` | Each `level`, `what` and `detail`. |
| `errors` | The number of errors. |

| Exit | When |
|---|---|
| 0 | No check is an error. |
| 1 | At least one check is an error, such as a missing program or a config git-paw can't read. |
| 2 | The folder is not in a git repository, or git is older than 2.38. |

## `git paw init`

```text
git paw init [--local]
```

Writes a commented version 3 config, then prints the commit to make, the line to add to
`AGENTS.md` and the next command. It has no `--json`.

| Flag | Does |
|---|---|
| `--local` | Writes this clone's local file instead of the repository's. It serves only you, at once, with nothing to commit. |

At a terminal, `init` asks where the config should go. Off one, it writes the repository's file and
says so.

- **The repository's file** is `.git-paw/config.toml`. `init` also adds `/.git-paw/worktrees/` to
  `.gitignore`. The team gets the file once you commit it on the base branch.
- **The local file** lives under `$XDG_CONFIG_HOME/git-paw/repos/` (by default
  `~/.config/git-paw/repos/`), named after the clone. `init --local` adds `/.git-paw/worktrees/` to
  `.git/info/exclude`. When the repository's file is version 3 and not committed, `init --local`
  moves it to the local file; an edit to one you committed is copied there, and the file stays.

When the file is a version 2 config, `init` keeps it beside the new one as `config.v2.toml` and prints
what became of each setting it has. It moves v0.23.0's user-level config aside the same way, with or
without `--local`, from `~/.config/git-paw/config.toml` and, on macOS, from
`~/Library/Application Support/git-paw/config.toml`. See
[Moving from v0.23.0](user-guide/migration.md).

| Exit | When |
|---|---|
| 0 | Written, or only v0.23.0's user-level config was moved, because the file is version 3 already. |
| 1 | An error. |
| 2 | The file is already version 3, is from a newer git-paw, isn't valid TOML, `config.v2.toml` already exists, or the prompt got no valid answer. Also when `.git-paw` or its `config.toml` is a symlink out of the repository: use `--local`. |

## `git paw config check`

```text
git paw config check [--strict] [--file <path>] [--json]
```

Checks the config without running anything, and prints where each value comes from. It reads the
repository's file from the worktree you are in, not from the base branch, so you can check an edit before
you commit it.

| Flag | Does |
|---|---|
| `--strict` | Fails on any warning, for CI. |
| `--file <path>` | Checks this file in place of the repository's file. Refuses with exit 2 when it doesn't exist. |
| `--json` | Prints one JSON document on stdout. |

It reports, per layer:

- errors: a command written as one string (it suggests `["sh", "-c", "..."]`), a gate naming a check
  with no command, a value a key doesn't take (such as `mode = "remote"`), a `timeout` that isn't a
  duration, a file that can't be read or isn't valid TOML, a version it can't read;
- warnings: a key of v0.23.0, with what became of it, an unknown key, with the closest known key, and an
  unknown placeholder;
- notes: sections a later release reads, such as `[agents]` from v0.25.0.

**JSON.** Top-level keys:

| Key | Holds |
|---|---|
| `schema_version` | `1` |
| `ok` | Whether the config passed (with `--strict`, warnings count). |
| `files` | Each layer: `layer`, `location`, `exists`, `version` and `skipped`. |
| `findings` | Each `file` (the layer), `level`, `key` and `message`. |
| `values` | Each `key` and the layer it comes `from`. |
| `error` | Why the config can't be used, or `null`. |

| Exit | When |
|---|---|
| 0 | No errors, and with `--strict` no warnings. |
| 1 | An error (a version 2 file included), or a warning with `--strict`. |
| 2 | `--file` names a file that doesn't exist. |

## `git paw help`

```text
git paw help [agents | <command>]
```

| Form | Prints |
|---|---|
| `git paw help` | The top-level help. |
| `git paw help agents` | The page an agent session reads: what to do when git-paw lands its branch, the commands to drive git-paw with `--json`, the exit codes and the JSON contract. Point your harness's sessions at it. |
| `git paw help <command>` | The command's full help. |

| Exit | When |
|---|---|
| 0 | Printed. |
| 2 | An unknown topic. |

## `git paw completions`

```text
git paw completions <shell>
```

Prints a shell completion script on stdout. `<shell>` is one of `bash`, `elvish`, `fish`,
`powershell` or `zsh`. For where to put it, see [Installation](installation.md).

| Exit | When |
|---|---|
| 0 | Printed. |
| 2 | An unknown shell. |

## Exit codes

Every command uses the same codes:

| Code | Means |
|---|---|
| `0` | Done. A `land` whose only branches left wait for a parent's request to merge also exits `0`. |
| `1` | Error: a git or hook command failed, a config has an error, `doctor` found an error, `config check --strict` met a warning, or a `land` was refused partway, after it had landed or tried a branch. |
| `2` | Nothing attempted: every branch left out, a refusal (a config git-paw refuses, a missing branch, a branch checked out in the main checkout), a declined prompt, a bare `land` that skipped every branch as in use, a removed command, or a usage error. |
| `3` | Ran but stopped short: a branch held, skipped as in use, or skipped at a no to its `--rewrite-remote` prompt; a named branch left out although it has work to land, beside one that was tried; a failed `verify` check; something `clean` kept that should have gone. |
| `129`, `130`, `143` | Stopped by `SIGHUP`, Ctrl-C (`SIGINT`) or `SIGTERM` (128 plus the signal number). `land` puts back each branch it rebased first, and `verify` removes its scratch worktree. |

A config git-paw refuses is a version 2 file, a file with no `version`, or a newer version. Commands
that need the config exit `2` on it and name the steps to take; `doctor` and `config check` report
it as an error and exit `1`. A version 3 file with an error, or one that is not valid TOML, exits
`1`.

## JSON output

`land`, `verify`, `provision`, `status`, `clean`, `doctor` and `config check` take `--json`. With
it:

- stdout carries exactly one JSON object, and its first key is `"schema_version": 1`;
- every key is always present: a missing value is `null`, an empty list is `[]`;
- the text output, progress (`check test: passed in 3s`) and warnings go to stderr;
- when a command fails before it has a document to print, the document is the error:

  ```json
  {
    "schema_version": 1,
    "error": "a bare land asks first, and this is no terminal: name the branches (git paw land feat/notes) or pass --all",
    "exit_code": 2
  }
  ```

A later release may add keys to a document; `schema_version` changes only for a change that would
break a reader. Read results from the JSON and the exit code, never from the text.

## Removed in v0.24.0

v0.24.0 starts no agents, so the commands that drove them through tmux are gone. Each one still
answers: it prints one line naming what replaces it and exits `2`. `git paw` with no command no
longer starts a session; it shows the status and the next step.

| v0.23.0 | Now |
|---|---|
| `start` | Start agents with your harness's own worktree or background command (see [harness hooks](user-guide/harness-hooks.md)), point each session at `git paw help agents`, and land their branches with `git paw land`. |
| `finish` | `git paw land`, then `git paw clean`. |
| `purge` | `git paw clean --all`. |
| `forget` | `git paw clean` removes worktrees; `git paw doctor --fix` clears what v0.23.0 left. |
| `pause` | Gone: v0.24.0 starts no agents. v0.25.0's headless workers save and resume on their own. |
| `add` | Comes back in v0.25.0, for tasks in a run. Until then, start the agent in your harness; `git paw provision` sets up the worktree. |
| `remove` | Comes back in v0.25.0. Until then, stop the agent in your harness and run `git paw provision --remove <path> --delete`. |
| `attach` | Comes back in v0.25.0. Until then, open your agent in the branch's worktree. |
| `stop` | Comes back in v0.25.0, for a run. Stop agents in your harness. |
| `list-clis`, `add-cli`, `remove-cli`, `setup-cli` | Gone: from v0.25.0 agents are config (`[agents.*]` and presets), with nothing built in. |
| `delegate` | Gone: v0.25.0 brings `git paw add --prompt <text> --worker <agent>`, a one-off task on any agent. |
| `approvals` | Gone: v0.25.0's `git paw logs --summary` counts denied actions per run. |
| `selftest` | `git paw doctor`. |
| `mcp` | Comes back in v0.25.x as a thin server over the new commands. |
| `dashboard`, `broker`, `broker-url`, `authority`, `record`, `replay`, `prompt-profile`, `send`, `capture-fixture`, `pane`, `sweep` | Gone with tmux and the broker. |
| `config migrate` | `git paw doctor --fix`, then `git paw init`, which keeps the old file as `config.v2.toml` and lists what to carry over. Then commit the new file and run `git paw doctor --fix` once more. |
| `doctor --live` | `git paw doctor`, which checks git, the config and its commands. |

Commands planned for later releases answer the same way, with exit `2`: `run`, `logs`, `wait`,
`answer` and `instruct` come in v0.25.0, and `orchestrate` in a later release. Any other unknown
command says `unknown command` and exits `2`.

To move a repository from v0.23.0, read [Moving from v0.23.0](user-guide/migration.md).
