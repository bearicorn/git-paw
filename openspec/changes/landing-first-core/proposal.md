## Why

git-paw v0.23.0 drives agent CLIs through tmux by reading their screens and typing into them.
That layer is most of the code (about 87k production lines) and most of the maintenance, and
every major harness now starts agents in their own worktrees on its own. What no harness does is
land several finished branches safely: forecast collisions, pick an order, rebase, re-test once on
the commit that lands, fast-forward or push and follow each request until it merges, and restack
what depends on it. v0.24.0 rebuilds git-paw around that, as a small headless tool driven by its
config, and starts no agents (they return, vendor-neutral, in v0.25.0).

## What Changes

- **BREAKING** Remove tmux, the broker, the dashboard, the v0.23.0 MCP server, replay, `setup-cli`,
  CLI families and screen reading, skills and `AGENTS.md` injection, spec providers, agent
  profiles, `delegate`, `selftest`, config version 2 and the deprecation registry. Removed
  commands print one line naming what replaces them and exit 2.
- **BREAKING** Config version 3 (`[branches.*]`, `[worktree]`, `[verify]`, `[land]`, `[guards]`),
  read in three layers: the user file, the repository's file as committed on the base branch, and
  a local file per clone. No automatic migration: `doctor --fix` clears what v0.23.0 left behind
  and `init` keeps the old file as `config.v2.toml`.
- New commands: `land` (local and host mode, over days), `verify`, `provision`, `status`, `clean`,
  `doctor` (with `--fix`), `init` (with `--local`), `config check`, `help agents`, `completions`.
- State moves out of the repository to `$XDG_STATE_HOME/git-paw/<repo>/`.
- A pure core behind six ports (`Git`, `Files`, `Procs`, `Store`, `Clock`, `Ask`); dependencies drop to clap,
  clap_complete, serde, serde_json, toml, signal-hook and libc.

## Capabilities

### New Capabilities

- `config-v3`: the version 3 file, its three layers and provenance, `config check`, `init`.
- `worktree-provisioning`: worktree location, env files, shared links, port slots, hooks.
- `verification`: named checks, setup, timeouts, results per commit and check.
- `landing`: branch selection and what is left out, targets, stacking, forecast, order, rebase, gate,
  fast-forward, push, requests, restacking, holds and restore.
- `state-store`: the state folder, its files, versions, atomic writes and locks.
- `branch-status`: `status` and bare `git paw`.
- `cleanup`: `clean`.
- `diagnostics`: `doctor` and `doctor --fix`, including v0.23.0's leftovers.
- `agent-help`: `help agents` and the removed-command notices.

### Removed Capabilities

Every capability under `openspec/specs/` describes v0.23.0's tmux-driven design and is removed
with this change.

## Impact

- All of `src/`, `tests/`, `assets/` and most user-guide pages are replaced.
- The CI workflow stops installing tmux.
- Users on v0.23.0 who run batches stay on it until v0.25.0 (`brew pin git-paw`).
