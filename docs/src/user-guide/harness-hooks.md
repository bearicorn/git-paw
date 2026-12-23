# Harness hooks

git-paw starts no agents. Your harness does: the program that runs an agent session, gives it a
place to work and decides when it may stop. This page shows how to wire the two together with
plain shell and git.

Put each snippet wherever your harness runs commands: a hook when a session starts or stops, a
wrapper script, or the instructions your agents read. git-paw needs nothing from the harness but
the ability to run a command and read its exit code.

## Tell agents how branches land

`git paw init` prints one line for the file your agents read, such as `AGENTS.md`:

```markdown
Branches in this repository are landed by git-paw: commit your work, run the quick checks, and leave rebasing and pushing to git-paw (`git paw help agents`).
```

The line points agents at `git paw help agents`, a page written for agent sessions: what to do
when git-paw lands their branch, which commands to drive it with, the exit codes and the JSON
contract.

## Run the checks before an agent stops

Agents run the quick checks, `[verify] quick`, before they stop. A hook that runs when an agent is
about to stop can make sure they did.

`git paw verify` runs checks on the branch checked out where it runs. `--check <name>` runs one
check; with no flag it runs the branch's gate. `verify` has no flag for the `quick` list, so name
its checks in the hook:

```sh
#!/bin/sh
# Before an agent stops: run the quick checks on its committed work.
# Exit 0 lets it stop; any other exit means it should keep working.
for check in lint unit; do        # the names in [verify] quick
  git paw verify --check "$check" || exit $?
done
```

| Exit | Means | What the agent does next |
|---|---|---|
| 0 | Every check passed | Stops |
| 3 | A check failed or timed out | Reads the output file the result names, fixes the code, commits, runs it again |
| 2 | Refused before running: uncommitted changes or untracked files, no such branch, or a check with no command | Commits its work, or fixes the check's name |
| 1 | An error | Shows it to the person |

- `verify` checks commits, not the working tree. With uncommitted changes it refuses: "a result must
  belong to a commit: commit them, then verify". It refuses untracked files too, unless git ignores
  them: the checks would see a new file the agent never added, and the commit wouldn't have it.
- Results are kept per commit. Run again on the same commit, each passed check is reused, so a
  hook that fires twice costs almost nothing the second time.
- When a check fails, `verify` also runs it on the tip of the branch it lands on. When it fails
  there too, the result says `base broken`: the failure isn't the agent's to fix.
- To run the full gate, as `land` will, use `git paw verify` with no flag.

## Start an agent in its own worktree

`git paw provision` sets up a worktree for a branch: it copies env files, links shared folders,
gives it a port slot and runs `on_create`, as `[worktree]` says. It prints the worktree's path as
the last line on stdout; notes go to stderr. A harness can `cd` there:

```sh
out=$(git paw provision --name "$TASK" --type feature) || exit $?
wt=$(printf '%s\n' "$out" | tail -n 1)
cd "$wt" || exit 1
```

With `--name "Login page" --type feature`, git-paw makes the branch `feat/login-page` from the
type's `name` template and starts it from the type's `base`, or the default branch. For a branch
that already exists, name it: `git paw provision feat/login`.

If your harness makes its own worktrees, let it. Then run `git paw provision` inside the new
worktree, or `git paw provision <path>`: git-paw adopts it and sets it up the same way. When
`git paw clean` later cleans up that branch, it runs `on_remove` and removes the shared links,
and leaves the worktree, since git-paw didn't make it.

When an agent is done with a worktree before its branch lands, `git paw provision --remove <path>`
runs `on_remove`, removes the shared links and frees the port slot. Add `--delete` to remove the
worktree too; its branch is deleted only when git-paw created it and it has landed.

## Keep agents from pushing or committing elsewhere

```toml
[guards]
provisioned = true
```

With this, each worktree `git paw provision` sets up or adopts gets git hooks that refuse two
things.

A push:

```text
git-paw: this worktree doesn't push; `git paw land` pushes its branch for you
```

A commit while `HEAD` isn't the worktree's own branch:

```text
git-paw: this worktree commits only on feat/login (HEAD is main); switch back with: git switch feat/login
```

After its own check, each hook runs the project's hook of the same name, so the hooks you already
have keep running.

git-paw writes these hooks to its state folder, `$XDG_STATE_HOME/git-paw/<repo>/hooks` (by
default under `~/.local/state`). It turns on `extensions.worktreeConfig` in the repository's
config and sets `core.hooksPath` in each guarded worktree's own config. The main checkout and
other worktrees keep their hooks. Scratch worktrees for `verify` and `land` aren't guarded.

These are guard rails against mistakes, not a sandbox: `git push --no-verify` and
`git commit --no-verify` skip them. To take the guard off one worktree by hand:

```sh
git -C path/to/worktree config --worktree --unset core.hooksPath
```

Separately from the guards, `git paw land` refuses to run inside a worktree git-paw set up, so
an agent never lands its own branch:

```text
git-paw: this is the worktree git-paw set up for feat/login; run `git paw land` from the main checkout (/home/you/src/app)
```

## Read results with `--json`

`land`, `verify`, `provision`, `status`, `clean`, `doctor` and `config check` take `--json`.
Each prints one JSON object on stdout, starting with `"schema_version": 1`. Keys are never left
out: a missing value is `null`, and a later version only adds keys. Progress, notes and warnings
go to stderr. Read the JSON, never the text.

When a command fails before it prints its document, the document is the error:

```json
{
  "schema_version": 1,
  "error": "no branch `feat/x`",
  "exit_code": 2
}
```

The snippets below use `jq`; any JSON reader works.

The path `provision` set up:

```sh
wt=$(git paw provision feat/login --json | jq -r '.path')
```

The checks that failed, with their saved output:

```sh
git paw verify --json |
  jq -r '.branches[].checks[] | select(.outcome != "pass") | "\(.name) \(.outcome): \(.log)"'
```

A check's `outcome` is `pass`, `fail` or `timeout`.

The branches a landing held, and the prompt git-paw wrote for each one's agent:

```sh
git paw land --all --json |
  jq -r '.outcomes[] | select(.result == "held") | .branch, .detail, (.next[] | select(startswith("prompt for its agent:")))'
```

An outcome's `result` is `landed`, `pushed`, `requested`, `up_to_date`, `waiting`, `held` or
`skipped`. For a branch held by a conflict or a failed gate, `next` lists the commands that
resolve the hold, then the prompt for the branch's agent.

Whether the branch an agent is on is held, and why, for a hook when a session starts:

```sh
git paw status "$(git branch --show-current)" --json |
  jq -r '.rows[0].hold.reason // empty'
```

In host mode, `status` fetches from the remote and runs `[land] state` first, so it takes a
moment.

## Drive git-paw from a session

An orchestrating session that lands branches for the person reads the same page as the agents,
`git paw help agents`. In short:

- Plan with `git paw land --dry-run --json`; it changes nothing.
- Land only when the person asks. A bare `git paw land` asks first at a terminal; off one, name
  the branches or pass `--all`.
- `land` takes as long as the gate: run it in the background and read its `--json` when it ends.
- When a branch is held, pass its prompt to that branch's agent rather than fixing the branch.

| Exit | Means |
|---|---|
| 0 | Done; also a `land` whose only branches left wait for a parent's request to merge |
| 1 | Error |
| 2 | Nothing attempted: a refused config, a declined plan, every branch skipped as in use, a removed command |
| 3 | Ran but stopped short: a held branch, a branch skipped as in use, a failed `verify` check |
| 129, 130, 143 | `land` stopped by a signal, after putting back what it rebased |

See the [landing guide](landing.md) for what `land` does with each branch, the
[configuration reference](../configuration/README.md) for `[verify]`, `[worktree]` and `[guards]`,
and the [CLI reference](../cli-reference.md) for every flag.
