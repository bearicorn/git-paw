## 1. Silent start failure (W5-08)

- [ ] 1.1 Reproduce: run `cargo test --test e2e_supervisor_launch launch_does_not_require_an_orchestrator_cli` in a loop (about 1 run in 6 fails) and capture the exit code and every exit path taken (add temporary tracing if needed; remove it before committing)
- [ ] 1.2 Fix the cause so the launch succeeds, and make every non-zero exit of `start` print an `error:` line naming its step
- [ ] 1.3 Tests: one per start failure path asserting a non-empty `error:` line; the two launch tests pass 10 runs in a row alone; remove both from `tests/known_flakes.toml`

## 2. Remove of the last pane (W5-09)

- [ ] 2.1 `git paw remove` refuses, before any change, when the removal would close the session's last pane; the message names `git paw stop` and `git paw purge`; exit non-zero (use the existing refusal exit code convention)
- [ ] 2.2 Tests: refused on a dashboard-less one-agent session with nothing changed; allowed on a session with a dashboard pane (session stays live); `--json` reports the refusal if remove has JSON output
- [ ] 2.3 Check every test that removes an agent still passes (they keep a bystander agent where needed)

## 3. Docs

- [ ] 3.1 `git paw remove --help`, the user guide's add/remove section, CHANGELOG Bug Fixes for both

## 4. Gates

- [ ] 4.1 `cargo fmt`, `just lint`
- [ ] 4.2 Targeted tests only; the orchestrator runs the full suite
- [ ] 4.3 `openspec validate session-exit-clarity --strict`
