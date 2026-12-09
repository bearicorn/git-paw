//! The support matrix's evidence and floor rules (`cli-support-matrix`),
//! over synthetic rows and fixture sets, and the rules the real roster
//! already meets.
//!
//! The floor and the built-in-data rule are not yet enforced on the real
//! roster: every row is unaudited until each CLI is captured (tasks 5.2,
//! 5.6), and enforcing them now would force every CLI out. Each rule is
//! still proven here on synthetic rows, so it fails loudly once enabled.

// Rows and step arrays are small copyable test values.
#![allow(clippy::large_types_passed_by_value)]

#[path = "helpers/conformance.rs"]
mod conformance;

use std::collections::BTreeMap;
use std::path::PathBuf;

use conformance::{
    Attestation, Case, CaseKind, FixtureSet, Manifest, MatrixRow, datum_failures, floor_failures,
    literal_failures, own_literals, roster_rows, row_failures, setup_failures,
};
use git_paw::agent_cli::{CliFamily, LifecycleStep, StepStatus, SupportRow};

fn row(version: Option<&'static str>, steps: [StepStatus; 12]) -> SupportRow {
    SupportRow {
        verified_version: version,
        verified_on: version.map(|_| "2026-12-01"),
        steps,
        ..SupportRow::UNAUDITED
    }
}

fn with(mut steps: [StepStatus; 12], step: LifecycleStep, status: StepStatus) -> [StepStatus; 12] {
    steps[step.index()] = status;
    steps
}

const UNVERIFIED: [StepStatus; 12] = [StepStatus::Unverified; 12];

fn case(name: &str, step: LifecycleStep, kind: CaseKind, file: &str) -> Case {
    Case {
        name: name.to_string(),
        step: step.id().to_string(),
        kind,
        file: file.to_string(),
        reviewed: true,
        expect: toml::Table::new(),
        known_gap: None,
    }
}

fn attest(step: LifecycleStep) -> Attestation {
    Attestation {
        step: step.id().to_string(),
        outcome: "pass".to_string(),
        note: "seen on a real install".to_string(),
        attested_on: "2026-12-01".to_string(),
    }
}

fn set(cli: &str, version: &str, cases: Vec<Case>, attestations: Vec<Attestation>) -> FixtureSet {
    let files: BTreeMap<String, String> = cases
        .iter()
        .map(|c| (c.file.clone(), String::new()))
        .collect();
    FixtureSet {
        dir: PathBuf::from(format!("tests/fixtures/clis/{cli}/{version}")),
        manifest: Manifest {
            format: 1,
            cli: cli.to_string(),
            version: version.to_string(),
            captured_on: "2026-12-01".to_string(),
            process_name: None,
            cases,
            attestations,
        },
        files,
    }
}

fn tool(row: SupportRow) -> MatrixRow<'static> {
    MatrixRow {
        name: "tool",
        family: CliFamily::Generic,
        row,
    }
}

/// A set for `tool` at 1.0 carrying a reviewed case for detection and launch.
fn floor_set() -> FixtureSet {
    set(
        "tool",
        "1.0",
        vec![
            case(
                "banner",
                LifecycleStep::Detection,
                CaseKind::Text,
                "banner.txt",
            ),
            case("help", LifecycleStep::Launch, CaseKind::Text, "help.txt"),
        ],
        vec![],
    )
}

fn floor_steps() -> [StepStatus; 12] {
    with(
        with(UNVERIFIED, LifecycleStep::Detection, StepStatus::Verified),
        LifecycleStep::Launch,
        StepStatus::Verified,
    )
}

#[test]
fn every_row_states_every_step() {
    for r in roster_rows() {
        assert_eq!(r.row.steps.len(), LifecycleStep::ALL.len(), "{}", r.name);
    }
    let failures = row_failures(&roster_rows(), &[]);
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn a_gap_without_a_note_is_rejected() {
    let r = tool(row(
        None,
        with(UNVERIFIED, LifecycleStep::Usage, StepStatus::Gap(" ")),
    ));
    let failures = row_failures(&[r], &[]);
    assert!(
        failures
            .iter()
            .any(|f| f.contains("'usage' is a gap without a note")),
        "{failures:?}"
    );
}

#[test]
fn a_verified_step_without_fixtures_fails_the_suite() {
    let steps = with(floor_steps(), LifecycleStep::Headless, StepStatus::Verified);
    let failures = row_failures(&[tool(row(Some("1.0"), steps))], &[floor_set()]);
    // Headless needs a fixture and an attestation; each is reported.
    assert_eq!(
        failures,
        [
            "tool: step 'headless' is verified without a reviewed fixture case",
            "tool: step 'headless' is verified without an attestation",
        ]
    );
    assert!(row_failures(&[tool(row(Some("1.0"), floor_steps()))], &[floor_set()]).is_empty());
}

#[test]
fn an_unreviewed_case_is_not_evidence() {
    let mut s = floor_set();
    s.manifest.cases[1].reviewed = false;
    let failures = row_failures(&[tool(row(Some("1.0"), floor_steps()))], &[s]);
    assert!(
        failures.iter().any(|f| f.contains("'launch'")),
        "{failures:?}"
    );
}

#[test]
fn a_live_only_part_needs_an_attestation() {
    let steps = with(
        floor_steps(),
        LifecycleStep::Readiness,
        StepStatus::Verified,
    );
    let mut s = floor_set();
    s.manifest.cases.push(case(
        "idle",
        LifecycleStep::Readiness,
        CaseKind::Screen,
        "idle.txt",
    ));
    let failures = row_failures(&[tool(row(Some("1.0"), steps))], &[s.clone()]);
    assert_eq!(
        failures,
        ["tool: step 'readiness' is verified without an attestation"]
    );
    s.manifest
        .attestations
        .push(attest(LifecycleStep::Readiness));
    assert!(row_failures(&[tool(row(Some("1.0"), steps))], &[s]).is_empty());
}

#[test]
fn a_known_gap_contradicts_a_verified_status() {
    let mut s = floor_set();
    let mut gap = case("help-old", LifecycleStep::Launch, CaseKind::Text, "old.txt");
    gap.known_gap = Some("flag renamed".to_string());
    s.manifest.cases.push(gap);
    let failures = row_failures(&[tool(row(Some("1.0"), floor_steps()))], &[s]);
    assert_eq!(
        failures,
        ["tool: step 'launch' is verified but has a known-gap case"]
    );
}

#[test]
fn the_recorded_version_must_have_a_fixture_set() {
    let failures = row_failures(&[tool(row(Some("2.0"), floor_steps()))], &[floor_set()]);
    assert!(
        failures
            .iter()
            .any(|f| f.contains("recorded version 2.0 has no fixture directory")),
        "{failures:?}"
    );
}

#[test]
fn an_older_version_keeps_replaying_beside_the_recorded_one() {
    let mut newer = floor_set();
    newer.manifest.version = "2.0".to_string();
    let failures = row_failures(
        &[tool(row(Some("2.0"), floor_steps()))],
        &[floor_set(), newer],
    );
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn a_row_below_the_floor_fails_the_suite() {
    let only_detection = with(UNVERIFIED, LifecycleStep::Detection, StepStatus::Verified);
    let failures = floor_failures(&[tool(row(Some("1.0"), only_detection))]);
    assert_eq!(failures.len(), 1);
    assert!(failures[0].contains("below the floor"), "{failures:?}");
    assert!(floor_failures(&[tool(row(Some("1.0"), floor_steps()))]).is_empty());
}

#[test]
fn an_unverified_step_cannot_carry_built_in_data() {
    let claude = |row| MatrixRow {
        name: "claude",
        family: CliFamily::Claude,
        row,
    };
    let failures = datum_failures(&[claude(SupportRow::UNAUDITED)]);
    for datum in [
        "approval flags",
        "session-id and resume args",
        "headless args",
        "prompt profile",
    ] {
        assert!(
            failures.iter().any(|f| f.contains(datum)),
            "{datum}: {failures:?}"
        );
    }
    let all = row(Some("1.0"), [StepStatus::Verified; 12]);
    assert!(datum_failures(&[claude(all)]).is_empty());
}

/// Generic-family roster rows carry no built-in data, so the rule already
/// holds for them while they wait for their audit.
#[test]
fn generic_roster_rows_carry_no_built_in_data() {
    let generic: Vec<_> = roster_rows()
        .into_iter()
        .filter(|r| r.family == CliFamily::Generic)
        .collect();
    assert!(!generic.is_empty());
    let failures = datum_failures(&generic);
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn a_verified_setup_row_needs_verified_steps() {
    let facts = [git_paw::cli_setup::facts::CLAUDE];
    let claude = |row| MatrixRow {
        name: "claude",
        family: CliFamily::Claude,
        row,
    };
    let failures = setup_failures(&[claude(SupportRow::UNAUDITED)], &facts);
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(failures[0].contains("allowlist") && failures[0].contains("native-modes"));
    let modes = with(UNVERIFIED, LifecycleStep::NativeModes, StepStatus::Verified);
    assert!(setup_failures(&[claude(row(Some("1.0"), modes))], &facts).is_empty());
}

#[test]
fn a_built_in_marker_absent_from_every_capture_fails() {
    let literals = own_literals(CliFamily::Claude);
    assert!(!literals.is_empty());
    let claude = MatrixRow {
        name: "claude",
        family: CliFamily::Claude,
        row: row(Some("1.0"), UNVERIFIED),
    };
    let mut s = set(
        "claude",
        "1.0",
        vec![case(
            "idle",
            LifecycleStep::PromptShapes,
            CaseKind::Screen,
            "idle.txt",
        )],
        vec![],
    );
    let every: String = literals.iter().map(|(_, l)| l.clone() + "\n").collect();
    s.files.insert("idle.txt".to_string(), every.clone());
    assert!(literal_failures(&[claude], &[s.clone()]).is_empty());

    let (field, dropped) = &literals[0];
    s.files
        .insert("idle.txt".to_string(), every.replace(dropped.as_str(), ""));
    let failures = literal_failures(&[claude], &[s.clone()]);
    assert!(
        failures
            .iter()
            .any(|f| f.contains(field) && f.contains(dropped.as_str())),
        "{failures:?}"
    );
    s.manifest.cases[0].reviewed = false;
    s.files.insert("idle.txt".to_string(), every);
    assert_eq!(literal_failures(&[claude], &[s]).len(), literals.len());
}
