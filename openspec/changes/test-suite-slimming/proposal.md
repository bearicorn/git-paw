## Why

The test suite is slow and its slow part is flaky:

- `tests/` holds 230 files; 151 of them start real tmux sessions or run the real `git-paw`
  binary. The full suite takes about 40 minutes locally and about 15 minutes per CI job, while
  the 3,679 unit tests in the binary crate take about one minute.
- All 19 entries in `tests/known_flakes.toml` are end-to-end tests that miss a fixed wait under
  parallel load. v0.21's release needed four CI rounds; two of the failures were timing, not
  behaviour.
- CI runs the same suite three times on Linux: `Test (ubuntu-latest)`, `Coverage (Linux)` and
  `Cold-start smoke (headless Linux)`. The test runner already strips `TMUX` from every test, so
  the cold-start job adds only `TERM=dumb`; each extra run is one more chance to hit a flake.

## What Changes

- **Audit first.** Sort every end-to-end test into keep, move to a unit test, or merge, in a
  written plan. No test code changes until the maintainer agrees the plan.
- **Thin end-to-end layer.** Each command keeps one or two real end-to-end tests of its normal
  path. Decision logic (what to do for a given state or input) moves to unit tests over pure
  functions; the rest is covered by integration tests over a fake terminal backend and a fake
  clock instead of real tmux sessions and real waiting.
- **One Linux CI run.** CI keeps the coverage job as its only Linux test run, with `TERM=dumb`
  set, and drops `Test (ubuntu-latest)` and `Cold-start smoke (headless Linux)`. The macOS test
  job stays.
- **Parallel runs.** `just test`, `just verify` and CI run the suite with cargo nextest, which
  runs each test in its own process and many at once; doctests run separately. No test shares a
  tmux server, broker port, home folder or repository with another, so none has to wait for
  another. Test sessions use `/bin/sh` and a short
  boot-prompt pause instead of the developer's shell and the 1.5 s default.
- **Flake register shrinks.** Every moved or deleted test leaves `tests/known_flakes.toml`
  under the register's existing rule.

No user-facing behaviour changes.

## Capabilities

### Modified Capabilities

- `core-ci-hygiene`: the CI matrix runs the suite once per platform; the headless settings move
  onto the coverage job; the macOS job runs the suite with cargo nextest.
- `supervisor-skill-discipline`: `just verify` runs the suite with cargo nextest and the doctests
  with `cargo test --doc`.

## Impact

- `.github/workflows/ci.yml`, `justfile`, `.config/nextest.toml`, `scripts/test-runner.sh`,
  `tests/`, unit tests in `src/`, `tests/known_flakes.toml`,
  CONTRIBUTING (where it describes the CI jobs and the smoke recipes).
- Contributors need cargo-nextest installed for `just test` and `just verify`.
- Coverage must stay at or above the 80% gate after tests move.
