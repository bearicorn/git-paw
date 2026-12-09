## ADDED Requirements

### Requirement: Every CLI is assessed against twelve worker-lifecycle steps

The support matrix SHALL assess every row against these step ids: `detection`, `launch`,
`readiness`, `boot-block`, `prompt-shapes`, `approval`, `send-submit`, `native-modes`, `resume`,
`headless`, `exit`, `usage`. Every row SHALL record exactly one status per step: `verified`, `gap`
with a non-empty note, or `unverified`. The Supported AI CLIs page SHALL define each step.

#### Scenario: Every row states every step

- **WHEN** the compiled support matrix's rows are enumerated
- **THEN** each row SHALL carry a status for each of the twelve step ids and for no other id

Test: `tests/cli_support_matrix_parity.rs::every_row_states_every_step`

#### Scenario: A gap without a note is rejected

- **GIVEN** a row that records `gap` for a step with an empty note
- **WHEN** the matrix parity suite runs
- **THEN** it SHALL fail, naming the row and the step

Test: `tests/cli_support_matrix_parity.rs::a_gap_without_a_note_is_rejected`

### Requirement: The escalation, approval and mode steps match what git-paw relies on

git-paw approves nothing on its own. `prompt-shapes` SHALL cover recognising every permission-prompt
form and the command or file target its escalation names. `approval` SHALL cover only that option
`1` is present and is not a durable grant, as `sweep.sh approve`'s option-1 guard reads it.
`native-modes` SHALL cover that each approval level launches as documented, and that a level
documented as prompt-free raises no permission prompt.

#### Scenario: A durable option 1 is not an answer-once

- **GIVEN** a reviewed `approval` case whose option `1` carries the profile's broad-grant marker
- **WHEN** the case is replayed
- **THEN** the option-1 reading SHALL be `durable`

Test: `tests/cli_conformance.rs::a_durable_option_one_is_not_an_answer_once`

### Requirement: Support tiers are derived from step statuses

A row's tier SHALL be computed from its step statuses and SHALL NOT be recorded on its own.
first-class: every step `verified`. supported: `detection` and `launch` `verified`, every other step
`verified` or `gap`. launch-only: `detection` and `launch` `verified`, at least one other step
`unverified`. A row whose `detection` or `launch` is not `verified` SHALL derive no tier.

#### Scenario: Tiers follow the step statuses

- **WHEN** a tier is derived for each of these rows
  - every step `verified`
  - one step `gap`, the rest `verified`
  - `detection` and `launch` `verified`, one other step `unverified`
  - `launch` `gap`, the rest `verified`
  - `detection` `unverified`, the rest `verified`
- **THEN** the derived tiers SHALL be first-class, supported, launch-only, none, and none
  respectively

Test: `agent_cli::support::tests::tiers_follow_the_step_statuses`

### Requirement: A verified step requires recorded evidence at the row's version

A step SHALL be recorded `verified` only when its evidence exists in the row's fixture set at the
row's recorded version: a reviewed fixture case that replays green for each part git-paw decides
from recorded CLI output, and a dated attestation for each part only a live run shows.
`boot-block` SHALL need an attestation only. A step with a `known_gap` case SHALL NOT be `verified`.

#### Scenario: A verified step without fixtures fails the suite

- **GIVEN** a row that records `prompt-shapes` as `verified`
- **AND** its fixture set has no reviewed `prompt-shapes` case
- **WHEN** the matrix parity suite runs
- **THEN** it SHALL fail, naming the row and the step

Test: `tests/cli_support_matrix_parity.rs::a_verified_step_without_fixtures_fails_the_suite`, `tests/cli_support_matrix_parity.rs::an_unreviewed_case_is_not_evidence`

#### Scenario: A live-only part needs an attestation

- **GIVEN** a row that records `boot-block` as `verified`
- **AND** its fixture set has no `boot-block` attestation
- **WHEN** the matrix parity suite runs
- **THEN** it SHALL fail, naming the row and the step

Test: `tests/cli_support_matrix_parity.rs::a_live_only_part_needs_an_attestation`

#### Scenario: A known gap contradicts a verified status

- **GIVEN** a fixture set with a `known_gap` case for `approval`
- **AND** the row records `approval` as `verified`
- **WHEN** the matrix parity suite runs
- **THEN** it SHALL fail, naming the row and the step

Test: `tests/cli_support_matrix_parity.rs::a_known_gap_contradicts_a_verified_status`

### Requirement: Each matrix row records the CLI version and date it was verified against

Every row SHALL record the exact CLI version its statuses were verified against and the date. Its
evidence SHALL live in the fixture directory for that version. Older version directories MAY remain,
and while they remain they SHALL keep replaying.

#### Scenario: The recorded version must have a fixture set

- **GIVEN** a row that records version `1.4.0` and no fixture directory for that CLI at `1.4.0`
- **WHEN** the matrix parity suite runs
- **THEN** it SHALL fail, naming the row and the missing version directory

Test: `tests/cli_support_matrix_parity.rs::the_recorded_version_must_have_a_fixture_set`

#### Scenario: An older version keeps replaying

- **GIVEN** fixture directories for a CLI at `1.3.0` and `1.4.0`, and a row that records `1.4.0`
- **WHEN** the conformance suite runs
- **THEN** the cases in both directories SHALL be replayed

Test: `tests/cli_conformance.rs::an_older_version_keeps_replaying`, `tests/cli_support_matrix_parity.rs::an_older_version_keeps_replaying_beside_the_recorded_one`

### Requirement: Conformance fixtures are stored per CLI and version

Fixtures SHALL live under `tests/fixtures/clis/<binary>/<version>/`: a `manifest.toml` and the case
files it names. The suite SHALL fail on a manifest with an unknown key or step id, a `cli` or
`version` that does not match its directory, an entry naming a missing file, or a case file no entry
names. The contributing guide SHALL document the manifest format.

#### Scenario: A well-formed fixture set loads

- **GIVEN** a fixture directory whose manifest names two existing case files with valid step ids
- **WHEN** the conformance suite loads it
- **THEN** both cases SHALL be replayed

Test: `tests/cli_conformance.rs::a_well_formed_fixture_set_loads`

#### Scenario: An unknown step id is rejected

- **GIVEN** a manifest whose case declares `step = "launching"`
- **WHEN** the conformance suite loads it
- **THEN** the suite SHALL fail, naming the manifest and the unknown step id

Test: `tests/cli_conformance.rs::an_unknown_step_id_is_rejected`

#### Scenario: An orphan case file is rejected

- **GIVEN** a fixture directory holding a `.txt` file that no manifest entry names
- **WHEN** the conformance suite loads it
- **THEN** the suite SHALL fail, naming the orphan file

Test: `tests/cli_conformance.rs::an_orphan_case_file_is_rejected`

### Requirement: Conformance fixtures are replayed offline through git-paw's own decisions

The suite SHALL replay every case in CI with no network, no terminal multiplexer and no CLI binary.
A `screen` case SHALL be read with the profile and dialogs the fixture's CLI resolves with no user
configuration. A `text` case SHALL be read by its step's decision. Every key in `expect` SHALL equal
git-paw's reading; absent keys SHALL NOT be asserted. A `known_gap` case SHALL fail its expectation,
and the suite SHALL fail if it passes.

#### Scenario: A mismatch names the fixture, key, and values

- **GIVEN** a reviewed `screen` case whose `expect` gives `readiness = "ready"`
- **AND** git-paw reads the capture as `indeterminate`
- **WHEN** the conformance suite runs
- **THEN** the suite SHALL fail, naming the fixture, the key, the expected value, and the actual
  value

Test: `tests/cli_conformance.rs::a_mismatch_names_the_fixture_key_and_values`

#### Scenario: Replay needs no CLI, multiplexer, or network

- **GIVEN** a CI runner with none of the matrix's CLI binaries and no tmux on PATH
- **WHEN** the conformance suite runs
- **THEN** every reviewed case SHALL be replayed and judged

Test: `tests/cli_conformance.rs::committed_fixtures_replay_offline`

#### Scenario: A known gap that starts passing fails the suite

- **GIVEN** a case that carries `known_gap` and whose `expect` git-paw's reading now matches
- **WHEN** the conformance suite runs
- **THEN** the suite SHALL fail and ask for the `known_gap` to be cleared

Test: `tests/cli_conformance.rs::a_known_gap_that_starts_passing_fails_the_suite`

### Requirement: The bundled helper agrees with the compiled detectors

Where `sweep.sh` reads the same profile field as a compiled detector, the case SHALL also be
replayed through `sweep.sh` and the readings SHALL agree. This covers the stuck shapes and the
`sweep.sh approve` option-1 guard. An `approval` case SHALL be replayed through that guard against a
stand-in terminal that serves the capture and records keystrokes. The guard SHALL send `1` then
`Enter` exactly when the reading is `once`.

#### Scenario: The helper's stuck reading must agree

- **GIVEN** a reviewed stuck-shape case that the compiled detector and `sweep.sh` classify
  differently
- **WHEN** the conformance suite runs
- **THEN** the suite SHALL fail, naming the case and both readings

Test: `tests/cli_conformance.rs::the_helpers_stuck_reading_must_agree`

#### Scenario: The approve guard must agree on option 1

- **GIVEN** a reviewed `approval` case whose capture is a live prompt with `1. Yes` and
  `2. Yes, and don't ask again`, and whose `expect` gives `option_one = "once"`
- **WHEN** the suite replays it through `sweep.sh approve`'s guard
- **THEN** the stand-in terminal SHALL record `1` then `Enter` and no other keystroke

Test: `tests/cli_conformance.rs::the_approve_guard_must_agree_on_option_one`

### Requirement: Only reviewed fixtures count as evidence

A case SHALL count as evidence only when its manifest marks it `reviewed = true`. The suite SHALL
fail while any case is unreviewed. Review SHALL confirm that `expect` states the correct behaviour,
not just git-paw's reading at capture time, and that the capture holds no secret or personal data.

#### Scenario: An unreviewed case fails the suite

- **GIVEN** a fixture set with one case marked `reviewed = false`
- **WHEN** the conformance suite runs
- **THEN** the suite SHALL fail, naming the unreviewed case

Test: `tests/cli_conformance.rs::an_unreviewed_case_fails_the_suite`

### Requirement: Fixtures are captured through the drive loop's observation path

A hidden command, `git paw __capture-fixture`, SHALL write one case into a directory given with
`--out`. A `screen` case SHALL be read with the capture the drive loop uses, with the worktree root
and home replaced by `{{WORKTREE_ROOT}}` and `{{HOME}}`, and `expect` pre-filled from git-paw's
reading. A `text` case SHALL be read from stdin. Cases SHALL be written unreviewed. It SHALL send no
input, SHALL NOT overwrite a case, and SHALL reject a non-kebab-case name.

#### Scenario: A screen capture is written unreviewed with placeholders

- **GIVEN** an agent `feat-x` showing a permission prompt that quotes a path in its worktree
- **WHEN** `git paw __capture-fixture --agent feat-x --case bash-prompt --step approval --out <dir>`
  is run
- **THEN** `<dir>` SHALL gain the case file and a manifest entry with `reviewed = false`
- **AND** the case file SHALL contain `{{WORKTREE_ROOT}}` where the worktree path appeared
- **AND** the agent's surface SHALL have received no input

Test: `commands::capture_fixture::tests::a_screen_capture_is_written_unreviewed_with_placeholders`

#### Scenario: An existing case is not overwritten

- **GIVEN** a fixture directory that already has a case named `bash-prompt`
- **WHEN** the capture command is run again with `--case bash-prompt`
- **THEN** it SHALL fail without changing the directory

Test: `commands::capture_fixture::tests::an_existing_case_is_not_overwritten`

#### Scenario: A traversing case name is rejected

- **WHEN** the capture command is run with `--case ../escape`
- **THEN** it SHALL fail without writing any file

Test: `commands::capture_fixture::tests::a_traversing_case_name_is_rejected`

### Requirement: The support matrix is part of the detection roster

Every detection roster entry SHALL carry exactly one support row, compiled into the binary, and no
row SHALL exist without a roster entry. Doctor and the evidence checks SHALL read these rows. The
Supported AI CLIs page SHALL list, per row, the binary, derived tier, verified version and date, and
every `gap` note. A parity test SHALL fail when the page and the rows disagree on a binary, tier or
version.

#### Scenario: A wrong tier on the docs page fails

- **GIVEN** a row that derives supported and a docs page that lists that CLI as first-class
- **WHEN** the parity test runs
- **THEN** it SHALL fail, naming the binary and both tiers

Test: `tests/supported_clis_docs_sync.rs::a_wrong_tier_or_missing_binary_on_the_docs_page_fails`, `tests/supported_clis_docs_sync.rs::docs_matrix_matches_the_roster_rows`

#### Scenario: A binary missing from either side fails

- **GIVEN** a docs page that omits one roster binary and lists one binary the roster lacks
- **WHEN** the parity test runs
- **THEN** it SHALL fail, naming both binaries

Test: `tests/supported_clis_docs_sync.rs::a_wrong_tier_or_missing_binary_on_the_docs_page_fails`

### Requirement: Every roster entry reaches at least launch-only

Every row SHALL derive at least launch-only. A CLI whose `detection` or `launch` cannot be verified
at any version the audit can obtain SHALL be removed from the roster. The changelog and the
Supported AI CLIs page SHALL record the removal, the reason and the `[clis.<name>]` route. An
explicit `default_cli`, `[clis.<name>]` entry or saved-session CLI naming a removed binary SHALL
still resolve as a pass-through.

#### Scenario: A row below the floor fails the suite

- **GIVEN** a row whose `launch` step is `unverified`
- **WHEN** the matrix parity suite runs
- **THEN** it SHALL fail, naming the row

Test: `tests/cli_support_matrix_parity.rs::a_row_below_the_floor_fails_the_suite` (synthetic rows; enforced on the roster once each CLI is audited)

#### Scenario: A removed CLI still resolves when named explicitly

- **GIVEN** a binary removed from the roster and a config whose `default_cli` names it
- **WHEN** the CLI is resolved for a launch
- **THEN** it SHALL resolve to that name as a pass-through
- **AND** auto-detection SHALL NOT list the binary

Pending: no CLI has been removed; the floor is not yet enforced on the roster (tasks 6.1, 6.2)

### Requirement: Built-in per-CLI data ships only for steps with evidence

A family SHALL carry a built-in datum for a roster CLI only when that CLI's row records the datum's
step as `verified` or `gap`. The contributing guide SHALL list which step each datum serves.
Restrict-only deny lists are exempt. A `git paw setup-cli` fact row SHALL be marked verified only
when every step its declared items serve is `verified`.

#### Scenario: An unverified step cannot carry built-in data

- **GIVEN** a CLI whose family has built-in approval flags
- **AND** its row records `launch` as `unverified`
- **WHEN** the matrix parity suite runs
- **THEN** it SHALL fail, naming the CLI, the datum, and the step

Test: `tests/cli_support_matrix_parity.rs::an_unverified_step_cannot_carry_built_in_data`, `tests/cli_support_matrix_parity.rs::generic_roster_rows_carry_no_built_in_data`

#### Scenario: A verified setup row needs verified steps

- **GIVEN** a setup-cli fact row marked verified that declares the allowlist item
- **AND** the CLI's row records `native-modes` as `gap`
- **WHEN** the matrix parity suite runs
- **THEN** it SHALL fail, naming the CLI, the item, and the step

Test: `tests/cli_support_matrix_parity.rs::a_verified_setup_row_needs_verified_steps`

### Requirement: Built-in screen literals come from captures

Every marker literal in a CLI's own prompt-shape profile, start-up dialogs and mode markers SHALL
appear verbatim in a reviewed `screen` case of that CLI at the row's version. The embedded default
profile and dialogs SHALL be checked against the `claude` row. Literals SHALL be copied from
captures, never from documentation, release notes or memory.

#### Scenario: A built-in marker absent from every capture fails

- **GIVEN** a CLI's own profile whose `readiness_markers` hold a literal
- **AND** none of that CLI's reviewed `screen` cases at the row's version contains it
- **WHEN** the matrix parity suite runs
- **THEN** it SHALL fail, naming the CLI, the field, and the literal

Test: `tests/cli_support_matrix_parity.rs::a_built_in_marker_absent_from_every_capture_fails`

### Requirement: opencode is read with its own family, built from captures

`opencode` SHALL resolve its own `opencode` family. Its profile (readiness markers, input sigil,
mid-response and CLI-unavailable markers) and its dialogs (the post-update notice and the
usage-limit blocking dialog) SHALL ship only for shapes with a reviewed capture at the row's version.
An uncaptured shape SHALL ship nothing, and its step SHALL be `gap` with a note naming the missing
capture, or `unverified`.

#### Scenario: opencode's idle screen reads as ready under its own profile

- **GIVEN** opencode's reviewed `screen` case of its idle screen with `readiness = "ready"`
- **WHEN** the case is replayed with no user configuration
- **THEN** the case SHALL pass under opencode's own profile, not the embedded default

Pending: waits on opencode captures (task 5.4)

#### Scenario: The post-update notice reads as a dismiss-key dialog

- **GIVEN** a reviewed `screen` case of opencode's post-update notice
- **AND** a `readiness` attestation recording the key that dismissed it
- **WHEN** the case is replayed
- **THEN** the start-up dialog reading SHALL be that notice with that dismiss key

Pending: waits on opencode captures (task 5.4)

#### Scenario: The usage-limit notice reads as blocking and unavailable

- **GIVEN** a reviewed `screen` case of opencode's usage-limit notice
- **WHEN** the case is replayed
- **THEN** the start-up dialog reading SHALL be `blocking`
- **AND** the CLI-unavailable line SHALL be the notice's line

Pending: waits on opencode captures (task 5.4)

#### Scenario: An uncaptured shape ships no data

- **GIVEN** opencode's fixture set at the row's version has no reviewed usage-limit capture
- **WHEN** the matrix parity suite runs
- **THEN** opencode's family SHALL carry no usage-limit marker or blocking dialog

Pending: waits on opencode captures (task 5.4)
