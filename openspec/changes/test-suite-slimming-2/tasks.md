## 1. CI and runner

- [x] 1.1 The docs job's coverage step and `just coverage` run under `cargo llvm-cov nextest` (shipped in 0.22.0 after the merge)
- [x] 1.2 The test runner sets `SHELL=$BASH` (shipped in 0.22.0)
- [ ] 1.3 `tests/ci_workflow_conventions.rs` checks that every suite-running step uses nextest or `--doc`

## 2. Flakes

- [ ] 2.1 Find the test that failed once in the pre-release full run (three full runs with `--no-fail-fast`, collect failures); fix it or add it to `tests/known_flakes.toml`
- [ ] 2.2 The MCP "writes nothing" test also checks that `git rev-parse HEAD`, `git for-each-ref` and `git status --porcelain` are unchanged, since its file snapshot skips `.git`

## 3. Move tests (next batches)

- [ ] 3.1 From the 0.22 audit in `openspec/changes/archive/2026-12-08-test-suite-slimming/design.md`, list the batches not yet moved, largest wall time first
- [ ] 3.2 Move or delete each batch, by command, to unit tests or fake-terminal tests; coverage stays at or above 80% after each batch
- [ ] 3.3 Record the suite time before and after
