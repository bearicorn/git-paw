//! Standing guard: every `config.toml` key a bundled helper script reads is
//! listed in the configuration reference's script-read key list.
//!
//! Those keys are a contract — renaming one needs a schema version bump and a
//! script change in the same release — so a script that starts reading a new
//! key must document it, and this test fails until it does.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use regex::Regex;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf()
}

/// The bundled scripts under `assets/agent-skills/*/scripts/`.
fn bundled_scripts() -> Vec<PathBuf> {
    let skills = repo_root().join("assets/agent-skills");
    let mut out = Vec::new();
    for skill in fs::read_dir(&skills).expect("read assets/agent-skills") {
        let scripts = skill.expect("dir entry").path().join("scripts");
        let Ok(entries) = fs::read_dir(&scripts) else {
            continue;
        };
        for entry in entries {
            let path = entry.expect("dir entry").path();
            if path.extension().is_some_and(|e| e == "sh") {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// Embedded Python blocks that load `config.toml` through `tomllib`.
fn toml_reading_blocks(script: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut current: Option<Vec<&str>> = None;
    for line in script.lines() {
        match current.as_mut() {
            None if line.contains("<<'PY'") => current = Some(Vec::new()),
            None => {}
            Some(block) if line.trim_start().starts_with("PY") => {
                let text = block.join("\n");
                if text.contains("tomllib.load(") {
                    blocks.push(text);
                }
                current = None;
            }
            Some(block) => block.push(line),
        }
    }
    blocks
}

/// Collects the keys a script reads, as `[section] key` or a bare top-level
/// `key`.
fn keys_read(script: &str) -> BTreeSet<String> {
    // A table read: `broker = data.get("broker", {})`.
    let section_var = Regex::new(r#"(\w+)\s*=\s*data\.get\("(\w+)",\s*\{\}\)"#).unwrap();
    let top_level = Regex::new(r#"data\.get\("(\w+)""#).unwrap();
    let field_get = Regex::new(r#"(\w+)\.get\("(\w+)""#).unwrap();
    // `read_config_value <dotted.path> [<version-1 dotted.path>]` reads one key
    // through the shared reader, each argument a literal dotted path.
    let read_value = Regex::new(r"read_config_value\s+([\w.]+)(?:\s+([\w.]+))?").unwrap();
    // `discover_drive_int <field> <v1_field> <default>` reads `[drive] <field>`
    // with the version-1 `[supervisor] <v1_field>` fallback.
    let drive_int = Regex::new(r"discover_drive_int\s+(\w+)\s+(\w+)").unwrap();

    let mut keys = BTreeSet::new();
    for block in toml_reading_blocks(script) {
        let sections: Vec<(String, String)> = section_var
            .captures_iter(&block)
            .map(|c| (c[1].to_string(), c[2].to_string()))
            .collect();
        for c in top_level.captures_iter(&block) {
            if !sections.iter().any(|(_, s)| s == &c[1]) {
                keys.insert(c[1].to_string());
            }
        }
        for c in field_get.captures_iter(&block) {
            if let Some((_, section)) = sections.iter().find(|(var, _)| var == &c[1]) {
                keys.insert(format!("[{section}] {}", &c[2]));
            }
        }
    }
    for c in read_value.captures_iter(script) {
        for dotted in [c.get(1), c.get(2)].into_iter().flatten() {
            if let Some((table, key)) = dotted.as_str().rsplit_once('.') {
                keys.insert(format!("[{table}] {key}"));
            }
        }
    }
    for c in drive_int.captures_iter(script) {
        if &c[1] != "field" {
            keys.insert(format!("[drive] {}", &c[1]));
            keys.insert(format!("[supervisor] {}", &c[2]));
        }
    }
    keys
}

/// The configuration reference's `### Script-read keys` section.
fn script_read_section() -> String {
    let path = repo_root().join("docs/src/configuration/README.md");
    let doc = fs::read_to_string(&path).expect("read configuration reference");
    let start = doc
        .find("### Script-read keys")
        .expect("configuration reference must have a `### Script-read keys` section");
    let rest = &doc[start + 3..];
    let end = rest.find("\n#").map_or(rest.len(), |i| i + 1);
    rest[..end].to_string()
}

#[test]
fn every_script_read_config_key_is_documented() {
    let section = script_read_section();
    let mut all = BTreeSet::new();
    for script in bundled_scripts() {
        let text = fs::read_to_string(&script).expect("read script");
        all.extend(keys_read(&text));
    }
    assert!(
        all.contains("[broker] port")
            && all.contains("docs_base_url")
            && all.contains("[orchestrator.gates] test_command")
            && all.contains("[drive] blocked_on_orchestrator_window_seconds")
            && all.contains("[supervisor] blocked_on_supervisor_window_seconds"),
        "the key collector must find the known script reads; found {all:?}"
    );
    let missing: Vec<&String> = all
        .iter()
        .filter(|k| !section.contains(&format!("`{k}`")))
        .collect();
    assert!(
        missing.is_empty(),
        "bundled scripts read config keys the configuration reference does not list \
         under `### Script-read keys`: {missing:?}"
    );
}
