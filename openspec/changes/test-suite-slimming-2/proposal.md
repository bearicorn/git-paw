## Why

0.22 moved the suite to cargo nextest and cut its time from 84 to about 12 minutes, but left work open:

- Only the first batch of end-to-end tests moved to unit tests. About 1,500 tests still start
  tmux or run the binary, and each one pays for real processes and files.
- Two CI failures after the 0.22 merge came from gaps the specs did not cover. The docs job still
  ran plain `cargo test`, and a test failed there. Test terminals started `/bin/sh`, which on
  Linux is dash; dash stays the terminal's running program instead of handing over to the
  command, so tests waiting to see `sleep` timed out.
- One full local run before the 0.22 release failed a test that passed on the rerun; which test
  is not known.

## What Changes

- Every CI job that runs the suite uses cargo nextest, and a test checks the workflow for it.
- Test terminals start bash, and the requirement says why.
- The next batches of end-to-end tests move to unit tests or to tests over the fake terminal,
  command by command, with coverage at or above 80% after each batch.
- The flaky test is found and fixed or registered.

No user-facing behaviour changes.

## Impact

- `.github/workflows/ci.yml`, `scripts/test-runner.sh`, `tests/ci_workflow_conventions.rs`,
  `tests/`, unit tests in `src/`, `tests/known_flakes.toml`.
