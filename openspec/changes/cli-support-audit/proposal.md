## Why

git-paw auto-detects 17 agent CLIs, listed once in the detection roster (`agent_cli::ROSTER`,
`src/agent_cli/mod.rs`). Only five roster names have a provider family with built-in facts
(`claude`, `codex`, `agy`, `qwen`, `cursor-agent`). The other twelve resolve the `generic` family.
No family has its own prompt-shape profile, so every CLI is read with the embedded Claude Code
profile unless the user overrides it. Nothing records which worker-lifecycle steps actually work
for which CLI at which version.

v1.0.0 will freeze which CLIs git-paw supports. Before that, each detected CLI has to be checked end
to end on the per-CLI provider layer that v0.19.0–v0.21.0 built, and the result published with
evidence that CI keeps honest.

## What Changes

- **Twelve worker-lifecycle steps.** detection, launch, readiness, boot block, prompt shapes,
  approval, send/submit, native modes, resume, headless one-shot, exit, usage. Each CLI records
  per step: verified, gap (with a note), or unverified. git-paw approves nothing on its own, so
  `prompt-shapes` carries the escalation guarantee. `approval` checks only that an explicit
  `sweep.sh approve` answers once. `native-modes` attests that each approval level (`manual`,
  `accept-edits`, `auto`, `full-auto`) launches as documented.
- **Tiers derived from step statuses.** first-class (all verified), supported (detection and launch
  verified, the rest verified or gap), launch-only (detection and launch verified). A pure function
  computes the tier. Nobody types it in.
- **Evidence bar.** A step is verified only with evidence at the row's recorded CLI version:
  reviewed fixtures that CI replays for what git-paw decides from recorded output, and a dated
  attestation for what only a live run shows.
- **Per-CLI conformance suite.** Fixtures per CLI and version under
  `tests/fixtures/clis/<binary>/<version>/`. CI replays them offline through git-paw's own
  detectors and through `sweep.sh` where it reads the same profile field. Unreviewed fixtures fail.
  Known-gap fixtures must keep failing until the gap is fixed.
- **Fixture capture.** A hidden maintainer command, `git paw __capture-fixture`, reads an agent's
  screen the way the drive loop does and writes an unreviewed case. It never sends input.
- **Opt-in live smoke per CLI.** `git paw doctor --live --cli <NAME>` launches each named CLI in a
  throwaway repository at `manual`, with no boot block and no prompt. Plain `--live` is unchanged.
- **Published matrix.** The matrix is compiled into the binary, one row per roster entry. `git paw
  doctor` (human and `--json`) shows each detected CLI's tier. The Supported AI CLIs page is
  parity-tested against it.
- **Roster floor.** Every roster entry must reach launch-only. A CLI that cannot is removed from the
  roster but still works through `[clis.<name>]`. **BREAKING** only for users who rely on
  auto-detecting a removed CLI.
- **Built-in data needs evidence.** A built-in per-CLI datum ships only for a step the CLI's row
  does not record as unverified. A `git paw setup-cli` fact row is marked verified only when its
  items' steps are verified. Every marker literal in a CLI's own profile, dialogs or mode markers
  must appear in one of its reviewed captures.
- **Start-up notices in the launch gate.** Besides acceptance and trust dialogs, a provider can
  declare a *notice* (dismissed once with a recorded key) and a *blocking* dialog (never answered;
  the launch fails saying the CLI is unavailable).
- **opencode (GP-88).** A 2026-10-29 spike on opencode 2.1.2 found that opencode is read with
  Claude's profile, which matches nothing on its screen. After an update it shows a "what's new"
  notice that takes input until Esc, and its free-usage limit is a dialog. opencode gets its own
  provider family, built only from reviewed captures. `[clis.<name>].family` accepts `opencode`.

Out of scope: the per-CLI findings the audit produces. Each is filed as its own change. Small ones
land this cycle; larger ones go to v0.24.0 or lower the CLI's tier. opencode is the one exception,
because its fix is only the data and gate handling that this change's rules govern.

## Capabilities

### New Capabilities
- `cli-support-matrix`: lifecycle steps and statuses, tiers, the evidence bar, fixture format,
  offline replay, review and capture, the compiled matrix and its docs parity, the roster floor, and
  the evidence rule for built-in data. Purpose (to backfill on archive): *Define which agent CLIs
  git-paw supports and how well, as tiers derived from per-step verification at a recorded CLI
  version, backed by fixtures that CI replays offline, and published from one compiled table to
  `git paw doctor` and the docs.*

### Modified Capabilities
- `cli-provider`: *A custom CLI declares its provider family* accepts `opencode`.
- `preflight-diagnostics`: two ADDED requirements. Doctor reports each detected CLI's tier, and the
  per-CLI live arm `--live --cli`.
- `tmux-orchestration`: two ADDED requirements. The launch gate dismisses a provider's notice and
  stops at a provider's blocking dialog.

`cli-resolution` is not modified. The roster already lives once in the provider records
(`cli-provider`, *The detection roster is part of the provider records*), and the matrix is keyed by
it. The README now carries a one-line binary list whose parity test stays as it is. If the floor
rule removes a CLI, that removal adds a MODIFIED delta of *Auto-detect known AI CLIs on PATH* and
*README Supported CLIs line matches `src/detect.rs`* to this change.

## Impact

- **Code:**
  - `src/agent_cli/mod.rs`: a support row per `RosterEntry`, `LifecycleStep`, `StepStatus`,
    `Tier`, `derive_tier`, `parse_cli_version`; `CliFamily::Opencode` and its provider; notice and
    blocking dialog data next to `DialogMarker`.
  - A pure `read_surface` observation composed from the existing detectors:
    `tmux::readiness::classify_pane_readiness`, `permission_prompt::has_approval_marker`,
    `live_prompt_markers_at_tail`, `drive::dedup_shape`, the option-line helpers with the profile's
    `broad_grant_marker`, and the `drive.rs` helpers `input_box_text`, `pane_has_buffered_input`,
    `cli_unavailable_line`.
  - `src/terminal/mod.rs`: `Key::Escape`, with the tmux mapping and the fake backend.
  - `src/tmux/readiness.rs`: the gate handles notices and blocking dialogs.
  - `src/doctor.rs`: per-CLI tier checks, the live-CLI probe and check, the `support` array.
  - `src/cli.rs`: `Doctor { cli }` and the hidden `CaptureFixture`; its handler in `src/commands/`.
- **Tests:** `tests/fixtures/clis/**` (not packaged), `tests/cli_conformance.rs`,
  `tests/cli_support_matrix_parity.rs`. The live arm and capture are tested over the fake terminal
  backend, with one tmux end-to-end test each.
- **Docs:** `docs/src/supported-clis.md`, `docs/src/user-guide/doctor.md`,
  `docs/src/cli-reference.md`, `docs/src/contributing.md`,
  `docs/src/user-guide/cli-prompt-profiles.md`, `docs/src/architecture.md`, the configuration
  reference (`family = "opencode"`).
- **Dependencies:** none new.
- **Enums:** `CliFamily` gains `Opencode` (`CliFamily::ALL` and `CliFamily::provider()`, the only
  exhaustive match). `Key` gains `Escape`. The new enums are fresh.
- **Config:** no new keys. `[clis.<name>].family` accepts `opencode`.
- **JSON:** doctor's document gains an additive `support` array and new check ids
  (`clis.support-<cli>`, `live-smoke.cli-<cli>-<step>`). `schema_version` stays 1.
- **Other 0.23 changes:**
  - `worker-done-signal` renders the MCP boot-block form only when a launch attaches git-paw's MCP
    server, and no launch does. The `boot-block` step is therefore attested on the `broker.sh`
    form for every CLI. The opencode family is not MCP-capable. This change does not touch the MCP
    requirement that `worker-done-signal` modifies.
  - `doctor-worker-user-settings` adds the CLIs-group check `clis.worker-user-settings`. The tier
    checks use the `clis.support-` prefix, so the ids do not collide.
  - `test-suite-slimming-2` moves end-to-end tests to the fake terminal. The new tests follow it.
- **Consumed by** v0.24.0 (fixes the findings; known-gap fixtures become its regression tests) and
  v1.0.0 (freezes the tier definitions and the first-class list).
