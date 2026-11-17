## 1. Runner

- [ ] 1.1 Rebase onto `ci-test-hygiene` once it has merged (its `TmuxTestEnv::new`, reaper, `spawn_paw_child` and `wait_until`)
- [ ] 1.2 Add `scripts/test-runner.sh` (POSIX sh): pass through a binary whose parent directory is not `deps`; otherwise create `<socket_base>/git-paw-tmux-run.XXXXXX` (mode 0700) with an `owner.pid` marker in `ci-test-hygiene`'s format, check the socket path length, run the binary with `TMUX`, `TMUX_PANE` and `GIT_PAW_BROKER_URL` removed and `TMUX_TMPDIR` set, forward `INT`/`TERM`/`HUP`, then `kill-server` on that socket (with `TMUX` unset), remove the directory and exit with the child's status
- [ ] 1.3 Add `.cargo/config.toml` with `[target.'cfg(unix)'] runner = "scripts/test-runner.sh"`; `shellcheck` and `shfmt -d` the script
- [ ] 1.4 Check that `cargo llvm-cov` and the CI jobs (Linux and macOS) run test binaries through the runner; if a tool does not, set the same environment in that job

## 2. Helpers

- [ ] 2.1 `tests/helpers/mod.rs`: `socket_base()` (`/tmp` when writable, else `std::env::temp_dir()`); `TmuxTestEnv::new` creates its `git-paw-tmux-*` directory there and fails when the socket path exceeds 100 bytes; the `ci-test-hygiene` reaper scans `socket_base()`
- [ ] 2.2 `tests/helpers/mod.rs::assert_isolated()`, called from `setup_test_repo` and `TmuxTestEnv::new`, with the panic text from design D4
- [ ] 2.3 `src/test_support.rs` (`#[cfg(test)]`): the same check; call it from `src/tmux/tests.rs::create_test_session`, `PausePaneSession::new`, the awkward-name session test, and `src/commands/helpers.rs`'s dashboard probe
- [ ] 2.4 Remove `guard_against_live_session`, `build_offending_session_message` and their tests; remove the calls in `setup_test_repo`, `tests/e2e_tests.rs:62` and `tests/agent_pane_liveness_e2e.rs:191`, `:241`, `:336`, `:410`
- [ ] 2.5 Apply `tmux_test_env` in `tests/stop_confirmation_test.rs`, `tests/rebase_integration.rs` and `tests/default_branch_fallback_integration.rs`; confirm every `tests/helpers/pty.rs` caller uses `apply_to_process`
- [ ] 2.6 Remove `GIT_PAW_ALLOW_LIVE_SESSION` from `tests/broker_origin_guard.rs`, `tests/command_library.rs`, `tests/orchestrator_launch_in_process.rs`, and the "run with" notes in `tests/broker_repo_identity_e2e.rs`, `tests/cli_recover_cwd.rs` and `tests/status_wave_e2e.rs`

## 3. Tests (one or more per scenario)

- [ ] 3.1 `tests/test_isolation_e2e.rs` drives `scripts/test-runner.sh` directly with probe scripts placed in a temp `deps/` directory, and an outer tmux server on a test-owned socket named in `TMUX`: `the_runner_strips_the_inherited_tmux_environment`, `a_probe_session_never_reaches_the_server_in_tmux`, `the_runner_passes_the_status_and_cleans_up`, `the_runner_passes_a_cargo_run_binary_through`, `a_long_caller_tmpdir_keeps_socket_paths_short`
- [ ] 3.2 `an_unisolated_test_binary_refuses_to_spawn_tmux` (run a probe that calls the check with `TMUX` set and no runner; assert the panic text and that the outer server saw no new client) and `a_live_paw_session_does_not_block_setup`
- [ ] 3.3 `tests/helpers/mod.rs::tests::an_over_long_socket_path_fails_before_tmux_starts`
- [ ] 3.4 `tests/ci_workflow_conventions.rs::verify_recipe_runs_the_suite_without_an_opt_out` (the `verify` recipe runs `cargo test --no-fail-fast` and names no `GIT_PAW_ALLOW_LIVE_SESSION`); a convention test that no file in `tests/` or `src/` reads `GIT_PAW_ALLOW_LIVE_SESSION`
- [ ] 3.5 Maintainer smoke check, recorded in the PR: inside a worker pane of a live session, run `cargo test --no-fail-fast` with no extra variables; record `tmux ls` and `tmux list-panes -a` for the live server before and after (unchanged), and the exit code; repeat in the root checkout with `TMPDIR` set to a worktree-local directory

## 4. Recipes, CI and docs

- [ ] 4.1 `justfile`: `verify` runs `cargo test --no-fail-fast` without the variable; `smoke` drops `-u GIT_PAW_ALLOW_LIVE_SESSION`
- [ ] 4.2 `.github/workflows/ci.yml`: drop `unset GIT_PAW_ALLOW_LIVE_SESSION`; keep `unset TMUX` for the cold job
- [ ] 4.3 `CONTRIBUTING.md` Testing Conventions and `docs/src/contributing.md`: the runner, why `cargo test` is safe in a live session and a worker pane, the manual recipe `env -u TMUX -u TMUX_PANE TMUX_TMPDIR="$(mktemp -d /tmp/git-paw-tmux-XXXXXX)" <binary>` for running a test binary by hand, and that `tmux_test_env` is still required per command
- [ ] 4.4 `docs/src/user-guide/supervisor.md` (the `just verify` paragraph) and `AGENTS.md` (testing gate: `cargo test --no-fail-fast`, no variable, safe in a pane)
- [ ] 4.5 `core-ci-hygiene` Purpose line: replace "`setup_test_repo` guards against running while a live `paw-*` session exists" with the runner at archive

## 5. Gates

- [ ] 5.1 Security and safety review per `.agents/skills/security-and-safety-review/SKILL.md` (the runner kills only the server in the directory it made; `/tmp` directory permissions); record the outcome in the PR
- [ ] 5.2 `cargo fmt`, then `just lint`; `shellcheck scripts/test-runner.sh`
- [ ] 5.3 `cargo test --no-fail-fast` with no opt-out variable, inside a live session, checking the real exit code
- [ ] 5.4 `just deny`
- [ ] 5.5 `mdbook build docs/`
- [ ] 5.6 `openspec validate live-session-safe-tests --type change --strict`
