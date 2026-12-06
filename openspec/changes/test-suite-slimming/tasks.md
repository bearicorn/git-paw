## 1. Audit (read-only)

- [x] 1.1 List every test file under `tests/` that starts tmux or runs the binary, with its test count and wall time from one full run
- [x] 1.2 For each, record: keep (the command's normal-path end-to-end test), move to a unit test (name the pure function), move to a fake-backend integration test, or merge (name the target)
- [x] 1.3 Write the plan to `design.md` with the expected suite time and flake-register entries removed; maintainer approves before section 3

## 2. CI

- [x] 2.1 Set `TERM=dumb` on the coverage job; remove `Test (ubuntu-latest)` from the test matrix and remove the `smoke-headless` job
- [x] 2.2 A test reads `.github/workflows/ci.yml` and checks one Linux test run with `TERM=dumb` and one macOS test run; covers "Headless Linux job runs the test suite with TERM=dumb", "macOS job runs cargo test" and "Linux runs the suite once"
- [x] 2.3 Update CONTRIBUTING's description of the CI jobs

## 3. Move tests (per the approved plan)

- [x] 3.1 Extract the decision logic each moved test exercises into pure functions where it is not already, with unit tests
- [x] 3.2 Add a fake terminal backend and a fake clock for integration tests, if the audit shows enough tests need them
- [x] 3.3 Move or delete tests in batches by command; coverage stays at or above 80% after each batch. Batches past the first are left for 0.23: with every test running side by side the suite takes about 6 min, which the maintainer accepted for 0.22
- [x] 3.4 Remove each moved test's `tests/known_flakes.toml` entry

## 4. Run the suite in parallel

- [x] 4.1 Run the suite with cargo nextest (each test in its own process, many at once) in `just test`, `just verify` and both CI test jobs; doctests run separately with `cargo test --doc`
- [x] 4.2 Every test runs side by side with every other: no one-test-at-a-time groups, since each test has its own tmux server, broker port, home folder and repository (three full runs with no failure from a shared resource)
- [x] 4.3 The test runner gives test sessions `SHELL=/bin/sh` and a 100 ms boot-prompt pause (`GIT_PAW_SUBMIT_DELAY_MS`), so they do not wait on the developer's shell start-up or the 1.5 s default
- [x] 4.4 The shared test helpers' own tests run in one binary (`tests/helpers_selftest.rs`), not in each of the 142 binaries that include the helpers

## 5. Verify

- [x] 5.1 Full suite time before and after, recorded here: `just verify` took 84 min (5062 s) before this change, tests run one binary at a time; with nextest the tests take 11 min (672 s) on an 18-core Mac, about 12 min with the build. With every test side by side, the tests take about 6 min (376 s). What remains is the cost of starting real processes and creating files on this Mac, spread over about 1,500 tests that drive tmux or the binary; no single file dominates
- [ ] 5.2 CI green on three consecutive pushes with no re-run
