# Moving from v0.23.0

v0.24.0 is a rebuild. git-paw no longer starts AI CLIs or drives them through tmux. It lands the
branches your agents built, whatever started them: it forecasts collisions, orders the branches,
rebases each one, runs your checks once on the commit that lands, then fast-forwards the target or
pushes the branch and follows its request until it merges.

This page says what was removed and why, who should wait for v0.25.0, and how to move a repository.

## Why it changed

v0.23.0 drove each agent CLI by reading its screen in a tmux pane and typing into it. That layer was
most of the code (about 87,000 lines) and most of the upkeep. Meanwhile every major agent harness
learned to start agents in their own worktrees by itself.

What none of them does is land a batch of finished branches safely. That is what v0.24.0 does, as a
small headless tool driven by its config. Agents come back in v0.25.0, as config with nothing built
in for any one CLI.

## What was removed

| v0.23.0 | In v0.24.0 |
|---|---|
| A tmux session with one agent pane per branch (`git paw`, `start`, `attach`, `pause`, `stop`) | Gone. Start agents with your harness; see [harness hooks](harness-hooks.md). `git paw` with no command shows the status and the next step. |
| Per-branch CLIs, `[clis.*]`, `list-clis`, `add-cli`, `remove-cli`, `setup-cli` | Gone. From v0.25.0 agents are config (`[agents.*]` and presets). |
| Agent profiles and `delegate` | Gone. v0.25.0 brings `[roles]` and `git paw add --prompt <text> --worker <agent>`. |
| Spec-driven launch (`--from-all-specs`, `[specs]`) | Comes back in v0.25.0 as `[tasks]`. |
| Runtime isolation: env files, port blocks, shared caches, `on_create` and `on_remove` hooks | Kept: `git paw provision` and `[worktree]`. |
| `git paw finish` (merging the branches) | `git paw land`, then `git paw clean`. Landing now rebases, gates and fast-forwards, or pushes and opens one request per branch. |
| Coordinated mode: the broker, the dashboard, `sweep`, learnings | Gone with tmux. |
| Unattended runs (`start --unattended`) | Come back in v0.25.0, with `run`, `logs`, `wait`, `answer` and `instruct`. |
| `git paw mcp` | Comes back in v0.25.x as a thin server over the new commands. |
| Session records, `replay`, `record`, `approvals` | Gone. v0.25.0's `git paw logs --summary` counts denied actions per run. |
| `doctor` and recovery | `git paw doctor` checks git, the config and its commands; `--fix` repairs git-paw's own records. `--live` is gone. |
| Sandboxed workers (`sandbox = ...`) | Gone with the per-CLI code. `[guards] provisioned` keeps provisioned worktrees from pushing or committing on another branch. |
| `selftest` | `git paw doctor`. |
| `config migrate` | `git paw init`; the steps are [below](#moving-a-repository). |
| Config version 2 | Version 3; see below. |

Every removed command still answers with one line naming what replaces it, and exits 2. The full
list is in the [CLI reference](../cli-reference.md).

## Who should stay on v0.23.0

Stay on v0.23.0 until v0.25.0 if you rely on git-paw to start, watch or drive agents: tmux sessions,
coordinated mode, unattended runs or the MCP server.

With Homebrew, pin it so `brew upgrade` leaves it alone:

```sh
brew pin git-paw
```

With cargo, install that version explicitly:

```sh
cargo install git-paw --version 0.23.0 --locked
```

Move now if you start agents another way and want git-paw to land what they build.

## Moving a repository

Stop v0.23.0's sessions first (`git paw stop`, before you upgrade): v0.24.0 can't stop them. Then
run these in the repository's main checkout, on the base branch:

1. `git paw doctor` lists what v0.23.0 left.
2. `git paw doctor --fix` clears what is this clone's own.
3. `git paw init` keeps the old config aside and writes a version 3 one.
4. You commit the new config on the base branch.
5. `git paw doctor --fix`, once more, clears what git tracks.

Your worktrees, branches and commits stay where they are.

### 1. See what v0.23.0 left

```sh
git paw doctor
```

`git paw` with no command also says it found v0.23.0's leftovers and lists these steps. `doctor`
lists each leftover as a warning:

```text
error    config: main:.git-paw/config.toml is config version 2, from git-paw v0.23.0 or earlier; run `git paw doctor`, then `git paw doctor --fix`, then `git paw init` (it keeps the old file as config.v2.toml), then commit the new file and run `git paw doctor --fix` once more
warning  v0.23.0 leftover: session record: /Users/you/Library/Application Support/git-paw/sessions/paw-app.json — `git paw doctor --fix` clears it
warning  v0.23.0 leftover: tmux session: paw-app — `tmux kill-session -t paw-app` stops it if it still runs
warning  v0.23.0 leftover: hook: /Users/you/src/app/.git/hooks/post-commit — `git paw doctor --fix` clears it
warning  v0.23.0 leftover: helper files: /Users/you/src/app/.git-paw/scripts/sweep.sh — `git paw doctor --fix` clears it
warning  v0.23.0 leftover: marker file: /Users/you/src/app/.git/worktrees/app-feat-a/paw-agent-id — `git paw doctor --fix` clears it
warning  v0.23.0 leftover: AGENTS.md section: /Users/you/src/app/AGENTS.md — `git paw doctor --fix` clears it once the version 3 config is committed
warning  v0.23.0 leftover: .gitignore line: .git-paw/scripts/ — `git paw doctor --fix` clears it once the version 3 config is committed
warning  v0.23.0 leftover: user-level config: /Users/you/Library/Application Support/git-paw/config.toml — `git paw init` keeps it as config.v2.toml and lists what to carry over
```

The config error stays, and `doctor` exits 1, until step 4 commits the new file. Until then
`land`, `status`, `verify`, `provision` and `clean` refuse to run, naming the same steps, and exit
2.

### 2. Clear it

```sh
git paw doctor --fix
```

`--fix` clears only what v0.23.0 wrote, and for now only what is this clone's own. Files git tracks
stay as they are until step 5, so teammates still on v0.23.0 aren't disturbed:

| Leftover | What `--fix` does |
|---|---|
| Session records for this repository (under `~/Library/Application Support/git-paw/sessions/` on macOS, `~/.local/share/git-paw/sessions/` elsewhere) | Copies each session's worktrees (session, branch, path, CLI and the CLI's session id) to `v023-sessions.json` in git-paw's state folder and prints them, then removes the records and their `.authority` files. A worktree that is still there becomes git-paw's own, with its port slot, so `land` and `clean` know it. |
| Hook blocks between `# >>> git-paw managed hook >>>` and `# <<< git-paw managed hook <<<` in `post-commit`, `post-rewrite`, `pre-push` and `pre-commit` | Strips the block and keeps the rest of the hook. A hook left empty, or holding only `#!/bin/sh`, is deleted. |
| `paw-agent-id`, `paw-frozen` and `paw-verified` markers in worktrees' git folders | Removes them. |
| Its helper files under `.git-paw/`, in every worktree: its skills and scripts, `sessions/`, `AGENTS.local.md`, `.sweep-progress`, `.sweep-stuck-dedup`, `.add-remove.lock` | Removes them, unless git tracks them. A skill or script you added stays. |
| Rules `setup-cli` added to a CLI's settings | Names each one still there, once. Remove by hand those you no longer want. |
| Managed sections in `AGENTS.md` (`<!-- git-paw:start ... -->` and `<!-- git-paw-orchestrator:start -->`) and its lines in `.gitignore` | In step 5. |
| tmux sessions | Names them; it never kills one. Run the `tmux kill-session` command it prints once you no longer need the session. |
| Your user-level config | Step 3 moves it. |

It also does what it always does, such as adding `/.git-paw/worktrees/` to `.git/info/exclude`.

```text
fixed    v0.23.0: feat/a in /Users/you/src/app/.git-paw/worktrees/app-feat-a ran claude, session id 3f1c-9a
fixed    v0.23.0: saved these in /Users/you/.local/state/git-paw/app-3a79f6da/v023-sessions.json; the worktrees and branches stay, now recorded as git-paw's own
fixed    v0.23.0: removed git-paw's block from /Users/you/src/app/.git/hooks/post-commit
fixed    v0.23.0: removed /Users/you/src/app/.git-paw/scripts/sweep.sh
fixed    v0.23.0: removed /Users/you/src/app/.git/worktrees/app-feat-a/paw-agent-id
warning  v0.23.0 leftover: tmux session: paw-app — `tmux kill-session -t paw-app` stops it if it still runs
```

The worktrees, branches and commits stay. So do your logs (`.git-paw/logs/`), the session summary
and learnings: delete them yourself when you no longer need them.

### 3. Write the version 3 config

```sh
git paw init
```

`init` keeps your old file beside the new one as `.git-paw/config.v2.toml`, writes a commented
version 3 `.git-paw/config.toml`, and says what became of each setting the old file has:

```text
kept /Users/you/Library/Application Support/git-paw/config.toml as /Users/you/Library/Application Support/git-paw/config.v2.toml
carry over by hand what you still need, then delete it:
  mouse -> removed with tmux
kept /Users/you/src/app/.git-paw/config.toml as /Users/you/src/app/.git-paw/config.v2.toml
carry over by hand what you still need, then delete it:
  branch_prefix -> `[branches.<type>] name`, such as "feat/{name}"
  orchestrator.gates -> `[verify.checks]`: each check a name and an argument list, with the name in `[verify] gate`
  worktree.hooks -> the same, as argument lists; `{worktree_id}` is now `{id}`
  worktree.shared_deps -> `[worktree] shared`
  clis -> v0.25.0: `[agents]`
  default_cli -> v0.25.0: `[roles]`
  finish -> "ff-only" is how `git paw land` always lands; "merge-commit" waits for v0.25.x: `[land] strategy`
  dashboard -> removed with the broker
wrote .git-paw/config.toml and .gitignore
fill in [verify.checks] and the gate, then commit it on the base branch:
  git add .git-paw/config.toml .gitignore && git commit -m "chore: add the git-paw config"
add this line to AGENTS.md, or the file your harness's agents read:
  Branches in this repository are landed by git-paw: commit your work, run the quick checks, and leave rebasing and pushing to git-paw (`git paw help agents`).
then: git paw land --dry-run
```

Nothing is carried over for you: copy what you still need by hand, then delete `config.v2.toml`.
[What became of each key](#what-became-of-each-key) lists them all.

`init` does the same with v0.23.0's **user-level config**, from both places it may be in:
`~/.config/git-paw/config.toml` (or under `XDG_CONFIG_HOME`) and, on macOS,
`~/Library/Application Support/git-paw/config.toml`. Each becomes `config.v2.toml` in its own
folder. You need no new user-level file. When the repository's file is already version 3, because a
teammate moved it, `init` moves only your user-level files and leaves the repository's alone.

A command written as one string becomes an argument list; for a pipe or `&&`, use
`["sh", "-c", "..."]`. Then check the file:

```sh
git paw config check
```

It reports an error for a command left as one string, a warning for each key of v0.23.0 you copied
that this release ignores (with what became of it), a warning for any other key it doesn't know, and
a note for a section a later release reads, such as `[agents]`. Every key is in the
[configuration reference](../configuration/README.md).

The line `init` prints for `AGENTS.md` makes agents commit their work and leave rebasing and pushing
to git-paw. Add it outside the old managed section.

### 4. Commit the new config

`land` and the other commands read the config from the base branch, so commit it there:

```sh
git add .git-paw/config.toml .gitignore AGENTS.md
git commit -m "chore: move the git-paw config to version 3"
```

`config.v2.toml` is only for your reference: leave it out of the commit.

### 5. Clear the tracked files

Run `--fix` once more. With the version 3 config committed, it removes v0.23.0's sections from
`AGENTS.md` and its lines from `.gitignore`, except lines for something you still have, such as your
logs:

```sh
git paw doctor --fix
```

It prints the commit to make:

```text
fixed    v0.23.0: removed v0.23.0's sections from AGENTS.md
fixed    v0.23.0: removed .git-paw/scripts/ from .gitignore
fixed    v0.23.0: commit what changed: git add AGENTS.md .gitignore && git commit -m "chore: remove what git-paw v0.23.0 added"
```

`git paw doctor` should now show no errors and no leftovers, and `git paw land --dry-run` shows your
branches. The [first hour](../first-hour.md) and [Landing Branches](landing.md) take it from there.

## Resuming a v0.23.0 session

git-paw doesn't resume the sessions v0.23.0 started, but their CLIs can. Step 2 prints each
worktree's branch, path, CLI and, when v0.23.0 recorded one, the CLI's session id, and saves them in
`v023-sessions.json` in git-paw's state folder.

- **Claude Code** is the only CLI v0.23.0 gave a session id by itself. Resume it from the worktree:

  ```sh
  cd <path> && claude --resume <id>
  ```

- **Any other CLI** has an id only when its `[clis.<name>]` in your old config set
  `session_id_args`. Run the CLI in the worktree with the `resume_args` from the same section,
  putting the id in place of `{{SESSION_ID}}`.
- **With no id**, open the CLI in the worktree's folder and use its own way to continue the last
  conversation, if it has one.

## When teammates stay on v0.23.0

v0.23.0 refuses to load a config with a newer version than it knows. Once the version 3 file is on
the base branch, teammates still on v0.23.0 can't use git-paw in that repository.

To try v0.24.0 alone first, write your own local file instead:

```sh
git paw init --local
```

It writes a version 3 file only your clone reads, under `~/.config/git-paw/repos/`, and commits
nothing. While it exists, v0.24.0 skips the repository's version 2 file and says so once a day. The
team moves later with the steps above.

## What comes back in v0.25.0

These config sections are reserved. v0.24.0 ignores them, and `git paw config check` notes each
one with the release that reads it:

| Section | Release |
|---|---|
| `[agents]` | v0.25.0 |
| `[roles]` | v0.25.0 |
| `[tasks]` | v0.25.0 |
| `[review]` | v0.25.0 |
| `[limits]` | v0.25.0 |
| `[notify]` | v0.25.0 |
| `[display]` | v0.25.x |
| `[mcp]` | v0.25.x |

v0.25.0 brings back agents, vendor-neutral and set up in config, with roles, task sources and
unattended runs, and with them the commands `add`, `remove`, `attach`, `stop`, `run`, `logs`,
`wait`, `answer` and `instruct`. A `worker` or `reviewer` key on a branch type is noted as read
from v0.25.0.

## What became of each key

Every key of a v0.23.0 config, with the version 1 spellings (`[supervisor]` and the rest). `init`
lists the ones your old file uses. A section stands for all its keys that have no row of their own.

<!-- The rows below are presets/v2-keys.toml, word for word; a test compares them. -->

It has a place in this release:

| Key in v0.23.0 | Now |
|---|---|
| `branch_prefix` | `[branches.<type>] name`, such as "feat/{name}" |
| `worktree_placement` | `[worktree] location`: "child" is the default; for "sibling", "../{repo}-{id}" |
| `worktree.env`, `worktree.ports` | the same |
| `worktree.hooks` | the same, as argument lists; `{worktree_id}` is now `{id}` |
| `worktree.shared_deps` | `[worktree] shared` |
| `orchestrator.gates` | `[verify.checks]`: each check a name and an argument list, with the name in `[verify] gate` |
| `supervisor.test_command`, `supervisor.lint_command`, `supervisor.build_command`, `supervisor.doc_build_command`, `supervisor.doc_tool_command`, `supervisor.spec_validate_command`, `supervisor.fmt_check_command`, `supervisor.security_audit_command` | `[verify.checks]`, with its name in `[verify] gate` |
| `workers.strict_branch_guard`, `supervisor.strict_branch_guard` | `[guards] provisioned = true` |

A later release reads it, or brings what replaces it:

| Key in v0.23.0 | Now |
|---|---|
| `finish` | "ff-only" is how `git paw land` always lands; "merge-commit" waits for v0.25.x: `[land] strategy` |
| `clis` | v0.25.0: `[agents]` |
| `default_cli`, `default_spec_cli`, `orchestrator`, `workers`, `supervisor` | v0.25.0: `[roles]` |
| `drive` | v0.25.0: `[limits]` |
| `specs` | v0.25.0: a `[tasks.<name>]` source |
| `governance` | v0.25.0: `[review] rules` |
| `mcp` | v0.25.x: `[mcp]` |

It is gone:

| Key in v0.23.0 | Now |
|---|---|
| `presets` | removed: from v0.25.0 a task list names the branches of a run |
| `profiles` | removed: v0.25.0's `git paw add --prompt` gives one task to any agent |
| `default_profile` | removed with `[profiles]` |
| `opsx` | removed: v0.25.0's runs check for this on their own |
| `workers.tell`, `supervisor.tell`, `workers.resume_message` | removed: v0.25.0's `git paw instruct` sends a worker a message |
| `drive.budget_max_tokens`, `drive.budget_max_cost`, `drive.budget_on_exhausted`, `supervisor.budget_max_tokens`, `supervisor.budget_max_cost`, `supervisor.budget_on_exhausted` | removed: two vendors' usage doesn't add up; set a spend limit with each vendor |
| `drive.learnings`, `supervisor.learnings`, `supervisor.learnings_config` | removed with learnings mode |
| `drive.manual_approvals_log`, `supervisor.manual_approvals_log` | removed: v0.25.0's `git paw logs --summary` counts denied actions |
| `drive.branch_refresh`, `supervisor.branch_refresh` | removed: `git paw land` rebases each branch before it lands |
| `drive.context_bloat_threshold_k`, `supervisor.context_bloat_threshold_k`, `mouse`, `layout`, `logging` | removed with tmux |
| `default_mode` | removed: this release starts no agents |
| `dashboard`, `broker` | removed with the broker |
| `docs_base_url` | removed: agents read `git paw help agents` |

<!-- end of the keys -->
