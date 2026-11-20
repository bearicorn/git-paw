//! Standing guard for `code-architecture` "Serialized contracts are wire
//! types separate from the domain model": no model type behind a contract
//! edge derives or implements `Serialize` / `Deserialize`. Its serialized
//! form belongs to the edge's wire module.

#[path = "helpers/source_scan.rs"]
mod source_scan;

use std::path::Path;

/// `(source file, model types defined there)` for every contract edge.
const MODEL_TYPES: &[(&str, &[&str])] = &[
    ("src/session.rs", &["Session", "WorktreeEntry"]),
    ("src/config/mod.rs", &["PawConfig"]),
    (
        "src/broker/messages.rs",
        &[
            "BrokerMessage",
            "StatusPayload",
            "ArtifactPayload",
            "BlockedPayload",
            "VerifiedPayload",
            "QuestionPayload",
            "Region",
            "FileIntent",
            "IntentPayload",
            "FeedbackPayload",
            "AnswerPayload",
            "AdvancedMainPayload",
            "LearningPayload",
        ],
    ),
    ("src/supervisor/manual_approvals.rs", &["ManualApproval"]),
];

/// The attribute lines directly above `pub struct name` / `pub enum name`,
/// or `None` when the file does not define the type.
fn attributes_of(code: &str, name: &str) -> Option<Vec<String>> {
    let lines: Vec<&str> = code.lines().collect();
    let def = lines.iter().position(|l| {
        let l = l.trim_start();
        [format!("pub struct {name} "), format!("pub enum {name} ")]
            .iter()
            .any(|p| l.starts_with(p.as_str()) || l == p.trim_end())
            || l.starts_with(&format!("pub struct {name}{{"))
    })?;
    Some(
        lines[..def]
            .iter()
            .rev()
            .map(|l| l.trim())
            .take_while(|l| l.starts_with("#[") || l.is_empty() || l.ends_with(")]"))
            .map(str::to_string)
            .collect(),
    )
}

#[test]
fn model_types_behind_a_contract_edge_carry_no_serde() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut offenders = Vec::new();
    for (file, types) in MODEL_TYPES {
        let source =
            std::fs::read_to_string(root.join(file)).unwrap_or_else(|e| panic!("read {file}: {e}"));
        let code = source_scan::production_code(&source);
        for name in *types {
            let attrs = attributes_of(&code, name)
                .unwrap_or_else(|| panic!("{file} no longer defines {name}; update this guard"));
            if attrs.iter().any(|a| {
                a.contains("Serialize") || a.contains("Deserialize") || a.contains("serde(")
            }) {
                offenders.push(format!("{file}: {name} derives serde: {attrs:?}"));
            }
            for imp in [
                format!("Serialize for {name} "),
                format!("Deserialize<'de> for {name} "),
            ] {
                if code.contains(&imp) {
                    offenders.push(format!("{file}: {name} implements {imp}"));
                }
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "model types must not carry serde; move the format into the edge's wire module:\n{}",
        offenders.join("\n")
    );
}

#[test]
fn the_guard_sees_a_derive() {
    let code = "#[derive(Debug, Serialize)]\n#[serde(rename_all = \"lowercase\")]\npub enum Session {\n}\n";
    let attrs = attributes_of(code, "Session").unwrap();
    assert!(attrs.iter().any(|a| a.contains("Serialize")), "{attrs:?}");
}
