# Configuration

git-paw reads one TOML format, config version 3, from up to three files. This page lists where
they live, how they combine, and every key this release reads.

A version 2 file from an earlier release is refused; see
[Moving from version 2](../user-guide/migration.md).

You don't need a config to look around: with none, `git paw land --dry-run` lists every branch
ahead of the default branch. `git paw init` writes a commented starting file.

> **Your agents' terms of use.** git-paw starts no agents in this release: your harness runs them,
> under your own logins. git-paw doesn't log in, store or share credentials, or call any vendor's API
> itself. Each vendor's terms decide whether automated, unattended or parallel use is allowed under
> your plan or subscription, and how much. Staying within them is your responsibility: read the terms
> of every agent whose branches you land before you run it in batches or unattended.

## Where git-paw reads config

git-paw reads three layers, in this order:

| Layer | File | Serves |
|---|---|---|
| user | `$XDG_CONFIG_HOME/git-paw/config.toml`, or `~/.config/git-paw/config.toml` when `XDG_CONFIG_HOME` is unset | You, in every repository |
| repository | `.git-paw/config.toml`, as committed on the default branch | Everyone who clones the repository |
| local | `$XDG_CONFIG_HOME/git-paw/repos/<repo>.toml`, or `~/.config/git-paw/repos/<repo>.toml` | This clone only |

The same paths apply on Linux and macOS. Every layer takes the same keys, and every file is
optional. A file that is there but can't be read stops every command that needs the config
(`<path> can't be read: Permission denied`): going on without it would run with settings you didn't
choose.

A later layer overrides an earlier one, field by field. The local file wins over the repository's
file, which wins over the user file.

### The repository file comes from the default branch

git-paw reads `.git-paw/config.toml` from the default branch with `git show`, not from the
working tree. Every worktree and every branch therefore sees the same config, and a branch's own
edits to the file only apply once they land on the default branch.

The default branch is the one the remote's `HEAD` points to (the remote is `origin`, or the only
remote). With no remote `HEAD`, it is `main` when that exists. When there is no default branch,
git-paw has no repository layer, and commands that need one say how to get one: with a remote,
`git remote set-head <remote> --auto`; without one, a branch called `main`.

git-paw reads whichever of the local branch and its remote-tracking copy is ahead. When the two
have diverged, it reads the local branch and prints a note.

### Uncommitted changes to the repository file

When `.git-paw/config.toml` in the main checkout is new or edited and not committed, commands
still read the committed copy and print a note on stderr:

```text
note: .git-paw/config.toml in the working tree is not committed; using the copy on main
```

A real `git paw land` refuses (exit 2) until the file is committed, because it would land under
the committed copy and ignore your edits:

```text
git-paw: .git-paw/config.toml in the working tree is not committed, and a real land reads the base's copy: commit it on main, or move it to your local file with `git paw init --local`
```

The way out it names depends on the file. One that was never committed can move to your local file with
`git paw init --local`, or out of the repository when you have a local file already. An edit to a
committed one has to be undone or committed. A file git ignores counts as not committed.

`git paw land --dry-run` goes on with the note.

`git paw config check` is the exception: it reads the working-tree file, so you can check an edit
before you commit it.

### The local file

The local file serves one clone. `<repo>` is the main checkout's folder name and a short hash of
its full path, such as `app-1a2b3c4d.toml`, so two clones both named `app` never share a file. For a
bare repository it is that repository's folder, or the one around it when it is called `.bare` or
`.git`, as in `app/.bare`.
`git paw config check` prints the exact path.

`git paw init --local` writes it, with one extra key, `clone`, holding the clone's path. If you
move the repository and keep its folder name, the hash changes and the old file no longer
applies. `git paw doctor` finds it by its `clone` path, which no longer exists, and prints the
`mv` command that adopts it for the clone you are in. Every other key works as in any layer.

## How the layers merge

Tables merge key by key. Any other value, a list included, replaces the earlier layer's value
whole: a `gate` in your local file replaces the repository's `gate`; it doesn't add to it.

So check names under `[verify.checks]` merge one by one, and so do the keys of each
`[branches.<type>]`.

After the three layers merge, a host preset fills in the `[land]` commands no layer set (see
[Host presets](../user-guide/host-presets.md)).

### How the files are checked

git-paw checks each file by itself for unknown keys, wrong values and bad durations, then merges
them. A `gate` or `quick` list is checked after the merge, so it may name a check another layer
defines: a local file with `gate = ["lint"]` is fine when the repository's file defines `lint`.

An error in any layer stops every command that needs the config. Warnings and notes don't.

### Seeing where each value came from

`git paw config check` lists the three files, each file's findings, and where every value came
from:

```text
user       /home/you/.config/git-paw/config.toml (not found)
repository /home/you/src/app/.git-paw/config.toml (version 3)
local      /home/you/.config/git-paw/repos/app-1a2b3c4d.toml (version 3)
mode: host, remote: origin
  land.host <- local
  land.login <- preset gitlab
  land.mode <- local
  land.request <- preset gitlab
  land.retarget <- preset gitlab
  land.state <- preset gitlab
  verify.checks.lint <- repository
  verify.gate <- repository
  version <- local
```

A value's source is `user`, `repository`, `local`, or `preset github` or `preset gitlab`. With
`--json`, the same list is the `values` array of `{ "key", "from" }` objects, beside `files`,
`findings` and `error`.

| Flag | Does |
|---|---|
| `--file <path>` | Checks that file in place of the repository's |
| `--strict` | Fails on any warning, for CI |
| `--json` | Prints one JSON document |

`config check` exits 0 when the config can be used, and 1 on an error, or on a warning with
`--strict`. See the [CLI reference](../cli-reference.md).

## Versions

Every file starts with `version = 3`.

| The file says | git-paw |
|---|---|
| `version = 3` | Reads it |
| `version = 2`, or no `version` | Refuses it (exit 2) and names the steps: `git paw doctor`, `git paw doctor --fix`, `git paw init`, which keeps the old file as `config.v2.toml`, then commit the new file and run `git paw doctor --fix` once more |
| A higher version | Refuses it (exit 2) and says to upgrade git-paw |

This holds for each of the three files. `git paw init` moves a version 2 user file aside too, and
refuses a file from a newer release. `config check` reports the same refusals, and exits 1 for them.

One case is let through: when the repository's file is version 2 (or has no `version`) and your
local file is version 3, git-paw skips the repository's file and uses yours. This lets you move
before your team does. `land`, `verify`, `provision`, `status` and `clean` note the skip at most
once in 24 hours; `config check` and `doctor` show it every time.

## Commands in the config

Every command in the config is an argument list: the program, then each argument. git-paw runs it
directly, with no shell.

```toml
lint = ["npm", "run", "lint"]
```

A command written as one string is an error. When you need a shell, for `&&`, pipes or
redirection, call it yourself:

```toml
e2e = ["sh", "-c", "npm run build && npm run e2e"]
```

Placeholders such as `{branch}` are filled inside each argument, so a branch name never becomes
shell syntax. Inside an `sh -c` script, pass a placeholder as a positional argument rather than
writing it into the script:

```toml
state = ["sh", "-c", "./scripts/host state \"$1\"", "sh", "{branch}"]
```

These commands run with your user's privileges, and the repository's file is part of what you clone.
In a repository you don't trust, read its `.git-paw/config.toml` before you run git-paw there. In host
mode that goes for `git paw land --dry-run`, `status`, `git paw` alone, `clean`, `provision --remove`
and `doctor` too: they run the `state` or `login` command.

A program path with a `/` that doesn't start with `/` is resolved from the main checkout, so
`["./scripts/wt-db", "create"]` works from any worktree. A program name with no `/` is looked up
on `PATH`. `git paw doctor` checks that the program of every check, `setup` and hook is found,
and in host mode those of the `[land]` commands too.

### Placeholders

| Key | Placeholders |
|---|---|
| `branches.<type>.name` | `{name}` |
| `worktree.location` | `{repo}`, `{id}` |
| `worktree.hooks.on_create`, `worktree.hooks.on_remove` | `{worktree}`, `{branch}`, `{id}`, `{purpose}` |
| `verify.setup`, `verify.checks.<name>` | `{target}`, `{base}`, `{name}` |
| `land.request`, `land.state`, `land.retarget` | `{branch}`, `{target}` |
| `land.login` | none |

| Placeholder | Is |
|---|---|
| `{branch}` | The branch name |
| `{target}` | The branch it lands on (for a host command, the request's target) |
| `{base}` | The repository's default branch |
| `{name}` | In a name template, the part that varies. In a check, that part of the branch's name, or the whole branch name when it matches no type |
| `{repo}` | The main checkout's folder name |
| `{id}` | The worktree's id: the branch name with each character other than letters, digits, `.`, `_` and `-` turned into `-`, such as `feat-login`; `-2`, `-3` and so on are added to keep it unique |
| `{worktree}` | The worktree's path |
| `{purpose}` | `task` (a worktree to work in, whether git-paw or another tool made it) or `scratch` (a temporary one for `verify` or `land`) |

`config check` warns about a placeholder a key doesn't take. At run time, an unknown placeholder
stays as written.

### Where commands run

| Command | Runs in |
|---|---|
| `[verify] setup` and checks | The worktree being checked |
| `[worktree] hooks` | The worktree being set up or removed |
| `[land] request`, `state`, `retarget`, `login` | The main checkout |

They get your environment, without the variables git sets for its own hooks, such as `GIT_DIR` and
`GIT_INDEX_FILE`, so a check that runs git works on the worktree it is in.

## Keys

### `version`

| Key | Type | Default | Meaning |
|---|---|---|---|
| `version` | integer | none: required | The config version. This release reads `3` |

### `[branches.<type>]`

A branch type says which branches git-paw takes, where they start and where they land. Name each
type yourself: `[branches.feature]`, `[branches.fix]`.

| Key | Type | Default | Meaning |
|---|---|---|---|
| `name` | string | unset | The name template, with `{name}` once, such as `"feat/{name}"`. A branch whose name matches is of this type |
| `base` | string | the default branch | Where `git paw provision` starts a new branch of this type |
| `land` | string | `base`, else the default branch | Where branches of this type land |
| `gate` | list of check names | `[verify] gate` | This type's own gate, in place of the repository's. `[]` means no gate for this type |

A branch matches a type by its name, or by the type `git paw provision --type` recorded for it.
A type with no `name` matches no branch by name, and `provision --name` can't use it. When a
branch's name matches two types, `land` leaves it out and names `--into` as the way to land it;
`config check` warns about two templates that can match one name.

`git paw provision --name "Login Page" --type feature` makes `feat/login-page`: the name is made
lower-case and each character other than letters, digits, `.`, `_` and `-` becomes `-`.

```toml
[branches.feature]
name = "feat/{name}"

[branches.fix]
name = "fix/{name}"
base = "release"
land = "release"
gate = ["lint", "unit"]
```

`worker` and `reviewer` keys on a branch type are read from v0.25.0; this release notes them and
starts no agents.

### `[worktree]`

How `git paw provision` sets up a worktree. `verify` and `land` set up their temporary scratch
worktrees the same way.

| Key | Type | Default | Meaning |
|---|---|---|---|
| `location` | string | `".git-paw/worktrees"` | Where worktrees go, from the main checkout. With `{id}`, it is each worktree's path; without, it is a folder holding one sub-folder per id |
| `env.copy` | list of paths | `[]` | Files copied from the main checkout into each worktree, never linked. A file the main checkout lacks is skipped, and one the worktree already has is never overwritten |
| `shared` | list of paths | `[]` | Paths linked to the main checkout's copy, such as a dependency cache. Skipped when the main checkout lacks it or the worktree already has a real file there |
| `ports.vars` | list of variable names | `[]` | Variables that get a port each |
| `ports.base` | integer | `3100` | The first port of slot 0 |
| `ports.stride` | integer | `10` | Ports per slot |
| `hooks.on_create` | argument list | unset | Runs after a worktree is set up |
| `hooks.on_remove` | argument list | unset | Runs before a worktree is removed |

The default location, `.git-paw/worktrees`, is inside the repository. For a bare repository it is in
that repository's folder, or beside it when it is called `.bare` or `.git`. git-paw adds it to
`.git/info/exclude` so it never shows as untracked, and `git paw init` adds
`/.git-paw/worktrees/` to `.gitignore`. A location outside the repository, such as
`"../{repo}-{id}"`, keeps worktrees beside the main checkout.

git ignores the default folder, but a test runner or linter started in the main checkout may still
walk into it and run every branch's tests too. Leave `.git-paw/worktrees` out in that tool's own
settings, or put worktrees outside the repository.

**Copied and shared paths** are kept out of `git status` through `.git/info/exclude`. git-paw refuses
to write one through a symlink that leads out of the worktree.

**Ports.** With a `ports` table, each worktree gets the lowest free slot; one made again after its
folder was deleted keeps its slot. Slot `n` starts at
`base + n * stride`, and each variable in `vars` gets the next port: with `base = 4100`,
`stride = 10` and `vars = ["PORT", "DB_PORT"]`, slot 1 is `PORT=4110` and `DB_PORT=4111`. Keep
`stride` at least the number of variables.

**Hook output.** Each `KEY=value` line `on_create` prints on stdout (an upper-case name of
letters, digits and `_`) is kept. git-paw writes the port values and these lines to a managed
block in the worktree's `.env.local`, adds `.env.local` to `.git/info/exclude`, and comments out
any other line in that file that sets the same key.

A failing `on_create` fails the command and names the hook. `{purpose}` lets a hook treat
scratch worktrees differently, such as skipping a database for them.

```toml
[worktree]
location = "../{repo}-{id}"
env      = { copy = [".env"] }
shared   = ["node_modules/.cache"]
ports    = { vars = ["PORT", "DB_PORT"], base = 4100, stride = 10 }

[worktree.hooks]
on_create = ["./scripts/wt-db", "create", "{id}", "{purpose}"]
on_remove = ["./scripts/wt-db", "drop", "{id}"]
```

### `[verify]` and `[verify.checks]`

Checks are named argument lists. `gate` names the ones `land` runs once, on the commit that lands;
`quick` names the ones an agent runs before it stops.

| Key | Type | Default | Meaning |
|---|---|---|---|
| `quick` | list of check names | `[]` | The checks an agent runs before it stops, and what host mode runs with `[land] checks = "quick"` |
| `gate` | list of check names | unset | The checks that must pass on the commit that lands. Unset means no gate configured; `[]` means no gate on purpose |
| `timeout` | duration | `"30m"` | A check, `setup` or worktree hook running longer than this, in time the machine is awake, is stopped with all its child processes and counts as failed. After Ctrl-C or another signal, a running `on_remove` gets at most a minute |
| `setup` | argument list | unset | What checks need installed. Runs before the first check in a worktree |
| `setup_on` | list of globs | `[]` | After a rebase changes a file matching one of these, `setup` runs again |
| `[verify.checks]` `<name>` | argument list | none | A check, by name |

**Unset gate and `[]`.** With no gate configured, `land` lands only a branch that needs no rebase.
A branch it had to rebase is put back and held:

```text
no gate configured, so a rebased commit can't land: set `[verify] gate` to the checks that must pass (`gate = []` for none)
```

`gate = []` lands rebased branches with no checks. A bare `git paw verify` needs a gate too;
`git paw verify --check <name>` runs one check either way.

**Durations** are a number and a unit, `s`, `m`, `h` or `d`, and can be combined: `"90s"`,
`"45m"`, `"1h30m"`. A bare number is an error.

**Setup** runs again in a worktree when it never ran there, when its argument list changed, or
after a rebase changes a file matching `setup_on`. A scratch worktree is new each time, so setup
always runs there. When setup fails, no check runs.

**Globs.** `*` and `?` match within one path part and `**` matches any number of parts. A
pattern with no `/` matches the file name at any depth: `package-lock.json` also matches
`web/package-lock.json`.

**Kept results.** Each check's result is kept per commit. A pass is reused while the check's
argument list, with placeholders filled, and `setup`'s are the same as when it ran. Editing one
check's command reruns only that check. A result isn't kept when tracked files changed or untracked
ones appeared while the checks ran. `git paw clean` drops results older than 30 days, with their saved
output, except those of the last gate of a branch git-paw follows.

```toml
[verify]
quick    = ["lint", "unit"]
gate     = ["lint", "unit", "e2e"]
timeout  = "45m"
setup    = ["npm", "ci"]
setup_on = ["package-lock.json"]

[verify.checks]
lint = ["npm", "run", "lint"]
unit = ["npm", "test", "--", "--changed-since={target}"]
e2e  = ["sh", "-c", "npm run build && npm run e2e"]
```

### `[land]`

How branches land: by fast-forward in local mode, or by push and request in host mode. The
[landing guide](../user-guide/landing.md) walks through both.

| Key | Type | Default | Meaning |
|---|---|---|---|
| `mode` | `"local"` or `"host"` | `"local"` | Local mode fast-forwards the target. Host mode pushes each branch and opens one request per branch |
| `ticks` | list of globs | `["tasks.md"]`, every `tasks.md` | Checkbox files: when both sides of a conflict in one only tick boxes, the rebase keeps every tick and the forecast doesn't count it as a collision |
| `strategy` | string | unset | Reserved for v0.25.x. This release always rebases |
| `remote` | string | `"origin"` | Where host mode fetches and pushes |
| `host` | `"github"` or `"gitlab"` | unset | A host preset: fills `request`, `state`, `retarget` and `login` where you leave them unset |
| `request` | argument list | from `host` | Opens a request for `{branch}` into `{target}` |
| `state` | argument list | from `host` | Prints `{branch}`'s requests as a JSON array |
| `retarget` | argument list | from `host` | Changes the target of `{branch}`'s request to `{target}` |
| `login` | argument list | from `host` | Checks the host login without changing anything; `git paw doctor` runs it |
| `checks` | `"gate"`, `"quick"` or `"none"` | `"gate"` | Host mode: what runs before a push. Local mode always runs the gate |
| `delete_remote` | boolean | `true` | Host mode: `git paw clean` deletes a landed branch's remote copy |
| `keep_until_target` | boolean | `true` | `git paw clean` without names, and `git paw provision --remove --delete`, keep a branch that landed only on another branch than its own target, such as `staging`, until its own target or the default branch has the work. `false` cleans it as soon as it landed anywhere; it doesn't change where `land` takes it |
| `keep_deleted_days` | whole number | `30` | For how many days the last commit of a branch git-paw deleted stays, and what `land --base` left out of a branch that is gone, so `git branch` can bring them back. `0` keeps nothing |

Host mode needs `state`: without it, `land` refuses and says to set `host` or the commands. The
[host presets page](../user-guide/host-presets.md) quotes what each preset fills in, documents the
JSON `state` prints, and covers `checks`, `delete_remote` and `login`.

```toml
[land]
mode   = "host"
host   = "github"
checks = "gate"
ticks  = ["docs/plans/*/tasks.md"]
```

### `[guards]`

Guard rails for worktrees agents work in.

| Key | Type | Default | Meaning |
|---|---|---|---|
| `provisioned` | boolean | `false` | Guard the worktrees `git paw provision` sets up or adopts: refuse `git push`, and refuse a commit on any branch but the worktree's own |
| `push` | boolean | `true` | With `provisioned`, refuse `git push` from a guarded worktree |
| `branch` | boolean | `true` | With `provisioned`, refuse a commit on any branch but the worktree's own |
| `hooks` | boolean | `true` | Accepted now, acted on from v0.25.0: hold a branch whose worker changed git hooks or config |

With `provisioned = true`, git-paw points each provisioned worktree at a hooks folder of its own,
through per-worktree git config, and sets `extensions.worktreeConfig` in the repository's config.
The hooks refuse a push (unless `push = false`), and a commit while `HEAD` isn't the worktree's
branch (unless `branch = false`), then run the project's own hook of the same name. Scratch worktrees aren't guarded.

These are guard rails, not a sandbox: `git push --no-verify` skips them. The
[harness hooks page](../user-guide/harness-hooks.md) shows the refusals.

```toml
[guards]
provisioned = true
```

## Sections from later releases

A file may hold sections a later release reads. This release accepts them and `config check`
reports each as a note, so a file shared across releases keeps working.

| Section or key | Read from |
|---|---|
| `[agents]`, `[roles]`, `[tasks]`, `[review]`, `[limits]`, `[notify]` | v0.25.0 |
| `branches.<type>.worker`, `branches.<type>.reviewer` | v0.25.0 |
| `[display]`, `[mcp]` | v0.25.x |
| `[land] strategy` | v0.25.x |

A key of a version 2 file that this release ignores is a warning that says what became of it:

```text
warning: [repository] `finish` is a key of git-paw v0.23.0, and this release ignores it: "ff-only" is how `git paw land` always lands; "merge-commit" waits for v0.25.x: `[land] strategy`
```

Any other key git-paw doesn't know is a warning, with the nearest known key when one is close:

```text
warning: [repository] unknown key `land.mdoe`: did you mean `land.mode`? A misspelled key switches a setting off without a word
```

## What `config check` reports

| Level | Means | Examples |
|---|---|---|
| error | The file can't be used; every command that needs the config stops | A command written as one string; `mode`, `host` or `checks` with a value it doesn't take; a value of the wrong type; a `timeout` that isn't a duration; a `gate` or `quick` naming a check no layer defines; invalid TOML; a file that can't be read; a refused version |
| warning | The file works, but probably not as meant; `--strict` fails on it | A key of a version 2 file; an unknown key; a placeholder the key doesn't take; two types whose name templates can match one branch |
| note | For information | A section or key a later release reads; a skipped version 2 file |

```text
error: [repository] `verify.checks.lint` is one string; write it as an argument list, such as ["sh", "-c", "npm run lint"] when it needs a shell
warning: [repository] unknown placeholder `{name}` in `land.request`; it takes {branch}, {target}
note: [repository] [agents] is read from v0.25.0; this release ignores it
```

## A complete example

A repository file for a project with feature and fix branches, worktrees beside the main
checkout, a database per worktree, and pull requests on GitHub:

```toml
version = 3

# Branch types: which branches git-paw lands, from where and onto what.
[branches.feature]
name = "feat/{name}"
base = "main"                 # new feature branches start here

[branches.fix]
name = "fix/{name}"
base = "release"
land = "release"
gate = ["lint", "unit"]       # fixes skip the slow end-to-end suite

[worktree]
location = "../{repo}-{id}"   # beside the main checkout
env      = { copy = [".env"] }
shared   = ["node_modules/.cache"]
ports    = { vars = ["PORT", "DB_PORT"], base = 4100, stride = 10 }

[worktree.hooks]
on_create = ["./scripts/wt-db", "create", "{id}", "{purpose}"]
on_remove = ["./scripts/wt-db", "drop", "{id}"]

[verify]
quick    = ["lint", "unit"]
gate     = ["lint", "unit", "e2e"]
timeout  = "45m"
setup    = ["npm", "ci"]
setup_on = ["package-lock.json"]

[verify.checks]
lint = ["npm", "run", "lint"]
unit = ["npm", "test", "--", "--changed-since={target}"]
e2e  = ["sh", "-c", "npm run build && npm run e2e"]

[land]
mode   = "host"
host   = "github"
remote = "origin"
checks = "gate"
ticks  = ["docs/plans/*/tasks.md"]
delete_remote = true
keep_until_target = true
keep_deleted_days = 30

[guards]
provisioned = true
```

It passes `git paw config check --strict` with no findings. Commit it on the default branch, then
run `git paw land --dry-run` to see the plan.
