## MODIFIED Requirements

### Requirement: git-paw provides a trustworthy verification recipe

The repository SHALL provide a `just verify` recipe that runs the WHOLE test suite with `cargo nextest run --workspace --all-targets --no-fail-fast` and the doctests with `cargo test --workspace --doc`, alongside the fmt, clippy, deny, and audit gates, and exits non-zero on any failure. The recipe SHALL NOT need any opt-out variable: the test runner isolates every test process from the live session, so the recipe is safe to run inside a live session and in a worker pane.

#### Scenario: just verify runs the full guard-neutralised suite

- **WHEN** `just verify` is invoked
- **THEN** it SHALL run `cargo nextest run --workspace --all-targets --no-fail-fast` and `cargo test --workspace --doc` with no `GIT_PAW_ALLOW_LIVE_SESSION` or other opt-out variable, plus fmt/clippy/deny/audit
- **AND** no test SHALL abort the run because a `paw-*` session is live

Test: `tests/ci_workflow_conventions.rs::verify_recipe_runs_the_suite_without_an_opt_out`
