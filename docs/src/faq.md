# FAQ

## General

### What does "paw" stand for?

Parallel AI Worktrees: the name comes from the versions that ran agents side by side. From
v0.24.0 git-paw lands what those agents built.

### Does git-paw start my agents?

Not in v0.24.0. Your harness starts agents; git-paw provisions their worktrees, checks their
branches and lands them. Agents come back in v0.25.0, vendor-neutral, configured under `[agents]`
and `[roles]`. If you rely on v0.23.0 to start agents in tmux, stay on it until then
(`brew pin git-paw`).

### Does git-paw work on Windows?

Inside WSL. git-paw relies on Unix process groups and signals.

### Which git does it need?

git 2.38 or newer, for `git merge-tree --write-tree`. Every command refuses an older git and
names the version it found.

## Moving a repository

### I moved or renamed my clone. What happens to git-paw's records?

git-paw keeps its records per folder, so a clone at a new path starts without them. Take them along
before you land or clean anything there, since the copy replaces what is new. When the folder
kept its name, `git paw doctor` finds the old ones and prints the steps to keep them. After a rename it
can't tell, so do the same by hand: run `git worktree repair`, copy the `branches` folder, `landed.json`,
`starts.json` and `given-up.json`, those there are, from the old name's folder in `~/.local/state/git-paw/`
into the new name's, and run `git paw provision <branch>` for each worktree.

## Landing

### Can I use a landed parent's branch name again?

Yes, once every branch that was stacked on it has landed. Before that, `land` takes the new branch for
their parent.

### Will `land` ever lose my work?

It is built not to. Before each rebase it writes a journal of the branch's old tip; a conflict, a
failed check, Ctrl-C or a kill puts the branch back on that tip (a killed `land` is put back by
the next `land` or `git paw doctor --fix`). A branch that gained commits or edits meanwhile is
never put back: it stays as it is, and the output names both tips. The rebased commit a check failed
on is kept under `refs/paw/held/<branch>`. The target only moves by fast-forward. On the remote,
commits your local branch lacks are never overwritten, and other commits git-paw didn't push are
rewritten only with your yes or `--rewrite-remote`.

### Why did `land` skip my branch?

Its worktree looked in use: a process working in it, changes in the last two minutes or git's
index lock. The skip says which; `git paw land <branch>` lands it once you know its agent is done
(with an index lock, once that git command has ended). A rebase or bisect stopped halfway skips it
too: finish or abort it first.

Uncommitted changes are different: the branch is held naming the files until they are committed or
discarded. Untracked files hold it too, unless git ignores them; `git paw land <branch> --force`
lands it without them.

### Does it work with a bare repository and worktrees?

Yes. All its worktrees share git-paw's records. The worktree that has the default branch checked out,
the one the bare repository's `HEAD` names, does what the main checkout does elsewhere: git-paw reads
and writes `.git-paw/config.toml` there, runs commands from there, and `land` moves it. New worktrees go in
`.git-paw/worktrees/` in the bare repository's folder, or beside it when it is called `.bare` or
`.git`. Without such a worktree git-paw refuses; add one with `git worktree add`.

### Why did a bare `land` leave my branch out?

The plan says why on its `left out:` line. The usual reasons: it failed on this very commit before,
you gave it up with `git paw clean`, someone else opened its request, or it follows a copy on the remote that git-paw didn't push first,
which is also how a branch you pushed yourself looks. Name it to land it. In local mode, one that git-paw can't say was all
made on it waits for your answer also when you name it: see
[whose commits land](user-guide/landing.md#whose-commits-land).

### Why is a branch held when its tests passed in the worktree?

The gate runs on the commit that will land: the branch rebased onto today's target. That commit
can fail where the agent's commit passed. `git paw verify <branch>` runs the same checks, and
tells you when the target already fails them (`base broken`).

### Can I land without a gate?

Yes, but then git-paw only lands a branch that needs no rebase: one already on its target's tip.
Anything else is held with `no gate configured`. Set `gate = []` to land without checks on purpose.

### Does git-paw merge requests on the host?

No. In host mode it pushes, opens one request per branch and follows it; a person or the host's
merge queue merges. Run `land` again after a merge and git-paw records it and restacks what was
built on it.

## Worktrees

### Where are worktrees made?

Under `[worktree] location`, by default `.git-paw/worktrees/<id>` inside the repository, kept out
of `git status` through `.git/info/exclude`. Set `location = "../{repo}-{id}"` to put them beside
the repository instead.

### Can I use worktrees git-paw didn't make?

Yes. `land` rebases a branch where it is checked out, and `git paw provision <branch>` adopts an
existing worktree, adding git-paw's setup to it without moving it.

## Configuration and state

### Where is the config?

Three layers, later ones winning field by field: your user file
(`~/.config/git-paw/config.toml`, or under `XDG_CONFIG_HOME`), the repository's
`.git-paw/config.toml` as committed on the base branch, and this clone's local file
(`~/.config/git-paw/repos/<repo>.toml`). `git paw config check` shows where each value came from.

### Why does my edit to `.git-paw/config.toml` not take effect?

The repository's file is read from the base branch, so a change counts once it is committed
there. Until then git-paw notes the uncommitted file, and a real `land` refuses; a file git ignores
counts as uncommitted. To try settings without committing, put them in this clone's local file, which
`git paw init --local` writes, and undo the edit to a file that is already committed.

### Where does git-paw keep its state?

Outside the repository, in `$XDG_STATE_HOME/git-paw/<repo>/` (`~/.local/state` by default):
records of worktrees and branches, holds, check results and logs, landings, the requests it follows
with who opened them, and your own login on the host. Nothing is written
to the repository's tracked files except what you ask `init` to write and, after v0.23.0, what
`doctor --fix` removes.

Deleted a clone for good? Delete its folder there too: nothing else removes it.

### Does the saved check output pile up?

`git paw clean` drops check results and their output once they are 30 days old, except those of the
last gate of a branch git-paw follows.

### My tests run once per worktree. Why?

The worktrees are inside the repository, under `.git-paw/worktrees/`. git ignores that folder, but some
test runners and linters don't look at git's ignore rules and walk into it. Leave the folder out in
the tool's own settings, or set `[worktree] location = "../{repo}-{id}"`.

### git-paw says my config is version 2

That file is from v0.23.0. Run `git paw doctor` to see what v0.23.0 left and `git paw doctor --fix` to
clear it, then `git paw init`, which keeps the old file as `config.v2.toml` and lists what to carry
over. Commit the new file on the base branch and run `git paw doctor --fix` once more. See
[Moving from v0.23.0](user-guide/migration.md).
