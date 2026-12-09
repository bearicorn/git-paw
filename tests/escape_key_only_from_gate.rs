//! Source audit (`tmux-orchestration`, *The launch gate dismisses a
//! provider's start-up notice*): only the launch gate sends `Escape`. In some
//! CLIs Esc also interrupts a running turn, so no other code may send it.
//!
//! In production code, `Key::Escape` may appear only where the key is named
//! (the tmux mapping and the fixture reading's key word) or declared as
//! provider data, and a notice's dismiss key may be read only by the gate.

#[path = "helpers/source_scan.rs"]
mod source_scan;

use std::path::{Path, PathBuf};

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read src").flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Every `(file, line)` of production code under `src/` containing `needle`.
fn production_hits(needle: &str) -> Vec<(String, usize)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    rust_files(&root.join("src"), &mut files);
    let mut hits = Vec::new();
    for file in files {
        let rel = file.strip_prefix(root).unwrap().display().to_string();
        if rel.ends_with("tests.rs") || rel.contains("/tests/") || rel.ends_with("_tests.rs") {
            continue;
        }
        let code = source_scan::production_code(&std::fs::read_to_string(&file).unwrap());
        for (i, line) in code.lines().enumerate() {
            if line.contains(needle) {
                hits.push((rel.clone(), i + 1));
            }
        }
    }
    hits
}

#[test]
fn only_the_gate_sends_escape() {
    let allowed = [
        "src/terminal/tmux.rs",
        "src/surface_reading.rs",
        "src/agent_cli/mod.rs",
    ];
    let stray: Vec<_> = production_hits("Key::Escape")
        .into_iter()
        .filter(|(f, _)| !allowed.contains(&f.as_str()))
        .collect();
    assert!(
        stray.is_empty(),
        "`Key::Escape` outside its mapping and data: {stray:?}"
    );

    let dismiss_readers: Vec<_> = production_hits(".dismiss")
        .into_iter()
        .filter(|(f, _)| f != "src/tmux/readiness.rs")
        .collect();
    assert!(
        dismiss_readers.is_empty(),
        "a notice's dismiss key is read outside the launch gate: {dismiss_readers:?}"
    );
}
