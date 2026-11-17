//! The known-flake register (`tests/known_flakes.toml`) names only tests that
//! exist (`core-ci-hygiene`).

use std::fs;
use std::path::Path;

use toml::Value;

/// Problems with one register entry's `test` value (`<file>::<fn>`), or
/// `None` when it names a test function in an existing file under the root.
fn stale_entry(root: &Path, test: &str) -> Option<String> {
    let Some((file, func)) = test.rsplit_once("::") else {
        return Some(format!("`{test}` is not `<file>::<fn>`"));
    };
    let Ok(body) = fs::read_to_string(root.join(file)) else {
        return Some(format!("`{test}`: {file} does not exist"));
    };
    let defines = body
        .match_indices(&format!("fn {func}("))
        .any(|(i, _)| i == 0 || !body[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_'));
    (!defines).then(|| format!("`{test}`: {file} has no `fn {func}(`"))
}

#[test]
fn every_registered_test_exists() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let tmp = tempfile::tempdir().expect("tempdir");
    fs::write(
        tmp.path().join("a.rs"),
        "fn kept() {}\nfn not_kept_either() {}\n",
    )
    .unwrap();
    for (test, stale) in [
        ("a.rs::kept", false),
        ("a.rs::renamed", true),
        ("a.rs::either", true),
        ("missing.rs::kept", true),
        ("kept", true),
    ] {
        assert_eq!(
            stale_entry(tmp.path(), test).is_some(),
            stale,
            "entry: {test}"
        );
    }

    let register: toml::Table = toml::from_str(
        &fs::read_to_string(root.join("tests/known_flakes.toml"))
            .expect("read tests/known_flakes.toml"),
    )
    .expect("tests/known_flakes.toml is TOML");
    let entries = register
        .get("flake")
        .and_then(Value::as_array)
        .expect("[[flake]] entries");
    let mut problems = Vec::new();
    for entry in entries {
        let field = |key: &str| entry.get(key).and_then(Value::as_str).unwrap_or_default();
        let test = field("test");
        for key in ["symptom", "first_seen"] {
            if field(key).is_empty() {
                problems.push(format!("`{test}` has no `{key}`"));
            }
        }
        problems.extend(stale_entry(root, test));
    }
    assert!(
        problems.is_empty(),
        "stale or incomplete entries in tests/known_flakes.toml: {problems:#?}"
    );
}
