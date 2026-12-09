//! Guard: the Supported AI CLIs lists must match `src/detect.rs`'s roster.
//!
//! The README's one-line Supported CLIs list and the mdBook
//! `docs/src/supported-clis.md` table can drift from the roster: a missing
//! binary under-advertises support, and one left after removal promises
//! detection that no longer happens (as the `cursor` → `cursor-agent` move
//! would have). The guard checks both directions for both lists.

use std::collections::BTreeSet;
use std::path::Path;

/// Parses the backticked binary cells out of the one markdown table in
/// `content` whose header row has a `Binary` column.
///
/// Only that column is read, so backticks appearing anywhere else in the
/// document's prose cannot be mistaken for an advertised binary. The table is
/// located by its header text rather than by line number so the surrounding
/// page can be re-organised freely.
fn binary_column(label: &str, content: &str) -> BTreeSet<String> {
    let lines: Vec<&str> = content.lines().collect();

    let mut header_rows = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if !trimmed.starts_with('|') {
            continue;
        }
        if let Some(col) = cells(trimmed)
            .iter()
            .position(|c| c.eq_ignore_ascii_case("binary"))
        {
            header_rows.push((idx, col));
        }
    }

    assert_eq!(
        header_rows.len(),
        1,
        "{label}: expected exactly one markdown table with a `Binary` header \
         column, found {}. Adjust this guard if the page gained another.",
        header_rows.len()
    );
    let (header_idx, col) = header_rows[0];

    // The row directly under the header is the `|---|---|` separator.
    let separator = lines.get(header_idx + 1).map_or("", |l| l.trim());
    assert!(
        separator.starts_with('|') && separator.contains("---"),
        "{label}: the row after the `Binary` header should be the table \
         separator, got {separator:?}"
    );

    let mut binaries = BTreeSet::new();
    for line in lines.iter().skip(header_idx + 2) {
        let trimmed = line.trim();
        if !trimmed.starts_with('|') {
            break; // end of the table
        }
        let row = cells(trimmed);
        let Some(cell) = row.get(col) else {
            continue;
        };
        let binary = cell.trim().trim_matches('`').trim();
        assert!(
            !binary.is_empty(),
            "{label}: empty binary cell in the Supported AI CLIs table row {trimmed:?}"
        );
        binaries.insert(binary.to_string());
    }

    assert!(
        !binaries.is_empty(),
        "{label}: parsed no binaries out of the Supported AI CLIs table"
    );
    binaries
}

/// The `` `<binary>` `` code spans on the first non-empty line after
/// `## Supported CLIs`. Only that line is read, so code spans elsewhere in
/// the README cannot count as advertised binaries.
fn readme_cli_line(content: &str) -> BTreeSet<String> {
    let mut lines = content.lines();
    assert!(
        lines.by_ref().any(|l| l.trim() == "## Supported CLIs"),
        "README.md: expected a `## Supported CLIs` section"
    );
    let line = lines
        .find(|l| !l.trim().is_empty())
        .expect("README.md: the Supported CLIs section is empty");

    let binaries: BTreeSet<String> = line
        .split('`')
        .skip(1)
        .step_by(2)
        .map(|span| span.trim().to_string())
        .collect();
    assert!(
        !binaries.is_empty(),
        "README.md: parsed no binary code spans from the Supported CLIs line {line:?}"
    );
    binaries
}

/// Splits one markdown table row into its trimmed cells.
fn cells(row: &str) -> Vec<String> {
    row.trim()
        .trim_matches('|')
        .split('|')
        .map(|c| c.trim().to_string())
        .collect()
}

#[test]
fn readme_and_book_tables_match_known_cli_roster() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let roster: BTreeSet<String> = git_paw::detect::known_cli_names()
        .iter()
        .map(|n| (*n).to_string())
        .collect();

    assert!(
        roster.contains("cursor-agent"),
        "the known-CLI roster should carry Cursor's agent CLI as `cursor-agent`"
    );

    let read = |rel: &str| {
        let path = root.join(rel);
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
    };
    let lists = [
        ("README.md", readme_cli_line(&read("README.md"))),
        (
            "docs/src/supported-clis.md",
            binary_column(
                "docs/src/supported-clis.md",
                &read("docs/src/supported-clis.md"),
            ),
        ),
    ];

    for (label, listed) in lists {
        let missing: Vec<&String> = roster.difference(&listed).collect();
        assert!(
            missing.is_empty(),
            "{label}: the Supported AI CLIs table is missing a row for these \
             binaries from src/detect.rs's known-CLI roster: {missing:?}"
        );

        let extra: Vec<&String> = listed.difference(&roster).collect();
        assert!(
            extra.is_empty(),
            "{label}: the Supported AI CLIs table lists these binaries, which \
             src/detect.rs's known-CLI roster does not auto-detect: {extra:?}"
        );

        assert!(
            !listed.contains("cursor"),
            "{label}: `cursor` is the Cursor editor launcher and is no longer \
             auto-detected — the table should name `cursor-agent` instead"
        );
    }
}

/// The docs page's matrix rows, keyed by binary: `(tier, verified version,
/// verified on)` as written.
fn matrix_rows(content: &str) -> std::collections::BTreeMap<String, [String; 3]> {
    let mut lines = content.lines().skip_while(|l| !l.contains("| Binary |"));
    let header = cells(lines.next().expect("matrix header").trim());
    let col = |name: &str| {
        header
            .iter()
            .position(|c| c.eq_ignore_ascii_case(name))
            .unwrap_or_else(|| panic!("matrix has no `{name}` column"))
    };
    let (b, t, v, d) = (
        col("Binary"),
        col("Tier"),
        col("Verified version"),
        col("Verified on"),
    );
    lines
        .skip(1)
        .take_while(|l| l.trim().starts_with('|'))
        .map(|l| {
            let row = cells(l.trim());
            (
                row[b].trim_matches('`').to_string(),
                [row[t].clone(), row[v].clone(), row[d].clone()],
            )
        })
        .collect()
}

/// What the docs page must say for `row`.
fn expected_cells(row: &git_paw::agent_cli::SupportRow) -> [String; 3] {
    let tier = git_paw::agent_cli::derive_tier(row).map_or_else(
        || {
            if row.verified_version.is_some() {
                "below launch-only"
            } else {
                "unaudited"
            }
        },
        git_paw::agent_cli::Tier::word,
    );
    [
        tier.to_string(),
        row.verified_version.unwrap_or("—").to_string(),
        row.verified_on.unwrap_or("—").to_string(),
    ]
}

/// Spec scenarios *A wrong tier on the docs page fails* and *A binary
/// missing from either side fails*: the page's matrix states each roster
/// row's derived tier, version and date, for exactly the roster's binaries.
#[test]
fn docs_matrix_matches_the_roster_rows() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let page = std::fs::read_to_string(root.join("docs/src/supported-clis.md")).unwrap();
    let failures = matrix_failures(
        &page,
        git_paw::agent_cli::ROSTER
            .iter()
            .map(|e| (e.name, e.support)),
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn matrix_failures<'a>(
    page: &str,
    roster: impl Iterator<Item = (&'a str, git_paw::agent_cli::SupportRow)>,
) -> Vec<String> {
    let mut documented = matrix_rows(page);
    let mut failures = Vec::new();
    for (name, row) in roster {
        match documented.remove(name) {
            None => failures.push(format!("`{name}` is in the roster but not the docs matrix")),
            Some(cells) if cells != expected_cells(&row) => failures.push(format!(
                "`{name}`: docs say {cells:?}, the roster derives {:?}",
                expected_cells(&row)
            )),
            Some(_) => {}
        }
    }
    failures.extend(
        documented
            .into_keys()
            .map(|name| format!("`{name}` is in the docs matrix but not the roster")),
    );
    failures
}

#[test]
fn a_wrong_tier_or_missing_binary_on_the_docs_page_fails() {
    use git_paw::agent_cli::{StepStatus, SupportRow};
    let page = "| CLI | Binary | Tier | Verified version | Verified on |\n|---|---|---|---|---|\n\
                | Tool | `tool` | first-class | 1.0 | 2026-12-01 |\n\
                | Gone | `gone` | unaudited | — | — |\n";
    let mut steps = [StepStatus::Verified; 12];
    steps[11] = StepStatus::Unverified;
    let row = SupportRow {
        verified_version: Some("1.0"),
        verified_on: Some("2026-12-01"),
        steps,
        ..SupportRow::UNAUDITED
    };
    let failures = matrix_failures(
        page,
        [("tool", row), ("new", SupportRow::UNAUDITED)].into_iter(),
    );
    assert_eq!(failures.len(), 3, "{failures:?}");
    let has = |needle: &str| failures.iter().any(|f| f.contains(needle));
    assert!(
        has("`tool`: docs say") && has("launch-only"),
        "{failures:?}"
    );
    assert!(has("`new` is in the roster but not the docs matrix"));
    assert!(has("`gone` is in the docs matrix but not the roster"));
}
