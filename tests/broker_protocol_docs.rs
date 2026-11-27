//! The broker protocol reference (`docs/src/user-guide/coordination.md`)
//! documents the wire contract (`broker-protocol`, `code-architecture`).

use std::path::Path;

fn chapter() -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/src/user-guide/coordination.md"),
    )
    .expect("read the coordination chapter")
}

/// The text of the `## <title>` section, up to the next `## ` heading.
fn section(doc: &str, title: &str) -> String {
    let start = doc
        .find(&format!("\n## {title}\n"))
        .unwrap_or_else(|| panic!("no `## {title}` section"));
    let rest = &doc[start + 1..];
    let end = rest[3..].find("\n## ").map_or(rest.len(), |i| i + 3);
    rest[..end].to_string()
}

#[test]
fn broker_log_is_documented_as_diagnostic_and_points_to_get_log() {
    let audit = section(&chapter(), "Audit Trail");
    assert!(audit.contains("diagnostic log"), "{audit}");
    assert!(audit.contains("not a stable contract"), "{audit}");
    assert!(audit.contains("`GET /log`"), "{audit}");
}

#[test]
fn the_reference_names_the_protocol_schema_version_and_twelve_types() {
    let doc = chapter();
    let status = section(&doc, "Checking Overall Status");
    for endpoint in ["`GET /status`", "`GET /log`", "`GET /messages/<agent_id>`"] {
        assert!(status.contains(endpoint), "{endpoint} in:\n{status}");
    }
    assert!(status.contains("\"schema_version\": 1"), "{status}");
    assert!(
        status.contains("`version`"),
        "distinct from version:\n{status}"
    );

    let types = section(&doc, "Message Types");
    for ty in [
        "agent.status",
        "agent.artifact",
        "agent.blocked",
        "agent.verified",
        "agent.feedback",
        "agent.answer",
        "agent.question",
        "agent.intent",
        "agent.advanced-main",
        "agent.learning",
        "orchestrator.verify-now",
        "orchestrator.freeze",
    ] {
        assert!(types.contains(&format!("`{ty}`")), "{ty}");
    }
    assert!(types.contains("twelve"), "{types}");
}
