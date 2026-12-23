//! What became of each key of a config from git-paw v0.23.0 or earlier: one
//! table, `presets/v2-keys.toml`, for `init`, `config check` and the
//! migration page.

use toml::Value;

/// Each old key and what became of it, those with a place now first.
pub fn keys() -> Vec<(String, String)> {
    let table: Value = toml::from_str(include_str!("../../presets/v2-keys.toml"))
        .unwrap_or_else(|_| Value::from(0));
    ["now", "later", "gone"]
        .iter()
        .filter_map(|s| table.get(s)?.as_table())
        .flatten()
        .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
        .collect()
}

/// The entry for a setting: its own, or its nearest section's.
fn entry<'a>(keys: &'a [(String, String)], key: &str) -> Option<&'a (String, String)> {
    let holds = |k: &str| {
        key.strip_prefix(k)
            .is_some_and(|r| r.is_empty() || r.starts_with('.'))
    };
    keys.iter()
        .filter(|(k, _)| holds(k))
        .max_by_key(|(k, _)| k.len())
}

/// What became of one key, if v0.23.0 had it.
pub fn went(key: &str) -> Option<String> {
    entry(&keys(), key).map(|(_, text)| text.clone())
}

/// The dotted name of every setting in a file.
fn settings(prefix: &str, v: &Value, out: &mut Vec<String>) {
    let Value::Table(t) = v else {
        out.push(prefix.trim_end_matches('.').to_string());
        return;
    };
    for (k, v) in t {
        settings(&format!("{prefix}{k}."), v, out);
    }
}

/// What to do about each setting of an old file: a line per entry of the
/// table that the file uses.
pub fn carry_over(old: &Value) -> Vec<String> {
    let (keys, mut used) = (keys(), Vec::new());
    settings("", old, &mut used);
    used.retain(|k| k != "version");
    let mut lines: Vec<String> = keys
        .iter()
        .filter(|e| used.iter().any(|s| entry(&keys, s) == Some(e)))
        .map(|(k, text)| format!("{k} -> {text}"))
        .collect();
    let unknown = used.iter().filter(|k| entry(&keys, k).is_none());
    lines.extend(unknown.map(|k| format!("{k} -> not a key of v0.23.0")));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_setting_says_where_it_went() {
        let old = r#"
default_cli = "claude"
typo = 1
[finish]
strategy = "merge-commit"
[supervisor]
test_command = "just test"
agent_approval = "auto"
[worktree.shared_deps]
links = [".yarn/cache"]
"#;
        let said = carry_over(&toml::from_str(old).unwrap());
        assert_eq!(said.len(), 6, "{said:#?}");
        for (key, went) in [
            ("worktree.shared_deps", "[worktree] shared"),
            ("supervisor.test_command", "[verify.checks]"),
            ("finish", "waits for v0.25.x"),
            ("default_cli", "[roles]"),
            ("supervisor ", "[roles]"),
            ("typo", "not a key"),
        ] {
            assert!(
                said.iter().any(|l| l.starts_with(key) && l.contains(went)),
                "{key}: {said:#?}"
            );
        }
    }
}
