## Context

Line references are at the HEAD of `feat/v0.21.0-specs` (`ca37be8`), except where a line names
`feat/ci-test-hygiene`.

How tmux picks its server matters here. Without `-S` or `-L`, a tmux client uses the socket
path in `TMUX` when that variable is set and not empty. Otherwise it uses
`$TMUX_TMPDIR/tmux-<uid>/default`, with `/tmp` when `TMUX_TMPDIR` is unset. Every pane of a
git-paw session has `TMUX` set to the live server's socket. So inside a worker pane, any test
that does not strip `TMUX` creates its sessions, and runs its `kill-session` calls, on the live
server.

Today's isolation is opt-in per `Command`. `TmuxTestEnv` (`tests/helpers/mod.rs:75-165`) owns a
`TempDir`. `apply` and `apply_assert` (`:106-125`) set `TMUX_TMPDIR` and strip `TMUX`,
`TMUX_PANE` and `GIT_PAW_BROKER_URL` on one child. `apply_to_process` (`:138-140`) does it for
the whole process and needs `#[serial]`. A test that forgets, or cannot reach
`tests/helpers`, is not isolated. The live-session guard was added to catch that case by
refusing to run at all.

`ci-test-hygiene` (in flight) changes `TmuxTestEnv::new` to create a `git-paw-tmux-*`
directory with an `owner.pid` marker under `std::env::temp_dir()`, and adds a reaper that scans
that directory (`git show feat/ci-test-hygiene:tests/helpers/mod.rs`, `reap_dead_owners`). It
also adds `spawn_paw_child`, `wait_until` and `wait_for_pane_command`.

### Defects

| # | Defect | Evidence |
|---|---|---|
| 1 | In-crate unit tests start real tmux sessions with the inherited environment. They cannot use `tests/helpers`. | `src/tmux/tests.rs:888-899` (`create_test_session`), `:1504-1532` (`PausePaneSession::new`, names `paw-pause-test-*`), `:913-923` (`paw-unit-test-lifecycle`), `:1573-1588` (`split-window`, `list-panes`); `src/commands/helpers.rs:589-625` (`paw-dashboard-send-probe`). Library calls such as `session.execute()` and `kill_session` in these tests also inherit `TMUX`. |
| 2 | Three integration files run tmux with no socket isolation. | `tests/stop_confirmation_test.rs:39-43` (`kill-session`), `:93-107` (`new-session` for `paw-stop-*`); `tests/rebase_integration.rs:41-43`, `:159`, `:210` (`git paw start`); `tests/default_branch_fallback_integration.rs:43-45`, `:120` (`git paw start`). None of them mentions `tmux_test_env`. Two of them are named in `core-ci-hygiene` as fixed for `HOME`, not for tmux. |
| 3 | The PTY harness leaves isolation to each caller. | `tests/helpers/pty.rs:5-7` (contract), `:33-37`, `:48-68`, `:71-89` (raw `tmux` calls). |
| 4 | The guard blocks the whole suite, and its opt-out is a variable workers cannot set. | `guard_against_live_session` (`tests/helpers/mod.rs:264-301`) is the first statement of `setup_test_repo` (`:363-364`) and is also called in `tests/e2e_tests.rs:62` and `tests/agent_pane_liveness_e2e.rs:191`, `:241`, `:336`, `:410`. It returns early only on `GIT_PAW_ALLOW_LIVE_SESSION` (`:265`). It does not protect defect 1 at all. |
| 5 | Socket directories live under `$TMPDIR`. Unit tests inherit the caller's `TMUX_TMPDIR`. | `TmuxTestEnv::new` uses `TempDir::new()` (`tests/helpers/mod.rs:81-84`), and `ci-test-hygiene` keeps `std::env::temp_dir()`. Tests in defect 1 use whatever `TMUX_TMPDIR` the shell had. A worktree-local value gives 123-134-byte socket paths, over macOS's 104-byte `sun_path` (W1-09). The 12-19 failures match the size of defect 1. |
| 6 | Recipes and docs require the opt-out. | `justfile:16-17` (`verify`), `CONTRIBUTING.md:126-133`, `docs/src/user-guide/supervisor.md:1436-1444`, `.github/workflows/ci.yml:148-153`, and explicit sets in `tests/broker_origin_guard.rs:262`, `tests/command_library.rs:175`, `tests/orchestrator_launch_in_process.rs:57`. |

This change does not prove what killed the server in W1-06. Defects 1 and 2 give tests a path
to it: they create, split and kill sessions on it under load, in parallel with a live session.
The fix removes that path for every test, whatever the exact trigger was.

## Goals / Non-Goals

**Goals:**
- `cargo test` (any flags) cannot reach the server named in `TMUX` or the default socket, from
  a plain shell, the root checkout of a live session, or a worker pane.
- No variable is needed to run the suite during a session.
- Socket paths stay short whatever `TMPDIR` or `TMUX_TMPDIR` the caller has.
- A test process that somehow skipped isolation fails before it touches tmux.

**Non-Goals:**
- Changing `ci-test-hygiene`'s reaper rules, `spawn_paw_child`, waits or flake register.
- `git paw selftest`, which is production code with its own per-run socket (`core-selftest`).
- The `just smoke` recipe's own `paw-*` check, which is about cold-start fidelity, not safety.
- Doctests. They do not start tmux, and rustdoc does not use the target runner.
- Windows. git-paw needs tmux.

## Decisions

### D1 — A Cargo target runner is the isolation point
`.cargo/config.toml`:

```toml
[target.'cfg(unix)']
runner = "scripts/test-runner.sh"
```

Cargo runs every test and bench harness binary through the runner, and so do `cargo nextest`
and `cargo llvm-cov`, which build on `cargo test`'s target settings (to verify, task 1.4). The
runner sets the environment before the test process starts. So there is no `set_var` race
between test threads, and children spawned by any test inherit it.

*Alternatives:*
- A `#[ctor]` in `tests/helpers`. More than 100 integration binaries never include
  `tests/helpers`, and the in-crate tests would need a second copy. It also adds a dependency
  that runs code before `main`.
- `[env]` with `force = true` in `.cargo/config.toml`. It cannot unset a variable or make a
  per-run directory, and it also applies to `rustc` and `cargo run`.
- Only fixing `just verify`. A plain `cargo test` stays unsafe, and that is what workers and
  IDEs run.

### D2 — What the runner does
`scripts/test-runner.sh <binary> [args…]`, POSIX sh:

1. If the binary's parent directory is not named `deps`, `exec` it unchanged. Test and bench
   harness binaries live in `target/<profile>/deps/`. A `cargo run` binary does not, so
   `cargo run -- start` still talks to the user's tmux.
2. Create `$(socket_base)/git-paw-tmux-run.XXXXXX` with `mktemp -d`, mode `0700`, and write
   `owner.pid` (the runner's pid and start time, in `ci-test-hygiene`'s marker format).
3. Check the socket path length (D3).
4. Run the binary with `TMUX`, `TMUX_PANE` and `GIT_PAW_BROKER_URL` removed and
   `TMUX_TMPDIR` set to that directory. The runner waits; it does not `exec`.
5. On exit, and on `INT`, `TERM` or `HUP` (forwarded to the child first): run
   `tmux -S <dir>/tmux-<uid>/default kill-server` with `TMUX` unset, remove the directory, and
   exit with the child's status (`128 + n` for a signal).

The directory name starts with `git-paw-tmux-`, so if the runner itself is killed,
`ci-test-hygiene`'s reaper finds it by its dead owner.

### D3 — One short socket base, and a length check
`socket_base()` is `/tmp` when it is a writable directory, and `std::env::temp_dir()`
otherwise. The runner, `TmuxTestEnv::new` and the reaper all use it.

The check: `len(dir) + len("/tmux-<uid>/default")` must be at most 100 bytes. That leaves a
margin under macOS's 104 and Linux's 108. If it is over, the runner or `TmuxTestEnv::new` fails
before starting tmux, with the path, its length and the limit. On a normal host the path is
about 45 bytes (`/tmp/git-paw-tmux-run.AbC123/tmux-501/default`).

A `TMPDIR` or `TMUX_TMPDIR` set by the caller no longer affects the path. That is the W1-09
fix.

### D4 — An isolation check replaces the guard
`tests/helpers::assert_isolated()` and the in-crate `crate::test_support::assert_isolated()`
check that `TMUX` is unset or empty and that `TMUX_TMPDIR` names a directory under
`socket_base()` whose name starts with `git-paw-tmux-`. If not, they panic:

```
this test process is not isolated from your tmux server (TMUX=<value>).
Run tests with `cargo test`: the repository's test runner isolates them.
To run a test binary by hand:
  env -u TMUX -u TMUX_PANE TMUX_TMPDIR="$(mktemp -d /tmp/git-paw-tmux-XXXXXX)" <binary>
```

Called from `setup_test_repo`, `TmuxTestEnv::new`, `src/tmux/tests.rs::create_test_session`,
`PausePaneSession::new`, and the dashboard probe in `src/commands/helpers.rs`. Under the runner
it always passes, so it never blocks a correct run. That is the difference from the guard.

### D5 — Remove the guard and the opt-out
No test needs the default socket. Each tmux test needs *a* server, and the runner or
`TmuxTestEnv` provides one. The only code that addressed the default socket on purpose was the
guard itself and its own tests. Removed:
- `guard_against_live_session`, `build_offending_session_message` and their four tests;
- the calls in `setup_test_repo`, `tests/e2e_tests.rs` and `tests/agent_pane_liveness_e2e.rs`;
- every reference to `GIT_PAW_ALLOW_LIVE_SESSION` in recipes, CI, docs and tests.

A shell that still sets the variable is harmless. Nothing reads it.

### D6 — Migrate the raw call sites anyway
The runner makes them safe. Moving the three files in defect 2 onto `tmux_test_env` keeps the
existing rule "every tmux-spawning integration test uses the helper" true, and gives each test
its own server instead of one per binary. `tests/helpers/pty.rs` stays caller-isolated, and
its callers are checked to use `apply_to_process`.

## Risks / Trade-offs

- [A tool runs test binaries without the Cargo runner, such as an IDE runner that calls the
  binary directly] → D4 fails the test before tmux starts, with the manual recipe.
- [A developer's own `target.<cfg>.runner` in `~/.cargo/config.toml`] → the repository's
  config is closer and wins. A developer who needs both can wrap theirs in the script.
- [Unit tests in one binary share one per-run server] → each binary gets its own. Tests in one
  binary that use fixed session names are already `#[serial]`. This is strictly better than
  today, where every binary shares the default server.
- [The runner leaves a directory behind when killed with SIGKILL] → `ci-test-hygiene`'s reaper
  removes it on the next run, by its prefix and marker.
- [`/tmp` is shared between users] → `mktemp -d` makes a `0700` directory with an unpredictable
  name, and the reaper ignores directories the user does not own.

## Migration Plan

1. Land after `ci-test-hygiene`; rebase onto its `TmuxTestEnv::new` and reaper.
2. Add `socket_base()`, the length check and `assert_isolated()`; move `TmuxTestEnv` and the
   reaper scan onto `socket_base()`.
3. Add the runner and `.cargo/config.toml`; add `tests/test_isolation_e2e.rs`.
4. Remove the guard; migrate the raw call sites; drop the variable from recipes, CI and tests.
5. Docs.

Rollback is a revert. Nothing persisted changes.

## Open Questions

1. **Does `cargo llvm-cov` honour `target.runner` on both CI platforms?** Expected yes, since
   it drives `cargo test`. Task 1.4 checks it. If not, the coverage job sets the environment
   itself and the D4 check still protects it.
2. **Should `git paw selftest` use the short base too?** It creates its socket directory under
   the system temp directory (`src/selftest.rs:274`), so a long `TMPDIR` could hit W1-09
   there. It is production code and out of scope here; worth a follow-up.
