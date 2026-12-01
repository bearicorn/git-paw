## 1. Audit (read-only)

- [ ] 1.1 List every test file under `tests/` that starts tmux or runs the binary, with its test count and wall time from one full run
- [ ] 1.2 For each, record: keep (the command's normal-path end-to-end test), move to a unit test (name the pure function), move to a fake-backend integration test, or merge (name the target)
- [ ] 1.3 Write the plan to `design.md` with the expected suite time and flake-register entries removed; maintainer approves before section 3

## 2. CI

- [x] 2.1 Set `TERM=dumb` on the coverage job; remove `Test (ubuntu-latest)` from the test matrix and remove the `smoke-headless` job
- [x] 2.2 A test reads `.github/workflows/ci.yml` and checks one Linux test run with `TERM=dumb` and one macOS test run; covers "Headless Linux job runs the test suite with TERM=dumb", "macOS job runs cargo test" and "Linux runs the suite once"
- [x] 2.3 Update CONTRIBUTING's description of the CI jobs

## 3. Move tests (per the approved plan)

- [ ] 3.1 Extract the decision logic each moved test exercises into pure functions where it is not already, with unit tests
- [ ] 3.2 Add a fake terminal backend and a fake clock for integration tests, if the audit shows enough tests need them
- [ ] 3.3 Move or delete tests in batches by command; coverage stays at or above 80% after each batch
- [ ] 3.4 Remove each moved test's `tests/known_flakes.toml` entry

## 4. Verify

- [ ] 4.1 Full suite time before and after, recorded here
- [ ] 4.2 CI green on three consecutive pushes with no re-run
