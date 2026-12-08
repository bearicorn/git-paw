## Context

Per-CLI support in v0.22.0:

- **Roster.** `agent_cli::ROSTER` (`src/agent_cli/mod.rs`) lists 17 binaries, each mapped to one
  `CliFamily`. `src/detect.rs` derives `KNOWN_CLIS` and display names from it.
- **Families.** `claude`, `codex`, `agy`, `qwen`, `cursor-agent`, `generic`. Each is a
  `CliProvider`. Its default methods are the Null Object. Twelve roster names resolve `generic`.
- **Built-in data on the providers.** Approval flags (claude, codex, agy, qwen), session-id, resume
  and conversation lookup (claude), headless args (claude, codex), native sandbox (codex), mode
  markers and usage (claude), operator isolation (claude), MCP capability. No family overrides
  `prompt_profile`, so every CLI reads with the embedded Claude profile. Every family uses
  `DEFAULT_DIALOG_MARKERS`.
- **`git paw setup-cli`.** `cli_setup::facts` has one row, `claude`, with `verified = true` and
  `verified_with = "Claude Code 2.1.322, 2026-11-12"`. Items are `allowlist`, `trust` (reserved),
  `hooks` (reserved).
- **Detectors.** Every production detector takes the profile of the surface it reads
  (`cli-prompt-profiles`). The launch gate reads `classify_pane_readiness(capture, profile,
  dialogs)`, which checks readiness markers before dialogs. git-paw approves nothing on its own; the
  only answer to a prompt is an explicit `sweep.sh approve <agent>`, which sends `1` + `Enter` after
  an option-1 guard.
- **Doctor.** Versioned JSON with stable check ids (`schema_version` 1). The CLIs group has
  `clis.detected`, a row per configured CLI, sandbox modes and approval levels. `--live` runs
  `selftest` with `cat` and spawns no AI CLI.
- **Docs.** `docs/src/supported-clis.md` lists all 17 with a "Cold resume" column and a provider
  family section. The README has a one-line binary list. `tests/supported_clis_docs_sync.rs` checks
  both against the roster. No fixture directory exists.

## Goals / Non-Goals

**Goals:**
- Tiers that a pure function derives from per-step evidence.
- Offline CI replay of recorded CLI output as the main evidence, at an exact CLI version.
- One source for the matrix. Doctor and docs are checked against it.
- No built-in per-CLI behaviour without evidence.

**Non-Goals:**
- The per-CLI findings and fixes. Each is its own change.
- An authentication preflight.
- Warning at launch about a launch-only worker.
- Tiers in `git paw list-clis`.
- Freezing the matrix. v1.0.0 does that.

## Decisions

### D1 — One change, not two

The tasks run harness, then audit, then publication. The display and the floor guard land last, so
no commit shows an unaudited matrix. Splitting off the harness stays possible if the audit runs long.

### D2 — Tiers are derived, never declared

`derive_tier(&SupportRow) -> Option<Tier>` is pure. Doctor and the docs render its value. A
hand-written tier column would be a second source of truth. "Lower the CLI's tier" becomes: record
a `gap`.

### D3 — The matrix lives on the roster

Each `RosterEntry` gains a `support: SupportRow`:

- `verified_version`, `verified_on`
- `version_args` (default `["--version"]`)
- `steps: [StepStatus; 12]`, indexed by `LifecycleStep`

The fixed-size array makes the compiler reject a row that omits a step. Putting the row on the
roster entry keeps `cli-provider`'s rule that no other list of CLI names exists, and makes "every
roster entry has a row" true by construction.

The docs page stays hand-written. A parity test reads it with `include_str!` and checks each row's
binary, tier word and version, like `tests/supported_clis_docs_sync.rs`.

*Rejected:* a TOML asset (loses exhaustiveness, needs a parse-failure path); a generated Markdown
fragment (adds a build step, drops the gap prose); a docs-only matrix (doctor needs it offline).

### D4 — The evidence bar

The code holds the step → evidence map once, as `required_evidence(step)`.

| Step | Fixture replays through | Attestation |
|---|---|---|
| `detection` | `parse_cli_version` over the banner | — |
| `launch` | token presence: every flag the provider renders per approval level and for operator isolation appears in the help text | — |
| `readiness` | `read_surface` readiness and dialog answer (option, dismiss key, or `blocking`) | a dismiss key worked and readiness followed |
| `boot-block` | — | the boot block arrived and the agent registered |
| `prompt-shapes` | `read_surface` approval marker, live prompt, escalation command, mid-response, stuck, CLI-unavailable | — |
| `approval` | `read_surface` option-1 reading, and `sweep.sh approve`'s guard against a stand-in terminal | — |
| `send-submit` | `read_surface` buffered input | — |
| `native-modes` | token presence for sandbox flags; `read_surface` mode reading against the mode markers | each approval level behaves as documented; a prompt-free level raised no prompt |
| `resume` | token presence for session-id and resume args | a resumed worker kept its context; conversation lookup matched |
| `headless` | token presence for headless args | a one-shot read stdin and exited |
| `exit` | the liveness rule over the foreground process name (`SHELL_COMMAND_NAMES`) | exit and crash read as not alive |
| `usage` | the provider's usage parser over a recorded artifact | — |

`boot-block` is attestation-only because delivery shows at the broker, not in recorded output.
With `worker-done-signal`, every worker gets the `broker.sh` form, so that is what gets attested.

Token presence proves a flag exists in that version, not that it works. The attestation covers
behaviour. The spec names readings, not functions, so a rename moves the replay, not the spec.

### D5 — Fixture format

`tests/fixtures/clis/<binary>/<version>/manifest.toml` plus `.txt` case files. `tests/` is not
packaged. The manifest uses `serde` + `toml` with `deny_unknown_fields` and `format = 1`:

- `format`, `cli`, `version`, `captured_on`, optional `process_name`
- `[[case]]`: `name`, `step`, `kind` (`screen` or `text`), `file`, `reviewed`, `expect`, optional
  `known_gap`
- `[[attestation]]`: `step`, `outcome`, `note`, `attested_on`

`expect` is partial: only the keys present are asserted. `{{WORKTREE_ROOT}}` and `{{HOME}}` become
`/tmp/paw-fixture/worktree` and `/tmp/paw-fixture/home` on replay.

### D6 — `read_surface`: one pure observation over existing detectors

`read_surface(tail, profile, family, ctx) -> SurfaceReading` returns readiness, dialog, approval
marker, live prompt, escalation command, `option_one` (`once`/`durable`/`missing`), mode,
mid-response, buffered input, stuck kind and CLI-unavailable line. It composes the existing
functions and adds no detection of its own. `option_one` is a few lines over the option-line
helpers and `broad_grant_marker`, mirroring the shell guard, so capture can pre-fill it and the
helper replay keeps the two equal.

*Rejected:* running the suite as a `#[cfg(test)]` module to reach private functions. It hides the
contract and puts fixture loading into unit tests.

### D7 — Known gaps fail by design; unreviewed captures fail CI

A `known_gap` case asserts the correct behaviour and must fail. When a fix makes it pass, the suite
fails until the flag is cleared. `reviewed = false` fails, so a pre-filled `expect` cannot become
the definition of correct.

### D8 — Capture reads the screen like the drive loop

`git paw __capture-fixture --agent <id> --case <name> --step <step> --out <dir> [--stdin]
[--cli-version <v>]` reads with the terminal port's `capture_tail`, the drive loop's read. `--out` is
required, so the binary assumes no repository layout. It never sends input, never overwrites a case,
and accepts only `^[a-z0-9]+(-[a-z0-9]+)*$` names. It prints a scrub reminder.

*Rejected:* v0.22.0 session-record casts as the fixture source. A cast is the raw byte stream, not
the rendered screen the drive loop reads. Casts stay useful for finding shapes to capture.

### D9 — The live smoke: explicit names, no model turn

`--live --cli <NAME>`, repeatable. Plain `--live` keeps its contract. The smoke opens a private
terminal-backend instance and a throwaway repository under `.git-paw/tmp/`, then:

- launches the CLI at `manual` with no bypass flags
- runs the launch gate with the CLI's resolved profile and dialogs
- reads `foreground_process` through the liveness rule
- sends interrupt, then end-of-input, a bounded number of times, and polls liveness

No boot block and no prompt, so no model turn. The CLI keeps the user's environment; an isolated
`HOME` would show every CLI as logged out. It may write its own state, which help and docs disclose.

| Check | Status |
|---|---|
| A running CLI reads as not alive | ✗ (`purge --stale` would treat a live session as stale) |
| An unresolved dialog | ✗ (the real launch fails) |
| A CLI with its own profile does not reach readiness | ⚠ (version drift) |
| A CLI without its own profile | ✓ informational: readiness not verified |

### D10 — Static doctor shows tiers without spawning anything

One informational ✓ per detected CLI, id `clis.support-<cli>`: `<binary>  <tier> · verified
<version> (<date>)`. Comparing the installed version needs a spawn, so only the live arm does it.
`--json` gains an additive `support` array; `schema_version` stays 1.

### D11 — The built-in data rule

A parity test checks each built-in datum against its step:

- approval flags, operator isolation → `launch`
- session-id, resume, conversation lookup → `resume`
- headless args → `headless`
- the CLI's own prompt profile → `prompt-shapes`
- the CLI's own dialogs (acceptance, trust, notice, blocking) → `readiness`
- native sandbox, mode markers → `native-modes`
- usage → `usage`
- a `setup-cli` row's items: allowlist and hooks → `native-modes`, trust → `readiness`

Deny lists (`sandbox_disabling_flags`, `permission_bypass_values`, `delegate_denied_flags`) only
restrict, so they are exempt.

A `setup-cli` row is per CLI, not per item. It may say `verified = true` only when every declared
item's step is `verified`. A `gap` is enough to ship other data, not to write into a user's CLI
settings.

Today's unverified data, such as `qwen --yolo`, either gains evidence or is removed in a finding.

A second check stops invented markers: every literal in a CLI's *own* profile, dialogs and mode
markers must appear in one of its reviewed `screen` cases at the row's version. The embedded
default (Claude's profile and `DEFAULT_DIALOG_MARKERS`) is the Claude row's own data and is checked
there.

### D12 — Bounded version probe, std-only

The live arm runs `<binary> <version_args>` with a 5 s deadline (`std::process::Child`,
`try_wait`, kill on expiry). `parse_cli_version` takes the first match of
`\d+\.\d+(\.\d+)?([-+.][0-9A-Za-z.-]+)?` on the first non-empty line. Doctor's `parse_version`
returns only (major, minor), which is not enough.

### D13 — Start-up notices and opencode (GP-88)

The spike found: opencode reads with Claude's profile, which matches nothing; a "what's new" notice
after an update takes input until Esc; the free-usage limit is a dialog. Today's gate would wait out
its budget, fall back, and type the boot block into the notice.

- **Two dialog kinds, both compiled provider data,** like `DialogMarker`. A *notice* records a
  dismiss key; the gate sends it once, then polls. A *blocking* dialog is never answered; the launch
  fails saying the CLI is unavailable. Both are checked before readiness markers, because a dialog
  drawn over the idle screen can leave its markers visible.
- **The key goes through `send_key`.** `Key` gains `Escape`. Widening `answer_dialog` would change
  the port. Only the launch gate sends `Escape`; Esc interrupts a running turn in some CLIs.
- **The usage-limit text lives in two places from one capture:** the blocking dialog and the
  family's `cli_unavailable_markers`, so a mid-session limit escalates as `cli-unavailable`.
- **opencode gets a family** with a profile and dialogs only. Its other facets are the Null
  Object's, so it is not MCP-capable.
- **No invented strings.** The spike saved no captures. Capturing them blocks every opencode datum.
  An uncaptured shape ships nothing and its step records `gap` or `unverified`.

## Risks / Trade-offs

- **[CLIs ship weekly]** → A tier claims only its recorded version. Older version directories keep
  replaying.
- **[Captures leak secrets or paths]** → Placeholders, a review with a scrub check,
  `reviewed = false` failing CI.
- **[First-class is out of reach for CLIs that lack a feature]** → Honest gaps make them supported.
  Revisit before v1.0.0.
- **[Docs parity is brittle]** → It checks only the backticked binary, tier word and version.
- **[The audit drops CLIs users rely on]** → `[clis.<name>]` keeps working; changelog and docs say how.
- **[A notice's key acts on the CLI]** → Compiled only, sent at most once, only by the gate, only
  after a read that recognised the notice.
- **[Live smoke side effects]** → No model turn, explicit names, `manual`, git-paw writes only under
  `.git-paw/tmp/`, CLI-side writes disclosed.

## Migration Plan

1. Seam: support types on the roster, `read_surface`, `parse_cli_version`. Detection unchanged.
2. Harness: loader, replay, review and known-gap rules, helper parity.
3. Tooling: capture and `doctor --live --cli`.
4. Audit: Claude first, then opencode, then the rest. Findings are filed as their own changes.
5. Publication: doctor tiers, the `support` array, the docs page, the parity and floor guards, and
   any removals.

Rollback: revert. No config or session format changes.

## Open Questions

- **First-class strictness.** Should a step a CLI lacks by design get `not-applicable`?
  *Recommendation:* keep three statuses; revisit at v1.0.0 if the first-class list is empty.
- **Ending the CLI in the live arm.** *Recommendation:* add a per-row `exit_input` only if the audit
  needs one.
- **CLIs the maintainers cannot obtain.** *Recommendation:* remove them; a finding change can bring
  one back once verified.
- **To verify in the audit:** `--version` support, whether start-up without a prompt uses quota,
  each foreground process name (a shell wrapper reads as a shell), that `cursor-agent` is Cursor's
  agent CLI everywhere, each CLI's prompt, dialog and stuck shapes, and for opencode whether Esc
  still dismisses the notice, how to bring the notice back, and whether the free-usage limit can be
  captured.
