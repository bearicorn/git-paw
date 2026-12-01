//! Docs guard for `session-logging`, "Session-logging documentation states
//! the privacy posture": the user guide's Privacy section names every fact a
//! reader needs about what a session record holds and how it is protected.
//!
//! Substance, not wording, is pinned: each fact is a keyword set, so
//! rewording a sentence does not break the test but dropping a fact does.

use std::path::Path;

/// The `## Privacy` section of the session-logging chapter, lower-cased.
fn privacy_section() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/src/user-guide/session-logging.md");
    let doc = std::fs::read_to_string(&path).expect("session-logging chapter exists");
    let start = doc
        .find("\n## Privacy")
        .expect("the chapter has a `## Privacy` section");
    let rest = &doc[start + 1..];
    let end = rest[3..].find("\n## ").map_or(rest.len(), |i| i + 3);
    rest[..end].to_lowercase()
}

#[test]
fn privacy_section_present() {
    let section = privacy_section();
    for (fact, keywords) in [
        ("records may contain secrets", &["secret"][..]),
        (
            "records are owner-only",
            &["owner-only", "0700", "0600"][..],
        ),
        (
            "records are gitignored",
            &["git paw init", ".gitignore"][..],
        ),
        ("records are never transmitted", &["never transmit"][..]),
        ("retention bounds records", &["retain_sessions"][..]),
        ("terminal capture can be off", &["capture_terminal"][..]),
    ] {
        for keyword in keywords {
            assert!(
                section.contains(keyword),
                "Privacy section must state that {fact} (missing {keyword:?}):\n{section}"
            );
        }
    }
}
