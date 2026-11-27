//! Docs-parity guards for the `dashboard-usage-view` change: the Dashboard
//! chapter (`broker-dashboard`, "Dashboard chapter reflects the
//! supervisor-as-pane state"), the configuration reference
//! (`core-configuration`, "The dashboard key is documented" and "Stamping a
//! version-1 file keeps its implied dashboard"), the CLI reference and the
//! README feature line.
//!
//! Substance, not prose style, is pinned: each test asserts the facts a
//! reader needs, so rewording a sentence does not break the suite but
//! dropping a fact does.

use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf()
}

fn read(rel: &str) -> String {
    let p = repo_root().join(rel);
    fs::read_to_string(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()))
}

fn chapter() -> String {
    read("docs/src/user-guide/dashboard.md")
}

/// Returns the markdown section introduced by `heading`, up to the next
/// heading at the same or a higher level. Fenced code blocks are skipped
/// when looking for the boundary, since a TOML `# comment` looks like a
/// heading.
fn section(doc: &str, heading: &str) -> String {
    let lines: Vec<&str> = doc.lines().collect();
    let start = lines
        .iter()
        .position(|l| l.trim() == heading)
        .unwrap_or_else(|| panic!("document must contain the heading {heading:?}"));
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

fn assert_contains_all(label: &str, haystack: &str, needles: &[&str]) {
    let missing = missing_from(haystack, needles);
    assert!(missing.is_empty(), "{label}: missing {missing:?}");
}

/// The document's sentences: paragraphs joined across line breaks, then
/// split at sentence ends.
fn sentences(doc: &str) -> Vec<String> {
    doc.split("\n\n")
        .map(|para| para.split_whitespace().collect::<Vec<_>>().join(" "))
        .flat_map(|para| {
            para.split(". ")
                .map(str::to_string)
                .collect::<Vec<String>>()
        })
        .filter(|s| !s.is_empty())
        .collect()
}

/// Every pane index named as `pane <N>` in `text`.
fn pane_indices(text: &str) -> Vec<u32> {
    let lower = text.to_lowercase();
    let mut out = Vec::new();
    let mut rest = lower.as_str();
    while let Some(at) = rest.find("pane ") {
        rest = &rest[at + "pane ".len()..];
        let digits: String = rest
            .trim_start_matches(['*', '`'])
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        if let Ok(n) = digits.parse::<u32>() {
            out.push(n);
        }
    }
    out
}

/// Scenario: Dashboard chapter does not promise a prompt inbox.
#[test]
fn dashboard_chapter_does_not_promise_a_prompt_inbox() {
    let doc = chapter();
    for sentence in sentences(&doc) {
        let lower = sentence.to_lowercase();
        if !(lower.contains("inbox") || lower.contains("questions panel")) {
            continue;
        }
        for promise in [
            "will add",
            "will include",
            "will return",
            "future",
            "upcoming",
            "planned",
            "coming in",
            "later release",
        ] {
            assert!(
                !lower.contains(promise),
                "the chapter must not promise a prompt inbox ({promise:?}): {sentence:?}"
            );
        }
    }
    let flowed = doc.split_whitespace().collect::<Vec<_>>().join(" ");
    assert_contains_all(
        "dashboard chapter",
        &flowed,
        &["no prompt inbox", "no agent roster"],
    );
}

/// Scenario: Dashboard chapter places the dashboard at pane 0 in every mode.
#[test]
fn dashboard_chapter_places_the_dashboard_at_pane_0_in_every_mode() {
    let doc = chapter();
    let mut placed_at_zero = false;
    for sentence in sentences(&doc) {
        if !sentence.to_lowercase().contains("dashboard") {
            continue;
        }
        for n in pane_indices(&sentence) {
            assert_eq!(
                n, 0,
                "a sentence about the dashboard may only name pane 0: {sentence:?}"
            );
            placed_at_zero = true;
        }
    }
    assert!(
        placed_at_zero,
        "the chapter must place the dashboard at pane 0"
    );
    assert_contains_all("dashboard chapter", &doc, &["pane 0 in every mode"]);
}

/// Scenario: Dashboard chapter states how to turn the view on.
#[test]
fn dashboard_chapter_states_how_to_turn_the_view_on() {
    assert_contains_all(
        "dashboard chapter",
        &chapter(),
        &[
            "[dashboard]\nenabled = true",
            "git paw start --coordinated --dashboard",
            "off by default",
            "needs the broker",
            "for agent state, run `git paw status`",
        ],
    );
}

/// Task 7.1: the chapter covers the version-1 implication, the usage panel's
/// rules, the broker log's per-agent collapse and the keys.
#[test]
fn dashboard_chapter_describes_usage_log_and_keys() {
    let doc = chapter();
    assert_contains_all(
        "dashboard chapter: version-1 configs",
        &section(&doc, "## Turning it on"),
        &["version-1 configs keep their dashboard", "version"],
    );
    assert_contains_all(
        "dashboard chapter: usage panel",
        &section(&doc, "## The usage panel"),
        &[
            "unknown is not zero",
            "cost only when the cli reports it",
            "budget_max_tokens",
            "not evaluable",
            "the dashboard only displays the caps",
            "drive loop",
            "exclude your own session",
        ],
    );
    assert_contains_all(
        "dashboard chapter: heartbeat collapse",
        &section(&doc, "### Heartbeat collapsing"),
        &["per agent", "other agents"],
    );
    assert_contains_all(
        "dashboard chapter: controls",
        &section(&doc, "## Controls"),
        &["`Tab`", "`PageUp`", "`Home`", "`l`", "`q`"],
    );
}

/// Scenario: The reference documents the key.
#[test]
fn configuration_reference_documents_dashboard_enabled() {
    let sec = section(&read("docs/src/configuration/README.md"), "## Dashboard");
    assert_contains_all(
        "configuration reference: Dashboard",
        &sec,
        &[
            "| `enabled` | `false` |",
            "needs the broker",
            "git paw start --dashboard",
            "one launch",
        ],
    );
}

/// Scenario: The reference states the stamping rule.
#[test]
fn configuration_reference_states_the_version_1_dashboard_rule() {
    let reference = read("docs/src/configuration/README.md");
    let migration = section(&reference, "## Migrating from `[supervisor]`");
    assert!(
        migration.contains("| Version-1 path | Version-2 path |"),
        "the migration section must hold the migration table"
    );
    let rule = section(&migration, "### Version-1 configs keep their dashboard");
    assert_contains_all(
        "configuration reference: version-1 dashboard rule",
        &rule,
        &[
            "[broker] enabled = true",
            "[dashboard]` table",
            "[dashboard] enabled = true",
            "in memory",
            "git paw init",
            "git paw add-cli",
            "version = 2",
        ],
    );
}

/// Task 7.2: the CLI reference documents `start --dashboard`, the status
/// agent columns, `worktrees[].agent` and `orchestrator_usage`.
#[test]
fn cli_reference_documents_dashboard_flag_and_status_fields() {
    let reference = read("docs/src/cli-reference.md");
    assert_contains_all(
        "cli reference: git paw start",
        &section(&reference, "## `git paw start`"),
        &["--dashboard", "needs the broker", "[broker] enabled"],
    );
    assert_contains_all(
        "cli reference: git paw status",
        &section(&reference, "## `git paw status`"),
        &[
            "| `agent` | object or `null` |",
            "last_seen_seconds",
            "pane_index",
            "orchestrator_usage",
            "unknown_invocations",
            "40s ago, pane 1",
        ],
    );
}

/// Task 7.4: the README names the dashboard as an opt-in usage and event view.
#[test]
fn readme_names_the_opt_in_usage_and_event_view() {
    let readme = read("README.md");
    let line = readme
        .lines()
        .find(|l| l.starts_with("- ") && l.contains("user-guide/dashboard.md"))
        .expect("README must have a feature line linking the Dashboard chapter");
    assert_contains_all(
        "README dashboard line",
        line,
        &["opt-in usage and event view", "user-guide/dashboard.md"],
    );
}
