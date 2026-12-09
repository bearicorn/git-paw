## ADDED Requirements

### Requirement: Doctor reports each detected CLI's support tier

`git paw doctor` SHALL report, without spawning any CLI, one informational ✓ check per detected
roster CLI in the CLIs group, id `clis.support-<cli>`, naming its tier, verified version and date. A
detected CLI with no row SHALL be reported as not in the support matrix. The `--json` document SHALL
gain a top-level `support` array, one object per detected CLI: `binary`, `tier` (null without a
row), `verified_version`, `verified_on`, `custom`.

#### Scenario: A detected matrix CLI shows its tier and version

- **GIVEN** a roster CLI on PATH whose row derives supported at version `1.4.0`
- **WHEN** `git paw doctor --json` is run
- **THEN** the check `clis.support-<cli>` SHALL have `"status": "ok"` and a detail naming
  `supported` and `1.4.0`

Test: `doctor::tests::support_checks_name_tier_and_version`

#### Scenario: The JSON report carries the support array

- **GIVEN** one roster CLI and one custom `[clis.my-agent]` CLI on PATH
- **WHEN** `git paw doctor --json` is run
- **THEN** the `support` array SHALL hold two objects
- **AND** the `my-agent` object SHALL have `tier` null and `custom` true
- **AND** `schema_version` SHALL still be 1

Test: `tests/doctor_live_cli_e2e.rs::the_json_report_carries_the_support_array`

#### Scenario: Tier reporting does not run the CLI

- **GIVEN** a roster CLI binary on PATH that records each time it is executed
- **WHEN** `git paw doctor` is run without `--live`
- **THEN** the binary SHALL NOT have been executed

Test: `tests/doctor_live_cli_e2e.rs::the_static_report_does_not_run_the_cli`

### Requirement: Per-CLI live smoke arm

`git paw doctor` SHALL accept a repeatable `--cli <NAME>`, valid only with `--live`. For each name it
SHALL read the version banner within a bounded time, launch the CLI in a throwaway repository on a
private terminal instance at `manual` with no boot block or prompt, run the launch gate, check
liveness while running and after exit, and remove what it created. Each outcome SHALL be a
Live-smoke check, id `live-smoke.cli-<cli>-<step>`. `--live` without `--cli` SHALL spawn no AI CLI.

#### Scenario: A CLI that reaches readiness passes

- **GIVEN** a stub CLI with its own readiness marker that exits on end-of-input
- **WHEN** `git paw doctor --live --cli stub` is run
- **THEN** the Live-smoke group SHALL report ✓ for its launch, readiness, liveness and exit checks
- **AND** no surface, socket or directory created by the smoke SHALL remain

Test: `live_cli::tests::a_cli_that_reaches_readiness_passes`, `tests/doctor_live_cli_e2e.rs::a_stub_cli_reaches_readiness_on_a_private_server`

#### Scenario: A named CLI that is not installed fails

- **WHEN** `git paw doctor --live --cli not-installed` is run
- **THEN** the Live-smoke group SHALL report ✗ for `not-installed` with a remedy
- **AND** the process SHALL exit non-zero

Test: `live_cli::tests::a_named_cli_that_is_not_installed_fails`

#### Scenario: An unresolvable start-up dialog fails

- **GIVEN** a stub CLI that shows a recognised dialog and never becomes ready
- **WHEN** `git paw doctor --live --cli stub` is run
- **THEN** its readiness check SHALL report ✗

Test: `live_cli::tests::an_unresolvable_dialog_fails`

#### Scenario: `--cli` requires `--live`

- **WHEN** `git paw doctor --cli claude` is run
- **THEN** it SHALL fail with a usage error

Test: `tests/doctor_live_cli_e2e.rs::cli_requires_live`

#### Scenario: Plain `--live` still spawns no AI CLI

- **GIVEN** a roster CLI binary on PATH that records each time it is executed
- **WHEN** `git paw doctor --live` is run without `--cli`
- **THEN** the binary SHALL NOT have been executed

Test: `tests/doctor_live_cli_e2e.rs::plain_live_spawns_no_ai_cli`

### Requirement: The per-CLI live smoke scores its checks and discloses its side effects

The live arm SHALL report ✗ when a named CLI is not found, does not start, is stuck on an
unresolved dialog, or reads as not alive while running. It SHALL report ⚠ when a CLI with its own
profile does not reach readiness, or exits only when its surface is killed. A CLI without its own
profile SHALL get an informational ✓ saying readiness is not verified. The report SHALL name the
installed and verified versions. Help and docs SHALL say the CLI runs with the user's environment.

#### Scenario: A CLI without its own profile is informational

- **GIVEN** a stub CLI that resolves the `generic` family
- **WHEN** `git paw doctor --live --cli stub` is run
- **THEN** its readiness check SHALL report ✓ saying readiness is not verified for this CLI

Test: `live_cli::tests::a_cli_without_its_own_profile_is_informational`

#### Scenario: `--json --live --cli` names the installed version

- **GIVEN** a stub CLI that prints version `1.5.0`
- **WHEN** `git paw doctor --json --live --cli stub` is run
- **THEN** stdout SHALL be one JSON document whose `live-smoke.cli-stub-detection` check names
  `1.5.0`

Test: `tests/doctor_live_cli_e2e.rs::a_stub_cli_reaches_readiness_on_a_private_server`
