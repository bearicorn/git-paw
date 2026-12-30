<div align="center">

<img src="https://raw.githubusercontent.com/bearicorn/git-paw/main/.github/assets/logo.jpg" alt="git-paw logo" width="152">

# git-paw

**Land the branches your agents built.** Forecast which collide, pick an order, rebase, re-test
once on the commit that lands, then fast-forward or push and follow each request until it merges.

[![CI](https://github.com/bearicorn/git-paw/actions/workflows/ci.yml/badge.svg)](https://github.com/bearicorn/git-paw/actions/workflows/ci.yml)
[![Crates.io](https://img.shields.io/crates/v/git-paw.svg)](https://crates.io/crates/git-paw)
[![Downloads](https://img.shields.io/crates/d/git-paw.svg)](https://crates.io/crates/git-paw)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![MSRV: 1.96](https://img.shields.io/badge/MSRV-1.96-brightgreen.svg)](Cargo.toml)

</div>

## What it does

Agents in your harness of choice work on branches in their own worktrees. When several are done,
`git paw land` takes them home safely:

1. **Forecast.** It works out, without touching a worktree, which branches conflict with their
   target or with each other, and which are built on another branch in the set.
2. **Order.** Named branches land in the order you name; otherwise clean ones go first, and a
   child always lands after its parent.
3. **Rebase and gate once.** Each branch is rebased onto its target and your gate checks run once,
   on the commit that will land. Conflicts made only of `tasks.md` checkbox ticks keep every tick.
4. **Land or hold.** In local mode the target is fast-forwarded. In host mode the branch is pushed
   and one request is opened per branch. A conflict or failed check puts the branch back where it
   was and says what to do next; after a failed check, the rebased commit is kept to look at.
5. **Follow up.** Run it again tomorrow: merged requests are recorded, and branches stacked on them
   are restacked, force-pushed with a lease and retargeted.

git-paw also sets up worktrees (`provision`: env files, shared caches, a port slot, your hooks),
runs named checks (`verify`) and cleans up after landed branches (`clean`). It starts no agents
and drives no terminal: it reads one config file and prints JSON on request, so any harness or
agent can drive it.

```
$ git paw land --all
land plan, local mode:
  1. feat/login at 0a0472fb36 -> main (type feature): rebase onto main (1 behind), gate: test, fast-forward
     lands:
       0a0472fb36  Add the login form  (Kim, 2 hours ago)
     collides with fix/typo
  2. feat/profile at c73c1f2e83 -> main (stacked on feat/login, which lands first): rebase onto main once feat/login lands, gate: test, fast-forward
     lands:
       c73c1f2e83  Show the profile page  (Kim, 1 hour ago)
     collides with fix/typo
  3. fix/typo at 71ae4bd4cb -> main (type fix): rebase onto main (1 behind), gate: test, fast-forward
     lands:
       71ae4bd4cb  Fix a typo in the README  (you, 5 minutes ago)
     collides with feat/login, feat/profile
     needs a restack once feat/login merges
...
feat/login: landed — main fast-forwarded to e5836a9d23
feat/profile: landed — main fast-forwarded to 03bb09604d
fix/typo: held — rebasing onto main conflicts
  conflicted: README.md
  resolve by hand in a checkout of fix/typo: git rebase main, fix the files, git add them, git rebase --continue
  then: git paw land fix/typo
  prompt for its agent: "rebase fix/typo onto main with `git rebase main` and resolve the conflicts in README.md, keeping both sides' intent; run the quick checks and commit"
```

## Why git-paw changed

Up to v0.23.0, git-paw launched AI CLIs in tmux panes and drove them by reading their screens and
typing into them. That layer was most of the code and most of the upkeep, and every major agent
harness now starts agents in their own worktrees by itself. What none of them does is land a batch
of finished branches safely. v0.24.0 rebuilds git-paw around that: a small, headless tool driven
by its config.

Stay on v0.23.0 if you rely on git-paw to start agents (`brew pin git-paw`): they come back,
vendor-neutral, in v0.25.0. To move now, stop v0.23.0's sessions, then:

1. `git paw doctor` lists what v0.23.0 left.
2. `git paw doctor --fix` clears what is this clone's own.
3. `git paw init` keeps the old config as `config.v2.toml`, writes a new one and lists what to carry
   over.
4. Commit the new config on the base branch, then run `git paw doctor --fix` once more.

[Moving from v0.23.0](docs/src/user-guide/migration.md) says what replaces each removed part and what
became of each config key.

## Install

```bash
cargo install git-paw                      # crates.io
brew install bearicorn/tap/git-paw         # Homebrew
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/bearicorn/git-paw/releases/latest/download/git-paw-installer.sh | sh
```

Needs git 2.38 or newer, on macOS or Linux; on Windows, use WSL. See
[Installation](docs/src/installation.md).

## Quick start

```bash
git paw init                                 # write .git-paw/config.toml; fill in your checks
git paw provision --name login --type feature  # a worktree per task; its path is printed last
# ... agents work and commit in their worktrees ...
git paw land --dry-run                       # the plan: order, collisions, parents
git paw land --all                           # land them
git paw status                               # what is held, and the next command for each
git paw clean                                # remove worktrees of landed branches
```

Walkthrough: [The first hour](docs/src/first-hour.md).

## Commands

| Command | What it does |
|---------|--------------|
| `land` | Forecast, order and land branches: fast-forward (local mode) or push and open a request per branch (host mode); run again later to notice merged requests and restack. |
| `verify` | Run the gate's checks on branches where `land` would, naming each check that fails and telling a broken base apart. |
| `provision` | Set up a worktree for a branch: env files, shared folders, a port slot and hooks; prints its path last. |
| `status` | Held branches first, then each branch's gate, request and next command. |
| `clean` | Remove worktrees of landed branches, the branches git-paw created, and remote copies it pushed. |
| `doctor` | Check git, the config, its commands and git-paw's state; `--fix` repairs git-paw's own, including what v0.23.0 left. |
| `init` | Write a version 3 config: the repository's file, or with `--local` this clone's. |
| `config check` | Report unknown keys, one-string commands and other findings, per layer; `--strict` for CI. |
| `help agents` | The page an agent session reads. |
| `completions` | Print a shell completion script. |

Every command that reports takes `--json` (`land`, `verify`, `provision`, `status`, `clean`, `doctor`, `config check`). Exit codes: `0` done, `1` error, `2` nothing attempted, `3` ran but
stopped short (a branch held or skipped). See the [CLI reference](docs/src/cli-reference.md).

## Configuration

One file, version 3, read in three layers: your user file, the repository's
`.git-paw/config.toml` as committed on the base branch, and a local file per clone. Every command
in it is an argument list, run without a shell.

```toml
version = 3

[branches.feature]
name = "feat/{name}"

[verify]
gate = ["lint", "test"]

[verify.checks]
lint = ["just", "lint"]
test = ["just", "test"]

[land]
mode = "host"
host = "github"
```

See the [Configuration reference](docs/src/configuration/README.md).

## Security

- Checks, hooks and host commands run with your user's privileges, from the config on the base branch.
  In host mode `git paw` alone, `status`, `clean`, `doctor`, `provision --remove` and `land --dry-run`
  run host commands too, so read the config of a repository you don't trust first.
- git-paw never rewrites commits on a remote branch that it didn't push without your yes. Every
  force-push carries a lease on the tip git-paw last fetched, so it fails when the remote moved since.
- State lives outside the repository, in private files, under `$XDG_STATE_HOME/git-paw/`.

## Your agents' terms of use

git-paw starts no agents in this release: your harness runs them, under your own logins. git-paw
doesn't log in, store or share credentials, or call any vendor's API itself; in host mode it runs your
host's own CLI, under the login you gave it. Each vendor's terms decide whether automated, unattended
or parallel use is allowed under your plan or subscription, and how much. Staying within them is your
responsibility: read the terms of every agent whose branches you land before you run it in batches or
unattended.

## Documentation

- [User guide](https://bearicorn.github.io/git-paw/), with the
  [tiered-model workflow](docs/src/user-guide/tiered-model-workflow.md): a capable model plans and
  lands, cheaper ones build
- [Changelog](CHANGELOG.md)
- [FAQ](docs/src/faq.md)

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

[MIT](LICENSE) — Copyright 2026 bearicorn
