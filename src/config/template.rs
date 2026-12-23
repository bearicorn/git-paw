//! Argument-list templates: placeholders such as `{branch}` are filled inside
//! each argument, so task text and names are never pasted into a shell line.

use std::collections::BTreeMap;
use std::path::Path;

/// Values for placeholders, by name without braces.
pub type Vars = BTreeMap<&'static str, String>;

/// The placeholders found in a text, without braces.
pub fn placeholders(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find('{') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else { break };
        let name = &after[..end];
        if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            out.push(name.to_string());
        }
        rest = &after[end + 1..];
    }
    out
}

/// Fills every placeholder in `text` that `vars` names; others stay as they
/// are. Returns the names that had no value.
pub fn fill(text: &str, vars: &Vars) -> (String, Vec<String>) {
    let mut out = text.to_string();
    let mut missing = Vec::new();
    for name in placeholders(text) {
        match vars.get(name.as_str()) {
            Some(v) => out = out.replace(&format!("{{{name}}}"), v),
            None => missing.push(name),
        }
    }
    (out, missing)
}

/// Expands an argument list. A relative program path with a `/` resolves
/// against the main checkout, so it works from any worktree.
pub fn expand(argv: &[String], vars: &Vars, main_checkout: &Path) -> (Vec<String>, Vec<String>) {
    let mut missing = Vec::new();
    let mut out: Vec<String> = argv
        .iter()
        .map(|a| {
            let (v, m) = fill(a, vars);
            missing.extend(m);
            v
        })
        .collect();
    if let Some(first) = out.first_mut()
        && first.contains('/')
        && !first.starts_with('/')
    {
        *first = main_checkout
            .join(first.trim_start_matches("./"))
            .to_string_lossy()
            .into_owned();
    }
    (out, missing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_placeholders_inside_one_argument() {
        let mut vars = Vars::new();
        vars.insert("branch", "feat/x y".into());
        let (out, missing) = expand(
            &["gh".into(), "--head={branch}".into(), "{target}".into()],
            &vars,
            Path::new("/r"),
        );
        assert_eq!(out, vec!["gh", "--head=feat/x y", "{target}"]);
        assert_eq!(missing, vec!["target"]);
    }

    #[test]
    fn relative_programs_resolve_from_the_main_checkout() {
        let (out, _) = expand(
            &["./scripts/wt-db".into(), "create".into()],
            &Vars::new(),
            Path::new("/r"),
        );
        assert_eq!(out[0], "/r/scripts/wt-db");
        let (out, _) = expand(&["just".into()], &Vars::new(), Path::new("/r"));
        assert_eq!(out[0], "just");
    }

    #[test]
    fn finds_placeholders_but_not_json_or_jq() {
        assert_eq!(placeholders("a {x} b {y_z}"), vec!["x", "y_z"]);
        assert!(placeholders("[.[] | {state: .state}]").is_empty());
    }
}
