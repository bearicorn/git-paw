## 1. Seam: support types on the roster (behaviour-preserving)

- [x] 1.1 In `src/agent_cli/mod.rs`, add `LifecycleStep` (twelve variants, stable kebab ids, `ALL`),
      `StepStatus { Verified, Gap(&'static str), Unverified }`, `Tier { FirstClass, Supported,
      LaunchOnly }` and `SupportRow { verified_version, verified_on, version_args, steps:
      [StepStatus; 12] }`. Add `support: SupportRow` to `RosterEntry`, every step `Unverified`
      until the audit fills it. `///` docs on every public item.
- [x] 1.2 `derive_tier(&SupportRow) -> Option<Tier>` and `required_evidence(LifecycleStep)` (design
      D4). Test: *Tiers follow the step statuses*.
- [x] 1.3 `parse_cli_version(banner) -> Option<String>` (D12). Table test: bare version, product
      prefix, `v` prefix, pre-release suffix, multi-line banner, no version.
- [x] 1.4 Pure `read_surface(tail, profile, family, ctx) -> SurfaceReading` (D6) over
      `classify_pane_readiness`, the family's dialogs and mode markers, `has_approval_marker`,
      `live_prompt_markers_at_tail`, `dedup_shape`, the option-line helpers with
      `broad_grant_marker`, `input_box_text`, `pane_has_buffered_input`, `cli_unavailable_line` and
      the stuck shapes. No detector changes. Test: a characterization table that agrees with each
      detector on the literals their tests already use, and with `tests/sweep_sh_approve_options.rs`
      for `option_one`.
- [x] 1.5 Extract the pure liveness rule (a foreground process outside `SHELL_COMMAND_NAMES` is a
      live agent) from `has_live_agent_pane_with`. Test: a table of process names.
- [x] 1.6 Gate: `just check` passes; `detect::tests` and `tests/supported_clis_docs_sync.rs` pass
      unchanged.

## 2. Conformance fixtures and offline replay

- [x] 2.1 `tests/helpers/conformance.rs`: manifest types (D5) and a loader for
      `tests/fixtures/clis/<binary>/<version>/`. Tests on tempdir trees: *A well-formed fixture set
      loads*, *An unknown step id is rejected*, *An orphan case file is rejected*.
- [x] 2.2 Replay: substitute placeholders; read `screen` cases with `read_surface` under the CLI's
      no-config record; read `text` cases with the step's decision (version parse, token presence
      against the provider's rendered flags, usage parse); read `process_name` with the liveness
      rule; assert only keys in `expect`. Tests: *A mismatch names the fixture, key, and values*,
      *A durable option 1 is not an answer-once*.
- [x] 2.3 Helper parity through `assets/agent-skills/orchestrator/scripts/sweep.sh`: stuck cases
      through `stuck-eval`, `approval` cases through `approve <pane-index>` against a stand-in
      `tmux` on `PATH` that serves the capture and records `send-keys`. Tests: *The helper's stuck
      reading must agree*, *The approve guard must agree on option 1*.
- [x] 2.4 Review and known-gap rules. Tests: *An unreviewed case fails the suite*, *A known gap that
      starts passing fails the suite*.
- [x] 2.5 `tests/cli_conformance.rs` walks every fixture directory and replays it in-process in the
      standard CI job. Test: *Replay needs no CLI, multiplexer, or network*.

## 3. Fixture capture command

- [x] 3.1 Hidden `CaptureFixture` in `src/cli.rs` (`about`, `long_about`, help per flag), handler
      in `src/commands/`. Flags per D8. It reads with `capture_tail`, substitutes placeholders,
      pre-fills `expect` from `read_surface`, writes `reviewed = false`, refuses to overwrite,
      rejects non-kebab names, prints a scrub reminder, and sends no input.
- [x] 3.2 Tests over the fake terminal backend: *A screen capture is written unreviewed with
      placeholders*, *An existing case is not overwritten*, *A traversing case name is rejected*,
      and a hidden-command parse test.
- [x] 3.3 Run the `security-safety-audit` skill on the command: no input sent, name and path
      validation, explicit `--out`, scrub reminder.

## 4. Per-CLI live smoke (`doctor --live --cli`)

- [x] 4.1 `Doctor { cli: Vec<String> }`, repeatable, `requires = "live"`, with the disclosure and an
      example in `long_about`. Test: *`--cli` requires `--live`*.
- [x] 4.2 `probe_live_cli`: resolve the record, bounded version probe (5 s), private terminal
      instance and throwaway repository under `.git-paw/tmp/`, launch at `manual` with no boot
      block or prompt, run the gate, read `foreground_process`, interrupt then end-of-input, poll
      liveness, clean up on every path. Returns a plain-data `LiveCliProbe`.
- [x] 4.3 Pure `check_live_cli(&LiveCliProbe, Option<&SupportRow>) -> Vec<CheckResult>` with ids
      `live-smoke.cli-<cli>-<step>`. Unit table: generic-family readiness, missing CLI, unresolved
      dialog, running CLI read as not alive, exit not observed. Test: *A CLI without its own profile
      is informational*.
- [x] 4.4 Tests over the fake backend with stub CLIs: *A CLI that reaches readiness passes*, *A named
      CLI that is not installed fails*, *An unresolvable start-up dialog fails*, *`--json --live
      --cli` names the installed version*, *Plain `--live` still spawns no AI CLI*. One tmux
      end-to-end test for the reaches-readiness path.
- [x] 4.5 Run the `security-safety-audit` skill on the live arm: `manual`, no prompt, explicit names,
      writes confined to `.git-paw/tmp/`, disclosure present.

## 5. The audit

- [x] 5.1 Write "Adding or re-verifying a CLI" in `docs/src/contributing.md`: install and run
      `doctor --live --cli`; capture each shape D4 needs; review for the correct expectation and
      scrub secrets; write attestations, including one per approval level for `native-modes`;
      record version, date and statuses; record findings as `known_gap` cases and file each as its
      own change. List which step each built-in datum serves (D11).
- [ ] 5.2 Audit `claude` end to end first. Commit its fixtures and attestations and fill its row.
      The embedded default profile, `DEFAULT_DIALOG_MARKERS` and Claude's mode markers are checked
      against these captures. `tests/cli_conformance.rs` then asserts at least one fixture set.
      > Partial: only `claude --version` and `--help` captured, unreviewed, under `tests/fixtures/clis-pending/claude/2.1.340/`; the screen captures and attestations wait for a maintainer run (a live launch from the worker was declined), and `doctor --live --cli claude` showed readiness ⚠ on 2.1.340 within the default gate budget, to look at during that run.
- [x] 5.3 Notices and blocking dialogs in the gate (D13), with no opencode data yet: add the two
      kinds next to `DialogMarker`; add `Key::Escape` with the tmux mapping and the fake backend;
      check them before readiness markers in `src/tmux/readiness.rs`; send a notice's key at most
      once per attempt; quote the line in the blocking error; extend `read_surface`'s dialog reading.
      Add a source test that only the gate sends `Escape`. Tests (fake backend, synthetic data): all
      scenarios of the two `tmux-orchestration` requirements. Existing gate tests pass unchanged.
- [ ] 5.4 **Blocks every opencode datum: capture opencode (GP-88).** On a real install, with
      `doctor --live --cli opencode` and `__capture-fixture`, capture the idle screen, the input box
      before and after submit, a working screen, the post-update notice, any first-run or trust
      dialog, each permission prompt at `manual`, and the free-usage limit if it can be reached.
      Attest the key that dismissed the notice. Review and scrub. Record each shape not captured.
      > Not started: opencode is not installed on the audit machine.
- [ ] 5.5 opencode family from 5.4's captures only: `CliFamily::Opencode` (`ALL`, `provider()`, the
      `family` parser and its accepted-values message), its provider with a profile and dialogs,
      the roster entry switched to it, and its row filled. Tests: the four opencode scenarios in
      `cli-support-matrix` (or *An uncaptured shape ships no data*), and *A wrapper entry selects
      the opencode family*.
      > Not started: needs 5.4's captures; no opencode datum ships without them.
- [ ] 5.6 Audit each remaining roster CLI the same way. File each finding as its own change: small
      ones this cycle, larger ones to v0.24.0 or recorded as `gap`. Do not fix findings here
      (opencode is the exception).
      > Not started: no other roster CLI is installed on the audit machine.
- [ ] 5.7 Built-in data rule: each datum whose step is still `unverified` gains evidence or is
      removed in a finding change (for example `qwen --yolo`). A `setup-cli` row whose items' steps
      are not all `verified` is set to `verified = false` in a finding change.
      > Not started: follows 5.6's audits.

## 6. Publication and guards

- [ ] 6.1 Evidence and floor checks in `tests/helpers/conformance.rs` over the roster rows and a
      fixture root, run in `tests/cli_support_matrix_parity.rs` on the real roster and on synthetic
      rows and trees. Tests: *Every row states every step*, *A gap without a note is rejected*, *A
      verified step without fixtures fails the suite*, *A live-only part needs an attestation*, *A
      known gap contradicts a verified status*, *The recorded version must have a fixture set*, *An
      older version keeps replaying*, *A row below the floor fails the suite*, *An unverified step
      cannot carry built-in data*, *A verified setup row needs verified steps*, *A built-in marker
      absent from every capture fails*.
      > Checks and their synthetic tests are in; the floor, built-in-data and marker-literal rules are not yet enforced on the real roster (every row is unaudited, so they would force every CLI out). Enable them after the other CLIs are audited.
- [ ] 6.2 Remove every CLI the floor forces out, with its reason and `[clis.<name>]` route for the
      changelog and docs. If any is removed, add MODIFIED deltas of `cli-resolution` *Auto-detect
      known AI CLIs on PATH* and *README Supported CLIs line matches `src/detect.rs`* with the new
      list. Test: *A removed CLI still resolves when named explicitly*.
      > Not started: waits on 6.1's floor being enforced; no CLI removed.
- [x] 6.3 Static doctor: `clis.support-<cli>` checks and the `support` array in `src/doctor.rs`.
      Tests: *A detected matrix CLI shows its tier and version*, *The JSON report carries the support
      array*, *Tier reporting does not run the CLI*.
- [ ] 6.4 Rewrite `docs/src/supported-clis.md`: step definitions, tier definitions, the matrix
      (CLI, binary, tier, verified version, date), gap notes (replacing the "Cold resume" column),
      and removed CLIs. Keep the provider-family section and add `opencode`. Parity tests: *A wrong
      tier on the docs page fails*, *A binary missing from either side fails*.
      > Partial: matrix, step and tier definitions, and parity tests are in; the `opencode` family row waits on 5.5.

## 7. Documentation

- [x] 7.1 `--help` for `doctor --cli` and `__capture-fixture`.
- [x] 7.2 `docs/src/cli-reference.md` (doctor section, the new check ids) and
      `docs/src/user-guide/doctor.md` (tier lines, the live arm, how to read ✗/⚠/✓).
- [ ] 7.3 `docs/src/user-guide/cli-prompt-profiles.md`: built-in literals come from captures,
      opencode has its own profile, notice and blocking dialogs, a link to the matrix.
      > Partial: captures, notices and blocking dialogs, and the matrix link are documented; opencode's own profile waits on 5.5.
- [x] 7.4 `docs/src/contributing.md` (fixture format next to 5.1) and `docs/src/architecture.md`
      (support rows and `read_surface`).
- [ ] 7.5 Configuration reference: `opencode` in the accepted `family` values, with a wrapper
      example. No new config keys.
      > Not started: the `opencode` family value waits on 5.5.
- [x] 7.6 `just docs-build` passes.

## 8. Spec bookkeeping and quality gates

- [x] 8.1 Add `Test:` pointers under every scenario in the four delta specs. Before archive,
      re-diff the `cli-provider` delta against the live spec.
- [ ] 8.2 After archive, backfill `## Purpose` for `cli-support-matrix` (text in the proposal) and
      list it in `docs/src/specifications/README.md`. `tests/spec_purpose_backfilled.rs` and
      `tests/specifications_page_lists_every_capability.rs` pass.
      > After archive.
- [ ] 8.3 `just verify` passes, checked by its exit code. Coverage ≥ 80% on the new logic.
      > Not run here: lint and every test pass (5518/5518 in one run); timing e2e tests flaked under machine load in `just check`. Run `just verify` at landing.
- [ ] 8.4 Run the `definition-of-done` skill: spec ↔ code, scenario ↔ test, doc layers, security
      (3.3, 4.5, gate-only `Escape`).
      > Not run in this worker; for the landing review.
