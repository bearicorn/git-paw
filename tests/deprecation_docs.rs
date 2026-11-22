//! Doc guards for the `core-deprecation` and `core-configuration` changes of
//! the supervisor vocabulary split.
//!
//! - *The CLI reference lists every deprecation*: the Deprecations section of
//!   `docs/src/cli-reference.md` carries one row per
//!   [`git_paw::deprecation::registry`] entry, with its kind, deprecating
//!   release, replacement ("no effect" for a no-effect entry) and removal
//!   release ("read through migration" when it has none).
//! - *The migration table matches the step*: the "Migrating from
//!   `[supervisor]`" table in `docs/src/configuration/README.md` lists exactly
//!   the rows of [`git_paw::config::migrate::V1_TO_V2`].

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use git_paw::config::migrate::{KeyTarget, V1_TO_V2};
use git_paw::deprecation::{Replacement, registry};

const NO_EFFECT: &str = "no effect";
const READ_THROUGH_MIGRATION: &str = "read through migration";
const DROPPED: &str = "dropped — deprecated 0.17.0, no effect";

fn read(rel: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(rel);
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

/// The body of the section introduced by the exact heading line `heading`,
/// up to the next heading of the same or a higher level outside a fence.
fn section<'a>(doc: &'a str, heading: &str) -> &'a str {
    let start = doc
        .find(&format!("\n{heading}\n"))
        .unwrap_or_else(|| panic!("missing heading {heading:?}"))
        + 1;
    let level = heading.len() - heading.trim_start_matches('#').len();
    let mut in_fence = false;
    let mut offset = start + heading.len() + 1;
    for line in doc[offset..].split_inclusive('\n') {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
        }
        let hashes = line.len() - line.trim_start_matches('#').len();
        if !in_fence && hashes > 0 && hashes <= level && line[hashes..].starts_with(' ') {
            break;
        }
        offset += line.len();
    }
    &doc[start..offset]
}

/// The data rows of the first Markdown table in `text`, as trimmed cells with
/// backticks removed.
fn table_rows(text: &str) -> Vec<Vec<String>> {
    text.lines()
        .skip_while(|l| !l.starts_with('|'))
        .take_while(|l| l.starts_with('|'))
        .skip(2)
        .map(|l| {
            l.trim()
                .trim_matches('|')
                .split('|')
                .map(|c| c.trim().replace('`', ""))
                .collect()
        })
        .collect()
}

#[test]
fn cli_reference_deprecations_section_lists_every_registry_entry() {
    let doc = read("docs/src/cli-reference.md");
    let rows = table_rows(section(&doc, "## Deprecations"));
    let by_item: BTreeMap<&str, &Vec<String>> = rows.iter().map(|r| (r[0].as_str(), r)).collect();
    assert_eq!(by_item.len(), rows.len(), "an item is listed twice");

    for dep in registry() {
        let row = by_item
            .get(dep.item)
            .unwrap_or_else(|| panic!("Deprecations section misses {:?}", dep.item));
        let replacement = match dep.replacement {
            Replacement::Use(new) => new,
            Replacement::NoEffect => NO_EFFECT,
        };
        let expected = [
            dep.item,
            dep.kind.label(),
            dep.since,
            replacement,
            dep.removed_in.unwrap_or(READ_THROUGH_MIGRATION),
        ];
        assert_eq!(row.as_slice(), expected, "row for {:?}", dep.item);
    }
    assert_eq!(
        rows.len(),
        registry().len(),
        "the Deprecations section lists an item the registry does not"
    );
}

#[test]
fn configuration_reference_migration_table_equals_the_mapping() {
    let doc = read("docs/src/configuration/README.md");
    let documented: Vec<(String, String)> =
        table_rows(section(&doc, "## Migrating from `[supervisor]`"))
            .into_iter()
            .map(|r| (r[0].clone(), r[1].clone()))
            .collect();
    let expected: Vec<(String, String)> = V1_TO_V2
        .iter()
        .map(|m| {
            let to = match m.to {
                KeyTarget::Moved(path) => path.to_string(),
                KeyTarget::Dropped => DROPPED.to_string(),
            };
            (m.from.to_string(), to)
        })
        .collect();
    assert_eq!(documented, expected);
}
