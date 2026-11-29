## 1. Markers

- [ ] 1.1 Add auto-mode and other-mode status-line markers to the Claude prompt profile (`auto mode on`; `manual mode on`, `accept edits on`, `plan mode on`); families without markers are not checked

## 2. Check

- [ ] 2.1 In the launch path shared by `start` and `add`: for each worker at `auto` whose profile has markers, read the ready screen within the existing launch deadline and classify it auto / other mode / unknown
- [ ] 2.2 Other mode: undo the launch (whole session for `start`; only the added agent for `add`), print the `error:` line (worker, mode, `[workers] approval = "accept-edits"` or `"manual"`, or enable auto mode / check `disableAutoMode`), exit non-zero using the existing launch-failure code
- [ ] 2.3 Unknown: one `warning:` line per worker, continue

## 3. Tests

- [ ] 3.1 One test per scenario in the spec delta, on the fake terminal backend
- [ ] 3.2 Non-`auto` approval and a family without markers are not checked

## 4. Docs

- [ ] 4.1 Approval-level docs and the security-posture page: replace the silent-fallback warning with what start and add now do; doctor still does not probe
- [ ] 4.2 CHANGELOG (Changed): start and add fail when a worker at `auto` starts in another mode

## 5. Gates

- [ ] 5.1 `cargo fmt`, `just lint`
- [ ] 5.2 Targeted tests only; the orchestrator runs the full suite
- [ ] 5.3 `openspec validate auto-mode-fallback-check --strict`
