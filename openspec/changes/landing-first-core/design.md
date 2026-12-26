## Context

The design is described for readers in `docs/src/architecture.md` (the shape, C4 diagrams, the
store, the contracts, exit codes and requirements). This file records only what the build needs
beyond that page.

## Decisions

- **Layout.** `main.rs` parses and calls one `app` use case; `cli/` dispatches and maps errors to exit
  codes; `args.rs` holds each command's arguments and `output.rs` renders text or versioned JSON, both
  outside `cli/` because `app/` takes them; `config/` loads version 3; `core/` is pure; `app/` reaches
  the outside only through the six ports in `ports.rs` (`Git`, `Files`, `Procs`, `Store`, `Clock`,
  `Ask`); `adapters/` implements the ports.
- **Exit codes.** `0` done, `1` error, `2` nothing attempted, `3` ran but stopped short, `129`,
  `130`, `143` for a `land` stopped by a signal after restoring what it rebased. A refusal partway
  through a `land` that already landed or tried a branch is an error, so `2` always means that nothing
  was attempted.
- **`land --force`** means "despite untracked files", for named branches only, and with checks that
  change tracked files it leaves those changes out. It overrides nothing else: uncommitted changes, a stopped rebase and git's index lock still stop a branch, and commits on
  the remote copy that the local branch lacks are never overwritten.
- **Whose branches a bare `land` takes.** A branch or request that somebody else pushed or opened is
  landed only when named. Being checked out here doesn't make it ours.
- **One rule for "landed"**, shared by `clean` and `status`, so one never deletes what the other shows
  as unlanded.
- **Git floor 2.38**, for `git merge-tree --write-tree`, checked once per command.
- **Awake time** for check timeouts: `Clock::awake` uses `CLOCK_UPTIME_RAW` on macOS and
  `CLOCK_MONOTONIC` on Linux, both of which stop while the machine sleeps.
- **Locks** are `flock` on files under `locks/`, so a killed command leaves none. A lock held for one
  write is worth waiting for, up to a minute; one held for a whole landing isn't, so a second `land`
  refuses after two seconds.
- **v0.23.0's keys** are data, `presets/v2-keys.toml`: `init`, `config check` and the migration page say
  the same about each, and a test compares the page with the table.
- **A bare repository with worktrees** has no main checkout; the worktree with the branch its `HEAD`
  names stands in, for the config, the commands' folder and the target. State is named after the bare
  repository itself, since that worktree may move, or after the folder around it when it is called `.bare`
  or `.git`. New worktrees go in that same folder: git deletes those inside another one along with it.
- **Did a child's work go on?** When a request merged into a branch nobody chose as its target,
  such as any it was ever stacked on, git-paw asks the host what became of that branch, also when it has
  no record of it, and looks for a commit that already holds all of the child: on the head that merged, on where that went, or on the branch itself while its request is open. Without one
  the child gets a new request, which a person can close; the other guess would delete its work. `land`,
  `status`, `clean` and `provision --remove` all go by this one answer (`went_on`).
- **Whose rebase it is.** git-paw runs its rebases with `GIT_REFLOG_ACTION="git-paw rebase"`, and undoes
  or resumes only one whose reflog says so, so a rebase the person did meanwhile is theirs.
- **Same change, other id.** git's patch ids leave out spacing, so git-paw compares the patches byte for
  byte and lets the rebase replay every commit; one the target holds already drops out as empty.
- **Whose commits a branch holds is asked, not worked out.** A branch lands without a question only when git's
  own log of it and git-paw's notes show that all of it was made on it (`core/own.rs`, pure). An earlier
  build compared changes to tell a branch's work from what came in; each fix brought new cases, and on 333
  awkward histories it was no better than asking. Work copied in as files leaves no trace in git, so
  it counts as the branch's own under both.
- **Same commit, other id.** Whether a parent or a target still has a commit is told by its author, author
  time and subject, which a rebase keeps; an amend keeps the first two. That decides only whether what a
  noted child was built on may stay out, or what a target undid.
- **What comes from the config.** The targets, the branch each type starts from, the remote and how long
  deleted branches are kept (`[land] keep_deleted_days`). No branch or remote name is fixed.
- **Where the build differs from the roadmap's plan.** The harness page shows generic hook commands, not
  one per harness; the README links to the migration page rather than repeating its tables; `status`
  prints what merged since the last `land` after the rows; the usage log counts a landing that only
  moved a request to another target as none.
- **No shell.** Every command from config is an argument list; a single string is refused by
  `config check` with the `["sh", "-c", "..."]` form.

## Risks

- The line budget (12k production lines, counted as tasks.md 10.1 says). Overruns move, in order: shell completions,
  `provision`'s guards, `verify` telling base failures apart, `doctor --fix` for the rarer
  v0.23.0 leftovers, then host-mode restacking.
