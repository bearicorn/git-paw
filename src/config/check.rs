//! What is wrong with one config file: unknown keys, unknown placeholders,
//! commands written as one string, values out of range, and sections a later
//! release reads.

use serde::Serialize;
use toml::Value;

use super::template::placeholders;

/// How serious a finding is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    /// The file can't be used.
    Error,
    /// The file works, but probably not as meant; `--strict` fails on it.
    Warning,
    /// For information only.
    Note,
}

/// One thing `config check` reports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Finding {
    /// How serious it is.
    pub level: Level,
    /// The dotted key it is about.
    pub key: String,
    /// What is wrong and what to write instead.
    pub message: String,
}

/// Sections a later release reads, and which.
const LATER: &[(&str, &str)] = &[
    ("agents", "v0.25.0"),
    ("roles", "v0.25.0"),
    ("tasks", "v0.25.0"),
    ("review", "v0.25.0"),
    ("limits", "v0.25.0"),
    ("notify", "v0.25.0"),
    ("display", "v0.25.x"),
    ("mcp", "v0.25.x"),
];

/// Every key v0.24.0 reads, with the placeholders its commands may use; `*`
/// stands for any name and `=` marks an argument list.
const KEYS: &[(&str, &[&str])] = &[
    ("version", &[]),
    ("clone", &[]),
    ("branches.*.name", &["name"]),
    ("branches.*.base", &[]),
    ("branches.*.land", &[]),
    ("branches.*.gate", &[]),
    ("branches.*.worker", &[]),
    ("branches.*.reviewer", &[]),
    ("worktree.location", &["repo", "id"]),
    ("worktree.env.copy", &[]),
    ("worktree.shared", &[]),
    ("worktree.ports.vars", &[]),
    ("worktree.ports.base", &[]),
    ("worktree.ports.stride", &[]),
    (
        "=worktree.hooks.on_create",
        &["worktree", "branch", "id", "purpose"],
    ),
    (
        "=worktree.hooks.on_remove",
        &["worktree", "branch", "id", "purpose"],
    ),
    ("verify.quick", &[]),
    ("verify.gate", &[]),
    ("verify.timeout", &[]),
    ("=verify.setup", &["target", "base", "name"]),
    ("verify.setup_on", &[]),
    ("=verify.checks.*", &["target", "base", "name"]),
    ("land.mode", &[]),
    ("land.ticks", &[]),
    ("land.strategy", &[]),
    ("land.remote", &[]),
    ("land.host", &[]),
    ("=land.request", &["branch", "target"]),
    ("=land.state", &["branch", "target"]),
    ("=land.retarget", &["branch", "target"]),
    ("=land.login", &[]),
    ("land.checks", &[]),
    ("land.delete_remote", &[]),
    ("guards.provisioned", &[]),
    ("guards.push", &[]),
    ("guards.branch", &[]),
    ("guards.hooks", &[]),
];

/// v0.23.0 spellings of placeholders, and what they are now.
const OLD_PLACEHOLDERS: &[(&str, &str)] = &[("worktree_id", "id")];

fn key_matches(pattern: &str, key: &str) -> bool {
    let p: Vec<&str> = pattern.trim_start_matches('=').split('.').collect();
    let k: Vec<&str> = key.split('.').collect();
    p.len() == k.len() && p.iter().zip(&k).all(|(a, b)| *a == "*" || a == b)
}

fn spec_for(key: &str) -> Option<(bool, &'static [&'static str])> {
    KEYS.iter()
        .find(|(p, _)| key_matches(p, key))
        .map(|(p, ph)| (p.starts_with('='), *ph))
}

/// Whether `key` is a section that holds more keys.
fn is_section_prefix(key: &str) -> bool {
    KEYS.iter().any(|(p, _)| {
        let p = p.trim_start_matches('=');
        let pp: Vec<&str> = p.split('.').collect();
        let kk: Vec<&str> = key.split('.').collect();
        pp.len() > kk.len() && pp.iter().zip(&kk).all(|(a, b)| *a == "*" || a == b)
    })
}

fn walk(prefix: &str, value: &Value, out: &mut Vec<Finding>) {
    let Value::Table(t) = value else { return };
    for (k, v) in t {
        let key = if prefix.is_empty() {
            k.clone()
        } else {
            format!("{prefix}.{k}")
        };
        if prefix.is_empty()
            && let Some((_, rel)) = LATER.iter().find(|(s, _)| s == k)
        {
            out.push(Finding {
                level: Level::Note,
                key: key.clone(),
                message: format!("[{k}] is read from {rel}; this release ignores it"),
            });
            continue;
        }
        if let Some((is_cmd, allowed)) = spec_for(&key) {
            check_value(&key, v, is_cmd, allowed, out);
        } else if v.is_table() && is_section_prefix(&key) {
            walk(&key, v, out);
        } else {
            out.push(Finding {
                level: Level::Warning,
                key: key.clone(),
                message: format!(
                    "unknown key `{key}`: a misspelled key switches a setting off without a word"
                ),
            });
        }
    }
}

fn check_value(key: &str, v: &Value, is_cmd: bool, allowed: &[&str], out: &mut Vec<Finding>) {
    if is_cmd && let Value::String(s) = v {
        out.push(Finding {
                level: Level::Error,
                key: key.to_string(),
                message: format!(
                    "`{key}` is one string; write it as an argument list, such as [\"sh\", \"-c\", {s:?}] when it needs a shell"
                ),
            });
        return;
    }
    let texts: Vec<&str> = match v {
        Value::String(s) => vec![s.as_str()],
        Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    for text in texts {
        for name in placeholders(text) {
            if allowed.contains(&name.as_str()) {
                continue;
            }
            let hint = OLD_PLACEHOLDERS
                .iter()
                .find(|(old, _)| *old == name)
                .map(|(_, new)| format!(" (v0.23.0's `{{{name}}}` is now `{{{new}}}`)"))
                .unwrap_or_default();
            let known = if allowed.is_empty() {
                "it takes none".to_string()
            } else {
                format!(
                    "it takes {}",
                    allowed
                        .iter()
                        .map(|a| format!("{{{a}}}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            };
            out.push(Finding {
                level: Level::Warning,
                key: key.to_string(),
                message: format!("unknown placeholder `{{{name}}}` in `{key}`{hint}; {known}"),
            });
        }
    }
}

fn get<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(v, |acc, k| acc.get(k))
}

fn one_of(v: &Value, path: &str, allowed: &[&str], out: &mut Vec<Finding>) {
    if let Some(s) = get(v, path).and_then(Value::as_str)
        && !allowed.contains(&s)
    {
        out.push(Finding {
            level: Level::Error,
            key: path.to_string(),
            message: format!("`{path}` is {s:?}; it takes {}", allowed.join(", ")),
        });
    }
}

/// Every finding for one file's parsed contents. `version` problems are
/// reported by the loader, which knows which layer a file is.
pub fn check_value_tree(v: &Value) -> Vec<Finding> {
    let mut out = Vec::new();
    walk("", v, &mut out);
    one_of(v, "land.mode", &["local", "host"], &mut out);
    one_of(v, "land.host", &["github", "gitlab"], &mut out);
    one_of(v, "land.checks", &["gate", "quick", "none"], &mut out);
    if get(v, "land.strategy").is_some() {
        out.push(Finding {
            level: Level::Note,
            key: "land.strategy".into(),
            message: "`[land] strategy` is read from v0.25.x; this release always rebases".into(),
        });
    }
    if let Some(t) = get(v, "verify.timeout").and_then(Value::as_str)
        && crate::util::parse_duration(t).is_none()
    {
        out.push(Finding {
            level: Level::Error,
            key: "verify.timeout".into(),
            message: format!(
                "`verify.timeout` is {t:?}; write a duration such as \"30m\" or \"1h\""
            ),
        });
    }
    let checks: Vec<String> = get(v, "verify.checks")
        .and_then(Value::as_table)
        .map(|t| t.keys().cloned().collect())
        .unwrap_or_default();
    let mut lists: Vec<(String, &Value)> = Vec::new();
    for k in ["verify.quick", "verify.gate"] {
        if let Some(x) = get(v, k) {
            lists.push((k.to_string(), x));
        }
    }
    if let Some(Value::Table(b)) = get(v, "branches") {
        for (name, bt) in b {
            if let Some(g) = bt.get("gate") {
                lists.push((format!("branches.{name}.gate"), g));
            }
        }
    }
    for (key, list) in lists {
        for name in list
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if !checks.iter().any(|c| c == name) {
                out.push(Finding {
                    level: Level::Error,
                    key: key.clone(),
                    message: format!(
                        "`{key}` names `{name}`, which has no command under [verify.checks]"
                    ),
                });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(text: &str) -> Vec<Finding> {
        check_value_tree(&toml::from_str::<Value>(text).unwrap())
    }

    #[test]
    fn a_full_v024_file_has_no_findings() {
        let f = check(
            r#"version = 3
[branches.feature]
name = "feat/{name}"
base = "main"
[worktree]
location = "../{repo}-{id}"
env = { copy = [".env"] }
shared = [".yarn/cache"]
ports = { vars = ["PORT"], base = 3100, stride = 10 }
hooks = { on_create = ["./scripts/wt-db", "create", "{id}"] }
[verify]
quick = ["lint"]
gate = ["lint", "test"]
timeout = "30m"
setup = ["just", "setup"]
[verify.checks]
lint = ["just", "lint"]
test = ["just", "test", "{target}"]
[land]
mode = "host"
host = "github"
checks = "quick"
[guards]
provisioned = true
"#,
        );
        assert!(f.is_empty(), "{f:?}");
    }

    #[test]
    fn reports_unknown_keys_and_later_sections() {
        let f = check("[land]\nmdoe = \"host\"\n[agents.claude]\npreset = \"claude\"\n");
        assert!(
            f.iter()
                .any(|x| x.level == Level::Warning && x.key == "land.mdoe")
        );
        assert!(
            f.iter()
                .any(|x| x.level == Level::Note && x.message.contains("v0.25.0"))
        );
    }

    #[test]
    fn reports_one_string_commands_with_the_list_form() {
        let f = check("[verify.checks]\nlint = \"just lint\"\n");
        assert_eq!(f[0].level, Level::Error);
        assert!(
            f[0].message.contains("[\"sh\", \"-c\", \"just lint\"]"),
            "{}",
            f[0].message
        );
    }

    #[test]
    fn names_the_new_spelling_of_an_old_placeholder() {
        let f = check("[worktree.hooks]\non_create = [\"x\", \"{worktree_id}\"]\n");
        assert!(f[0].message.contains("is now `{id}`"), "{}", f[0].message);
    }

    #[test]
    fn checks_values_and_check_names() {
        let f =
            check("[land]\nmode = \"cloud\"\n[verify]\ngate = [\"test\"]\ntimeout = \"soon\"\n");
        assert_eq!(
            f.iter().filter(|x| x.level == Level::Error).count(),
            3,
            "{f:?}"
        );
    }
}
