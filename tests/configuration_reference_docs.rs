//! Docs-parity guard for the `core-configuration` capability.
//!
//! Requirement *Configuration reference documents the configuration tables*:
//! `docs/src/configuration/README.md` is the deliverable, so these tests
//! assert the authored reference actually documents each table — the Gate-4
//! doc audit expressed as a standing test.
//!
//! Substance, not prose style, is what is pinned: each test asserts that a
//! section exists and names the specific field identifiers a reader needs,
//! so rewording a sentence does not break the suite but dropping a field
//! does.

use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf()
}

fn reference() -> String {
    let p = repo_root().join("docs/src/configuration/README.md");
    fs::read_to_string(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()))
}

/// Returns the markdown section introduced by `heading`, up to the next
/// heading at the same or a higher level.
///
/// Fenced code blocks are skipped when looking for that boundary: a TOML
/// example's `# comment` lines look exactly like markdown headings, and
/// treating one as the end of the section would silently truncate it — and
/// so silently weaken every assertion made against it.
fn section(doc: &str, heading: &str) -> String {
    let lines: Vec<&str> = doc.lines().collect();
    let start = lines
        .iter()
        .position(|l| l.trim() == heading)
        .unwrap_or_else(|| panic!("configuration reference must contain the heading {heading:?}"));
    let level = heading.len() - heading.trim_start_matches('#').len();

    let mut out = vec![lines[start]];
    let mut in_fence = false;
    for line in &lines[start + 1..] {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
        }
        if !in_fence {
            let hashes = line.len() - line.trim_start_matches('#').len();
            if hashes > 0 && hashes <= level && line[hashes..].starts_with(' ') {
                break;
            }
        }
        out.push(line);
    }
    out.join("\n")
}

/// Case-insensitive "contains all of these substrings"; returns the misses.
fn missing_from(haystack: &str, needles: &[&str]) -> Vec<String> {
    let lower = haystack.to_lowercase();
    needles
        .iter()
        .filter(|n| !lower.contains(&n.to_lowercase()))
        .map(|n| (*n).to_string())
        .collect()
}

/// Scenario: Configuration reference documents `[drive.conflict]` (version 2
/// of `[supervisor.conflict]`).
#[test]
fn reference_documents_drive_conflict() {
    let sec = section(&reference(), "### Conflict detector tuning");
    let missing = missing_from(
        &sec,
        &[
            "[drive.conflict]",
            "window_seconds",
            "warn_on_intent_overlap",
            "escalate_on_violation",
        ],
    );
    assert!(
        missing.is_empty(),
        "the [drive.conflict] subsection must list every field; missing: {missing:?}"
    );
}

/// Scenario: Configuration reference marks the auto-approval tables
/// deprecated (and, since version 2, dropped by the migration).
///
/// The highest-value assertion in this file: the two tables still parse, so
/// nothing in the code will tell a user they have stopped working. The
/// reference is the only place that says so, and it must also say what to
/// use instead — otherwise a reader who deletes them has no replacement.
#[test]
fn reference_marks_the_auto_approval_tables_deprecated() {
    let sec = section(&reference(), "### Deprecated auto-approval tables");

    let missing = missing_from(
        &sec,
        &[
            "[supervisor.auto_approve]",
            "[supervisor.common_dev_allowlist]",
        ],
    );
    assert!(
        missing.is_empty(),
        "the deprecation subsection must name both tables; missing: {missing:?}"
    );

    let lower = sec.to_lowercase();
    assert!(
        lower.contains("deprecated"),
        "the subsection must call both tables deprecated"
    );
    assert!(
        lower.contains("no effect"),
        "the subsection must state that the tables have no effect"
    );
    assert!(
        lower.contains("drops"),
        "the subsection must state that the version-2 migration drops both tables"
    );

    // The replacement must be named, or a reader who removes the tables is
    // left with no way to stop a routine command prompting.
    assert!(
        lower.contains("allow rules"),
        "the subsection must point at the agent CLI's own allow rules as the replacement"
    );
    assert!(
        lower.contains("[workers] approval = \"full-auto\"") && lower.contains("sandbox"),
        "the subsection must offer `full-auto` inside the sandbox as the prompt-free alternative"
    );
}

/// Scenario: Configuration reference documents `[drive.learnings]` (version 2
/// of `[supervisor] learnings` and `[supervisor.learnings_config]`).
#[test]
fn reference_documents_drive_learnings() {
    let sec = section(&reference(), "### Learnings mode tuning");
    let missing = missing_from(
        &sec,
        &[
            "[drive.learnings]",
            "enabled",
            "flush_interval_seconds",
            "broker_publish",
        ],
    );
    assert!(
        missing.is_empty(),
        "the [drive.learnings] subsection must name its fields; missing: {missing:?}"
    );
}

/// Scenario: The configuration reference documents the version-2 tables and
/// the one-unit merge rule.
#[test]
fn reference_documents_the_version_2_tables_and_merge_rule() {
    let doc = reference();
    let coordinated = section(&doc, "## Coordinated mode");
    let missing = missing_from(
        &coordinated,
        &[
            "[orchestrator]",
            "[orchestrator.gates]",
            "[orchestrator.escalation]",
            "[workers]",
            "[workers.tell]",
            "[drive]",
            "[drive.correction]",
            "[drive.conflict]",
            "[drive.learnings]",
            "one unit",
        ],
    );
    assert!(missing.is_empty(), "## Coordinated mode misses {missing:?}");

    let mode = section(&doc, "### `default_mode`");
    let missing = missing_from(
        &mode,
        &["\"coordinated\"", "\"bare\"", "--coordinated", "--bare"],
    );
    assert!(missing.is_empty(), "### `default_mode` misses {missing:?}");

    let version = section(&doc, "### `version`");
    assert!(version.contains("version = 2"), "{version}");

    let merging = section(&doc, "## Merging Rules");
    let missing = missing_from(
        &merging,
        &[
            "default_mode",
            "orchestrator",
            "workers",
            "drive",
            "one unit",
        ],
    );
    assert!(missing.is_empty(), "## Merging Rules misses {missing:?}");
}

/// Scenario: Configuration reference documents governance — all five fields.
#[test]
fn reference_documents_governance_with_all_five_fields() {
    let sec = section(&reference(), "## Governance");
    let missing = missing_from(
        &sec,
        &[
            "[governance]",
            "adr",
            "test_strategy",
            "security",
            "dod",
            "constitution",
        ],
    );
    assert!(
        missing.is_empty(),
        "the [governance] subsection must list all five fields; missing: {missing:?}"
    );
}

/// Requirement *Configuration reference documents every specs type value*: the
/// `[specs]` example names every value `--specs-format` accepts.
#[test]
fn the_specs_example_lists_every_specs_type_value() {
    let doc = reference();
    let line = doc
        .lines()
        .find(|l| l.trim_start().starts_with("# type = ") && l.contains("\"openspec\""))
        .expect("the commented [specs] type example");
    for value in ["openspec", "markdown", "speckit", "superpowers"] {
        assert!(
            line.contains(&format!("\"{value}\"")),
            "missing {value}: {line}"
        );
    }
}

/// Scenario: The configuration reference documents every profile key.
#[test]
fn reference_documents_every_profile_key() {
    let doc = reference();
    let sec = section(&doc, "## Agent profiles");
    let mut needles: Vec<String> = git_paw::config::PROFILE_KEYS
        .iter()
        .map(|k| format!("`{k}`"))
        .collect();
    needles.push("[profiles.<name>]".to_string());
    let refs: Vec<&str> = needles.iter().map(String::as_str).collect();
    let missing = missing_from(&sec, &refs);
    assert!(missing.is_empty(), "## Agent profiles misses {missing:?}");
    let default = section(&doc, "### `default_profile`");
    assert!(default.contains("default_cli"), "{default}");
}
